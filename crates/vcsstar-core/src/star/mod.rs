//! Repository sync across independent remote connections.

pub mod engine;
pub mod item;
mod landing;
pub mod local;
pub mod remote;
pub mod service;
pub mod store;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

/// Provider-neutral content. Attribution and original time are preserved.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Item {
    pub kind: String,
    pub data: Value,
    pub actor: Option<Uuid>,
    pub author: String,
    pub created_at: i64,
    pub url: Option<String>,
}

/// Fields that each system derives for itself. They never make two
/// records different. A pull request's base SHA is the base tip that its
/// own system recorded (at the last head change, or at the merge); no
/// provider API can set it.
const DERIVED: &[(&str, &str)] = &[("pr", "base_sha")];

impl Item {
    pub fn equivalent(&self, other: &Self) -> bool {
        self.kind == other.kind
            && comparable(&self.kind, &self.data) == comparable(&other.kind, &other.data)
    }
}

/// The form of a record's data that two systems can agree on. Each
/// system stores the same content with small differences that are not
/// changes:
/// - `DERIVED` fields are removed.
/// - GitHub removes white space at the end of a body and keeps white
///   space around a title. Vcsstar trims a title.
/// - A status that the mirror wrote with an App or credential has an
///   attribution (`[VcsStar: author]`, or the older `[VCSStar: author]`) at the end of its description.
/// - A fork that no longer exists is `github:<deleted>` in a GitHub
///   import and empty in a connection read.
fn comparable(kind: &str, data: &Value) -> Value {
    let Some(fields) = data.as_object() else {
        return data.clone();
    };
    let mut out = fields.clone();
    for (k, field) in DERIVED {
        if *k == kind {
            out.remove(*field);
        }
    }
    fn edit(out: &mut serde_json::Map<String, Value>, field: &str, f: &dyn Fn(&str) -> String) {
        if let Some(Value::String(s)) = out.get_mut(field) {
            *s = f(s);
        }
    }
    edit(&mut out, "title", &|s| s.trim().to_string());
    edit(&mut out, "body", &|s| s.trim_end().to_string());
    if kind == "status" {
        edit(&mut out, "description", &|s| {
            let s = s.trim_end();
            match s.rfind("[VCSStar: ").or_else(|| s.rfind("[VcsStar: ")) {
                Some(at) if s.ends_with(']') => s[..at].trim_end().to_string(),
                _ => s.to_string(),
            }
        });
    }
    if matches!(kind, "pr" | "issue") {
        // Attributes that older baselines do not have: blank is absent.
        // Label names ignore case; people and labels have no order.
        for field in ["labels", "assignees", "reviewers"] {
            if let Some(Value::Array(a)) = out.get_mut(field) {
                let mut v: Vec<String> = a
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|s| {
                        if field == "labels" {
                            s.to_lowercase()
                        } else {
                            s.to_string()
                        }
                    })
                    .collect();
                v.sort();
                v.dedup();
                *a = v.into_iter().map(Value::String).collect();
            }
        }
        out.retain(|k, v| {
            !(matches!(k.as_str(), "labels" | "assignees" | "reviewers" | "draft") && blank_attr(v))
        });
    }
    if kind == "label" {
        edit(&mut out, "name", &|s| s.trim().to_string());
        edit(&mut out, "color", &|s| {
            s.trim_start_matches('#').to_lowercase()
        });
        if out.get("description").is_some_and(|d| blank(Some(d))) {
            out.remove("description");
        }
    }
    if kind == "pr" {
        edit(&mut out, "head_remote", &|s| {
            if s == "github:<deleted>" {
                String::new()
            } else {
                s.to_string()
            }
        });
    }
    Value::Object(out)
}

/// An attribute with its default value: false, null, or an empty list.
fn blank_attr(v: &Value) -> bool {
    matches!(v, Value::Null | Value::Bool(false)) || v.as_array().is_some_and(|a| a.is_empty())
}

/// A value that holds no content: absent, null, false, zero, or empty.
fn blank(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) => s.trim().is_empty(),
        Some(Value::Array(a)) => a.is_empty(),
        Some(Value::Object(o)) => o.is_empty(),
        Some(Value::Bool(_)) | Some(Value::Number(_)) => false,
    }
}

