//! Per-object sync. A local change becomes one task per connection and
//! object; a webhook becomes one task that names the remote records it
//! changed. Each task reads one destination record and applies the same
//! per-key logic as a full pass (`engine::process_key`), so a comment or a
//! push reaches the destination in seconds instead of after a pass.
//!
//! The full pass remains the authority. Work that one record cannot decide
//! (summaries, an absent record, a conflict, a legacy mapping) requests a
//! full pass instead (`store::wake_connection`).
use super::{engine, local, remote, store, text, Item};
use crate::{vcs, App, Code, Error};
use diesel::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::time::Duration;
use uuid::Uuid;

/// Local changes to export.
pub const ITEM_QUEUE: &str = "sync:item";
/// Webhooks that name remote records to import.
pub const WEBHOOK_QUEUE: &str = "sync:webhook";
pub const ITEM_PRIORITY: i64 = 100;
pub const WEBHOOK_PRIORITY: i64 = 50;
/// A task that failed waits below new work.
pub const RETRY_PRIORITY: i64 = 10;
/// Attempts before a task gives its object to a full pass.
pub const MAX_ATTEMPTS: u32 = 6;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Task {
    pub connection_id: Uuid,
    /// The local object key of an exported change.
    #[serde(default)]
    pub key: Option<String>,
    /// The digest of a stored webhook body (`store::archive_webhook`).
    #[serde(default)]
    pub webhook: Option<String>,
    #[serde(default)]
    pub attempt: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Synced,
    /// Nothing to do: the connection is paused, gone, or the key is equal.
    Unchanged,
    /// Try the same task again after this delay.
    Retry(Duration),
    /// A pass was requested for this work. A partial pass reads the
    /// records that changed at the destination and the unsynced local ones.
    Deferred(String),
    /// A full pass was requested for this work.
    DeferredFull(String),
    /// No pass can help until a person acts (an open conflict). Its
    /// resolution requests a full pass.
    Waiting(String),
}

/// Event kinds that the dispatcher turns into per-object tasks. The outbox
/// does not request a pass for these (see `outbox::emit`).
pub fn covered(kind: &str) -> bool {
    matches!(
        kind,
        "pr_opened"
            | "pr_updated"
            | "pr_closed"
            | "pr_reopened"
            | "pr_retargeted"
            | "pr_merged"
            | "pr_head_moved"
            | "pr_comment"
            | "pr_comment_edited"
            | "pr_comment_deleted"
            | "pr_review"
            | "status_set"
            | "push"
            | "ref_create"
            | "ref_delete"
            | "tag_create"
            | "tag_delete"
            | "pr_labeled"
            | "pr_unlabeled"
            | "pr_assigned"
            | "pr_unassigned"
            | "pr_review_requested"
            | "pr_review_request_removed"
            | "pr_ready_for_review"
            | "pr_converted_to_draft"
            | "issue_opened"
            | "issue_updated"
            | "issue_closed"
            | "issue_reopened"
            | "issue_comment"
            | "issue_comment_edited"
            | "issue_comment_deleted"
            | "issue_labeled"
            | "issue_unlabeled"
            | "issue_assigned"
            | "issue_unassigned"
            | "label_created"
            | "label_updated"
            | "label_deleted"
    )
}

