//! Durable, connection-scoped reconciliation. Unrelated objects continue
//! when an item needs a resolver or destination permission.
use super::{decide, landing, local, remote, store, text, Decision, Item};
use crate::{mirror, vcs, App, Code, Error};
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Text, Uuid as SqlUuid};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

pub const QUEUE: &str = "sync:connections";
#[derive(Debug, Serialize, Deserialize)]
pub struct Task {
    pub connection_id: Uuid,
    #[serde(default)]
    pub webhook: Option<Vec<u8>>,
}

// A busy repository can have several connections. Skip their rows in this
// scan without changing their due time or putting copies on a message queue.
pub fn run_due(app: &App, prefer_requested: bool) -> Result<bool, Error> {
    let mut conn = app.conn()?;
    let mut busy = Vec::new();
    let mut requested_only = prefer_requested;
    loop {
        let candidates = store::due(&mut conn, requested_only, &busy)?;
        if candidates.is_empty() {
            if requested_only {
                requested_only = false;
                continue;
            }
            return Ok(false);
        }
        for c in candidates {
            if run_connection(app, &mut conn, &c)? {
                return Ok(true);
            }
            busy.push(c.id);
        }
    }
}

/// Existing configurations remain available through their old API. Once
/// import finishes, a connection takes over their sync work.
pub fn adopt_legacy(app: &App, conn: &mut PgConnection, only: Option<Uuid>) -> Result<(), Error> {
    if app.config.credential_key.is_none() {
        return Ok(());
    }
    use vcsstar_db::schema::{mirror_state, repos};
    let mut query = mirror_state::table.inner_join(repos::table)
        .filter(repos::mirror_enabled.eq(true))
        .filter(diesel::dsl::sql::<Bool>("NOT EXISTS (SELECT FROM sync_connections WHERE sync_connections.repo_id = mirror_state.repo_id)"))
        .select(mirror::StateRow::as_select()).into_boxed();
    if let Some(repo) = only {
        query = query.filter(mirror_state::repo_id.eq(repo));
    }
    for old in query.load::<mirror::StateRow>(conn)? {
        let secret = mirror::cred::seal(app, Uuid::new_v4().to_string().as_bytes())?;
        conn.transaction::<(),Error,_>(|conn|{
            let inserted = diesel::sql_query("INSERT INTO sync_connections(id,repo_id,provider,host,project,paused,webhook_secret,inbound_enabled,outbound_enabled) VALUES($1,$2,$3,$4,$5,$6,$7,true,true) ON CONFLICT DO NOTHING")
                .bind::<SqlUuid,_>(Uuid::now_v7()).bind::<SqlUuid,_>(old.repo_id).bind::<Text,_>(&old.provider).bind::<Text,_>(&old.host).bind::<Text,_>(&old.github_repo).bind::<Bool,_>(old.paused).bind::<diesel::sql_types::Binary,_>(&secret).execute(conn)?;
            if inserted == 0 { return Ok(()); }
            let (org,repo)=local::load_repo(conn,old.repo_id)?;
            local::emit(conn,&org,&repo,"sync_connected","legacy",None)?;
            Ok(())
        })?;
    }
    Ok(())
}

fn key_for(
    c: &store::Connection,
    r: &remote::RemoteItem,
    remote_keys: &BTreeMap<&str, &str>,
    known: &BTreeMap<String, Item>,
    legacy: &BTreeMap<String, String>,
) -> String {
    if matches!(
        r.item.kind.as_str(),
        "ref" | "settings" | "status" | "history"
    ) {
        return r.id.clone();
    }
    if let Some(mapped) = remote_keys.get(r.id.as_str()) {
        return (*mapped).into();
    }
    // Issue conversion preserves GitHub's number and comment IDs, including
    // comments written directly on GitHub without a Vcsstar marker.
    if c.provider == "github" {
        let old =
            r.id.strip_prefix("pr:")
                .map(|n| format!("summary:{n}"))
                .or_else(|| {
                    r.id.strip_prefix("comment:")
                        .map(|id| format!("history-comment:{id}"))
                });
        if let Some(mapped) = old.as_deref().and_then(|id| remote_keys.get(id)) {
            return (*mapped).into();
        }
    }
    if let Some(key) = legacy.get(&r.id) {
        return key.clone();
    }
    // Markers recover a POST whose response was lost. They must name an
    // object in this repository; unknown markers never select another row.
    if let Some(key) = r.key.as_ref().filter(|key| {
        known.get(*key).is_some_and(|original| {
            original.kind == r.item.kind
                || (matches!(original.kind.as_str(), "pr" | "history") && r.item.kind == "summary")
                || (original.kind == "review" && r.item.kind == "comment")
        })
    }) {
        return key.clone();
    }
    // A label is one per name at both ends. At first contact, a local label
    // with the same name (case ignored) that no remote label holds yet is
    // the same label.
    if r.item.kind == "label" {
        let name = text(&r.item.data, "name").trim().to_lowercase();
        if let Some((key, _)) = known.iter().find(|(key, item)| {
            item.kind == "label"
                && text(&item.data, "name").trim().to_lowercase() == name
                && !remote_keys.values().any(|mapped| mapped == key)
        }) {
            return key.clone();
        }
    }
    format!("{}:{}", r.item.kind, Uuid::new_v5(&c.id, r.id.as_bytes()))
}
fn legacy_keys(
    conn: &mut PgConnection,
    c: &store::Connection,
) -> Result<BTreeMap<String, String>, Error> {
    let mut keys = BTreeMap::new();
    if c.provider != "github" {
        return Ok(keys);
    }
    if !mirror::state_for(conn, c.repo_id)?
        .is_some_and(|s| s.provider == c.provider && s.host == c.host && s.github_repo == c.project)
    {
        return Ok(keys);
    }
    use vcsstar_db::schema::{pr_comments as pc, pr_reviews as rv, pull_requests as pr};
    let prs: Vec<(Uuid, Option<i32>)> = pr::table
        .filter(pr::repo_id.eq(c.repo_id))
        .select((pr::id, pr::github_number))
        .load(conn)?;
    for (id, number) in prs {
        let Some(number) = number else {
            continue;
        };
        keys.insert(format!("pr:{number}"), format!("pr:{id}"));
        for (id, remote, kind) in pc::table
            .filter(pc::pr_id.eq(id))
            .select((pc::id, pc::github_id, pc::github_kind))
            .load::<(Uuid, Option<i64>, Option<String>)>(conn)?
        {
            if let Some(remote) = remote {
                keys.insert(
                    format!(
                        "{}:{number}:{remote}",
                        if kind.as_deref() == Some("review") {
                            "inline"
                        } else {
                            "comment"
                        }
                    ),
                    format!("comment:{id}"),
                );
            }
        }
        for (id, remote) in rv::table
            .filter(rv::pr_id.eq(id))
            .select((rv::id, rv::github_id))
            .load::<(Uuid, Option<i64>)>(conn)?
        {
            if let Some(remote) = remote {
                keys.insert(format!("review:{number}:{remote}"), format!("review:{id}"));
            }
        }
    }
    Ok(keys)
}
#[allow(clippy::too_many_arguments)]
pub fn read_remote(
    app: &App,
    conn: &mut PgConnection,
    c: &store::Connection,
    client: &remote::Client,
    dir: &std::path::Path,
    known: &BTreeMap<String, Item>,
    replicas: &[store::Replica],
    mode: remote::Mode<'_>,
) -> Result<(BTreeMap<String, remote::RemoteItem>, Option<remote::Scope>), Error> {
    let (raw, scope) = remote::snapshot(app, conn, c, client, dir, mode)?;
    let remote_keys = replicas
        .iter()
        .filter_map(|r| Some((r.remote_id.as_deref()?, r.object_key.as_str())))
        .collect();
    let legacy = legacy_keys(conn, c)?;
    let keys: BTreeMap<_, _> = raw
        .iter()
        .map(|r| (r.id.clone(), key_for(c, r, &remote_keys, known, &legacy)))
        .collect();
    let mut out = BTreeMap::new();
    for mut r in raw {
        store::archive(conn, c.id, &r.id, &r.raw)?;
        if let Some(parent) = r.item.data.get("parent").and_then(Value::as_str) {
            let Some(key) = keys
                .get(parent)
                .or_else(|| known.get_key_value(parent).map(|(key, _)| key))
            else {
                return Err(Error::invalid(
                    "remote comment parent missing from complete snapshot",
                ));
            };
            r.item.data["parent"] = json!(key);
        }
        let key = keys[&r.id].clone();
        match out.entry(key) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(r);
            }
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                let previous: &mut remote::RemoteItem = entry.get_mut();
                previous.item.kind = "collision".into();
                previous.item.data = json!({"error":"multiple remote records claim this local object; repair their markers at the destination","first":previous.id,"other":r.id});
            }
        }
    }
    Ok((out, scope))
}