/// At first contact (no baseline on either side), the side that only
/// adds content where the other side is blank. A repository imported
/// with no description must not conflict with its GitHub description.
fn first_contact_fill(local: &Item, remote: &Item) -> Option<Decision> {
    let a = comparable(&local.kind, &local.data);
    let b = comparable(&remote.kind, &remote.data);
    let (a, b) = (a.as_object()?, b.as_object()?);
    let differ: Vec<&String> = a
        .keys()
        .chain(b.keys())
        .filter(|k| a.get(*k) != b.get(*k))
        .collect();
    if differ.iter().all(|k| blank(a.get(*k))) {
        Some(Decision::Import)
    } else if differ.iter().all(|k| blank(b.get(*k))) {
        Some(Decision::Export)
    } else {
        None
    }
}

/// Both sides of a status changed, but one is the pending state of the
/// same run (the same target URL, not empty) that the other finished. A run never goes
/// back to pending under the same URL, so the finished state is newer.
fn finished_status(local: &Item, remote: &Item) -> Option<Decision> {
    let url = text(&local.data, "target_url");
    if local.kind != "status" || url.is_empty() || url != text(&remote.data, "target_url") {
        return None;
    }
    match (text(&local.data, "state"), text(&remote.data, "state")) {
        ("pending", r) if r != "pending" => Some(Decision::Import),
        (l, "pending") if l != "pending" => Some(Decision::Export),
        _ => None,
    }
}

/// Both sides changed, but every field that one side changed already has
/// the other side's value. The other side holds both changes, so it wins.
/// Example: the git mirror moves a GitHub request's head to the head that
/// Vcsstar has, and Vcsstar merges the request before the next pass.
fn contains_other(local: &Item, remote: &Item, lb: &Item, rb: &Item) -> Option<Decision> {
    if [remote, lb, rb].iter().any(|i| i.kind != local.kind) {
        return None;
    }
    let [l, r, lb, rb] = [local, remote, lb, rb].map(|i| comparable(&i.kind, &i.data));
    let (l, r, lb, rb) = (
        l.as_object()?,
        r.as_object()?,
        lb.as_object()?,
        rb.as_object()?,
    );
    let changed = |now: &serde_json::Map<String, Value>, base: &serde_json::Map<String, Value>| {
        now.keys()
            .chain(base.keys())
            .filter(|k| now.get(*k) != base.get(*k))
            .cloned()
            .collect::<Vec<String>>()
    };
    if changed(r, rb).iter().all(|k| r.get(k) == l.get(k)) {
        Some(Decision::Export)
    } else if changed(l, lb).iter().all(|k| l.get(k) == r.get(k)) {
        Some(Decision::Import)
    } else {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Equal,
    Import,
    Export,
    Conflict,
}

/// Compare each side with its own last acknowledged representation. A
/// summary on a remote can differ from the full local record indefinitely.
pub fn decide(
    local: Option<&Item>,
    remote: Option<&Item>,
    local_base: Option<&Item>,
    remote_base: Option<&Item>,
) -> Decision {
    fn same(a: Option<&Item>, b: Option<&Item>) -> bool {
        match (a, b) {
            (Some(a), Some(b)) => a.equivalent(b),
            (None, None) => true,
            _ => false,
        }
    }
    if same(local, remote) {
        return Decision::Equal;
    }
    match (!same(local, local_base), !same(remote, remote_base)) {
        (false, false) => Decision::Equal,
        (false, true) => Decision::Import,
        (true, false) => Decision::Export,
        (true, true) => {
            settled(local, remote, local_base, remote_base).unwrap_or(Decision::Conflict)
        }
    }
}

/// The direction for two changed sides that a rule settles without a
/// person: a blank side at first contact, a finished status, or one side
/// that already holds the other side's change.
pub fn settled(
    local: Option<&Item>,
    remote: Option<&Item>,
    local_base: Option<&Item>,
    remote_base: Option<&Item>,
) -> Option<Decision> {
    let (l, r) = (local?, remote?);
    let first = local_base.is_none() && remote_base.is_none();
    (if first {
        first_contact_fill(l, r)
    } else {
        None
    })
    .or_else(|| finished_status(l, r))
    .or_else(|| contains_other(l, r, local_base?, remote_base?))
}

pub fn digest(value: &Value) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(value.to_string().as_bytes()))
}