/// The sync object keys that one outbox event changed. `None` means the
/// event is not covered and the outbox already requested a pass.
pub fn event_keys(
    conn: &mut PgConnection,
    repo_id: Uuid,
    kind: &str,
    payload_cbor: &[u8],
) -> Result<Option<Vec<String>>, Error> {
    use vcsstar_types::EventPayload;
    if !covered(kind) {
        return Ok(None);
    }
    let Ok(event) = vcsstar_types::decode_event(payload_cbor) else {
        return Ok(None);
    };
    let keys = match &event.payload {
        EventPayload::Variant0(p) => ref_key(&p.r#ref),
        EventPayload::Variant1(p) => ref_key(&p.r#ref),
        EventPayload::Variant6(p) => {
            vec![format!("status:{}:{}", p.sha, super::encoded(&p.context))]
        }
        EventPayload::Variant2(p) => {
            if let Some(id) = p
                .comment_id
                .as_deref()
                .filter(|_| kind.starts_with("pr_comment"))
            {
                vec![format!("comment:{id}")]
            } else if let Some(id) = p.review_id.as_deref().filter(|_| kind == "pr_review") {
                vec![format!("review:{id}")]
            } else {
                use vcsstar_db::schema::pull_requests as pr;
                let number = i32::try_from(p.number).map_err(|_| Error::invalid("PR number"))?;
                match pr::table
                    .filter(pr::repo_id.eq(repo_id))
                    .filter(pr::number.eq(number))
                    .select(pr::id)
                    .first::<Uuid>(conn)
                    .optional()?
                {
                    Some(id) => vec![format!("pr:{id}")],
                    None => vec![],
                }
            }
        }
        EventPayload::Variant8(p) => {
            if let Some(id) = p
                .comment_id
                .as_deref()
                .filter(|_| kind.starts_with("issue_comment"))
            {
                vec![format!("comment:{id}")]
            } else {
                use vcsstar_db::schema::issues;
                let number = i32::try_from(p.number).map_err(|_| Error::invalid("issue number"))?;
                match issues::table
                    .filter(issues::repo_id.eq(repo_id))
                    .filter(issues::number.eq(number))
                    .select(issues::id)
                    .first::<Uuid>(conn)
                    .optional()?
                {
                    Some(id) => vec![format!("issue:{id}")],
                    None => vec![],
                }
            }
        }
        // A deleted label still names its key; the label id is the key.
        EventPayload::Variant9(p) => vec![format!("label:{}", p.label.id)],
        _ => return Ok(None),
    };
    Ok(Some(keys))
}
fn ref_key(name: &str) -> Vec<String> {
    if name.starts_with("refs/heads/") || name.starts_with("refs/tags/") {
        vec![format!("ref:{name}")]
    } else {
        vec![]
    }
}

/// The corndogs submission key of an export task: one per event and
/// connection, so a second edit within the receipt retention is a new
/// task. Long object keys (ref names) are hashed to fit 128 bytes.
pub fn item_submission_key(connection: Uuid, key: &str, seq: i64) -> String {
    format!("item:{}:{}:{seq}", connection.simple(), short_hash(key))
}
pub fn webhook_submission_key(connection: Uuid, digest: &str) -> String {
    format!(
        "hook:{}:{}",
        connection.simple(),
        &digest[..digest.len().min(48)]
    )
}
fn short_hash(s: &str) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(&Sha256::digest(s.as_bytes())[..8])
}

pub fn encode(task: &Task) -> Vec<u8> {
    let mut out = Vec::new();
    ciborium::ser::into_writer(task, &mut out).expect("cbor encode");
    out
}
pub fn decode(bytes: &[u8]) -> Option<Task> {
    ciborium::de::from_reader(bytes).ok()
}

/// Run one task. The caller completes, parks, or drops it by the outcome.
pub fn run(app: &App, task: &Task) -> Result<Outcome, Error> {
    let outcome = match (&task.key, &task.webhook) {
        (Some(key), _) => sync_key(app, task.connection_id, key, None, task.attempt)?,
        (None, Some(digest)) => webhook(app, task, digest)?,
        (None, None) => Outcome::Unchanged,
    };
    match &outcome {
        Outcome::Deferred(reason) => {
            let mut conn = app.conn()?;
            store::request_pass(&mut conn, task.connection_id)?;
            tracing::info!(connection=%task.connection_id, key=?task.key, reason, "sync object deferred to a pass");
        }
        Outcome::DeferredFull(reason) => {
            let mut conn = app.conn()?;
            store::wake_connection(&mut conn, task.connection_id)?;
            tracing::info!(connection=%task.connection_id, key=?task.key, reason, "sync object deferred to a full pass");
        }
        Outcome::Waiting(reason) => {
            tracing::debug!(connection=%task.connection_id, key=?task.key, reason, "sync object waits");
        }
        _ => {}
    }
    Ok(outcome)
}

/// A replica without a remote id is an export that may have reached the
/// destination. Only a refusal before or by the destination proves that
/// nothing was created; anything else goes to a pass, which finds markers.
fn nothing_created(error: Option<&str>) -> bool {
    error.is_some_and(|e| {
        e.contains("parent")
            || e.contains(": HTTP 4")
            || e.contains("held for an outage or rate limit")
            || e.contains("rate limit reached")
    })
}

/// Records the legacy mirror imported carry a GitHub id. Without a replica,
/// only a full pass can map them (`engine::legacy_keys`).
fn legacy_owned(conn: &mut PgConnection, key: &str) -> Result<bool, Error> {
    use vcsstar_db::schema::{pr_comments as pc, pr_reviews as rv, pull_requests as pr};
    let Some((kind, id)) = key.split_once(':') else {
        return Ok(false);
    };
    let Ok(id) = Uuid::parse_str(id) else {
        return Ok(false);
    };
    Ok(match kind {
        "pr" => pr::table
            .find(id)
            .select(pr::github_number)
            .first::<Option<i32>>(conn)
            .optional()?
            .flatten()
            .is_some(),
        "comment" => pc::table
            .find(id)
            .select(pc::github_id)
            .first::<Option<i64>>(conn)
            .optional()?
            .flatten()
            .is_some(),
        "review" => rv::table
            .find(id)
            .select(rv::github_id)
            .first::<Option<i64>>(conn)
            .optional()?
            .flatten()
            .is_some(),
        _ => false,
    })
}

/// A full pass publishes a ref after a closed request whose comparison
/// still needs that ref (`engine::refs_after_github_prs`). Leave such a ref
/// to the pass.
fn ref_waits_for_request(
    conn: &mut PgConnection,
    c: &store::Connection,
    repo: &vcsstar_db::models::Repo,
    key: &str,
    local: Option<&Item>,
    remote_sha: Option<&str>,
) -> Result<bool, Error> {
    if c.provider != "github" {
        return Ok(false);
    }
    let Some(remote_sha) = remote_sha else {
        return Ok(false);
    };
    let name = key.trim_start_matches("ref:");
    use vcsstar_db::schema::pull_requests as pr;
    let ids: Vec<Uuid> = pr::table
        .filter(pr::repo_id.eq(c.repo_id))
        .filter(pr::state.ne("open"))
        .filter(pr::base_ref.eq(name).or(pr::head_ref.eq(name)))
        .select(pr::id)
        .load(conn)?;
    for id in ids {
        let pr_key = format!("pr:{id}");
        if store::replica(conn, c.id, &pr_key)?
            .and_then(|r| r.remote_id)
            .is_some_and(|id| id.starts_with("pr:"))
        {
            continue;
        }
        let Some(item) = local::current(conn, repo, &pr_key)? else {
            continue;
        };
        for (branch, commit) in [("base_ref", "base_sha"), ("head_ref", "head_sha")] {
            if branch == "head_ref" && !text(&item.data, "head_remote").is_empty() {
                continue;
            }
            if text(&item.data, branch) == name
                && text(&item.data, commit) == remote_sha
                && local.is_none_or(|l| text(&l.data, "sha") != remote_sha)
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn parent_of(item: Option<&Item>) -> Option<String> {
    item.and_then(|i| i.data.get("parent"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// Reconcile one key of one connection. `hint` is the remote id of a
/// record that a webhook named and that has no replica yet.
pub fn sync_key(
    app: &App,
    connection: Uuid,
    key: &str,
    hint: Option<&str>,
    attempt: u32,
) -> Result<Outcome, Error> {
    let mut conn = app.conn()?;
    let c = match store::connection(&mut conn, connection) {
        Ok(c) => c,
        Err(e) if e.code == Code::NotFound => return Ok(Outcome::Unchanged),
        Err(e) => return Err(e),
    };
    if c.paused || (!c.inbound_enabled && !c.outbound_enabled) {
        return Ok(Outcome::Unchanged);
    }
    if c.provision_pending || (!c.setup_done && c.outbound_enabled) {
        return Ok(Outcome::Deferred("connection setup".into()));
    }
    if !engine::try_key_lock(&mut conn, c.id, key)? {
        return Ok(Outcome::Retry(Duration::from_secs(2)));
    }
    let result = locked(app, &mut conn, &c, key, hint, attempt);
    // Release the lock even when the work failed; the pooled connection
    // is reused.
    let unlocked = engine::key_unlock(&mut conn, c.id, key);
    let outcome = result?;
    unlocked?;
    Ok(outcome)
}

fn locked(
    app: &App,
    conn: &mut vcsstar_db::DbConn,
    c: &store::Connection,
    key: &str,
    hint: Option<&str>,
    attempt: u32,
) -> Result<Outcome, Error> {
    let (_, repo) = local::load_repo(conn, c.repo_id)?;
    let local = local::current(conn, &repo, key)?;
    let replica = store::replica(conn, c.id, key)?;
    if !store::object_conflicts(conn, c.repo_id, key)?.is_empty() {
        return Ok(Outcome::Waiting("open conflict".into()));
    }
    if replica.is_none() && hint.is_none() && legacy_owned(conn, key)? {
        return Ok(Outcome::DeferredFull("record of the legacy mirror".into()));
    }
    if let Some(p) = replica.as_ref().filter(|p| p.remote_id.is_none()) {
        if p.placeholder() || !nothing_created(p.last_error.as_deref()) {
            return Ok(Outcome::DeferredFull("unconfirmed export".into()));
        }
    }
    let client = remote::client(app, conn, c, None)?;
    let dir = vcs::hydrate(app, conn, &repo)?;
    let remote_id = replica
        .as_ref()
        .and_then(|p| p.remote_id.clone())
        .or_else(|| hint.map(str::to_owned))
        .or_else(|| (key.starts_with("ref:") || key.starts_with("status:")).then(|| key.into()));
    let mut parent_key =
        |conn: &mut PgConnection, remote: &str| store::key_for_remote(conn, c.id, remote);
    let r = match &remote_id {
        None => None,
        Some(id) => match remote::read_one(app, conn, c, &client, &dir, id, &mut parent_key)? {
            remote::ReadOne::Found(r) => Some(r),
            remote::ReadOne::Absent => {
                // A status list cannot show a deletion; a ref list can.
                if !key.starts_with("ref:")
                    && replica.as_ref().is_some_and(|p| p.remote_base.is_some())
                {
                    return Ok(Outcome::DeferredFull(
                        "remote status record not found".into(),
                    ));
                }
                None
            }
            remote::ReadOne::Unsupported(why) => return Ok(Outcome::DeferredFull(why.into())),
        },
    };
    if key.starts_with("ref:")
        && c.outbound_enabled
        && ref_waits_for_request(
            conn,
            c,
            &repo,
            key,
            local.as_ref(),
            r.as_ref().map(|r| text(&r.item.data, "sha")),
        )?
    {
        return Ok(Outcome::Deferred("ref waits for its pull request".into()));
    }
    // A comment can arrive before its request exists at the destination.
    let mut replicas = BTreeMap::new();
    let parent = parent_of(local.as_ref()).or_else(|| parent_of(r.as_ref().map(|r| &r.item)));
    if let Some(parent) = &parent {
        if let Some(p) = store::replica(conn, c.id, parent)? {
            replicas.insert(parent.clone(), p);
        }
    }
    // A new remote copy: no replica, or one whose earlier attempt was
    // refused before anything was created (checked above).
    let creates = replica.as_ref().is_none_or(|p| p.remote_id.is_none())
        && local.is_some()
        && r.is_none()
        && matches!(
            key.split(':').next(),
            Some("pr" | "comment" | "review" | "issue" | "label")
        );
    if let Some(p) = replica.clone().filter(|p| !p.placeholder()) {
        replicas.insert(key.to_string(), p);
    }
    if creates {
        // Written before the destination call: if this worker dies after
        // the call, the next attempt leaves the object to a full pass.
        store::save_replica(conn, c.id, key, None, None, None, store::EXPORTING, None)?;
    }
    let before = fingerprint(store::replica(conn, c.id, key)?)?;
    let mut cx = engine::Cx {
        app,
        c,
        client: &client,
        dir: &dir,
        remote: r.map(|r| (key.to_string(), r)).into_iter().collect(),
        replicas,
        problems: Vec::new(),
    };
    if let engine::Step::Stop = engine::process_key(&mut cx, conn, key)? {
        return Ok(Outcome::Unchanged);
    }
    if !cx.problems.is_empty() {
        let problem = cx.problems.join("; ");
        if attempt + 1 >= MAX_ATTEMPTS {
            return Ok(Outcome::DeferredFull(format!(
                "retries exhausted: {problem}"
            )));
        }
        tracing::info!(connection=%c.id, key, attempt, problem, "sync object will retry");
        return Ok(Outcome::Retry(Duration::from_secs(2u64 << attempt.min(6))));
    }
    let after = fingerprint(store::replica(conn, c.id, key)?)?;
    Ok(if after != before || creates {
        Outcome::Synced
    } else {
        Outcome::Unchanged
    })
}

type Fingerprint = (Option<String>, String, Option<Value>, Option<Value>);

/// What a replica says about content: attribution fields of the remote
/// copy can be rewritten without a change.
fn fingerprint(p: Option<store::Replica>) -> Result<Option<Fingerprint>, Error> {
    let Some(p) = p else { return Ok(None) };
    let data = |v: &Option<Value>| -> Result<Option<Value>, Error> {
        Ok(store::item(v)?.map(|i| serde_json::json!([i.kind, i.data])))
    };
    Ok(Some((
        p.remote_id.clone(),
        p.outcome.clone(),
        data(&p.local_base)?,
        data(&p.remote_base)?,
    )))
}

/// The remote ids that a webhook body names, by its shape. `None` means
/// the body needs a pass (an unknown event or an issue that is not a
/// request).
pub fn webhook_targets(c: &store::Connection, body: &Value) -> Option<Vec<String>> {
    let number = |v: &Value| v.as_u64().map(|n| n.to_string());
    if c.provider == "github" {
        let event = crate::github_webhooks::classify(body)?;
        return match event {
            "push" => Some(vec![format!("ref:{}", text(body, "ref"))]),
            "pull_request" => Some(vec![format!("pr:{}", number(&body["number"])?)]),
            "issue_comment" => Some(vec![format!(
                "{}:{}:{}",
                if body
                    .pointer("/issue/pull_request")
                    .is_some_and(|v| !v.is_null())
                {
                    "comment"
                } else {
                    "issue-comment"
                },
                number(&body["issue"]["number"])?,
                number(&body["comment"]["id"])?
            )]),
            "issues" => {
                if body
                    .pointer("/issue/pull_request")
                    .is_some_and(|v| !v.is_null())
                {
                    return Some(vec![format!("pr:{}", number(&body["issue"]["number"])?)]);
                }
                Some(vec![format!("issue:{}", number(&body["issue"]["number"])?)])
            }
            "label" => Some(vec![format!("label:{}", number(&body["label"]["id"])?)]),
            "pull_request_review_comment" => Some(vec![format!(
                "inline:{}:{}",
                number(&body["pull_request"]["number"])?,
                number(&body["comment"]["id"])?
            )]),
            "pull_request_review" => Some(vec![format!(
                "review:{}:{}",
                number(&body["pull_request"]["number"])?,
                number(&body["review"]["id"])?
            )]),
            "status" => Some(vec![format!(
                "status:{}:{}",
                text(body, "sha"),
                super::encoded(text(body, "context"))
            )]),
            "ping" => Some(vec![]),
            _ => None,
        };
    }
    match text(body, "object_kind") {
        "push" | "tag_push" => Some(vec![format!("ref:{}", text(body, "ref"))]),
        "merge_request" => Some(vec![format!(
            "pr:{}",
            number(&body["object_attributes"]["iid"])?
        )]),
        "note"
            if body.get("merge_request").is_some()
                && body
                    .pointer("/object_attributes/type")
                    .is_none_or(Value::is_null) =>
        {
            Some(vec![format!(
                "comment:{}:{}",
                number(&body["merge_request"]["iid"])?,
                number(&body["object_attributes"]["id"])?
            )])
        }
        _ => None,
    }
}

/// Import the records that one stored webhook names.
fn webhook(app: &App, task: &Task, digest: &str) -> Result<Outcome, Error> {
    let mut conn = app.conn()?;
    let c = match store::connection(&mut conn, task.connection_id) {
        Ok(c) => c,
        Err(e) if e.code == Code::NotFound => return Ok(Outcome::Unchanged),
        Err(e) => return Err(e),
    };
    if c.paused || !c.inbound_enabled {
        return Ok(Outcome::Unchanged);
    }
    let Some(body) = store::webhook_body(&mut conn, c.id, digest)? else {
        return Ok(Outcome::Unchanged);
    };
    let Some(targets) = webhook_targets(&c, &body) else {
        return Ok(Outcome::Deferred("webhook names no single record".into()));
    };
    let mut keys = Vec::with_capacity(targets.len());
    for remote_id in targets {
        let key = match store::key_for_remote(&mut conn, c.id, &remote_id)? {
            Some(key) => key,
            None if remote_id.starts_with("ref:") || remote_id.starts_with("status:") => {
                remote_id.clone()
            }
            None => match new_remote_key(app, &mut conn, &c, &remote_id)? {
                Some(key) => key,
                None => return Ok(Outcome::Deferred("new remote record needs a pass".into())),
            },
        };
        keys.push((key, remote_id));
    }
    // `sync_key` takes its own pooled connection.
    drop(conn);
    let mut result = Outcome::Unchanged;
    for (key, remote_id) in keys {
        match sync_key(app, c.id, &key, Some(&remote_id), task.attempt)? {
            Outcome::Unchanged => {}
            Outcome::Synced => result = Outcome::Synced,
            other => return Ok(other),
        }
    }
    Ok(result)
}

/// The local key for a remote record that has no replica: its marker, when
/// the marker names a local object of the same kind, else the key that a
/// full pass would give it (`engine::key_for`).
fn new_remote_key(
    app: &App,
    conn: &mut vcsstar_db::DbConn,
    c: &store::Connection,
    remote_id: &str,
) -> Result<Option<String>, Error> {
    // Legacy mirrors map GitHub numbers to existing rows.
    if c.provider == "github"
        && crate::mirror::state_for(conn, c.repo_id)?.is_some_and(|s| {
            s.provider == c.provider
                && s.host == c.host
                && s.github_repo.eq_ignore_ascii_case(&c.project)
        })
    {
        return Ok(None);
    }
    // A request converted from a history issue keeps the issue's replica.
    if let Some(n) = remote_id.strip_prefix("pr:") {
        if store::key_for_remote(conn, c.id, &format!("summary:{n}"))?.is_some() {
            return Ok(None);
        }
    }
    let (_, repo) = local::load_repo(conn, c.repo_id)?;
    let client = remote::client(app, conn, c, None)?;
    let dir = vcs::hydrate(app, conn, &repo)?;
    let mut parent_key =
        |conn: &mut PgConnection, remote: &str| store::key_for_remote(conn, c.id, remote);
    let remote::ReadOne::Found(r) =
        remote::read_one(app, conn, c, &client, &dir, remote_id, &mut parent_key)?
    else {
        return Ok(None);
    };
    if let Some(marked) = r.key.as_deref() {
        let original = local::current(conn, &repo, marked)?;
        return Ok(original
            .filter(|o| o.kind == r.item.kind || (o.kind == "review" && r.item.kind == "comment"))
            .map(|_| marked.to_string()));
    }
    Ok(Some(format!(
        "{}:{}",
        r.item.kind,
        Uuid::new_v5(&c.id, remote_id.as_bytes())
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn submission_keys_fit_corndogs_limits() {
        let id = Uuid::now_v7();
        let long = format!("ref:refs/heads/{}", "x".repeat(400));
        let key = item_submission_key(id, &long, i64::MAX);
        assert!(key.len() <= 128, "{}", key.len());
        assert_ne!(
            item_submission_key(id, "comment:a", 1),
            item_submission_key(id, "comment:a", 2)
        );
        let digest = super::super::digest(&serde_json::json!({"a":1}));
        assert!(webhook_submission_key(id, &digest).len() <= 128);
    }

    #[test]
    fn covered_kinds_name_objects() {
        assert!(covered("pr_comment"));
        assert!(covered("push"));
        assert!(!covered("sync_configured"));
        assert!(!covered("repo_settings_changed"));
    }

    #[test]
    fn only_refusals_prove_nothing_was_created() {
        assert!(nothing_created(Some(
            "parent request is not synced to this destination yet"
        )));
        assert!(nothing_created(Some(
            "github POST /repos/a/b/issues/1/comments: HTTP 422"
        )));
        assert!(!nothing_created(Some(
            "github POST /repos/a/b/issues/1/comments: connection failed"
        )));
        assert!(!nothing_created(Some(
            "github POST /repos/a/b/issues/1/comments: HTTP 502"
        )));
        assert!(!nothing_created(None));
    }
}