/// The destination records behind local changes that are not synced yet:
/// a partial pass reads them, so a change that its per-object task missed
/// still converges without a full pass. A full pass also reads the records
/// of open conflicts (a status on an old revision is otherwise never read),
/// so a resolution applies and a conflict that is gone closes.
fn unsynced(
    known: &BTreeMap<String, Item>,
    replicas: &[store::Replica],
    full: bool,
) -> Result<remote::Extra, Error> {
    let by_key: BTreeMap<&str, &store::Replica> = replicas
        .iter()
        .map(|r| (r.object_key.as_str(), r))
        .collect();
    let number = |key: &str| -> Option<u64> {
        by_key
            .get(key)
            .and_then(|r| r.remote_id.as_deref())
            .and_then(|id| id.strip_prefix("pr:"))
            .and_then(|n| n.parse().ok())
    };
    let issue_number = |key: &str| -> Option<u64> {
        by_key
            .get(key)
            .and_then(|r| r.remote_id.as_deref())
            .and_then(|id| id.strip_prefix("issue:"))
            .and_then(|n| n.parse().ok())
    };
    let mut extra = remote::Extra::default();
    for (key, item) in known {
        // A conflict waits for its resolution, which requests a full pass.
        let settled = match by_key.get(key.as_str()) {
            Some(r) if r.outcome == "conflict" => !full,
            Some(r) => store::item(&r.local_base)?.is_some_and(|base| base.equivalent(item)),
            None => false,
        };
        if settled {
            continue;
        }
        match item.kind.as_str() {
            "pr" => extra.pulls.extend(number(key)),
            "issue" => extra.issues.extend(issue_number(key)),
            "label" => extra.labels = true,
            "comment" | "review" => {
                if let Some(parent) = item.data.get("parent").and_then(Value::as_str) {
                    extra.pulls.extend(number(parent));
                    extra.issues.extend(issue_number(parent));
                }
            }
            "status" => {
                let sha = text(&item.data, "sha");
                if !sha.is_empty() {
                    extra.shas.insert(sha.to_string());
                }
            }
            _ => {}
        }
    }
    Ok(extra)
}