pub fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}
pub fn encoded(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn item(kind: &str, value: &str) -> Item {
        Item {
            kind: kind.into(),
            data: serde_json::json!({"body":value}),
            actor: None,
            author: "author".into(),
            created_at: 0,
            url: None,
        }
    }
    #[test]
    fn reconciliation_tracks_both_acknowledged_projections() {
        let full = item("review", "full");
        let summary = item("comment", "summary");
        let local_edit = item("review", "edited");
        let remote_edit = item("comment", "edited");
        assert_eq!(
            decide(Some(&full), Some(&summary), Some(&full), Some(&summary)),
            Decision::Equal
        );
        assert_eq!(
            decide(
                Some(&local_edit),
                Some(&summary),
                Some(&full),
                Some(&summary)
            ),
            Decision::Export
        );
        assert_eq!(
            decide(Some(&full), Some(&remote_edit), Some(&full), Some(&summary)),
            Decision::Import
        );
        assert_eq!(
            decide(
                Some(&local_edit),
                Some(&remote_edit),
                Some(&full),
                Some(&summary)
            ),
            Decision::Conflict
        );
        assert_eq!(
            decide(None, Some(&summary), Some(&full), Some(&summary)),
            Decision::Export
        );
        assert_eq!(
            decide(Some(&full), None, Some(&full), Some(&summary)),
            Decision::Import
        );
        assert_eq!(
            decide(None, Some(&remote_edit), Some(&full), Some(&summary)),
            Decision::Conflict
        );
        assert_eq!(
            decide(Some(&local_edit), None, Some(&full), Some(&summary)),
            Decision::Conflict
        );
        assert_eq!(decide(Some(&full), None, None, None), Decision::Export);
        assert_eq!(decide(None, Some(&full), None, None), Decision::Import);
        assert_eq!(
            decide(Some(&full), Some(&local_edit), None, None),
            Decision::Conflict
        );
        assert_eq!(
            decide(None, None, Some(&full), Some(&summary)),
            Decision::Equal
        );
        // An intentionally omitted destination stays acknowledged.
        assert_eq!(
            decide(Some(&full), None, Some(&full), None),
            Decision::Equal
        );
        assert_eq!(
            decide(
                Some(&local_edit),
                Some(&local_edit),
                Some(&full),
                Some(&full)
            ),
            Decision::Equal
        );
    }
    #[test]
    fn a_pull_requests_base_sha_never_makes_a_difference() {
        let pr = |state: &str, base: &str, head: &str| Item {
            kind: "pr".into(),
            data: serde_json::json!({"title":"t","state":state,"base_sha":base,"head_sha":head,"merge_sha":"m"}),
            actor: None,
            author: "author".into(),
            created_at: 0,
            url: None,
        };
        // First contact: a merged PR whose systems recorded different bases.
        let local = pr("merged", "m", "h");
        let remote = pr("merged", "before", "h");
        assert!(local.equivalent(&remote));
        assert_eq!(
            decide(Some(&local), Some(&remote), None, None),
            Decision::Equal
        );
        // The base branch moved here; the destination still has the old base.
        let moved = pr("open", "new", "h");
        let old = pr("open", "old", "h");
        assert_eq!(
            decide(Some(&moved), Some(&old), Some(&old), Some(&old)),
            Decision::Equal
        );
        // Other fields still count, and other kinds compare every field.
        assert!(!pr("open", "a", "h").equivalent(&pr("closed", "a", "h")));
        let mut status = item("status", "x");
        status.data["base_sha"] = serde_json::json!("a");
        let mut other = status.clone();
        other.data["base_sha"] = serde_json::json!("b");
        assert!(!status.equivalent(&other));
        // An import keeps the local base of an open PR unless its head moves.
        let mut titled = old.clone();
        titled.data["title"] = serde_json::json!("renamed");
        let imported = remote::import_projection(&moved, &titled, Some(&old)).unwrap();
        assert_eq!(imported.data["title"], "renamed");
        assert_eq!(imported.data["base_sha"], "new");
        let pushed = pr("open", "newest", "h2");
        let imported = remote::import_projection(&moved, &pushed, Some(&old)).unwrap();
        assert_eq!(imported.data["base_sha"], "newest");
        let imported = remote::import_projection(&moved, &titled, None).unwrap();
        assert_eq!(imported.data["base_sha"], "new");
    }
    #[test]
    fn storage_differences_are_not_changes() {
        let with = |kind: &str, data: serde_json::Value| Item {
            kind: kind.into(),
            data,
            actor: None,
            author: "author".into(),
            created_at: 0,
            url: None,
        };
        // GitHub drops white space at the end of a body.
        let local = with("pr", serde_json::json!({"title":"t","body":"text\n"}));
        let remote = with("pr", serde_json::json!({"title":"t","body":"text"}));
        assert!(local.equivalent(&remote));
        // A local edit after an export still exports, not a conflict.
        let edited = with("comment", serde_json::json!({"body":"report v2\n\n\n"}));
        let base = with("comment", serde_json::json!({"body":"report v1\n\n\n"}));
        let trimmed = with("comment", serde_json::json!({"body":"report v1"}));
        assert_eq!(
            decide(Some(&edited), Some(&trimmed), Some(&base), Some(&base)),
            Decision::Export
        );
        // Leading white space in a body is content.
        let code = with("comment", serde_json::json!({"body":"    code"}));
        assert!(!code.equivalent(&with("comment", serde_json::json!({"body":"code"}))));
        // Titles are trimmed on both ends.
        let spaced = with("pr", serde_json::json!({"title":" fix: x ","body":""}));
        let plain = with("pr", serde_json::json!({"title":"fix: x","body":""}));
        assert!(spaced.equivalent(&plain));
        // The mirror's attribution on a status description.
        let status = |d: &str, state: &str| {
            with(
                "status",
                serde_json::json!({"sha":"s","context":"c","state":state,"target_url":"u","description":d}),
            )
        };
        assert!(status("CI build passed", "success").equivalent(&status(
            "CI build passed [VCSStar: ci@github.com]",
            "success"
        )));
        assert!(!status("CI build passed", "success").equivalent(&status(
            "CI build failed [VCSStar: ci@github.com]",
            "success"
        )));
        // A fork that no longer exists.
        let gone = with(
            "pr",
            serde_json::json!({"title":"t","head_remote":"github:<deleted>"}),
        );
        let empty = with("pr", serde_json::json!({"title":"t","head_remote":""}));
        assert!(gone.equivalent(&empty));
        let fork = with(
            "pr",
            serde_json::json!({"title":"t","head_remote":"github:o/r"}),
        );
        assert!(!fork.equivalent(&empty));
    }
    #[test]
    fn rules_settle_two_changed_sides() {
        let settings = |d: &str, branch: &str| Item {
            kind: "settings".into(),
            data: serde_json::json!({"description":d,"default_branch":branch,"archived":false}),
            actor: None,
            author: "a".into(),
            created_at: 0,
            url: None,
        };
        // First contact: a blank local description takes the remote one.
        assert_eq!(
            decide(
                Some(&settings("", "main")),
                Some(&settings("charts", "main")),
                None,
                None
            ),
            Decision::Import
        );
        assert_eq!(
            decide(
                Some(&settings("charts", "main")),
                Some(&settings("", "main")),
                None,
                None
            ),
            Decision::Export
        );
        // Content on both sides still conflicts.
        assert_eq!(
            decide(
                Some(&settings("", "dev")),
                Some(&settings("charts", "main")),
                None,
                None
            ),
            Decision::Conflict
        );
        // With baselines, a blank is a change like any other.
        let base = settings("old", "main");
        assert_eq!(
            decide(
                Some(&settings("", "main")),
                Some(&settings("new", "main")),
                Some(&base),
                Some(&base)
            ),
            Decision::Conflict
        );
        // The finished state of the same run wins over its pending state.
        let status = |state: &str, url: &str| Item {
            kind: "status".into(),
            data: serde_json::json!({"sha":"s","context":"c","state":state,"target_url":url,"description":state}),
            actor: None,
            author: "a".into(),
            created_at: 0,
            url: None,
        };
        let base = status("pending", "run-0");
        assert_eq!(
            decide(
                Some(&status("pending", "run-1")),
                Some(&status("success", "run-1")),
                Some(&base),
                Some(&base)
            ),
            Decision::Import
        );
        assert_eq!(
            decide(
                Some(&status("failure", "run-1")),
                Some(&status("pending", "run-1")),
                Some(&base),
                Some(&base)
            ),
            Decision::Export
        );
        // No URL names no run.
        let base = status("failure", "");
        assert_eq!(
            decide(
                Some(&status("pending", "")),
                Some(&status("success", "")),
                Some(&base),
                Some(&base)
            ),
            Decision::Conflict
        );
        let base = status("pending", "run-0");
        // Another run is a real conflict.
        assert_eq!(
            decide(
                Some(&status("pending", "run-2")),
                Some(&status("success", "run-1")),
                Some(&base),
                Some(&base)
            ),
            Decision::Conflict
        );
        // The git mirror moves the GitHub head to the Vcsstar head, and the
        // request merges on Vcsstar: Vcsstar holds both changes.
        let pr = |state: &str, head: &str, merge: &str, base_sha: &str| Item {
            kind: "pr".into(),
            data: serde_json::json!({"title":"t","body":"b","state":state,"head_sha":head,"merge_sha":merge,"base_sha":base_sha}),
            actor: None,
            author: "a".into(),
            created_at: 0,
            url: None,
        };
        let base = pr("open", "h1", "", "b1");
        let merged = pr("merged", "h2", "m", "b1");
        let moved = pr("open", "h2", "", "b2");
        assert_eq!(
            decide(Some(&merged), Some(&moved), Some(&base), Some(&base)),
            Decision::Export
        );
        // The mirror image: GitHub merged, Vcsstar only has the new head.
        assert_eq!(
            decide(Some(&moved), Some(&merged), Some(&base), Some(&base)),
            Decision::Import
        );
        // A different value for a field that both sides changed conflicts.
        assert_eq!(
            decide(
                Some(&merged),
                Some(&pr("open", "h3", "", "b1")),
                Some(&base),
                Some(&base)
            ),
            Decision::Conflict
        );
    }
    #[test]
    fn destination_edits_preserve_fields_missing_from_a_projection() {
        let mut full = item("comment", "original");
        full.data = serde_json::json!({"body":"original","path":"src/main.rs","line":7,"commit_sha":"abc","parent":"pr:one"});
        let mut baseline = full.clone();
        baseline.data = serde_json::json!({"body":"src/main.rs:7\n\noriginal","path":null,"line":null,"commit_sha":null,"parent":"pr:one"});
        let mut changed = baseline.clone();
        changed.data["body"] = serde_json::json!("src/main.rs:7\n\nedited remotely");
        let imported = remote::import_projection(&full, &changed, Some(&baseline)).unwrap();
        assert_eq!(imported.data["body"], "edited remotely");
        assert_eq!(imported.data["path"], "src/main.rs");
        assert_eq!(imported.data["line"], 7);
        assert_eq!(imported.data["commit_sha"], "abc");
        // Closing a destination copy does not erase an acknowledged merge.
        let mut merged = item("pr", "body");
        merged.data["state"] = serde_json::json!("merged");
        let mut closed = merged.clone();
        closed.data["state"] = serde_json::json!("closed");
        let mut edited = closed.clone();
        edited.data["body"] = serde_json::json!("new body");
        let imported = remote::import_projection(&merged, &edited, Some(&closed)).unwrap();
        assert_eq!(imported.data["state"], "merged");
        assert_eq!(imported.data["body"], "new body");
    }
}