/// The keys a partial pass may decide. A key outside the scope was not
/// read at the destination, so its absence there means nothing.
fn in_scope(
    key: &str,
    scope: &remote::Scope,
    remote: &BTreeMap<String, remote::RemoteItem>,
    known: &BTreeMap<String, Item>,
    replicas: &BTreeMap<String, store::Replica>,
) -> Result<bool, Error> {
    if remote.contains_key(key) || key == "settings" || key.starts_with("ref:") {
        return Ok(true);
    }
    // A full pass read every request and summary; it read the statuses of
    // `scope.shas` only. Status histories come with the statuses read.
    if scope.all_pulls {
        if let Some(rest) = key.strip_prefix("status:") {
            let sha = rest.split(':').next().unwrap_or("");
            return Ok(scope.shas.contains(sha));
        }
        return Ok(!key.starts_with("history:"));
    }
    // Requests read in full, by their remote id.
    let scoped_pr = |pr: &str| -> bool {
        remote.get(pr).is_some_and(|r| scope.pulls.contains(&r.id))
            || replicas
                .get(pr)
                .and_then(|p| p.remote_id.as_deref())
                .is_some_and(|id| scope.pulls.contains(id))
    };
    if key.starts_with("pr:") || key.starts_with("issue:") {
        return Ok(scoped_pr(key));
    }
    // Labels are read by a full pass, or by a partial pass when a local
    // label waits (`Extra.labels`); then the remote list is complete.
    if key.starts_with("label:") {
        return Ok(scope.labels);
    }
    let parent = |item: Option<Item>| {
        item.and_then(|i| {
            i.data
                .get("parent")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
    };
    let replica = replicas.get(key);
    let mut parents = vec![parent(known.get(key).cloned())];
    if let Some(p) = replica {
        parents.push(parent(store::item(&p.local_base)?));
        parents.push(parent(store::item(&p.remote_base)?));
    }
    if parents.iter().flatten().any(|p| scoped_pr(p)) {
        return Ok(true);
    }
    if let Some(rest) = key.strip_prefix("status:") {
        let sha = rest.split(':').next().unwrap_or("");
        return Ok(scope.shas.contains(sha));
    }
    Ok(false)
}

pub fn receive_legacy(app: &App, task: &Task) -> Result<(), Error> {
    let Some(body) = &task.webhook else {
        return Ok(());
    };
    let mut conn = app.conn()?;
    match store::connection(&mut conn, task.connection_id) {
        Ok(_) => store::receive_webhook(
            &mut conn,
            task.connection_id,
            &serde_json::from_slice(body).map_err(Error::internal)?,
        ),
        Err(e) if e.code == Code::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

pub fn run_connection(
    app: &App,
    conn: &mut vcsstar_db::DbConn,
    c: &store::Connection,
) -> Result<bool, Error> {
    // One connection pass per repository. A crashed connection releases
    // this session lock; there is no clock-based claim to outlive.
    #[derive(QueryableByName)]
    struct Locked {
        #[diesel(sql_type=Bool)]
        locked: bool,
    }
    let bits = c.repo_id.as_u128();
    let lock_key = (bits as u64 ^ (bits >> 64) as u64) as i64;
    let locked: Locked = diesel::sql_query("SELECT pg_try_advisory_lock($1) AS locked")
        .bind::<BigInt, _>(lock_key)
        .get_result(conn)?;
    if !locked.locked {
        return Ok(false);
    }
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let c = match store::connection(conn, c.id) {
            Ok(c) => c,
            Err(e) if e.code == Code::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        if c.paused
            || (!c.inbound_enabled && !c.outbound_enabled)
            || c.poll_after > time::OffsetDateTime::now_utc()
        {
            return Ok(());
        }
        let started = std::time::Instant::now();
        let result = run_locked(app, conn, &c);
        let elapsed = started.elapsed().as_millis() as u64;
        match &result {
            Ok(pass) => {
                let mode = if pass.full { "full" } else { "partial" };
                crate::metrics::sync_pass(
                    mode,
                    if pass.problems { "problems" } else { "ok" },
                    elapsed,
                    pass.calls,
                );
                tracing::info!(connection=%c.id, project=%c.project, generation=c.requested, mode, api_calls=pass.calls, elapsed_ms=elapsed, "connection sync pass finished");
            }
            Err(e) => {
                diesel::sql_query("UPDATE sync_connections SET last_error=$2,poll_after=now()+interval '60 seconds' WHERE id=$1")
                    .bind::<SqlUuid,_>(c.id).bind::<Text,_>(&e.message).execute(conn)?;
                crate::metrics::sync_pass("unknown", "error", elapsed, 0);
                tracing::info!(connection=%c.id, project=%c.project, generation=c.requested, elapsed_ms=elapsed, error=%e.message, "connection sync pass finished");
            }
        }
        result.map(|_| ())
    }));
    // Always unlock before returning the pooled connection. This also
    // releases a per-object lock that a panic left behind.
    let _ = lock_key;
    let unlock = diesel::sql_query("SELECT pg_advisory_unlock_all()").execute(conn);
    unlock?;
    match result {
        Ok(result) => result.map(|()| true),
        Err(panic) => std::panic::resume_unwind(panic),
    }
}
/// The two halves of the per-object lock: a separate keyspace from the
/// one-argument repository lock that `run_connection` takes.
fn key_lock_ids(connection: Uuid, key: &str) -> (i32, i32) {
    use sha2::{Digest, Sha256};
    let bits = connection.as_u128();
    let a = (bits as u32) ^ ((bits >> 32) as u32) ^ ((bits >> 64) as u32) ^ ((bits >> 96) as u32);
    let h = Sha256::digest(key.as_bytes());
    (a as i32, i32::from_be_bytes([h[0], h[1], h[2], h[3]]))
}
/// Take the session lock of one object on one connection, without waiting.
pub(super) fn try_key_lock(
    conn: &mut PgConnection,
    connection: Uuid,
    key: &str,
) -> Result<bool, Error> {
    #[derive(QueryableByName)]
    struct Locked {
        #[diesel(sql_type=Bool)]
        locked: bool,
    }
    let (a, b) = key_lock_ids(connection, key);
    let locked: Locked = diesel::sql_query("SELECT pg_try_advisory_lock($1,$2) AS locked")
        .bind::<diesel::sql_types::Integer, _>(a)
        .bind::<diesel::sql_types::Integer, _>(b)
        .get_result(conn)?;
    Ok(locked.locked)
}
pub(super) fn key_unlock(
    conn: &mut PgConnection,
    connection: Uuid,
    key: &str,
) -> Result<(), Error> {
    let (a, b) = key_lock_ids(connection, key);
    diesel::sql_query("SELECT pg_advisory_unlock($1,$2)")
        .bind::<diesel::sql_types::Integer, _>(a)
        .bind::<diesel::sql_types::Integer, _>(b)
        .execute(conn)?;
    Ok(())
}
/// The row id in a pull request key.
pub(super) fn pr_id(key: &str) -> Result<Uuid, Error> {
    key.strip_prefix("pr:")
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| Error::invalid("invalid PR key"))
}
fn lock_native(conn: &mut PgConnection, repo: Uuid, key: &str) -> Result<(), Error> {
    // Lock the actual row to serialize with normal API mutations.
    let (kind, id) = key.split_once(':').unwrap_or((key, ""));
    if let Ok(id) = Uuid::parse_str(id) {
        let table = match kind {
            "pr" => "pull_requests",
            "comment" => {
                diesel::sql_query("SELECT id FROM issue_comments WHERE id=$1 FOR UPDATE")
                    .bind::<SqlUuid, _>(id)
                    .execute(conn)?;
                "pr_comments"
            }
            "review" => "pr_reviews",
            "issue" => "issues",
            "label" => "labels",
            _ => return Ok(()),
        };
        diesel::sql_query(format!("SELECT id FROM {table} WHERE id=$1 FOR UPDATE"))
            .bind::<SqlUuid, _>(id)
            .execute(conn)?;
    } else if kind == "settings" {
        diesel::sql_query("SELECT id FROM repos WHERE id=$1 FOR UPDATE")
            .bind::<SqlUuid, _>(repo)
            .execute(conn)?;
    }
    Ok(())
}
fn fetch_item(
    app: &App,
    conn: &mut PgConnection,
    c: &store::Connection,
    _client: &remote::Client,
    dir: &std::path::Path,
    key: &str,
    r: &remote::RemoteItem,
) -> Result<(), Error> {
    let (source, sha) = if r.item.kind == "ref" {
        (
            key.trim_start_matches("ref:").to_string(),
            text(&r.item.data, "sha"),
        )
    } else if r.item.kind == "pr" && !text(&r.item.data, "head_sha").is_empty() {
        let number = r.id.split(':').nth(1).unwrap_or("");
        (
            if c.provider == "github" {
                format!("refs/pull/{number}/head")
            } else {
                format!("refs/merge-requests/{number}/head")
            },
            text(&r.item.data, "head_sha"),
        )
    } else {
        return Ok(());
    };
    if sha.is_empty() || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::invalid("remote revision is not a hex id"));
    }
    let client = remote::client_for(app, conn, c, None, "import_fetch")?;
    let destination = format!("refs/vcsstar/sync/{}/{}", c.id, super::digest(&json!(key)));
    match mirror::fetch_ref_for(
        dir,
        &c.git_url(app),
        (!client.token.is_empty()).then_some(client.token.as_str()),
        &source,
        &destination,
        c.provider == "github",
    ) {
        Ok(()) => {
            vcs::capture(
                app,
                conn,
                c.repo_id,
                dir,
                &[],
                &[vcsstar_vcs::RevId(sha.into())],
            )?;
            Ok(())
        }
        Err(e)
            if r.item.kind == "pr"
                && text(&r.item.data, "state") != "open"
                && e.message().contains("couldn't find remote ref") =>
        {
            // Some providers remove the hidden ref after a request closes.
            // Keep its record even when its object is no longer advertised.
            if app
                .store
                .backend()
                .object_exists(dir, &vcsstar_vcs::RevId(sha.into()), &vec![])
            {
                vcs::capture(
                    app,
                    conn,
                    c.repo_id,
                    dir,
                    &[],
                    &[vcsstar_vcs::RevId(sha.into())],
                )?;
            }
            Ok(())
        }
        Err(e) => Err(e.into()),
    }
}
/// A Vcsstar fork can use the same branch name as its parent. Resolve the
/// fork's own mirror before sending the branch name to GitHub.
fn github_fork_project(
    conn: &mut PgConnection,
    c: &store::Connection,
    key: &str,
) -> Result<Option<String>, Error> {
    use vcsstar_db::schema::pull_requests as pr;
    let id = pr_id(key)?;
    let head = pr::table
        .find(id)
        .filter(pr::repo_id.eq(c.repo_id))
        .select(pr::head_repo_id)
        .first::<Option<Uuid>>(conn)?;
    let Some(fork) = head.filter(|id| *id != c.repo_id) else {
        return Ok(None);
    };
    let mut candidates = store::connections(conn, fork)?
        .into_iter()
        .filter(|other| other.provider == "github" && other.host == c.host);
    let first = candidates.next();
    match (first, candidates.next()) {
        (Some(mirror), None) => Ok(Some(mirror.project)),
        _ => Err(Error::new(
            Code::PreconditionFailed,
            "PR head fork needs an unambiguous GitHub connection",
        )),
    }
}

fn refs_after_github_prs(
    known: &BTreeMap<String, Item>,
    remote: &BTreeMap<String, remote::RemoteItem>,
) -> BTreeSet<String> {
    let mut deferred = BTreeSet::new();
    for (key, pr) in known {
        if pr.kind != "pr"
            || text(&pr.data, "state") == "open"
            || remote.get(key).is_some_and(|r| r.item.kind == "pr")
        {
            continue;
        }
        for (branch, commit) in [("base_ref", "base_sha"), ("head_ref", "head_sha")] {
            if branch == "head_ref" && !text(&pr.data, "head_remote").is_empty() {
                continue;
            }
            let key = format!("ref:{}", text(&pr.data, branch));
            let sha = text(&pr.data, commit);
            if !sha.is_empty()
                && remote.get(&key).is_some_and(|r| r.item.data["sha"] == sha)
                && known.get(&key).is_none_or(|r| r.data["sha"] != sha)
            {
                deferred.insert(key);
            }
        }
    }
    deferred
}

/// State that one connection pass shares across its keys. The per-object
/// path in `star::item` builds the same state for a single key.
pub(super) struct Cx<'a> {
    pub app: &'a App,
    pub c: &'a store::Connection,
    pub client: &'a remote::Client,
    pub dir: &'a std::path::Path,
    pub remote: BTreeMap<String, remote::RemoteItem>,
    pub replicas: BTreeMap<String, store::Replica>,
    pub problems: Vec<String>,
}
pub(super) enum Step {
    Next,
    Stop,
}

/// Reconcile one object key. The full pass calls this for every key; the
/// per-object worker calls it for one key with a fresh remote read.
pub(super) fn process_key(
    cx: &mut Cx<'_>,
    conn: &mut vcsstar_db::DbConn,
    key: &str,
) -> Result<Step, Error> {
    let key = key.to_string();
    let app = cx.app;
    let c = cx.c;
    let client = cx.client;
    let dir = cx.dir;
    let remote = &mut cx.remote;
    let replicas = &mut cx.replicas;
    let problems = &mut cx.problems;
    let current = store::connection(conn, c.id)?;
    if current.paused || (!current.inbound_enabled && !current.outbound_enabled) {
        return Ok(Step::Stop);
    }
    // Reload local rows: another API request may have changed them while
    // the remote was read, or the preceding ref import changed a PR.
    let (org, repo) = local::load_repo(conn, c.repo_id)?;
    let local = local::current(conn, &repo, &key)?;
    let r = remote.get(&key).cloned();
    if !replicas.contains_key(&key) {
        if let (Some(local), Some(r)) = (&local, &r) {
            if r.key.as_deref() == Some(key.as_str())
                && remote::expand_projection(local, &r.item)
                    .is_some_and(|expanded| expanded.equivalent(local))
            {
                store::save_replica(
                    conn,
                    c.id,
                    &key,
                    Some(&r.id),
                    Some(local),
                    Some(&r.item),
                    "synced",
                    None,
                )?;
                if let Some(updated) = store::replica(conn, c.id, &key)? {
                    replicas.insert(key.clone(), updated);
                }
            }
        }
    }
    let replica = replicas.get(&key).cloned();
    let lb = replica
        .as_ref()
        .map(|p| store::item(&p.local_base))
        .transpose()?
        .flatten();
    let rb = replica
        .as_ref()
        .map(|p| store::item(&p.remote_base))
        .transpose()?
        .flatten();
    if r.as_ref().is_some_and(|r| r.item.kind == "collision") {
        store::record_conflict(conn, c, &key, local.as_ref(), r.as_ref().map(|r| &r.item))?;
        problems.push(format!(
            "{key}: duplicate remote markers; repair the affected records"
        ));
        return Ok(Step::Next);
    }
    let mut decision = decide(
        local.as_ref(),
        r.as_ref().map(|r| &r.item),
        lb.as_ref(),
        rb.as_ref(),
    );
    if c.provider == "github" && c.outbound_enabled && key.starts_with("pr:") {
        let retry_omitted = decision == Decision::Equal
            && local.is_some()
            && r.is_none()
            && lb.is_some()
            && rb.is_none();
        let repair = local.as_ref().zip(r.as_ref()).is_some_and(|(pr, copy)| {
            copy.key.as_deref() == Some(&key)
                && ((decision == Decision::Equal && copy.item.kind == "summary")
                    || remote::resume_github_pr(
                        pr,
                        copy,
                        rb.as_ref(),
                        replica.as_ref().and_then(|p| p.remote_id.as_deref()),
                    ))
        });
        if retry_omitted || repair {
            decision = Decision::Export;
        } else if rb.as_ref().is_some_and(|old| old.kind == "summary")
            && r.as_ref().is_some_and(|copy| copy.item.kind == "pr")
        {
            decision = Decision::Conflict;
        }
    }
    // Importing a target ref updates base_sha on its open PRs before
    // the worker reads their metadata. That derived change belongs to
    // the same merge as the remote PR transition.
    let merged_base_move =
        decision == Decision::Conflict
            && local.as_ref().zip(lb.as_ref()).zip(r.as_ref()).is_some_and(
                |((now, old), remote)| {
                    if now.kind != "pr"
                        || old.kind != "pr"
                        || remote.item.kind != "pr"
                        || now.data["state"] != "open"
                        || remote.item.data["state"] != "merged"
                        || now.data["base_ref"] != remote.item.data["base_ref"]
                        || now.data["base_sha"] != remote.item.data["merge_sha"]
                    {
                        return false;
                    }
                    let mut prior = now.data.clone();
                    prior["base_sha"] = old.data["base_sha"].clone();
                    prior == old.data
                },
            );
    if merged_base_move {
        decision = Decision::Import;
    }
    // A GitHub echo can differ from both baselines. Acknowledge only the
    // remote side so a pending local status can still be exported.
    let github_status = c.provider == "github" && key.starts_with("status:");
    let skip_native_status =
        |conn: &mut PgConnection, observed: Option<&Item>| -> Result<bool, Error> {
            if !github_status
                || !crate::github_sync::native_reporter(conn, observed.and_then(|i| i.actor))?
            {
                return Ok(false);
            }
            store::save_replica(
                conn,
                c.id,
                &key,
                r.as_ref().map(|r| r.id.as_str()),
                lb.as_ref(),
                r.as_ref().map(|r| &r.item),
                "skipped",
                Some("ignored status set by a local reporter"),
            )?;
            Ok(true)
        };
    if c.inbound_enabled
        && matches!(decision, Decision::Import | Decision::Conflict)
        && skip_native_status(conn, local.as_ref())?
    {
        return Ok(Step::Next);
    }
    let existing = store::object_conflicts(conn, c.repo_id, &key)?;
    let preferred = store::policy(conn, c.repo_id)?.and_then(|p| p.preferred_source);
    if existing.iter().any(|f| f.connection_id != c.id)
        && preferred.as_deref() != Some(c.id.to_string().as_str())
    {
        return Ok(Step::Next);
    }
    // An open conflict stays open only while the record is still a
    // conflict. When the sides agree, a rule settles them, or one side is
    // back at its baseline, the decision goes ahead and the conflict
    // closes after it is applied.
    let own_conflict = existing.iter().find(|f| f.connection_id == c.id);
    if let Some(conflict) = own_conflict.filter(|f| f.resolution.is_some()) {
        let unchanged = store::item(&conflict.local_value)?
            .as_ref()
            .map(|i| &i.data)
            == local.as_ref().map(|i| &i.data)
            && store::item(&conflict.remote_value)?
                .as_ref()
                .map(|i| &i.data)
                == r.as_ref().map(|r| &r.item.data);
        if unchanged {
            decision = if conflict.resolution.as_deref() == Some("remote") {
                Decision::Import
            } else {
                Decision::Export
            };
        } else {
            diesel::sql_query(
                "UPDATE sync_conflicts SET resolution=NULL,resolved_by=NULL WHERE id=$1",
            )
            .bind::<SqlUuid, _>(conflict.id)
            .execute(conn)?;
            decision = Decision::Conflict;
        }
    } else if decision == Decision::Conflict {
        decision = match preferred.as_deref() {
            Some("local") => Decision::Export,
            Some(id) if id == c.id.to_string() => Decision::Import,
            Some(id) if store::object(conn, c.repo_id, &key)?.is_some_and(|o| o.source == id) => {
                Decision::Export
            }
            _ => Decision::Conflict,
        };
    }
    if decision == Decision::Conflict {
        conn.transaction::<(), Error, _>(|conn| {
            store::save_replica(
                conn,
                c.id,
                &key,
                r.as_ref().map(|r| r.id.as_str()),
                lb.as_ref(),
                rb.as_ref(),
                "conflict",
                None,
            )?;
            store::record_conflict(conn, c, &key, local.as_ref(), r.as_ref().map(|r| &r.item))?;
            if own_conflict.is_none() {
                local::emit(conn, &org, &repo, "sync_conflict", &key, None)?;
            }
            Ok(())
        })?;
        return Ok(Step::Next);
    }
    // Recheck after conflict policy selects a direction. Keep the old
    // baselines for deferred work so that enabling it catches up. An item
    // already in progress can finish; the next item uses current settings.
    let current = store::connection(conn, c.id)?;
    if current.paused || (!current.inbound_enabled && !current.outbound_enabled) {
        return Ok(Step::Stop);
    }
    if (decision == Decision::Import && !current.inbound_enabled)
        || (decision == Decision::Export && !current.outbound_enabled)
    {
        return Ok(Step::Next);
    }
    let result = (|| -> Result<(), Error> {
        match decision {
            Decision::Equal => {
                // Preserve different acknowledged projections (summaries).
                if replica.is_none()
                    || local
                        .as_ref()
                        .zip(r.as_ref())
                        .is_some_and(|(l, r)| l.equivalent(&r.item))
                {
                    store::save_replica(
                        conn,
                        c.id,
                        &key,
                        r.as_ref().map(|r| r.id.as_str()),
                        local.as_ref(),
                        r.as_ref().map(|r| &r.item),
                        "synced",
                        None,
                    )?;
                }
            }
            Decision::Import => {
                // A merge at the destination also moves the target branch.
                // Its key lock keeps other workers from the same branch.
                let landing = r
                    .as_ref()
                    .map(|r| &r.item)
                    .filter(|item| landing::lands(c, local.as_ref(), item));
                let branch = landing.map(landing::base_key);
                if let Some(branch) = &branch {
                    if !try_key_lock(conn, c.id, branch)? {
                        return Err(Error::new(
                            Code::PreconditionFailed,
                            "the target branch syncs now; retry",
                        ));
                    }
                }
                let imported = (|conn: &mut vcsstar_db::DbConn| -> Result<bool, Error> {
                    if let Some(r) = &r {
                        fetch_item(app, conn, c, client, dir, &key, r)?;
                    }
                    if let Some(pr) = landing {
                        landing::fetch(app, conn, c, dir, pr)?;
                    }
                    conn.transaction::<bool,Error,_>(|conn|{
                    if github_status || landing.is_some() { crate::protection::lock(conn,repo.id)?; }
                    lock_native(conn,repo.id,&key)?;
                    let (_,latest_repo)=local::load_repo(conn,repo.id)?;
                    let latest=local::current(conn,&latest_repo,&key)?;
                    if skip_native_status(conn, latest.as_ref())? {
                        return Ok(false);
                    }
                    if latest.as_ref().map(|i|&i.data)!=local.as_ref().map(|i|&i.data){return Err(Error::new(Code::Conflict,"local item changed during sync"));}
                    if local.as_ref().is_some_and(|i|i.kind=="history") && r.as_ref().is_some_and(|r|r.item.kind=="summary") {
                        return Err(Error::new(Code::Conflict,"status history is an audit record; change the status at its source and keep the local history record"));
                    }
                    let expanded = match (&local,&r) {
                        (Some(original),Some(r)) => Some(remote::import_projection(original,&r.item,rb.as_ref()).ok_or_else(||Error::new(Code::Conflict,"the remote summary no longer contains a complete record; keep or edit the local record"))?),
                        _=>r.as_ref().map(|r|r.item.clone()),
                    };
                    let incoming=expanded.as_ref();
                    // Check a known request before its import changes the
                    // base and head that its reviews name. A new request
                    // needs its row first.
                    let merged = incoming.filter(|_| landing.is_some());
                    if let Some(pr) = merged.filter(|_| local.is_some()) {
                        landing::move_base(app,conn,&org,&latest_repo,&key,pr,c)?;
                    }
                    local::apply(app,conn,&org,&latest_repo,&key,incoming,c)?;
                    if let Some(pr) = merged.filter(|_| local.is_none()) {
                        landing::move_base(app,conn,&org,&latest_repo,&key,pr,c)?;
                    }
                    local::emit_collaboration_change(conn,&org,&latest_repo,c,&key,latest.as_ref(),incoming)?;
                    store::save_replica(conn,c.id,&key,r.as_ref().map(|r|r.id.as_str()),incoming,r.as_ref().map(|r| &r.item),"synced",None)?;
                    Ok(true)
                })
                })(conn);
                if let Some(branch) = &branch {
                    key_unlock(conn, c.id, branch)?;
                }
                if !imported? {
                    return Ok(());
                }
            }
            Decision::Export => {
                let parent = local
                    .as_ref()
                    .and_then(|i| i.data.get("parent"))
                    .and_then(Value::as_str);
                let parent_remote = parent.and_then(|key| {
                    remote
                        .get(key)
                        .map(|r| r.id.clone())
                        .or_else(|| replicas.get(key).and_then(|p| p.remote_id.clone()))
                });
                if c.provider == "github"
                    && parent.is_some_and(|p| p.starts_with("pr:"))
                    && parent_remote
                        .as_deref()
                        .is_some_and(|id| id.starts_with("summary:"))
                {
                    return Err(Error::new(
                        Code::PreconditionFailed,
                        "waiting for parent GitHub pull request",
                    ));
                }
                if parent.is_some_and(|parent| {
                    replicas
                        .get(parent)
                        .is_some_and(|p| p.outcome == "skipped" && p.remote_id.is_none())
                }) {
                    store::save_replica(
                        conn,
                        c.id,
                        &key,
                        None,
                        local.as_ref(),
                        None,
                        "skipped",
                        None,
                    )?;
                    store::save_object(conn, c.repo_id, &key, local.as_ref(), "local")?;
                    return Ok(());
                }
                let actor = local.as_ref().and_then(|i| i.actor);
                let purpose = if key.starts_with("ref:") {
                    "mirror_git_push"
                } else {
                    "mirror_api"
                };
                let mut acting = remote::client_for(app, conn, c, actor, purpose)?;
                let mut outbound = local.as_ref().map(std::borrow::Cow::Borrowed);
                if c.provider == "github"
                    && key.starts_with("pr:")
                    && r.as_ref().is_none_or(|r| r.item.kind == "summary")
                {
                    if let Some(pr) = outbound
                        .as_mut()
                        .filter(|pr| text(&pr.data, "head_remote").is_empty())
                    {
                        if let Some(project) = github_fork_project(conn, c, &key)? {
                            pr.to_mut().data["head_remote"] = json!(format!("github:{project}"));
                        }
                    }
                }
                let mut written = remote::write(
                    app,
                    c,
                    &acting,
                    dir,
                    &key,
                    outbound.as_deref(),
                    r.as_ref(),
                    parent_remote.as_deref(),
                );
                if acting.user
                    && written.as_ref().is_err_and(|e| {
                        e.code == Code::Forbidden
                            || e.code == Code::Unauthenticated
                            || (key.starts_with("ref:") && e.code == Code::PreconditionFailed)
                    })
                {
                    if let Some(actor) = actor.filter(|_| {
                        written
                            .as_ref()
                            .is_err_and(|e| e.code == Code::Unauthenticated)
                    }) {
                        if c.provider == "github" {
                            crate::github_link::mark_broken(
                                conn,
                                actor,
                                "destination refused the linked token; reconnect this account",
                            );
                        }
                        diesel::sql_query("UPDATE sync_links SET broken_reason=$4 WHERE identity_id=$1 AND provider=$2 AND host=$3").bind::<SqlUuid,_>(actor).bind::<Text,_>(&c.provider).bind::<Text,_>(&c.host).bind::<Text,_>("destination refused the linked token; reconnect this account").execute(conn)?;
                    }
                    acting = remote::client_for(app, conn, c, None, purpose)?;
                    written = remote::write(
                        app,
                        c,
                        &acting,
                        dir,
                        &key,
                        outbound.as_deref(),
                        r.as_ref(),
                        parent_remote.as_deref(),
                    );
                }
                let written = written?;
                store::save_replica(
                    conn,
                    c.id,
                    &key,
                    written.id.as_deref(),
                    local.as_ref(),
                    written.remote.as_ref(),
                    if written.skipped { "skipped" } else { "synced" },
                    None,
                )?;
                if let (Some(id), Some(item)) = (written.id, written.remote) {
                    remote.insert(
                        key.clone(),
                        remote::RemoteItem {
                            id,
                            key: Some(key.clone()),
                            item,
                            raw: Value::Null,
                        },
                    );
                }
                if let Some(updated) = store::replica(conn, c.id, &key)? {
                    replicas.insert(key.clone(), updated);
                }
            }
            Decision::Conflict => unreachable!(),
        }
        if let Some(conflict) = own_conflict {
            conn.transaction::<(), Error, _>(|conn| {
                diesel::sql_query("UPDATE sync_conflicts SET resolved_at=now() WHERE id=$1")
                    .bind::<SqlUuid, _>(conflict.id)
                    .execute(conn)?;
                local::emit(conn, &org, &repo, "sync_resolved", &key, None)
            })?;
        }
        // Keep complete native records, including those exported as a summary.
        let (_, repo) = local::load_repo(conn, c.repo_id)?;
        let fresh = local::current(conn, &repo, &key)?;
        let source = if decision == Decision::Import
            || preferred.as_deref() == Some(c.id.to_string().as_str())
        {
            c.id.to_string()
        } else {
            store::object(conn, c.repo_id, &key)?
                .filter(|o| {
                    serde_json::from_value::<Item>(o.payload.clone())
                        .is_ok_and(|old| fresh.as_ref().is_some_and(|f| old.equivalent(f)))
                })
                .map(|o| o.source)
                .unwrap_or_else(|| "local".into())
        };
        store::save_object(conn, c.repo_id, &key, fresh.as_ref(), &source)?;
        Ok(())
    })();
    if let Err(error) = result {
        if error.code == Code::Conflict {
            store::save_replica(
                conn,
                c.id,
                &key,
                r.as_ref().map(|r| r.id.as_str()),
                lb.as_ref(),
                rb.as_ref(),
                "conflict",
                Some(&error.message),
            )?;
            store::record_conflict(conn, c, &key, local.as_ref(), r.as_ref().map(|r| &r.item))?;
        } else {
            store::save_replica(
                conn,
                c.id,
                &key,
                r.as_ref()
                    .map(|r| r.id.as_str())
                    .or_else(|| replica.as_ref().and_then(|p| p.remote_id.as_deref())),
                lb.as_ref(),
                rb.as_ref(),
                "blocked",
                Some(&error.message),
            )?;
        }
        problems.push(format!("{key}: {}", error.message));
    }
    Ok(Step::Next)
}

fn run_locked(
    app: &App,
    conn: &mut vcsstar_db::DbConn,
    c: &store::Connection,
) -> Result<PassSummary, Error> {
    if c.provision_pending {
        if !c.outbound_enabled {
            return Err(Error::new(
                Code::PreconditionFailed,
                "enable outbound sync to create the GitHub repository",
            ));
        }
        remote::provision_github(app, conn, c)?;
    }
    let client = remote::client(app, conn, c, None)?;
    // Setup can create a repository or change its webhooks.
    if !c.setup_done && c.outbound_enabled {
        remote::setup(app, conn, c, &client)?;
    }
    // The pass start orders this pass against per-object work (see the key
    // loop) and becomes the watermark of the next partial pass.
    let started = store::db_now(conn)?;
    let since = c
        .pulls_watermark
        .filter(|_| c.full_pass_after.is_some_and(|due| due > started));
    let (_, repo) = local::load_repo(conn, c.repo_id)?;
    let dir = vcs::hydrate(app, conn, &repo)?;
    let known = local::snapshot(conn, &repo)?;
    // A placeholder belongs to the per-object worker: an export that it
    // started and did not confirm. The pass recovers it through markers.
    let replicas: Vec<_> = store::replicas(conn, c.id)?
        .into_iter()
        .filter(|r| !r.placeholder())
        .collect();
    let mut marker_objects = known.clone();
    for saved in store::objects(conn, c.repo_id)? {
        marker_objects
            .entry(saved.object_key)
            .or_insert(serde_json::from_value(saved.payload).map_err(Error::internal)?);
    }
    let extra = unsynced(&known, &replicas, since.is_none())?;
    // A connection without any replica has never synced: its first pass
    // reads the statuses of the whole history.
    let mode = match since {
        Some(since) => remote::Mode::Partial(since, &extra),
        None if replicas.is_empty() => remote::Mode::Deep,
        None => remote::Mode::Full(&extra),
    };
    let (remote, scope) = read_remote(
        app,
        conn,
        c,
        &client,
        &dir,
        &marker_objects,
        &replicas,
        mode,
    )?;
    let full = scope.as_ref().is_none_or(|s| s.all_pulls);
    // Import refs before requests and requests before their comments/reviews.
    let keys: BTreeSet<_> = known
        .keys()
        .chain(remote.keys())
        .chain(replicas.iter().map(|r| &r.object_key))
        .cloned()
        .collect();
    let mut keys: Vec<_> = keys.into_iter().collect();
    let replicas: BTreeMap<_, _> = replicas
        .into_iter()
        .map(|r| (r.object_key.clone(), r))
        .collect();
    if let Some(scope) = &scope {
        let mut scoped = Vec::with_capacity(keys.len());
        for key in keys {
            if in_scope(&key, scope, &remote, &known, &replicas)? {
                scoped.push(key);
            }
        }
        keys = scoped;
    }
    // Publish new branches first. Preserve an existing comparison long
    // enough to create its PR if the merge also advanced or deleted a ref.
    let mut deferred = if c.provider == "github" && c.outbound_enabled {
        refs_after_github_prs(&known, &remote)
    } else {
        BTreeSet::new()
    };
    // A request that merged at the destination moves its target branch
    // itself, with the merge gates. Read that branch after the request.
    deferred.extend(remote.iter().filter_map(|(key, r)| {
        known
            .get(key)
            .filter(|l| landing::lands(c, Some(l), &r.item))
            .map(|_| landing::base_key(&r.item))
    }));
    keys.sort_by_key(|k| {
        if deferred.contains(k) {
            3
        } else if k.starts_with("ref:") {
            0
        } else if k == "settings" || k.starts_with("label:") {
            1
        } else if k.starts_with("pr:") || k.starts_with("issue:") {
            2
        } else {
            4
        }
    });
    let mut cx = Cx {
        app,
        c,
        client: &client,
        dir: &dir,
        remote,
        replicas,
        problems: Vec::new(),
    };
    for key in keys {
        // The per-object worker can change a key while this pass runs. It
        // holds the key lock while it works; a replica it wrote after this
        // pass read the destination makes the pass's copy stale. The next
        // pass reads that key again.
        if !try_key_lock(conn, c.id, &key)? {
            continue;
        }
        let step = (|| -> Result<Step, Error> {
            let fresh = store::replica(conn, c.id, &key)?;
            if fresh.as_ref().is_some_and(|r| r.updated_at > started) {
                return Ok(Step::Next);
            }
            process_key(&mut cx, conn, &key)
        })();
        key_unlock(conn, c.id, &key)?;
        match step? {
            Step::Next => {}
            Step::Stop => break,
        }
    }
    let problems = cx.problems;
    let error = (!problems.is_empty()).then(|| problems.join("; "));
    store::finish_pass(
        conn,
        c,
        started,
        full,
        error.as_deref(),
        app.config.sync_poll_interval,
        app.config.sync_full_interval,
    )?;
    Ok(PassSummary {
        full,
        calls: client.calls(),
        problems: !problems.is_empty(),
    })
}

/// What one pass did, for its log line and metrics.
pub(super) struct PassSummary {
    pub full: bool,
    pub calls: u64,
    pub problems: bool,
}

/// Authenticate before recording the notification and waking its connection.
pub fn accept_webhook(
    app: &App,
    id: Uuid,
    signature: Option<&str>,
    gitlab_token: Option<&str>,
    _delivery: Option<&str>,
    body: &[u8],
) -> Result<(), Error> {
    use hmac::{Hmac, Mac};
    let mut conn = app.conn()?;
    let c = store::connection(&mut conn, id)?;
    let secret = mirror::cred::open(app, &c.webhook_secret)?;
    let valid = if c.provider == "github" {
        signature
            .is_some_and(|s| crate::github::verify_webhook_signature(secret.as_bytes(), body, s))
    } else if let Some(supplied) = gitlab_token {
        let mut actual =
            Hmac::<sha2::Sha256>::new_from_slice(secret.as_bytes()).map_err(Error::internal)?;
        actual.update(b"gitlab-webhook-token");
        let mut candidate =
            Hmac::<sha2::Sha256>::new_from_slice(supplied.as_bytes()).map_err(Error::internal)?;
        candidate.update(b"gitlab-webhook-token");
        actual
            .verify_slice(&candidate.finalize().into_bytes())
            .is_ok()
    } else {
        false
    };
    if !valid {
        return Err(Error::forbidden("invalid webhook authentication"));
    }
    let value: Value =
        serde_json::from_slice(body).map_err(|_| Error::invalid("webhook body is not JSON"))?;
    let project = if c.provider == "github" {
        value.pointer("/repository/full_name")
    } else {
        value.pointer("/project/path_with_namespace")
    }
    .and_then(Value::as_str);
    if project.is_some_and(|p| {
        if c.provider == "github" {
            !p.eq_ignore_ascii_case(&c.project)
        } else {
            p != c.project
        }
    }) {
        return Err(Error::invalid(
            "webhook project does not match this connection",
        ));
    }
    // A webhook that names its records becomes one per-record task. The
    // body is stored first; without the task, a pass reads the change.
    if app.config.sync_item_workers > 0
        && c.inbound_enabled
        && !c.paused
        && super::item::webhook_targets(&c, &value).is_some()
    {
        let digest = store::archive_webhook(&mut conn, c.id, &value)?;
        let task = super::item::Task {
            connection_id: c.id,
            key: None,
            webhook: Some(digest.clone()),
            attempt: 0,
        };
        match app.submit_task(
            super::item::WEBHOOK_QUEUE,
            &super::item::webhook_submission_key(c.id, &digest),
            super::item::encode(&task),
            super::item::WEBHOOK_PRIORITY,
        ) {
            Ok(()) => return Ok(()),
            Err(e) if e.code == Code::AlreadyExists => return Ok(()),
            Err(e) => {
                tracing::warn!(connection=%c.id, error=%e.message, "webhook task submission failed; requesting a pass");
            }
        }
    }
    store::receive_webhook(&mut conn, c.id, &value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(kind: &str, data: Value) -> Item {
        Item {
            kind: kind.into(),
            data,
            actor: None,
            author: String::new(),
            created_at: 0,
            url: None,
        }
    }

    fn observed(id: &str, item: Item) -> remote::RemoteItem {
        remote::RemoteItem {
            id: id.into(),
            key: None,
            item,
            raw: Value::Null,
        }
    }

    #[test]
    fn preserve_the_branch_comparison_until_a_merged_pr_is_created() {
        let pr = item(
            "pr",
            json!({"state":"merged","head_ref":"refs/heads/topic","base_ref":"refs/heads/main","head_sha":"head","base_sha":"base"}),
        );
        let main = "ref:refs/heads/main".to_owned();
        let topic = "ref:refs/heads/topic".to_owned();
        let known = BTreeMap::from([
            ("pr:local".into(), pr.clone()),
            (main.clone(), item("ref", json!({"sha":"head"}))),
        ]);
        // The local merge fast-forwarded main and deleted topic. Both refs
        // on GitHub still describe the original comparison.
        let mut remote = BTreeMap::from([
            (
                main.clone(),
                observed(&main, item("ref", json!({"sha":"base"}))),
            ),
            (
                topic.clone(),
                observed(&topic, item("ref", json!({"sha":"head"}))),
            ),
        ]);
        assert_eq!(
            refs_after_github_prs(&known, &remote),
            BTreeSet::from([main, topic])
        );
        remote.insert("pr:local".into(), observed("pr:12", pr));
        assert!(refs_after_github_prs(&known, &remote).is_empty());
    }

    #[test]
    fn recover_a_partially_written_pr_without_reopening_the_native_merge() {
        let pr = item(
            "pr",
            json!({"state":"merged","title":"A change","body":"Original body","head_ref":"refs/heads/topic","base_ref":"refs/heads/main","head_sha":"head","merge_sha":"merge"}),
        );
        let mut copy = observed("pr:12", pr.clone());
        copy.item.data["state"] = json!("open");
        assert!(remote::resume_github_pr(&pr, &copy, None, None));
        copy.item.data["body"] = json!("An independent edit");
        assert!(!remote::resume_github_pr(&pr, &copy, None, None));
        let summary = item("summary", json!({"body":"Historical issue record"}));
        assert!(!remote::resume_github_pr(
            &pr,
            &copy,
            Some(&summary),
            Some("summary:12")
        ));
        copy.item.data["body"] = summary.data["body"].clone();
        assert!(remote::resume_github_pr(
            &pr,
            &copy,
            Some(&summary),
            Some("summary:12")
        ));
        assert!(!remote::resume_github_pr(
            &pr,
            &copy,
            Some(&summary),
            Some("summary:13")
        ));
    }
}
