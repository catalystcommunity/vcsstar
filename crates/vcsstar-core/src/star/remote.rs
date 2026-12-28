//! Provider adapters. All mutations use the destination's own permissions.
use super::{encoded, local, store::Connection, text, Item};
use crate::{mirror, App, Code, Error};
use diesel::prelude::*;
use diesel::sql_types::{Binary, Text, Uuid as SqlUuid};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::time::Duration;
use uuid::Uuid;

#[derive(Debug)]
pub struct ApiError {
    pub status: Option<u16>,
    pub message: String,
}
impl From<ApiError> for Error {
    fn from(e: ApiError) -> Self {
        Error::new(
            match e.status {
                Some(401) => Code::Unauthenticated,
                Some(403) => Code::Forbidden,
                Some(429) => Code::ResourceExhausted,
                Some(500..=599) | None => Code::Unavailable,
                _ => Code::PreconditionFailed,
            },
            e.message,
        )
    }
}
pub struct Client {
    pub provider: String,
    pub base: String,
    pub token: String,
    pub user: bool,
    label: String,
    agent: ureq::Agent,
    calls: std::sync::atomic::AtomicU64,
    /// Read threads for `list_many` (`sync_http_per_app`).
    parallel: usize,
    total: std::sync::Arc<Gate>,
    per_app: std::sync::Arc<Gate>,
}

/// One result of `Client::list_many`, filled by a read thread.
type Slot = std::sync::Mutex<Option<Result<Vec<Value>, Error>>>;

/// A counting semaphore for calls in flight.
struct Gate {
    limit: usize,
    used: std::sync::Mutex<usize>,
    freed: std::sync::Condvar,
}
impl Gate {
    fn new(limit: usize) -> Self {
        Self {
            limit: limit.max(1),
            used: std::sync::Mutex::new(0),
            freed: std::sync::Condvar::new(),
        }
    }
    fn enter(&self) -> GatePass<'_> {
        let mut used = self.used.lock().unwrap_or_else(|p| p.into_inner());
        while *used >= self.limit {
            used = self.freed.wait(used).unwrap_or_else(|p| p.into_inner());
        }
        *used += 1;
        GatePass(self)
    }
}
struct GatePass<'a>(&'a Gate);
impl Drop for GatePass<'_> {
    fn drop(&mut self) {
        let mut used = self.0.used.lock().unwrap_or_else(|p| p.into_inner());
        *used -= 1;
        self.0.freed.notify_one();
    }
}

/// The node's limits on provider calls in flight: one for all sync calls
/// (`sync_http_total`) and one per GitHub App or other credential
/// (`sync_http_per_app`). The first `App` sets the limits.
fn gates(app: &App, label: &str) -> (std::sync::Arc<Gate>, std::sync::Arc<Gate>) {
    use std::sync::{Arc, Mutex, OnceLock};
    static TOTAL: OnceLock<Arc<Gate>> = OnceLock::new();
    static PER_APP: OnceLock<Mutex<std::collections::HashMap<String, Arc<Gate>>>> = OnceLock::new();
    let total = TOTAL
        .get_or_init(|| Arc::new(Gate::new(app.config.sync_http_total)))
        .clone();
    // `app:<app id>/<installation>`: every installation of an App counts
    // against the same App.
    let key = match label.strip_prefix("app:") {
        Some(rest) => format!("app:{}", rest.split('/').next().unwrap_or(rest)),
        None => label.to_owned(),
    };
    let per_app = PER_APP
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .entry(key)
        .or_insert_with(|| Arc::new(Gate::new(app.config.sync_http_per_app)))
        .clone();
    (total, per_app)
}

/// Conditional GET cache: an unchanged answer costs GitHub no rate limit.
/// Keyed by token label and path, so one token never reads another's copy.
fn etags() -> &'static std::sync::Mutex<std::collections::HashMap<String, (String, String)>> {
    static CACHE: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, (String, String)>>,
    > = std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}
const ETAG_ENTRIES: usize = 8192;
impl Client {
    pub fn new(app: &App, c: &Connection, token: String, user: bool) -> Self {
        let label = crate::github_health::token_label(&token);
        let (total, per_app) = gates(app, &label);
        Self {
            parallel: app
                .config
                .sync_http_per_app
                .min(app.config.sync_http_total)
                .max(1),
            total,
            per_app,
            provider: c.provider.clone(),
            base: if c.provider == "github" {
                app.config.github_api_base.trim_end_matches('/').into()
            } else {
                format!("https://{}/api/v4", c.host)
            },
            label,
            token,
            user,
            agent: ureq::AgentBuilder::new()
                .timeout(Duration::from_secs(30))
                .redirects(0)
                .build(),
            calls: Default::default(),
        }
    }
    /// Provider calls made through this client.
    pub fn calls(&self) -> u64 {
        self.calls.load(std::sync::atomic::Ordering::Relaxed)
    }
    pub fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, ApiError> {
        use crate::github_health::{self as health, Lane};
        if self.provider == "github"
            && (health::rate_hold(&self.label).is_some() || health::hold(Lane::Api).is_some())
        {
            return Err(ApiError {
                status: Some(429),
                message: "GitHub calls are held for an outage or rate limit; sync will retry"
                    .into(),
            });
        }
        self.calls
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut request = self
            .agent
            .request(method, &format!("{}{}", self.base, path))
            .set("Accept", "application/json")
            .set("User-Agent", "vcsstar");
        let cache_key =
            (method == "GET" && body.is_none()).then(|| format!("{}|{path}", self.label));
        let cached = cache_key
            .as_ref()
            .and_then(|k| etags().lock().ok()?.get(k).cloned());
        if let Some((etag, _)) = &cached {
            request = request.set("If-None-Match", etag);
        }
        if !self.token.is_empty() {
            request = if self.provider == "github" {
                request.set("Authorization", &format!("Bearer {}", self.token))
            } else {
                request.set("PRIVATE-TOKEN", &self.token)
            };
        }
        let response = {
            let _per_app = self.per_app.enter();
            let _total = self.total.enter();
            match body {
                Some(b) => request
                    .set("Content-Type", "application/json")
                    .send_string(&b.to_string()),
                None => request.call(),
            }
        };
        if self.provider == "github" {
            match &response {
                Ok(r) | Err(ureq::Error::Status(_, r)) => {
                    let number =
                        |header: &str| r.header(header).and_then(|v| v.parse::<u64>().ok());
                    if let (Some(left), Some(limit), Some(reset)) = (
                        number("x-ratelimit-remaining"),
                        number("x-ratelimit-limit"),
                        number("x-ratelimit-reset"),
                    ) {
                        if let Ok(at) = time::OffsetDateTime::from_unix_timestamp(reset as i64) {
                            health::note_rate_limit(&self.label, left, limit, at);
                        }
                    }
                    if r.status() == 429
                        || (r.status() == 403
                            && (number("retry-after").is_some()
                                || number("x-ratelimit-remaining") == Some(0)))
                    {
                        health::note_retry_after(
                            &self.label,
                            Duration::from_secs(number("retry-after").unwrap_or(60)),
                        );
                        return Err(ApiError {
                            status: Some(429),
                            message: "GitHub rate limit reached; sync will retry".into(),
                        });
                    }
                    if r.status() >= 500 {
                        health::record_failure(
                            Lane::Api,
                            "GitHub server error during connection sync",
                        );
                    } else {
                        health::record_success(Lane::Api);
                    }
                }
                Err(_) => health::record_failure(Lane::Api, "GitHub connection failed during sync"),
            }
        }
        match response {
            Ok(r) => {
                if r.status() == 204 {
                    return Ok(Value::Null);
                }
                if r.status() == 304 {
                    if let Some((_, body)) = cached {
                        return serde_json::from_str(&body).map_err(|_| ApiError {
                            status: None,
                            message: "invalid cached provider response".into(),
                        });
                    }
                }
                let etag = r.header("etag").map(str::to_owned);
                let body = r.into_string().map_err(|_| ApiError {
                    status: None,
                    message: "could not read provider response".into(),
                })?;
                if let (Some(key), Some(etag)) = (cache_key, etag) {
                    if let Ok(mut cache) = etags().lock() {
                        if cache.len() >= ETAG_ENTRIES {
                            cache.clear();
                        }
                        cache.insert(key, (etag, body.clone()));
                    }
                }
                if body.is_empty() {
                    Ok(Value::Null)
                } else {
                    serde_json::from_str(&body).map_err(|_| ApiError {
                        status: None,
                        message: "invalid provider JSON response".into(),
                    })
                }
            }
            Err(ureq::Error::Status(status, _)) => Err(ApiError {
                status: Some(status),
                message: format!(
                    "{} {method} {path}: HTTP {status}{}",
                    self.provider,
                    if matches!(status, 401 | 403) {
                        "; credentials lack access. Configure the required permissions in the destination, or perform setup manually."
                    } else {
                        ""
                    }
                ),
            }),
            Err(_) => Err(ApiError {
                status: None,
                message: format!("{} {method} {path}: connection failed", self.provider),
            }),
        }
    }
    pub fn list(&self, path: &str) -> Result<Vec<Value>, Error> {
        let mut result = vec![];
        for page in 1.. {
            let sep = if path.contains('?') { '&' } else { '?' };
            let value = self.call("GET", &format!("{path}{sep}per_page=100&page={page}"), None)?;
            let batch = value
                .as_array()
                .ok_or_else(|| Error::invalid("provider list response is not an array"))?;
            result.extend(batch.iter().cloned());
            if batch.len() < 100 {
                return Ok(result);
            }
        }
        unreachable!()
    }
    /// `list` for each path, on up to `sync_http_per_app` threads. The
    /// results keep the order of `paths`.
    pub fn list_many(&self, paths: &[String]) -> Vec<Result<Vec<Value>, Error>> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let threads = self.parallel.min(paths.len());
        if threads <= 1 {
            return paths.iter().map(|p| self.list(p)).collect();
        }
        let next = AtomicUsize::new(0);
        let results: Vec<Slot> = paths.iter().map(|_| std::sync::Mutex::new(None)).collect();
        std::thread::scope(|s| {
            for _ in 0..threads {
                s.spawn(|| loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(path) = paths.get(i) else {
                        break;
                    };
                    let result = self.list(path);
                    *results[i].lock().unwrap_or_else(|p| p.into_inner()) = Some(result);
                });
            }
        });
        results
            .into_iter()
            .map(|r| {
                r.into_inner()
                    .unwrap_or_else(|p| p.into_inner())
                    .unwrap_or_else(|| Err(Error::internal("provider read did not run")))
            })
            .collect()
    }
    pub fn project_path(&self, c: &Connection) -> String {
        if self.provider == "github" {
            format!("/repos/{}", c.project)
        } else {
            format!("/projects/{}", encoded(&c.project))
        }
    }
}

/// Credentials are selected by provider, host, purpose, and repository.
/// A linked user's failure can fall back to the bot, but never changes ACLs.
pub fn client(
    app: &App,
    conn: &mut PgConnection,
    c: &Connection,
    actor: Option<Uuid>,
) -> Result<Client, Error> {
    client_for(app, conn, c, actor, "mirror_api")
}

pub fn client_for(
    app: &App,
    conn: &mut PgConnection,
    c: &Connection,
    actor: Option<Uuid>,
    purpose: &str,
) -> Result<Client, Error> {
    #[derive(QueryableByName)]
    struct Link {
        #[diesel(sql_type=Binary)]
        token: Vec<u8>,
    }
    let (org, repo) = local::load_repo(conn, c.repo_id)?;
    let personal = org.personal_identity_id;
    if let Some(actor) = crate::personal::linked_actor(personal, actor) {
        let link:Option<Link>=diesel::sql_query("SELECT token FROM sync_links WHERE identity_id=$1 AND provider=$2 AND host=$3 AND broken_reason IS NULL")
            .bind::<SqlUuid,_>(actor).bind::<Text,_>(&c.provider).bind::<Text,_>(&c.host).get_result(conn).optional()?;
        if let Some(link) = link {
            return Ok(Client::new(
                app,
                c,
                mirror::cred::open(app, &link.token)?,
                true,
            ));
        }
        if c.provider == "github" {
            if let Some((_, token)) = crate::github_link::user_token(app, conn, actor)? {
                return Ok(Client::new(app, c, token, true));
            }
        }
    }
    if c.provider == "github" && personal.is_none() {
        if let Some(token) = mirror::cred::instance_app_token_for(app, &c.project)? {
            let label = token.label();
            let mut client = Client::new(app, c, token.value, false);
            client.label = label;
            return Ok(client);
        }
    }
    use vcsstar_db::schema::credentials as cr;
    let purposes = match purpose {
        "mirror_git_push" => ["mirror_git_push", "mirror_api", "import_fetch"],
        "import_fetch" => ["import_fetch", "mirror_git_push", "mirror_api"],
        _ => ["mirror_api", "mirror_git_push", "import_fetch"],
    };
    for purpose in purposes {
        let rows = cr::table
            .filter(cr::org_id.eq(repo.org_id))
            .filter(cr::provider.eq(&c.provider))
            .filter(cr::host.eq(&c.host))
            .filter(cr::purpose.eq(purpose))
            .filter(cr::enabled.eq(true))
            .filter(cr::repo_id.eq(repo.id).or(cr::repo_id.is_null()))
            .order(cr::repo_id.desc().nulls_last())
            .select(mirror::CredentialRow::as_select())
            .load::<mirror::CredentialRow>(conn)?;
        use rand::seq::SliceRandom;
        let scoped: Vec<_> = if rows.iter().any(|r| r.repo_id == Some(repo.id)) {
            rows.iter().filter(|r| r.repo_id == Some(repo.id)).collect()
        } else {
            rows.iter().collect()
        };
        if let Some(row) = scoped.choose(&mut rand::thread_rng()) {
            let value = mirror::cred::value(app, row)?;
            let value = if row.auth_method == "github_app" {
                crate::github_app::installation_token(app, row.id, &value)?
            } else {
                value
            };
            return Ok(Client::new(app, c, value, false));
        }
    }
    Ok(Client::new(app, c, String::new(), false))
}
fn time(v: &Value, key: &str) -> i64 {
    v.get(key)
        .and_then(Value::as_str)
        .and_then(|s| liblinkkeys::timestamp::parse_rfc3339(s).ok())
        .map(crate::to_ms)
        .unwrap_or(0)
}
pub fn marker(repo: Uuid, key: &str) -> String {
    format!("<!-- vcsstar-sync:{repo}:{key} -->")
}
fn find_marker(body: &str, repo: Uuid) -> Option<String> {
    let p = format!("<!-- vcsstar-sync:{repo}:");
    let s = body.split_once(&p)?.1;
    Some(s.split_once(" -->")?.0.to_string())
}
fn clean(body: &str) -> String {
    body.split("\n\n<!-- vcsstar-sync-attribution -->")
        .next()
        .unwrap_or(body)
        .lines()
        .filter(|l| !l.starts_with("<!-- vcsstar-sync:"))
        .collect::<Vec<_>>()
        .join("\n")
        .trim_end()
        .to_string()
}
#[derive(Clone, Debug)]
pub struct RemoteItem {
    pub id: String,
    pub key: Option<String>,
    pub item: Item,
    pub raw: Value,
}
fn make(
    conn: &mut PgConnection,
    c: &Connection,
    id: String,
    kind: &str,
    data: Value,
    raw: &Value,
    body: &str,
) -> Result<RemoteItem, Error> {
    let user = raw
        .get("user")
        .or_else(|| raw.get("author"))
        .or_else(|| raw.get("creator"))
        .filter(|u| u.is_object() && u.get("id").is_some_and(|id| !id.is_null()));
    let actor = match user {
        Some(user) if kind == "status" && c.provider == "github" => {
            Some(crate::github_sync::shadow_identity(conn, user)?.id)
        }
        Some(user) => Some(local::identity(conn, c, user)?.id),
        None if matches!(kind, "pr" | "comment" | "review" | "issue") => Some(
            local::identity(
                conn,
                c,
                &json!({"id":0,"login":"former-user","username":"former-user"}),
            )?
            .id,
        ),
        None => None,
    };
    let author = user
        .and_then(|u| u.get("username").or_else(|| u.get("login")))
        .and_then(Value::as_str)
        .map(|s| format!("{s}@{}", c.host))
        .unwrap_or_else(|| c.host.clone());
    Ok(RemoteItem {
        id,
        key: find_marker(body, c.repo_id),
        item: Item {
            kind: kind.into(),
            data,
            actor,
            author,
            created_at: if raw.get("created_at").is_some() {
                time(raw, "created_at")
            } else {
                time(raw, "submitted_at")
            },
            url: raw
                .get("web_url")
                .or_else(|| raw.get("html_url"))
                .and_then(Value::as_str)
                .map(str::to_owned),
        },
        raw: raw.clone(),
    })
}

/// Provision only the destination requested by native repository creation. The
/// homepage identifies a successful POST when its response or our DB update
/// was lost. A name collision must never import someone else's repository.
pub(super) fn provision_github(
    app: &App,
    conn: &mut PgConnection,
    c: &Connection,
) -> Result<(), Error> {
    let (org, repo) = local::load_repo(conn, c.repo_id)?;
    let (owner, name) = c
        .project
        .split_once('/')
        .ok_or_else(|| Error::invalid("invalid GitHub project"))?;
    let (token, _) = mirror::cred::token_for_owner(app, conn, org.id, owner, None)?;
    let mut client = Client::new(app, c, token.value.clone(), false);
    client.label = token.label();
    let path = client.project_path(c);
    let homepage = format!(
        "{}/{}/{}#vcsstar-{}",
        app.config.public_url.trim_end_matches('/'),
        org.name,
        repo.name,
        c.id
    );
    match client.call("GET", &path, None) {
        Ok(info) if text(&info, "homepage") == homepage => {}
        Ok(_) => return Err(Error::new(Code::AlreadyExists, format!("GitHub repository {} already exists; use the organization import action to connect an existing repository", c.project))),
        Err(e) if e.status == Some(404) => {
            // The token of a personal account creates only in that account.
            let own = org.personal_identity_id.is_some()
                && client
                    .call("GET", "/user", None)
                    .is_ok_and(|u| text(&u, "login").eq_ignore_ascii_case(owner));
            let target = if own {
                "/user/repos".to_string()
            } else {
                format!("/orgs/{owner}/repos")
            };
            let created = client.call("POST", &target, Some(&json!({
                "name":name, "description":repo.description.as_deref().unwrap_or(""),
                "private":repo.visibility != "public", "auto_init":false, "homepage":homepage,
            })));
            if created.as_ref().is_err_and(|e| e.status == Some(403)) {
                return Err(Error::forbidden(format!("GitHub denied repository creation under {owner}. Grant the GitHub App or organization credential Repository creation write permission and approve it in the GitHub organization.")));
            }
            created?;
        }
        Err(e) => return Err(e.into()),
    }
    diesel::sql_query("UPDATE sync_connections SET provision_pending=false WHERE id=$1")
        .bind::<SqlUuid, _>(c.id)
        .execute(conn)?;
    Ok(())
}

pub fn setup(
    app: &App,
    conn: &mut PgConnection,
    c: &Connection,
    client: &Client,
) -> Result<(), Error> {
    let path = client.project_path(c);
    let mut created = false;
    match client.call("GET", &path, None) {
        Ok(_) => {}
        Err(e) if e.status == Some(404) && c.create_remote => {
            created = true;
            let (namespace, name) = c
                .project
                .rsplit_once('/')
                .ok_or_else(|| Error::invalid("project path"))?;
            if c.provider == "github" {
                let user = client.call("GET", "/user", None).ok();
                let path = if user
                    .as_ref()
                    .is_some_and(|u| text(u, "login").eq_ignore_ascii_case(namespace))
                {
                    "/user/repos".into()
                } else {
                    format!("/orgs/{namespace}/repos")
                };
                client.call("POST", &path, Some(&json!({"name":name,"private":true})))?;
            } else {
                let namespaces = client.list(&format!(
                    "/namespaces?search={}",
                    encoded(namespace.rsplit('/').next().unwrap_or(namespace))
                ))?;
                let id=namespaces.iter().find(|n|text(n,"full_path")==namespace).and_then(|n|n.get("id")).ok_or_else(||Error::forbidden("namespace is not available to this token; create the project manually or grant project creation permission"))?;
                client.call(
                    "POST",
                    "/projects",
                    Some(
                        &json!({"name":name,"path":name,"namespace_id":id,"visibility":"private"}),
                    ),
                )?;
            }
        }
        Err(e) => return Err(e.into()),
    }
    if created {
        let info = client.call("GET", &path, None)?;
        let remote = Item {
            kind: "settings".into(),
            data: json!({"description":text(&info,"description"),"default_branch":info.get("default_branch").and_then(Value::as_str).unwrap_or("main"),"archived":info.get("archived").and_then(Value::as_bool).unwrap_or(false)}),
            actor: None,
            author: c.host.clone(),
            created_at: 0,
            url: None,
        };
        super::store::save_replica(
            conn,
            c.id,
            "settings",
            Some("settings"),
            None,
            Some(&remote),
            "pending",
            None,
        )?;
    }
    if c.automatic_webhook {
        let url = c.webhook_url(app);
        let hooks = client.list(&format!("{path}/hooks"))?;
        let secret = mirror::cred::open(app, &c.webhook_secret)?;
        let body = if c.provider == "github" {
            json!({"name":"web","active":true,"events":["push","pull_request","pull_request_review","pull_request_review_comment","issue_comment","status","check_run","repository"],"config":{"url":url,"content_type":"json","secret":secret,"insecure_ssl":"0"}})
        } else {
            json!({"url":url,"token":secret,"push_events":true,"tag_push_events":true,"merge_requests_events":true,"note_events":true,"pipeline_events":true,"job_events":true,"enable_ssl_verification":true})
        };
        if let Some(hook) = hooks.iter().find(|h| {
            h.pointer("/config/url")
                .or_else(|| h.get("url"))
                .and_then(Value::as_str)
                == Some(url.as_str())
        }) {
            client.call(
                if c.provider == "github" {
                    "PATCH"
                } else {
                    "PUT"
                },
                &format!("{path}/hooks/{}", hook["id"]),
                Some(&body),
            )?;
        } else {
            client.call("POST", &format!("{path}/hooks"), Some(&body))?;
        }
    }
    diesel::sql_query("UPDATE sync_connections SET setup_done=true WHERE id=$1")
        .bind::<SqlUuid, _>(c.id)
        .execute(conn)?;
    Ok(())
}

/// Complete reads precede deletion detection. An error on any page aborts
/// the pass; a partial list must never be interpreted as remote deletion.
/// What a partial snapshot read. Records outside it were not read, so
/// their absence is not a deletion.
#[derive(Debug, Default, Clone)]
pub struct Scope {
    /// A full pass: every request was read with all its children. Only
    /// statuses are limited to `shas`.
    pub all_pulls: bool,
    /// Remote request ids (`pr:<number>`) read with all their children.
    pub pulls: BTreeSet<String>,
    /// Revisions whose statuses were read.
    pub shas: BTreeSet<String>,
    /// The complete label list was read.
    pub labels: bool,
}

/// Records that a partial pass reads although they did not change at the
/// destination: the requests and revisions behind unsynced local changes.
#[derive(Debug, Default, Clone)]
pub struct Extra {
    pub pulls: BTreeSet<u64>,
    pub shas: BTreeSet<String>,
    /// Issues (GitHub numbers) behind unsynced local changes.
    pub issues: BTreeSet<u64>,
    /// A local label is not synced: read the label list.
    pub labels: bool,
}

/// How much of the destination a pass reads.
#[derive(Clone, Copy)]
pub enum Mode<'a> {
    /// Everything, with the statuses of every revision in the history of
    /// each branch and request. The first pass of a connection.
    Deep,
    /// Every request with its children, every summary, and the statuses
    /// of branch tips, open request heads, and the revisions in `Extra`.
    /// Older statuses do not change; the pass decides only those it read.
    Full(&'a Extra),
    /// Requests changed after the time or named in `Extra`, and the
    /// statuses of changed tips, open requests, and `Extra`.
    Partial(time::OffsetDateTime, &'a Extra),
}

/// Read the destination. With `since`, read only the requests that
/// changed after it or that `extra` names, the statuses of changed tips,
/// open requests, and `extra` revisions, and all refs; the returned scope
/// names what was read.
pub fn snapshot(
    app: &App,
    conn: &mut PgConnection,
    c: &Connection,
    client: &Client,
    dir: &std::path::Path,
    mode: Mode<'_>,
) -> Result<(Vec<RemoteItem>, Option<Scope>), Error> {
    let refs = ls_remote(app, conn, c, dir)?;
    snapshot_scoped(conn, c, client, refs, mode)
}

/// All branches and tags of the destination, from one `git ls-remote`.
pub fn ls_remote(
    app: &App,
    conn: &mut PgConnection,
    c: &Connection,
    dir: &std::path::Path,
) -> Result<Vec<(String, String)>, Error> {
    let git_client = client_for(app, conn, c, None, "import_fetch")?;
    let token = (!git_client.token.is_empty()).then_some(git_client.token.as_str());
    Ok(mirror::ls_remote_for(
        dir,
        &c.git_url(app),
        token,
        c.provider == "github",
    )?)
}

/// Read provider records for a complete set of branches and tags.
pub fn snapshot_records(
    conn: &mut PgConnection,
    c: &Connection,
    client: &Client,
    refs: Vec<(String, String)>,
) -> Result<Vec<RemoteItem>, Error> {
    Ok(snapshot_scoped(conn, c, client, refs, Mode::Deep)?.0)
}

/// Requests changed after `since`, newest first (GitHub) or filtered by
/// the provider (GitLab).
fn changed_pulls(
    client: &Client,
    c: &Connection,
    path: &str,
    since: time::OffsetDateTime,
) -> Result<Vec<Value>, Error> {
    // Clock skew and GitHub's eventual consistency: read a margin.
    let since = since - time::Duration::minutes(5);
    if c.provider == "gitlab" {
        let after = since
            .format(&time::format_description::well_known::Rfc3339)
            .map_err(Error::internal)?;
        return client.list(&format!(
            "{path}/merge_requests?scope=all&state=all&order_by=updated_at&sort=desc&updated_after={}",
            encoded(&after)
        ));
    }
    let limit = crate::to_ms(since);
    let mut result = vec![];
    for page in 1.. {
        let value = client.call(
            "GET",
            &format!("{path}/pulls?state=all&sort=updated&direction=desc&per_page=100&page={page}"),
            None,
        )?;
        let batch = value
            .as_array()
            .ok_or_else(|| Error::invalid("provider list response is not an array"))?;
        for pull in batch {
            if time(pull, "updated_at") < limit {
                return Ok(result);
            }
            result.push(pull.clone());
        }
        if batch.len() < 100 {
            break;
        }
    }
    Ok(result)
}

/// GitHub issues (and pull requests, which the caller skips) updated after
/// `since`, newest first. The first page has a stable URL, so an unchanged
/// repository answers 304 from the ETag cache.
fn changed_issues(
    client: &Client,
    path: &str,
    since: time::OffsetDateTime,
) -> Result<Vec<Value>, Error> {
    let limit = crate::to_ms(since - time::Duration::minutes(5));
    let mut result = vec![];
    for page in 1.. {
        let value = client.call(
            "GET",
            &format!(
                "{path}/issues?state=all&sort=updated&direction=desc&per_page=100&page={page}"
            ),
            None,
        )?;
        let batch = value
            .as_array()
            .ok_or_else(|| Error::invalid("provider list response is not an array"))?;
        for issue in batch {
            if time(issue, "updated_at") < limit {
                return Ok(result);
            }
            result.push(issue.clone());
        }
        if batch.len() < 100 {
            break;
        }
    }
    Ok(result)
}

/// An issue that the summary writer made for a record GitHub cannot hold
/// (`[VcsStar history]`, or the older `[VCSStar history]`).
fn stand_in(issue: &Value) -> bool {
    let title = text(issue, "title");
    title.starts_with("[VcsStar history]") || title.starts_with("[VCSStar history]")
}

fn issue_data(issue: &Value) -> Value {
    json!({"title":text(issue,"title"),"body":clean(text(issue,"body")),
        "state":if text(issue,"state")=="closed" {"closed"} else {"open"}})
}

fn label_data(label: &Value) -> Value {
    json!({"name":text(label,"name"),"color":text(label,"color").to_lowercase(),
        "description":text(label,"description")})
}

/// Local identity ids for GitHub users, sorted. A user without a local
/// identity gets a shadow identity, as an author does.
fn github_people(
    conn: &mut PgConnection,
    c: &Connection,
    users: &Value,
) -> Result<Vec<String>, Error> {
    let mut out = Vec::new();
    for user in users.as_array().into_iter().flatten() {
        if user.get("id").is_some_and(|id| !id.is_null()) && user.get("login").is_some() {
            out.push(local::identity(conn, c, user)?.id.to_string());
        }
    }
    out.sort();
    out.dedup();
    Ok(out)
}

/// Labels, assignees, and (for a pull request) requested reviewers and
/// draft state, from a GitHub pull request or issue. Team review
/// requests do not sync.
fn github_attributes(
    conn: &mut PgConnection,
    c: &Connection,
    raw: &Value,
    data: &mut Value,
    pr: bool,
) -> Result<(), Error> {
    let mut labels: Vec<String> = raw["labels"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|l| l.get("name").and_then(Value::as_str))
        .map(str::to_owned)
        .collect();
    labels.sort_by_key(|l| l.to_lowercase());
    data["labels"] = json!(labels);
    data["assignees"] = json!(github_people(conn, c, &raw["assignees"])?);
    if pr {
        data["reviewers"] = json!(github_people(conn, c, &raw["requested_reviewers"])?);
        data["draft"] = json!(raw["draft"].as_bool().unwrap_or(false));
    }
    Ok(())
}

/// (logins, the ids that have one, the ids that have none).
type Logins = (Vec<String>, Vec<String>, Vec<String>);

/// The GitHub login of each local identity: a linked account first, then
/// the GitHub user behind a shadow identity.
fn github_logins(conn: &mut PgConnection, ids: &[String]) -> Result<Logins, Error> {
    use vcsstar_db::schema::{github_identities as gi, github_links as gl};
    let (mut logins, mut mapped, mut unmapped) = (vec![], vec![], vec![]);
    for id in ids {
        let Ok(uuid) = Uuid::parse_str(id) else {
            unmapped.push(id.clone());
            continue;
        };
        let login = match gl::table
            .find(uuid)
            .filter(gl::broken_at.is_null())
            .select(gl::login)
            .first::<String>(conn)
            .optional()?
        {
            Some(l) => Some(l),
            None => gi::table
                .find(uuid)
                .select(gi::login)
                .first::<String>(conn)
                .optional()?,
        };
        match login {
            Some(l) => {
                logins.push(l);
                mapped.push(id.clone());
            }
            None => unmapped.push(id.clone()),
        }
    }
    Ok((logins, mapped, unmapped))
}

/// Record people that GitHub cannot hold. The record syncs without them.
fn note_unmapped(conn: &mut PgConnection, c: &Connection, key: &str, field: &str, ids: &[String]) {
    if ids.is_empty() {
        return;
    }
    tracing::info!(connection=%c.id, key, field, people=?ids, "people without a GitHub account do not sync");
    let _ = super::store::archive(
        conn,
        c.id,
        &format!("note:{key}:{field}"),
        &json!({"note":"these people have no GitHub account and are not on GitHub","field":field,"identities":ids}),
    );
}

fn strings_of(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}
fn same_set(a: &[String], b: &[String], lower: bool) -> bool {
    let norm = |v: &[String]| {
        let mut v: Vec<String> = v
            .iter()
            .map(|s| if lower { s.to_lowercase() } else { s.clone() })
            .collect();
        v.sort();
        v.dedup();
        v
    };
    norm(a) == norm(b)
}

/// Bring the labels, assignees, requested reviewers, and draft state of
/// GitHub issue or pull request `n` to the local values. Only the parts
/// that differ from `current` cost a call. Returns the values GitHub holds.
#[allow(clippy::too_many_arguments)]
fn github_write_attributes(
    app: &App,
    client: &Client,
    c: &Connection,
    key: &str,
    n: u64,
    item: &Item,
    current: &Value,
    node_id: Option<&str>,
    pr: bool,
) -> Result<serde_json::Map<String, Value>, Error> {
    let path = client.project_path(c);
    let want_labels = strings_of(&item.data["labels"]);
    let want_assignees = strings_of(&item.data["assignees"]);
    let want_reviewers = strings_of(&item.data["reviewers"]);
    let want_draft = item.data["draft"].as_bool().unwrap_or(false);
    let have_labels = strings_of(&current["labels"]);
    let have_assignees = strings_of(&current["assignees"]);
    let have_reviewers = strings_of(&current["reviewers"]);
    let have_draft = current["draft"].as_bool().unwrap_or(false);
    let mut out = serde_json::Map::new();
    out.insert("labels".into(), json!(have_labels));
    out.insert("assignees".into(), json!(have_assignees));
    if pr {
        out.insert("reviewers".into(), json!(have_reviewers));
        out.insert("draft".into(), json!(have_draft));
    }
    let labels_differ = !same_set(&want_labels, &have_labels, true);
    let assignees_differ = !same_set(&want_assignees, &have_assignees, false);
    let reviewers_differ = pr && !same_set(&want_reviewers, &have_reviewers, false);
    if !labels_differ && !assignees_differ && !reviewers_differ && (!pr || want_draft == have_draft)
    {
        return Ok(out);
    }
    // Never hold a pooled connection across a GitHub call: each call
    // records lane health on a connection of its own.
    let added: Vec<String> = want_reviewers
        .iter()
        .filter(|r| !have_reviewers.contains(r))
        .cloned()
        .collect();
    let removed: Vec<String> = have_reviewers
        .iter()
        .filter(|r| !want_reviewers.contains(r))
        .cloned()
        .collect();
    let (assignee_logins, assignees_mapped, add_logins, remove_logins) = {
        let mut conn = app.conn()?;
        let (logins, mapped, unmapped) = github_logins(&mut conn, &want_assignees)?;
        if assignees_differ {
            note_unmapped(&mut conn, c, key, "assignees", &unmapped);
        }
        let (add, _, unmapped) = github_logins(&mut conn, &added)?;
        note_unmapped(&mut conn, c, key, "reviewers", &unmapped);
        let (remove, _, _) = github_logins(&mut conn, &removed)?;
        (logins, mapped, add, remove)
    };
    if labels_differ || assignees_differ {
        let mut payload = json!({});
        if labels_differ {
            payload["labels"] = json!(want_labels);
        }
        if assignees_differ && !same_set(&assignees_mapped, &have_assignees, false) {
            payload["assignees"] = json!(assignee_logins);
        }
        if payload.as_object().is_some_and(|o| !o.is_empty()) {
            let issue = client.call("PATCH", &format!("{path}/issues/{n}"), Some(&payload))?;
            let mut data = json!({});
            let mut conn = app.conn()?;
            github_attributes(&mut conn, c, &issue, &mut data, false)?;
            out.insert("labels".into(), data["labels"].clone());
            out.insert("assignees".into(), data["assignees"].clone());
        }
    }
    if reviewers_differ {
        let endpoint = format!("{path}/pulls/{n}/requested_reviewers");
        let mut last = None;
        if !remove_logins.is_empty() {
            last = Some(client.call(
                "DELETE",
                &endpoint,
                Some(&json!({"reviewers":remove_logins})),
            )?);
        }
        if !add_logins.is_empty() {
            match client.call("POST", &endpoint, Some(&json!({"reviewers":add_logins}))) {
                Ok(v) => last = Some(v),
                // Only collaborators can be requested; the others stay local.
                Err(e) if e.status == Some(422) => {
                    let mut conn = app.conn()?;
                    note_unmapped(&mut conn, c, key, "reviewers", &added);
                }
                Err(e) => return Err(e.into()),
            }
        }
        let pull = match last {
            Some(v) => v,
            None => client.call("GET", &format!("{path}/pulls/{n}"), None)?,
        };
        let mut conn = app.conn()?;
        out.insert(
            "reviewers".into(),
            json!(github_people(&mut conn, c, &pull["requested_reviewers"])?),
        );
    }
    if pr && want_draft != have_draft {
        let node = match node_id.filter(|s| !s.is_empty()) {
            Some(id) => id.to_owned(),
            None => text(
                &client.call("GET", &format!("{path}/pulls/{n}"), None)?,
                "node_id",
            )
            .to_owned(),
        };
        // REST cannot change draft state; GraphQL can.
        let mutation = if want_draft {
            "mutation($id:ID!){convertPullRequestToDraft(input:{pullRequestId:$id}){pullRequest{isDraft}}}"
        } else {
            "mutation($id:ID!){markPullRequestReadyForReview(input:{pullRequestId:$id}){pullRequest{isDraft}}}"
        };
        let answer = client.call(
            "POST",
            "/graphql",
            Some(&json!({"query":mutation,"variables":{"id":node}})),
        )?;
        if let Some(errors) = answer.get("errors").filter(|e| !e.is_null()) {
            return Err(Error::new(
                Code::PreconditionFailed,
                format!("GitHub refused the draft change: {errors}"),
            ));
        }
        out.insert("draft".into(), json!(want_draft));
    }
    Ok(out)
}

/// Write a label (GitHub). Labels are addressed by name; the replica keeps
/// the GitHub label id, so a rename at either end moves the same label.
fn write_github_label(
    client: &Client,
    c: &Connection,
    item: &Item,
    current: Option<&RemoteItem>,
) -> Result<Written, Error> {
    let path = format!("{}/labels", client.project_path(c));
    let name = text(&item.data, "name");
    let fields =
        json!({"color":text(&item.data,"color"),"description":text(&item.data,"description")});
    let response = match current {
        Some(r) => {
            let mut body = fields.clone();
            body["new_name"] = json!(name);
            client.call(
                "PATCH",
                &format!("{path}/{}", encoded(text(&r.item.data, "name"))),
                Some(&body),
            )?
        }
        None => {
            let mut body = fields.clone();
            body["name"] = json!(name);
            match client.call("POST", &path, Some(&body)) {
                Ok(v) => v,
                // The label exists at GitHub already: take it over.
                Err(e) if e.status == Some(422) => {
                    let mut body = fields.clone();
                    body["new_name"] = json!(name);
                    client.call("PATCH", &format!("{path}/{}", encoded(name)), Some(&body))?
                }
                Err(e) => return Err(e.into()),
            }
        }
    };
    let mut remote = item.clone();
    remote.data = label_data(&response);
    Ok(Written {
        id: Some(format!("label:{}", response["id"])),
        remote: Some(remote),
        skipped: false,
    })
}

/// Write an issue (GitHub): one POST or PATCH, and an attribute update
/// only when labels or assignees differ.
fn write_github_issue(
    app: &App,
    client: &Client,
    c: &Connection,
    key: &str,
    item: &Item,
    current: Option<&RemoteItem>,
) -> Result<Written, Error> {
    let path = format!("{}/issues", client.project_path(c));
    let body = content(c, key, item, client.user);
    let state = text(&item.data, "state");
    let existing = current.filter(|r| r.item.kind == "issue");
    let mut issue = match existing {
        Some(r) => {
            let n = number(&r.id).unwrap_or("");
            client.call(
                "PATCH",
                &format!("{path}/{n}"),
                Some(&json!({"title":item.data["title"],"body":body,"state":state})),
            )?
        }
        None => client.call(
            "POST",
            &path,
            Some(&json!({"title":item.data["title"],"body":body,"labels":item.data["labels"]})),
        )?,
    };
    let n = issue["number"]
        .as_u64()
        .ok_or_else(|| Error::invalid("missing GitHub issue number"))?;
    if existing.is_none() && state != "open" {
        issue = client.call(
            "PATCH",
            &format!("{path}/{n}"),
            Some(&json!({"state":state})),
        )?;
    }
    let mut data = issue_data(&issue);
    let mut have = json!({});
    {
        let mut conn = app.conn()?;
        github_attributes(&mut conn, c, &issue, &mut have, false)?;
    }
    let attrs = github_write_attributes(app, client, c, key, n, item, &have, None, false)?;
    for (k, v) in attrs {
        data[k] = v;
    }
    let mut remote = item.clone();
    remote.data = data;
    Ok(Written {
        id: Some(format!("issue:{n}")),
        remote: Some(remote),
        skipped: false,
    })
}

/// The children of each GitHub pull request, by number.
#[derive(Default)]
struct Children {
    commits: Vec<Value>,
    comments: Vec<Value>,
    reviews: Vec<Value>,
    inline: Vec<Value>,
}

/// The number at the end of a GitHub API URL (`.../issues/12`).
fn url_number(v: &Value, key: &str) -> Option<u64> {
    text(v, key).rsplit('/').next()?.parse().ok()
}

/// Read the children of `pulls` on parallel threads. A full or deep pass
/// reads the conversation and inline comments of the whole repository in
/// two lists; the conversation list also holds the comments of summary
/// issues. A partial pass reads the comments of each request.
fn github_children(
    client: &Client,
    path: &str,
    pulls: &[Value],
    mode: Mode<'_>,
) -> Result<std::collections::HashMap<u64, Children>, Error> {
    let numbers: Vec<u64> = pulls.iter().filter_map(|p| p["number"].as_u64()).collect();
    let mut out: std::collections::HashMap<u64, Children> = Default::default();
    let mut paths = Vec::new();
    let partial = matches!(mode, Mode::Partial(..));
    for n in &numbers {
        paths.push(format!("{path}/pulls/{n}/reviews"));
        if partial {
            paths.push(format!("{path}/issues/{n}/comments"));
            paths.push(format!("{path}/pulls/{n}/comments"));
        }
        if matches!(mode, Mode::Deep) {
            paths.push(format!("{path}/pulls/{n}/commits"));
        }
    }
    if !partial {
        paths.push(format!("{path}/issues/comments?sort=created&direction=asc"));
        paths.push(format!("{path}/pulls/comments?sort=created&direction=asc"));
    }
    let mut results = client.list_many(&paths).into_iter();
    for n in &numbers {
        let entry = out.entry(*n).or_default();
        entry.reviews = results.next().transpose()?.unwrap_or_default();
        if partial {
            entry.comments = results.next().transpose()?.unwrap_or_default();
            entry.inline = results.next().transpose()?.unwrap_or_default();
        }
        if matches!(mode, Mode::Deep) {
            entry.commits = results.next().transpose()?.unwrap_or_default();
        }
    }
    if !partial {
        for comment in results.next().transpose()?.unwrap_or_default() {
            if let Some(n) = url_number(&comment, "issue_url") {
                out.entry(n).or_default().comments.push(comment);
            }
        }
        for comment in results.next().transpose()?.unwrap_or_default() {
            if let Some(n) = url_number(&comment, "pull_request_url") {
                out.entry(n).or_default().inline.push(comment);
            }
        }
    }
    Ok(out)
}

pub fn snapshot_scoped(
    conn: &mut PgConnection,
    c: &Connection,
    client: &Client,
    refs: Vec<(String, String)>,
    mode: Mode<'_>,
) -> Result<(Vec<RemoteItem>, Option<Scope>), Error> {
    let (since, extra) = match mode {
        Mode::Deep => (None, None),
        Mode::Full(extra) => (None, Some(extra)),
        Mode::Partial(since, extra) => (Some(since), Some(extra)),
    };
    let deep = matches!(mode, Mode::Deep);
    let full = matches!(mode, Mode::Full(_));
    let github = c.provider == "github";
    let mut scope = match mode {
        Mode::Deep => None,
        Mode::Full(_) => Some(Scope {
            all_pulls: true,
            ..Scope::default()
        }),
        Mode::Partial(..) => Some(Scope::default()),
    };
    let mut out = vec![];
    let path = client.project_path(c);
    let info = client.call("GET", &path, None)?;
    // GitHub reports its organization default even before a branch exists.
    let default_branch = if c.provider == "github"
        && !refs.iter().any(|(name, _)| name.starts_with("refs/heads/"))
    {
        local::load_repo(conn, c.repo_id)?.1.default_branch
    } else {
        info.get("default_branch")
            .and_then(Value::as_str)
            .unwrap_or("main")
            .to_owned()
    };
    out.push(make(conn,c,"settings".into(),"settings",json!({"description":info.get("description").and_then(Value::as_str).unwrap_or(""),"default_branch":default_branch,"archived":info.get("archived").and_then(Value::as_bool).unwrap_or(false)}),&info,"")?);
    let mut shas = BTreeSet::new();
    let mut branches = Vec::new();
    for (name, sha) in refs {
        branches.push(name.clone());
        if since.is_none() {
            shas.insert(sha.clone());
        }
        out.push(make(
            conn,
            c,
            format!("ref:{name}"),
            "ref",
            json!({"sha":sha}),
            &Value::Null,
            "",
        )?);
    }
    let pulls = match mode {
        Mode::Partial(since, extra) => {
            let mut pulls = changed_pulls(client, c, &path, since)?;
            let key = if c.provider == "github" {
                "number"
            } else {
                "iid"
            };
            let listed: BTreeSet<u64> = pulls.iter().filter_map(|p| p[key].as_u64()).collect();
            for n in extra.pulls.difference(&listed) {
                let endpoint = if c.provider == "github" {
                    format!("{path}/pulls/{n}")
                } else {
                    format!("{path}/merge_requests/{n}")
                };
                match client.call("GET", &endpoint, None) {
                    Ok(pull) => pulls.push(pull),
                    // Absent here: the next full pass decides about it.
                    Err(e) if e.status == Some(404) => {}
                    Err(e) => return Err(e.into()),
                }
            }
            pulls
        }
        Mode::Deep | Mode::Full(_) => client.list(&format!(
            "{path}/{}",
            if github {
                "pulls?state=all&sort=created&direction=asc"
            } else {
                "merge_requests?scope=all&state=all&order_by=created_at&sort=asc"
            }
        ))?,
    };
    // GitHub children, read before the loop: on parallel threads, and in a
    // full pass the comments of the whole repository in two lists.
    let mut children = if github {
        github_children(client, &path, &pulls, mode)?
    } else {
        Default::default()
    };
    for mut pull in pulls {
        let number = pull[if c.provider == "github" {
            "number"
        } else {
            "iid"
        }]
        .as_u64()
        .ok_or_else(|| Error::invalid("request number missing"))?;
        if c.provider == "gitlab" {
            pull = client.call("GET", &format!("{path}/merge_requests/{number}"), None)?;
        }
        let pr_id = format!("pr:{number}");
        if let Some(scope) = scope.as_mut() {
            scope.pulls.insert(pr_id.clone());
        }
        let body = pull[if c.provider == "github" {
            "body"
        } else {
            "description"
        }]
        .as_str()
        .unwrap_or("");
        let mut data = request_data(c, &pull);
        if github {
            github_attributes(conn, c, &pull, &mut data, true)?;
        }
        let head_sha = text(&data, "head_sha").to_string();
        // A full pass reads the statuses of open heads only.
        if !head_sha.is_empty() && (!full || text(&data, "state") == "open") {
            shas.insert(head_sha.clone());
        }
        out.push(make(conn, c, pr_id.clone(), "pr", data, &pull, body)?);
        let mut mine = children.remove(&number).unwrap_or_default();
        // Only a deep pass reads the statuses of every revision.
        let commits = if !deep {
            vec![]
        } else if github {
            std::mem::take(&mut mine.commits)
        } else {
            client.list(&format!("{path}/merge_requests/{number}/commits"))?
        };
        for commit in commits {
            if let Some(sha) = commit
                .get("sha")
                .or_else(|| commit.get("id"))
                .and_then(Value::as_str)
            {
                shas.insert(sha.to_string());
            }
        }
        let notes = if github {
            std::mem::take(&mut mine.comments)
        } else {
            client.list(&format!("{path}/merge_requests/{number}/notes"))?
        };
        for note in notes {
            if note["system"].as_bool() == Some(true) {
                continue;
            }
            let body = text(&note, "body");
            out.push(make(conn,c,format!("comment:{number}:{}",note["id"]),"comment",json!({"parent":pr_id,"body":clean(body),"path":null,"line":null,"commit_sha":null}),&note,body)?);
        }
        if github {
            for review in std::mem::take(&mut mine.reviews) {
                if text(&review, "state") == "PENDING" {
                    continue;
                }
                let body = text(&review, "body");
                let state = match text(&review, "state") {
                    "APPROVED" => "approved",
                    "CHANGES_REQUESTED" => "changes_requested",
                    _ => "comment",
                };
                out.push(make(conn,c,format!("review:{number}:{}",review["id"]),"review",json!({"parent":pr_id,"body":clean(body),"state":state,"head_sha":text(&review,"commit_id")}),&review,body)?);
            }
            for note in std::mem::take(&mut mine.inline) {
                let body = text(&note, "body");
                out.push(make(conn,c,format!("inline:{number}:{}",note["id"]),"comment",json!({"parent":pr_id,"body":clean(body),"path":note["path"],"line":note.get("line").filter(|l|!l.is_null()).or_else(||note.get("original_line")),"commit_sha":note["commit_id"]}),&note,body)?);
            }
        } else {
            for discussion in client.list(&format!("{path}/merge_requests/{number}/discussions"))? {
                for note in discussion["notes"].as_array().into_iter().flatten() {
                    if note["type"].as_str() != Some("DiffNote")
                        || note["system"].as_bool() == Some(true)
                    {
                        continue;
                    }
                    let body = text(note, "body");
                    // Notes also lists diff notes; replace that projection.
                    out.retain(|r| r.id != format!("comment:{number}:{}", note["id"]));
                    out.push(make(conn,c,format!("inline:{number}:{}:{}",discussion["id"].as_str().unwrap_or(""),note["id"]),"comment",json!({"parent":pr_id,"body":clean(body),"path":note.pointer("/position/new_path").or_else(||note.pointer("/position/old_path")),"line":note.pointer("/position/new_line").or_else(||note.pointer("/position/old_line")),"commit_sha":note.pointer("/position/head_sha")}),note,body)?);
                }
            }
            match client.call(
                "GET",
                &format!("{path}/merge_requests/{number}/approvals"),
                None,
            ) {
                Ok(approvals) => {
                    for entry in approvals["approved_by"].as_array().into_iter().flatten() {
                        let raw = json!({"author":entry["user"],"created_at":pull["updated_at"]});
                        out.push(make(conn,c,format!("approval:{number}:{}",entry["user"]["id"]),"review",json!({"parent":pr_id,"body":"","state":"approved","head_sha":head_sha}),&raw,"")?);
                    }
                }
                Err(e) if matches!(e.status, Some(404 | 405 | 501)) => {
                    for replica in super::store::replicas(conn, c.id)? {
                        if let Some(id) = replica
                            .remote_id
                            .filter(|id| id.starts_with(&format!("approval:{number}:")))
                        {
                            if let Some(item) = super::store::item(&replica.remote_base)? {
                                out.push(RemoteItem {
                                    id,
                                    key: Some(replica.object_key),
                                    item,
                                    raw: Value::Null,
                                });
                            }
                        }
                    }
                }
                Err(e) => return Err(e.into()),
            }
        }
    }
    // Include API-created history summaries so a retry can find its marker.
    // A partial pass leaves summaries to the next full pass. GitHub issues
    // sync as records: a full pass reads all of them, a partial pass the
    // ones changed since its watermark and those behind local changes.
    let issues = match (mode, github) {
        (Mode::Deep | Mode::Full(_), _) => client.list(&format!("{path}/issues?state=all"))?,
        (Mode::Partial(since, extra), true) => {
            let mut issues = changed_issues(client, &path, since)?;
            let listed: BTreeSet<u64> =
                issues.iter().filter_map(|i| i["number"].as_u64()).collect();
            for n in extra.issues.difference(&listed) {
                match client.call("GET", &format!("{path}/issues/{n}"), None) {
                    Ok(issue) => issues.push(issue),
                    Err(e) if e.status == Some(404) => {}
                    Err(e) => return Err(e.into()),
                }
            }
            issues
        }
        (Mode::Partial(..), false) => vec![],
    };
    let stand_ins: BTreeSet<String> = super::store::replicas(conn, c.id)?
        .into_iter()
        .filter_map(|r| r.remote_id)
        .filter(|id| id.starts_with("summary:"))
        .collect();
    let mut changed_issues: Vec<(u64, Value)> = Vec::new();
    for issue in issues {
        if issue.get("pull_request").is_some_and(|v| !v.is_null()) {
            continue;
        }
        let body = issue[if c.provider == "github" {
            "body"
        } else {
            "description"
        }]
        .as_str()
        .unwrap_or("");
        let n = issue[if c.provider == "github" {
            "number"
        } else {
            "iid"
        }]
        .as_u64()
        .ok_or_else(|| Error::invalid("issue number missing"))?;
        let marker = find_marker(body, c.repo_id);
        if github && marker.as_deref().is_none_or(|k| k.starts_with("issue:")) {
            // A history stand-in is never an issue record.
            if stand_in(&issue) || stand_ins.contains(&format!("summary:{n}")) {
                continue;
            }
            changed_issues.push((n, issue));
            continue;
        }
        if since.is_some() {
            continue;
        }
        if marker.is_some() {
            let notes = match children.remove(&n) {
                Some(mine) => mine.comments,
                None if github => vec![],
                None => client.list(&if github {
                    format!("{path}/issues/{n}/comments")
                } else {
                    format!("{path}/issues/{n}/notes")
                })?,
            };
            for note in notes {
                if note["system"].as_bool() == Some(true) {
                    continue;
                }
                let body = text(&note, "body");
                out.push(make(conn,c,format!("history-comment:{n}:{}",note["id"]),"comment",json!({"parent":format!("summary:{n}"),"body":clean(body),"path":null,"line":null,"commit_sha":null}),&note,body)?);
            }
            out.push(make(
                conn,
                c,
                format!("summary:{n}"),
                "summary",
                json!({"body":body}),
                &issue,
                body,
            )?);
        }
    }
    // Issue comments: a full pass has them from the repository-wide list;
    // a partial pass reads the comments of each changed issue.
    let partial_notes = if since.is_some() {
        client.list_many(
            &changed_issues
                .iter()
                .map(|(n, _)| format!("{path}/issues/{n}/comments"))
                .collect::<Vec<_>>(),
        )
    } else {
        vec![]
    };
    let mut partial_notes = partial_notes.into_iter();
    for (n, issue) in changed_issues {
        let issue_id = format!("issue:{n}");
        if let Some(scope) = scope.as_mut() {
            scope.pulls.insert(issue_id.clone());
        }
        let body = text(&issue, "body").to_string();
        let mut data = issue_data(&issue);
        github_attributes(conn, c, &issue, &mut data, false)?;
        out.push(make(
            conn,
            c,
            issue_id.clone(),
            "issue",
            data,
            &issue,
            &body,
        )?);
        let notes = if since.is_some() {
            partial_notes.next().transpose()?.unwrap_or_default()
        } else {
            children.remove(&n).map(|m| m.comments).unwrap_or_default()
        };
        for note in notes {
            let body = text(&note, "body");
            out.push(make(conn,c,format!("issue-comment:{n}:{}",note["id"]),"comment",json!({"parent":issue_id,"body":clean(body),"path":null,"line":null,"commit_sha":null}),&note,body)?);
        }
    }
    // Labels: a full pass, or a partial pass behind an unsynced local label.
    if github
        && match mode {
            Mode::Deep | Mode::Full(_) => true,
            Mode::Partial(_, extra) => extra.labels,
        }
    {
        for label in client.list(&format!("{path}/labels"))? {
            out.push(make(
                conn,
                c,
                format!("label:{}", label["id"]),
                "label",
                label_data(&label),
                &label,
                "",
            )?);
        }
        if let Some(scope) = scope.as_mut() {
            scope.labels = true;
        }
    }
    if since.is_some() {
        // Statuses of changed tips, the default branch, and open requests.
        // Older revisions keep their statuses until the next full pass.
        let mut seen: std::collections::BTreeMap<String, String> = Default::default();
        for replica in super::store::replicas(conn, c.id)? {
            if let Some(name) = replica.object_key.strip_prefix("ref:") {
                if let Some(base) = super::store::item(&replica.remote_base)? {
                    seen.insert(name.to_string(), text(&base.data, "sha").to_string());
                }
            }
        }
        for item in out.iter().filter(|r| r.item.kind == "ref") {
            let name = item.id.trim_start_matches("ref:");
            let sha = text(&item.item.data, "sha");
            if seen.get(name).map(String::as_str) != Some(sha)
                || name == format!("refs/heads/{default_branch}")
            {
                shas.insert(sha.to_string());
            }
        }
        use vcsstar_db::schema::pull_requests as pr;
        for head in pr::table
            .filter(pr::repo_id.eq(c.repo_id))
            .filter(pr::state.eq("open"))
            .select(pr::head_sha)
            .load::<String>(conn)?
        {
            if !head.is_empty() {
                shas.insert(head);
            }
        }
    }
    if full {
        // Open requests that the destination may not list yet.
        use vcsstar_db::schema::pull_requests as pr;
        for head in pr::table
            .filter(pr::repo_id.eq(c.repo_id))
            .filter(pr::state.eq("open"))
            .select(pr::head_sha)
            .load::<String>(conn)?
        {
            if !head.is_empty() {
                shas.insert(head);
            }
        }
    }
    for branch in branches.into_iter().filter(|_| deep) {
        let endpoint = if c.provider == "github" {
            format!("{path}/commits?sha={}", encoded(&branch))
        } else {
            format!("{path}/repository/commits?ref_name={}", encoded(&branch))
        };
        for commit in client.list(&endpoint)? {
            if let Some(sha) = commit
                .get("sha")
                .or_else(|| commit.get("id"))
                .and_then(Value::as_str)
            {
                shas.insert(sha.to_string());
            }
        }
    }
    // Include formerly reachable revisions so they do not appear deleted.
    // A partial pass reads only the revisions in its scope.
    for replica in super::store::replicas(conn, c.id)?
        .into_iter()
        .filter(|_| deep)
    {
        if replica.object_key.starts_with("status:") {
            if let Some(sha) = replica.object_key.split(':').nth(1) {
                shas.insert(sha.to_string());
            }
        }
    }
    if let Some(extra) = extra {
        shas.extend(extra.shas.iter().cloned());
    }
    if let Some(scope) = scope.as_mut() {
        scope.shas = shas.clone();
    }
    let shas: Vec<String> = shas.into_iter().collect();
    let paths: Vec<String> = shas
        .iter()
        .map(|sha| {
            if github {
                format!("{path}/commits/{sha}/statuses")
            } else {
                format!("{path}/repository/commits/{sha}/statuses?all=true")
            }
        })
        .collect();
    for (sha, records) in shas.into_iter().zip(client.list_many(&paths)) {
        let records = records?;
        let mut histories: std::collections::BTreeMap<String, Vec<Value>> = Default::default();
        for status in &records {
            let context = status
                .get("context")
                .or_else(|| status.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("default");
            histories
                .entry(context.into())
                .or_default()
                .push(status.clone());
        }
        for (context, records) in histories {
            let id = format!(
                "history:{}",
                Uuid::new_v5(&c.id, format!("statuses:{sha}:{context}").as_bytes())
            );
            let data = json!({"title":format!("Status history: {context} on {sha}"),"body":format!("Status history from {}/{}",c.host,c.project),"sha":sha,"context":context,"records":records});
            out.push(make(conn, c, id, "history", data.clone(), &data, "")?);
        }
        let mut seen = BTreeSet::new();
        for status in records {
            super::store::archive(
                conn,
                c.id,
                &format!("status-history:{sha}:{}", status["id"]),
                &status,
            )?;
            let context = status
                .get("context")
                .or_else(|| status.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("default");
            if !seen.insert(context.to_owned()) {
                continue;
            }
            let state = match status
                .get("state")
                .or_else(|| status.get("status"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_lowercase()
                .as_str()
            {
                "success" => "success",
                "failed" | "failure" => "failure",
                "error" | "canceled" => "error",
                _ => "pending",
            };
            let key = format!("status:{sha}:{}", encoded(context));
            out.push(make(conn,c,key,"status",json!({"sha":sha,"context":context,"state":state,"description":status["description"],"target_url":status["target_url"]}),&status,"")?);
        }
    }
    for item in out
        .iter()
        .filter(|r| r.key.as_ref().is_some_and(|k| k.starts_with("tombstone:")))
    {
        super::store::archive(conn, c.id, &item.id, &item.raw)?;
    }
    out.retain(|r| !r.key.as_ref().is_some_and(|k| k.starts_with("tombstone:")));
    Ok((out, scope))
}

pub struct Written {
    pub id: Option<String>,
    pub remote: Option<Item>,
    pub skipped: bool,
}
fn content(c: &Connection, key: &str, item: &Item, user: bool) -> String {
    let mut body = text(&item.data, "body").to_string();
    body.push_str(&format!("\n\n{}", marker(c.repo_id, key)));
    if !user || item.created_at > 0 {
        body.push_str("\n\n<!-- vcsstar-sync-attribution -->\n");
        body.push_str(&format!(
            "Synced from VcsStar. Original author: {}. Original time: {}.",
            item.author, item.created_at
        ));
        if let Some(url) = &item.url {
            body.push_str(&format!(" Source: {url}"));
        }
    }
    body
}
fn number(id: &str) -> Option<&str> {
    id.split(':').nth(1)
}
fn unavailable(e: &ApiError) -> bool {
    matches!(e.status, Some(405 | 422 | 501))
}

/// On an unsupported representation, try a readable record. Authentication
/// failures, missing permissions, throttling, and outages are never success.
fn summary(
    client: &Client,
    c: &Connection,
    key: &str,
    item: &Item,
    parent: Option<&str>,
    current: Option<&RemoteItem>,
) -> Result<Written, Error> {
    let mut summary = item.clone();
    let details = serde_json::to_string_pretty(&item.data).map_err(Error::internal)?;
    summary.data["body"] = json!(format!(
        "VcsStar {} record\n\n```json\n{details}\n```",
        item.kind
    ));
    let body = content(c, key, &summary, false);
    let path = client.project_path(c);
    let (endpoint, payload) = if let Some(parent) = parent {
        let n = number(parent).ok_or_else(|| Error::invalid("remote parent id"))?;
        let endpoint = if client.provider == "github" {
            format!("{path}/issues/{n}/comments")
        } else if parent.starts_with("summary:") {
            format!("{path}/issues/{n}/notes")
        } else {
            format!("{path}/merge_requests/{n}/notes")
        };
        (endpoint, json!({"body":body}))
    } else {
        (
            format!("{path}/issues"),
            if client.provider == "github" {
                json!({"title":format!("[VcsStar history] {}",text(&item.data,"title")),"body":body})
            } else {
                json!({"title":format!("[VcsStar history] {}",text(&item.data,"title")),"description":body})
            },
        )
    };
    let (method, endpoint) = if let Some(current) = current {
        (
            if c.provider == "github" {
                "PATCH"
            } else {
                "PUT"
            },
            comment_endpoint(client, c, &current.id)?,
        )
    } else {
        ("POST", endpoint)
    };
    match client.call(method, &endpoint, Some(&payload)) {
        Ok(response) => {
            let (id, remote) = if let Some(parent) = parent {
                let id = format!(
                    "{}:{}:{}",
                    if parent.starts_with("summary:") {
                        "history-comment"
                    } else {
                        "comment"
                    },
                    number(parent).unwrap_or(""),
                    response["id"]
                );
                let mut remote = item.clone();
                remote.kind = "comment".into();
                remote.data = json!({"parent":item.data["parent"],"body":clean(&body),"path":null,"line":null,"commit_sha":null});
                (id, remote)
            } else {
                let id = format!(
                    "summary:{}",
                    response[if client.provider == "github" {
                        "number"
                    } else {
                        "iid"
                    }]
                );
                let mut remote = item.clone();
                remote.kind = "summary".into();
                remote.data = json!({"body":body});
                (id, remote)
            };
            Ok(Written {
                id: Some(id),
                remote: Some(remote),
                skipped: false,
            })
        }
        Err(e) if unavailable(&e) => Ok(Written {
            id: None,
            remote: None,
            skipped: true,
        }),
        Err(e) => Err(e.into()),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn write(
    app: &App,
    c: &Connection,
    client: &Client,
    dir: &std::path::Path,
    key: &str,
    item: Option<&Item>,
    current: Option<&RemoteItem>,
    parent: Option<&str>,
) -> Result<Written, Error> {
    let path = client.project_path(c);
    let kind = key.split(':').next().unwrap_or(key);
    if kind == "ref" {
        let name = key
            .strip_prefix("ref:")
            .ok_or_else(|| Error::invalid("ref key"))?;
        vcsstar_vcs::check_ref_name(name)?;
        let sha = item.map(|i| text(&i.data, "sha"));
        let lease = current.map(|r| text(&r.item.data, "sha"));
        match mirror::push_ref_for(
            dir,
            &c.git_url(app),
            &client.token,
            name,
            sha,
            lease,
            false,
            c.provider == "github",
        ) {
            mirror::PushResult::Ok => {
                return Ok(Written {
                    id: Some(key.into()),
                    remote: item.cloned(),
                    skipped: false,
                })
            }
            mirror::PushResult::StaleLease => {
                return Err(Error::new(
                    Code::Conflict,
                    "remote ref changed during sync; read it again",
                ))
            }
            mirror::PushResult::Failed(e) => return Err(e.into()),
        }
    }
    // GitLab issues and labels are out of scope (docs/gitlab.md).
    if c.provider != "github" && matches!(kind, "issue" | "label")
        || (c.provider != "github"
            && kind == "comment"
            && parent.is_some_and(|p| p.starts_with("issue:")))
    {
        return Ok(Written {
            id: None,
            remote: None,
            skipped: true,
        });
    }
    let Some(item) = item else {
        let Some(current) = current else {
            return Ok(Written {
                id: None,
                remote: None,
                skipped: false,
            });
        };
        if current.item.kind == "label" {
            match client.call(
                "DELETE",
                &format!(
                    "{path}/labels/{}",
                    encoded(text(&current.item.data, "name"))
                ),
                None,
            ) {
                Ok(_) => {}
                Err(e) if e.status == Some(404) => {}
                Err(e) => return Err(e.into()),
            }
            return Ok(Written {
                id: Some(current.id.clone()),
                remote: None,
                skipped: false,
            });
        }
        if current.item.kind == "issue" {
            // GitHub cannot delete an issue through the API: close it.
            let mut closed = current.item.clone();
            closed.data["body"] = json!(format!(
                "{}\n\nThis issue was deleted at VcsStar. The stored history remains available.",
                text(&closed.data, "body")
            ));
            closed.data["state"] = json!("closed");
            let body = content(c, key, &closed, false);
            let n = number(&current.id).unwrap_or("");
            let issue = client.call(
                "PATCH",
                &format!("{path}/issues/{n}"),
                Some(&json!({"state":"closed","body":body})),
            )?;
            closed.data = issue_data(&issue);
            return Ok(Written {
                id: Some(current.id.clone()),
                remote: Some(closed),
                skipped: false,
            });
        }
        let ids: Vec<_> = current.id.split(':').collect();
        let endpoint = match (c.provider.as_str(), ids.as_slice()) {
            ("github", ["comment" | "history-comment" | "issue-comment", _, id]) => {
                Some(format!("{path}/issues/comments/{id}"))
            }
            ("github", ["inline", _, id]) => Some(format!("{path}/pulls/comments/{id}")),
            ("gitlab", ["history-comment", pr, id]) => {
                Some(format!("{path}/issues/{pr}/notes/{id}"))
            }
            ("gitlab", ["comment", pr, id]) => {
                Some(format!("{path}/merge_requests/{pr}/notes/{id}"))
            }
            ("gitlab", ["inline", pr, discussion, id]) => Some(format!(
                "{path}/merge_requests/{pr}/discussions/{discussion}/notes/{id}"
            )),
            _ => None,
        };
        if let Some(endpoint) = endpoint {
            match client.call("DELETE", &endpoint, None) {
                Ok(_) => {}
                Err(e) if e.status == Some(404) => {}
                Err(e) => return Err(e.into()),
            }
            return Ok(Written {
                id: Some(current.id.clone()),
                remote: None,
                skipped: false,
            });
        }
        if current.item.kind == "pr" {
            if c.provider == "gitlab" {
                match client.call(
                    "DELETE",
                    &format!(
                        "{path}/merge_requests/{}",
                        number(&current.id).unwrap_or("")
                    ),
                    None,
                ) {
                    Ok(_) => {
                        return Ok(Written {
                            id: Some(current.id.clone()),
                            remote: None,
                            skipped: false,
                        })
                    }
                    Err(e) if e.status == Some(404) => {
                        return Ok(Written {
                            id: Some(current.id.clone()),
                            remote: None,
                            skipped: false,
                        })
                    }
                    Err(e) if unavailable(&e) => {}
                    Err(e) => return Err(e.into()),
                }
            }
            let mut deleted = current.item.clone();
            deleted.data["body"] = json!(format!(
                "{}\n\nThis request was deleted at VcsStar. The stored history remains available.",
                text(&deleted.data, "body")
            ));
            let body = content(c, key, &deleted, false);
            let response = client.call(
                if c.provider == "github" {
                    "PATCH"
                } else {
                    "PUT"
                },
                &format!(
                    "{path}/{}/{}",
                    if c.provider == "github" {
                        "pulls"
                    } else {
                        "merge_requests"
                    },
                    number(&current.id).unwrap_or("")
                ),
                Some(&if c.provider == "github" {
                    json!({"state":"closed","body":body})
                } else {
                    json!({"state_event":"close","description":body})
                }),
            )?;
            deleted.data = request_data(c, &response);
            return Ok(Written {
                id: Some(current.id.clone()),
                remote: Some(deleted),
                skipped: false,
            });
        }
        if current.item.kind == "summary" {
            let mut projection = current.item.clone();
            let body = format!(
                "{}\n\nThis record was deleted at VcsStar. The stored history remains available.",
                text(&projection.data, "body")
            );
            let payload = if c.provider == "github" {
                json!({"state":"closed","body":body})
            } else {
                json!({"state_event":"close","description":body})
            };
            client.call(
                if c.provider == "github" {
                    "PATCH"
                } else {
                    "PUT"
                },
                &format!("{path}/issues/{}", number(&current.id).unwrap_or("")),
                Some(&payload),
            )?;
            projection.data["body"] = json!(body);
            return Ok(Written {
                id: Some(current.id.clone()),
                remote: Some(projection),
                skipped: false,
            });
        }
        if current.item.kind == "review" {
            let n = number(&current.id).ok_or_else(|| Error::invalid("review parent id"))?;
            let endpoint = if c.provider == "github" {
                format!("{path}/issues/{n}/comments")
            } else {
                format!("{path}/merge_requests/{n}/notes")
            };
            let tombstone = format!("tombstone:{key}");
            if !client.list(&endpoint)?.iter().any(|note| {
                find_marker(text(note, "body"), c.repo_id).as_deref() == Some(&tombstone)
            }) {
                let mut notice = current.item.clone();
                notice.data["body"]=json!(format!("This review was deleted at VcsStar. Its original state was {}. The stored history remains available.",text(&notice.data,"state")));
                match client.call(
                    "POST",
                    &endpoint,
                    Some(&json!({"body":content(c,&tombstone,&notice,false)})),
                ) {
                    Ok(_) => {}
                    Err(e) if unavailable(&e) => {}
                    Err(e) => return Err(e.into()),
                }
            }
        }
        // Review/request deletion has no faithful universal operation.
        // Retain the full archived record locally and mark this projection done.
        return Ok(Written {
            id: Some(current.id.clone()),
            remote: Some(current.item.clone()),
            skipped: true,
        });
    };
    if kind == "settings" {
        if c.provider == "gitlab"
            && current.is_some_and(|r| r.item.data["archived"] == true)
            && item.data["archived"] == false
        {
            client.call("POST", &format!("{path}/unarchive"), None)?;
        }
        let mut body = json!({"description":item.data["description"]});
        if current.is_none_or(|r| r.item.data["default_branch"] != item.data["default_branch"]) {
            body["default_branch"] = item.data["default_branch"].clone();
        }
        if c.provider == "github" {
            body["archived"] = item.data["archived"].clone();
        }
        client.call(
            if c.provider == "github" {
                "PATCH"
            } else {
                "PUT"
            },
            &path,
            Some(&body),
        )?;
        if c.provider == "gitlab"
            && current.is_none_or(|r| r.item.data["archived"] != item.data["archived"])
        {
            client.call(
                "POST",
                &format!(
                    "{path}/{}",
                    if item.data["archived"].as_bool() == Some(true) {
                        "archive"
                    } else {
                        "unarchive"
                    }
                ),
                None,
            )?;
        }
        return Ok(Written {
            id: Some("settings".into()),
            remote: Some(item.clone()),
            skipped: false,
        });
    }
    if kind == "status" {
        let sha = text(&item.data, "sha");
        let endpoint = if c.provider == "github" {
            format!("{path}/statuses/{sha}")
        } else {
            format!("{path}/statuses/{}", encoded(sha))
        };
        let mut body = item.data.clone();
        if !client.user {
            let attribution = format!("[VcsStar: {}]", item.author);
            let attribution: String = attribution.chars().take(100).collect();
            let remaining = 140usize.saturating_sub(attribution.chars().count() + 1);
            let description: String = text(&item.data, "description")
                .chars()
                .take(remaining)
                .collect();
            body["description"] = json!(format!("{description} {attribution}").trim());
        }
        if c.provider == "gitlab" {
            body["name"] = body["context"].clone();
            if body["state"] == "failure" || body["state"] == "error" {
                body["state"] = json!("failed");
            }
        }
        client.call("POST", &endpoint, Some(&body))?;
        let mut projection = item.clone();
        projection.data["description"] = body["description"].clone();
        if c.provider == "gitlab" && text(&item.data, "state") == "error" {
            projection.data["state"] = json!("failure");
        }
        return Ok(Written {
            id: Some(key.into()),
            remote: Some(projection),
            skipped: false,
        });
    }
    if c.provider == "github" && kind == "pr" {
        return write_github_pr(app, client, c, key, item, current);
    }
    if kind == "label" {
        return write_github_label(client, c, item, current);
    }
    if kind == "issue" {
        return write_github_issue(app, client, c, key, item, current);
    }
    if current.is_some_and(|r| r.item.kind == "summary") {
        let old = current.expect("present");
        let mut summary = item.clone();
        summary.data["body"] = json!(format!(
            "VcsStar {} record\n\n```json\n{}\n```",
            item.kind,
            serde_json::to_string_pretty(&item.data).map_err(Error::internal)?
        ));
        let body = content(c, key, &summary, false);
        let payload = if c.provider == "github" {
            json!({"body":body})
        } else {
            json!({"description":body})
        };
        match client.call(
            if c.provider == "github" {
                "PATCH"
            } else {
                "PUT"
            },
            &format!("{path}/issues/{}", number(&old.id).unwrap_or("")),
            Some(&payload),
        ) {
            Ok(_) => {}
            Err(e) if unavailable(&e) => {
                return Ok(Written {
                    id: Some(old.id.clone()),
                    remote: Some(old.item.clone()),
                    skipped: true,
                })
            }
            Err(e) => return Err(e.into()),
        }
        let mut remote = item.clone();
        remote.kind = "summary".into();
        remote.data = json!({"body":body});
        return Ok(Written {
            id: Some(old.id.clone()),
            remote: Some(remote),
            skipped: false,
        });
    }
    if kind == "history" {
        return summary(client, c, key, item, None, None);
    }
    if kind == "pr" {
        if current.is_none()
            && (text(&item.data, "state") != "open" || !text(&item.data, "head_remote").is_empty())
        {
            return summary(client, c, key, item, None, None);
        }
        let mut described = item.clone();
        if text(&item.data, "state") == "merged"
            && current.is_some_and(|r| text(&r.item.data, "state") != "merged")
        {
            described.data["body"] = json!(format!(
                "{}\n\nVcsStar records this request as merged at commit {}.",
                text(&item.data, "body"),
                text(&item.data, "merge_sha")
            ));
        }
        let body = content(c, key, &described, client.user);
        let endpoint = format!("{path}/merge_requests");
        let mut payload = json!({"title":item.data["title"],"description":body,"source_branch":text(&item.data,"head_ref").trim_start_matches("refs/heads/"),"target_branch":text(&item.data,"base_ref").trim_start_matches("refs/heads/")});
        let (method, endpoint) = if let Some(current) = current {
            let old = text(&current.item.data, "state");
            let open = text(&item.data, "state") == "open";
            if old != "merged" && (old == "open") != open {
                payload["state_event"] = json!(if open { "reopen" } else { "close" });
            }
            (
                "PUT",
                format!("{endpoint}/{}", number(&current.id).unwrap_or("")),
            )
        } else {
            ("POST", endpoint)
        };
        match client.call(method, &endpoint, Some(&payload)) {
            Ok(response) => {
                let id = format!("pr:{}", response["iid"]);
                let mut remote = item.clone();
                remote.data = request_data(c, &response);
                return Ok(Written {
                    id: Some(id),
                    remote: Some(remote),
                    skipped: false,
                });
            }
            Err(e) if unavailable(&e) && current.is_none() => {
                return summary(client, c, key, item, None, None)
            }
            Err(e) => return Err(e.into()),
        }
    }
    let parent = parent.ok_or_else(|| {
        Error::new(
            Code::PreconditionFailed,
            "parent request is not synced to this destination yet",
        )
    })?;
    let n = number(parent).ok_or_else(|| Error::invalid("remote parent"))?;
    if kind == "review" && current.is_some_and(|r| r.item.kind == "comment") {
        return summary(client, c, key, item, Some(parent), current);
    }
    if kind == "review" && c.provider == "gitlab" {
        return summary(
            client,
            c,
            key,
            item,
            Some(parent),
            current.filter(|r| r.item.kind == "comment"),
        );
    }
    let body = content(c, key, item, client.user);
    let result = if kind == "review"
        && current.is_none()
        && c.provider == "github"
        && !parent.starts_with("summary:")
    {
        let event = match text(&item.data, "state") {
            "approved" => "APPROVE",
            "changes_requested" => "REQUEST_CHANGES",
            _ => "COMMENT",
        };
        client
            .call(
                "POST",
                &format!("{path}/pulls/{n}/reviews"),
                Some(&json!({"event":event,"body":body,"commit_id":item.data["head_sha"]})),
            )
            .map(|r| (format!("review:{n}:{}", r["id"]), item.clone()))
    } else if kind == "review" && current.is_some_and(|r| r.item.kind == "review") {
        let current = current.expect("present");
        client
            .call(
                "PUT",
                &format!(
                    "{path}/pulls/{n}/reviews/{}",
                    current.id.rsplit(':').next().unwrap_or("")
                ),
                Some(&json!({"body":format!("Review state: {}\n\n{}",text(&item.data,"state"),body)})),
            )
            .map(|_| { let mut projection=current.item.clone(); projection.data["body"]=json!(format!("Review state: {}\n\n{}",text(&item.data,"state"),clean(&body))); (current.id.clone(), projection) })
    } else {
        let (method, endpoint) = if let Some(current) = current {
            (
                if c.provider == "github" {
                    "PATCH"
                } else {
                    "PUT"
                },
                comment_endpoint(client, c, &current.id)?,
            )
        } else {
            (
                "POST",
                if c.provider == "github" {
                    format!("{path}/issues/{n}/comments")
                } else {
                    format!(
                        "{path}/{}/{n}/notes",
                        if parent.starts_with("summary:") {
                            "issues"
                        } else {
                            "merge_requests"
                        }
                    )
                },
            )
        };
        // Conversation comments preserve the original diff location in text
        // when the destination cannot place a historical inline comment.
        let inline = current.is_some_and(|r| r.id.starts_with("inline:"));
        let body = if !inline && !item.data["path"].is_null() {
            format!(
                "{}:{}\n\n{body}",
                text(&item.data, "path"),
                item.data["line"]
            )
        } else {
            body
        };
        client.call(method,&endpoint,Some(&json!({"body":body}))).map(|r|{
            let mut remote=item.clone();remote.kind="comment".into();
            if inline { remote.data["body"]=json!(clean(&body)); }
            else { remote.data=json!({"parent":item.data["parent"],"body":clean(&body),"path":null,"line":null,"commit_sha":null}); }
            (current.map(|r|r.id.clone()).unwrap_or_else(||format!("{}:{n}:{}",if parent.starts_with("summary:"){ "history-comment" }else if parent.starts_with("issue:"){"issue-comment"}else{"comment"},r["id"])),remote)
        })
    };
    match result {
        Ok((id, remote)) => Ok(Written {
            id: Some(id),
            remote: Some(remote),
            skipped: false,
        }),
        Err(e) if unavailable(&e) => summary(
            client,
            c,
            key,
            item,
            Some(parent),
            current.filter(|r| r.item.kind == "comment"),
        ),
        Err(e) => Err(e.into()),
    }
}

fn comment_endpoint(client: &Client, c: &Connection, id: &str) -> Result<String, Error> {
    let path = client.project_path(c);
    let ids: Vec<_> = id.split(':').collect();
    match (c.provider.as_str(), ids.as_slice()) {
        ("github", ["comment" | "history-comment" | "issue-comment", _, id]) => {
            Ok(format!("{path}/issues/comments/{id}"))
        }
        ("github", ["inline", _, id]) => Ok(format!("{path}/pulls/comments/{id}")),
        ("gitlab", ["comment", pr, id]) => Ok(format!("{path}/merge_requests/{pr}/notes/{id}")),
        ("gitlab", ["history-comment", pr, id]) => Ok(format!("{path}/issues/{pr}/notes/{id}")),
        ("gitlab", ["inline", pr, discussion, id]) => Ok(format!(
            "{path}/merge_requests/{pr}/discussions/{discussion}/notes/{id}"
        )),
        _ => Err(Error::invalid("unsupported remote comment id")),
    }
}
fn github_pr_body(item: &Item) -> String {
    let body = text(&item.data, "body");
    if text(&item.data, "state") == "merged" {
        format!(
            "{body}\n\nVcsStar records this request as merged at commit {}.",
            text(&item.data, "merge_sha")
        )
    } else {
        body.to_owned()
    }
}

/// A successful POST can outlive a failed PATCH or database write. Recognize
/// our marked PR before reconciliation can import its temporary open state.
pub(super) fn resume_github_pr(
    local: &Item,
    remote: &RemoteItem,
    old_remote: Option<&Item>,
    saved_id: Option<&str>,
) -> bool {
    if local.kind != "pr" || remote.item.kind != "pr" {
        return false;
    }
    if remote.item.data["head_ref"] != local.data["head_ref"]
        || remote.item.data["base_ref"] != local.data["base_ref"]
    {
        return false;
    }
    let body = text(&remote.item.data, "body");
    if let Some(old) = old_remote {
        if old.kind != "summary" || saved_id.and_then(number) != remote.id.strip_prefix("pr:") {
            return false;
        }
        // GitHub initially copies the issue body verbatim. A completed
        // PATCH with a lost response already has the normal PR body below.
        if body == clean(text(&old.data, "body")) {
            return true;
        }
    }
    remote.item.data["head_sha"] == local.data["head_sha"]
        && (remote.item.data["state"] == "open" || local.data["state"] != "open")
        && remote.item.data["title"] == local.data["title"]
        && (body == github_pr_body(local).trim_end()
            || body
                == github_pr_body(local)
                    .replace("VcsStar records", "VCSStar records")
                    .trim_end()
            || (remote.item.data["state"] == "open"
                && body == text(&local.data, "body").trim_end()))
}

/// GitHub PRs and issues share numbers and conversation comments. Convert
/// an old history issue in place so both the number and discussion survive.
fn write_github_pr(
    app: &App,
    client: &Client,
    c: &Connection,
    key: &str,
    item: &Item,
    current: Option<&RemoteItem>,
) -> Result<Written, Error> {
    let path = format!("{}/pulls", client.project_path(c));
    let mut described = item.clone();
    described.data["body"] = json!(github_pr_body(item));
    let body = content(c, key, &described, client.user);
    let open = text(&item.data, "state") == "open";
    let existing = current.filter(|r| r.item.kind == "pr");
    let mut pull = if let Some(pr) = existing {
        pr.raw.clone()
    } else {
        let mut payload = github_pr_fields(&item.data, body.clone(), None);
        let branch = text(&item.data, "head_ref")
            .strip_prefix("refs/heads/")
            .ok_or_else(|| Error::invalid("GitHub pull requests require a head branch"))?;
        let head = text(&item.data, "head_remote");
        let project = if head.is_empty() {
            c.project.as_str()
        } else {
            head.strip_prefix("github:").ok_or_else(|| {
                Error::new(Code::PreconditionFailed, "PR head has no GitHub repository")
            })?
        };
        mirror::check_project("github", project)?;
        if !project.eq_ignore_ascii_case(&c.project) {
            let (owner, repo) = project.split_once('/').expect("validated GitHub project");
            payload["head"] = json!(format!("{owner}:{branch}"));
            payload["head_repo"] = json!(repo);
        }
        if !open {
            // A branch can be reused after a merge. Do not open a historical
            // PR against unrelated work that now has the same branch name.
            let tip = client.call(
                "GET",
                &format!("/repos/{project}/branches/{}", encoded(branch)),
                None,
            )?;
            let sha = text(&item.data, "head_sha");
            if sha.is_empty() || tip.pointer("/commit/sha").and_then(Value::as_str) != Some(sha) {
                return Err(Error::new(
                    Code::PreconditionFailed,
                    "GitHub head branch no longer points at the recorded PR head",
                ));
            }
        }
        if item.data["draft"].as_bool() == Some(true) && open {
            payload["draft"] = json!(true);
        }
        if let Some(issue) = current {
            let id = issue
                .id
                .strip_prefix("summary:")
                .and_then(|n| n.parse::<u64>().ok())
                .filter(|_| issue.item.kind == "summary" && issue.key.as_deref() == Some(key))
                .ok_or_else(|| Error::invalid("expected a marked GitHub PR history issue"))?;
            let fields = payload.as_object_mut().expect("PR fields are an object");
            fields.remove("title");
            fields.remove("body");
            fields.insert("issue".into(), json!(id));
        }
        client
            .call("POST", &path, Some(&payload))
            .map_err(|mut e| {
                if e.status == Some(422) {
                    e.message.push_str(&format!(
                        "; GitHub rejected the pull request from {} to {}",
                        text(&payload, "head"),
                        text(&payload, "base")
                    ));
                }
                e
            })?
    };
    let n = match existing {
        Some(r) => r.id.strip_prefix("pr:").and_then(|s| s.parse::<u64>().ok()),
        None => pull["number"].as_u64(),
    }
    .ok_or_else(|| Error::invalid("missing GitHub pull request number"))?;
    if current.is_some() || !open {
        let previous = existing
            .map(|r| text(&r.item.data, "base_ref"))
            .unwrap_or(text(&item.data, "base_ref"));
        let mut payload = github_pr_fields(&item.data, body, Some(previous));
        if !existing.is_some_and(|r| text(&r.item.data, "state") == "merged")
            && pull["merged_at"].is_null()
            && pull["merged"] != true
        {
            payload["state"] = json!(if open { "open" } else { "closed" });
        }
        pull = client.call("PATCH", &format!("{path}/{n}"), Some(&payload))?;
    }
    let mut remote = item.clone();
    remote.data = request_data(c, &pull);
    let mut have = json!({});
    {
        let mut conn = app.conn()?;
        github_attributes(&mut conn, c, &pull, &mut have, true)?;
    }
    // A closed request keeps its attributes; GitHub refuses a draft change.
    let mut wanted = item.clone();
    if !open {
        wanted.data["draft"] = have["draft"].clone();
    }
    let attrs = github_write_attributes(
        app,
        client,
        c,
        key,
        n,
        &wanted,
        &have,
        pull.get("node_id").and_then(Value::as_str),
        true,
    )?;
    for (k, v) in attrs {
        remote.data[k] = v;
    }
    Ok(Written {
        id: Some(format!("pr:{n}")),
        remote: Some(remote),
        skipped: false,
    })
}

fn github_pr_fields(data: &Value, body: String, previous_base: Option<&str>) -> Value {
    let mut payload = json!({"title":data["title"], "body":body});
    if previous_base.is_none() {
        payload["head"] = json!(text(data, "head_ref").trim_start_matches("refs/heads/"));
    }
    // GitHub closes a PR before it validates a base edit. Sending its
    // unchanged base can return 422 even though the close took effect.
    let base = text(data, "base_ref");
    if previous_base != Some(base) {
        payload["base"] = json!(base.trim_start_matches("refs/heads/"));
    }
    payload
}

fn request_data(c: &Connection, pull: &Value) -> Value {
    let github = c.provider == "github";
    let body = text(pull, if github { "body" } else { "description" });
    let merged = pull.get("merged_at").is_some_and(|v| !v.is_null())
        || pull["merged"] == true
        || text(pull, "state") == "merged";
    let state = if merged {
        "merged"
    } else if ["closed", "locked"].contains(&text(pull, "state")) {
        "closed"
    } else {
        "open"
    };
    let head = if github {
        pull.pointer("/head/ref")
            .and_then(Value::as_str)
            .unwrap_or("")
    } else {
        text(pull, "source_branch")
    };
    let base = if github {
        pull.pointer("/base/ref")
            .and_then(Value::as_str)
            .unwrap_or("")
    } else {
        text(pull, "target_branch")
    };
    let head_remote = if github {
        pull.pointer("/head/repo/full_name")
            .and_then(Value::as_str)
            .filter(|s| !s.eq_ignore_ascii_case(&c.project))
            .map(|s| format!("github:{s}"))
            .unwrap_or_default()
    } else if pull["source_project_id"] != pull["target_project_id"] {
        format!("gitlab:{}:{}", c.host, pull["source_project_id"])
    } else {
        String::new()
    };
    json!({"title":text(pull,"title"),"body":clean(body),"head_ref":format!("refs/heads/{head}"),"base_ref":format!("refs/heads/{base}"),
        "head_sha":pull.pointer("/head/sha").or_else(||pull.get("sha")).and_then(Value::as_str).unwrap_or(""),
        "base_sha":pull.pointer("/base/sha").or_else(||pull.pointer("/diff_refs/start_sha")).or_else(||pull.pointer("/diff_refs/base_sha")).and_then(Value::as_str).unwrap_or(""),
        "state":state,"merge_sha":if merged {text(pull,"merge_commit_sha")}else{""},"head_remote":head_remote})
}

/// Restore the complete object from an attributed history summary. A free
/// text edit that removes the record needs a resolver instead of data loss.
pub fn expand_projection(original: &Item, projection: &Item) -> Option<Item> {
    if original.kind == projection.kind {
        return Some(projection.clone());
    }
    let body = text(&projection.data, "body");
    // Older summaries spell the name "VCSStar".
    let json = ["VcsStar", "VCSStar"]
        .iter()
        .find_map(|name| {
            body.strip_prefix(&format!("{name} {} record\n\n```json\n", original.kind))
        })?
        .split_once("\n```")?
        .0;
    let data: Value = serde_json::from_str(json).ok()?;
    if !data.is_object()
        || original
            .data
            .as_object()?
            .keys()
            .any(|key| data.get(key).is_none())
    {
        return None;
    }
    let mut full = original.clone();
    full.data = data;
    Some(full)
}

/// Apply changes to a destination copy without losing full local fields
/// which that copy could not represent (for example an inline location).
/// An open pull request keeps its own base SHA unless the import moves
/// its head: each system records the base tip at a head change.
fn keep_local_base(original: &Item, full: &mut Item) {
    if original.kind == "pr"
        && full.data["state"] == "open"
        && full.data["head_sha"] == original.data["head_sha"]
        && !original.data["base_sha"].is_null()
    {
        full.data["base_sha"] = original.data["base_sha"].clone();
    }
}

pub fn import_projection(
    original: &Item,
    projection: &Item,
    baseline: Option<&Item>,
) -> Option<Item> {
    if original.kind != projection.kind {
        return expand_projection(original, projection);
    }
    let Some(baseline) = baseline else {
        let mut full = projection.clone();
        keep_local_base(original, &mut full);
        return Some(full);
    };
    if baseline.kind != original.kind {
        return expand_projection(original, projection);
    }
    let mut full = original.clone();
    for (key, value) in projection.data.as_object()? {
        if baseline.data.get(key) != Some(value) {
            full.data[key] = value.clone();
        }
    }
    if original.kind == "pr"
        && original.data["state"] == "open"
        && projection.data["state"] == "merged"
    {
        // Keep the base reviewed before the merge. The target ref can have
        // moved to the merge commit during this very reconciliation.
        full.data["base_sha"] = projection.data["base_sha"].clone();
    } else {
        keep_local_base(original, &mut full);
    }
    if original.kind == "comment"
        && !original.data["path"].is_null()
        && baseline.data["path"].is_null()
    {
        let prefix = format!(
            "{}:{}\n\n",
            text(&original.data, "path"),
            original.data["line"]
        );
        if let Some(body) = text(&full.data, "body").strip_prefix(&prefix) {
            full.data["body"] = json!(body);
        }
    }
    Some(full)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gates_limit_calls_in_flight() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let gate = Gate::new(3);
        let now = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        std::thread::scope(|s| {
            for _ in 0..12 {
                s.spawn(|| {
                    let _pass = gate.enter();
                    let n = now.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(n, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(5));
                    now.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
        assert_eq!(peak.load(Ordering::SeqCst), 3);
        assert_eq!(*gate.used.lock().unwrap(), 0);
    }

    #[test]
    fn repository_wide_comments_name_their_request() {
        let comment = json!({"issue_url":"https://api.github.com/repos/o/r/issues/42","pull_request_url":"https://api.github.com/repos/o/r/pulls/7"});
        assert_eq!(url_number(&comment, "issue_url"), Some(42));
        assert_eq!(url_number(&comment, "pull_request_url"), Some(7));
        assert_eq!(url_number(&json!({}), "issue_url"), None);
    }

    #[test]
    fn github_pr_updates_only_send_branch_fields_when_needed() {
        let pr =
            json!({"title":"Review", "head_ref":"refs/heads/topic", "base_ref":"refs/heads/main"});
        let open = github_pr_fields(&pr, String::new(), None);
        assert_eq!(open["head"], "topic");
        assert_eq!(open["base"], "main");
        let close = github_pr_fields(&pr, String::new(), Some("refs/heads/main"));
        assert_eq!(close, json!({"title":"Review","body":""}));
        let retarget = github_pr_fields(&pr, String::new(), Some("refs/heads/old"));
        assert_eq!(retarget["base"], "main");
        assert!(retarget.get("head").is_none());
    }
}

/// Maps a remote request id to the local key of its request.
pub type ParentKey<'a> = dyn FnMut(&mut PgConnection, &str) -> Result<Option<String>, Error> + 'a;

/// The result of reading one destination record by its remote id.
#[derive(Debug)]
pub enum ReadOne {
    Found(RemoteItem),
    /// Known absent: a ref missing from a complete ref list.
    Absent,
    /// This record needs a full pass (summaries, ambiguous absence, or a
    /// shape that only a complete listing can map).
    Unsupported(&'static str),
}

/// Read one destination record. `parent` maps a remote request id
/// (`pr:<number>`) to the local key of its request. A missing record is
/// `Unsupported`: a single 404 cannot tell a deletion from missing access,
/// so only a full pass may treat it as a deletion.
pub fn read_one(
    app: &App,
    conn: &mut PgConnection,
    c: &Connection,
    client: &Client,
    dir: &std::path::Path,
    remote_id: &str,
    parent: &mut ParentKey<'_>,
) -> Result<ReadOne, Error> {
    let path = client.project_path(c);
    let github = c.provider == "github";
    let get = |endpoint: &str| -> Result<Option<Value>, Error> {
        match client.call("GET", endpoint, None) {
            Ok(v) => Ok(Some(v)),
            Err(e) if e.status == Some(404) => Ok(None),
            Err(e) => Err(e.into()),
        }
    };
    let parts: Vec<&str> = remote_id.split(':').collect();
    match parts.as_slice() {
        ["ref", ..] => {
            let name = remote_id.trim_start_matches("ref:");
            let refs = ls_remote(app, conn, c, dir)?;
            Ok(match refs.into_iter().find(|(n, _)| n == name) {
                Some((name, sha)) => ReadOne::Found(make(
                    conn,
                    c,
                    format!("ref:{name}"),
                    "ref",
                    json!({"sha":sha}),
                    &Value::Null,
                    "",
                )?),
                None => ReadOne::Absent,
            })
        }
        ["pr", n] => {
            let endpoint = if github {
                format!("{path}/pulls/{n}")
            } else {
                format!("{path}/merge_requests/{n}")
            };
            let Some(pull) = get(&endpoint)? else {
                return Ok(ReadOne::Unsupported("remote request not found"));
            };
            let body = text(&pull, if github { "body" } else { "description" }).to_string();
            let mut data = request_data(c, &pull);
            if github {
                github_attributes(conn, c, &pull, &mut data, true)?;
            }
            Ok(ReadOne::Found(make(
                conn,
                c,
                remote_id.into(),
                "pr",
                data,
                &pull,
                &body,
            )?))
        }
        ["comment", n, id] => {
            let Some(parent_key) = parent(conn, &format!("pr:{n}"))? else {
                return Ok(ReadOne::Unsupported("comment parent is not mapped"));
            };
            let endpoint = if github {
                format!("{path}/issues/comments/{id}")
            } else {
                format!("{path}/merge_requests/{n}/notes/{id}")
            };
            let Some(note) = get(&endpoint)? else {
                return Ok(ReadOne::Unsupported("remote comment not found"));
            };
            if note["system"].as_bool() == Some(true) || note["type"].as_str() == Some("DiffNote") {
                return Ok(ReadOne::Unsupported(
                    "remote note is not a conversation comment",
                ));
            }
            let body = text(&note, "body").to_string();
            Ok(ReadOne::Found(make(
                conn,
                c,
                remote_id.into(),
                "comment",
                json!({"parent":parent_key,"body":clean(&body),"path":null,"line":null,"commit_sha":null}),
                &note,
                &body,
            )?))
        }
        ["issue", n] if github => {
            let Some(issue) = get(&format!("{path}/issues/{n}"))? else {
                return Ok(ReadOne::Unsupported("remote issue not found"));
            };
            let body = text(&issue, "body").to_string();
            if issue.get("pull_request").is_some_and(|v| !v.is_null())
                || stand_in(&issue)
                || find_marker(&body, c.repo_id).is_some_and(|k| !k.starts_with("issue:"))
            {
                return Ok(ReadOne::Unsupported("remote issue is not an issue record"));
            }
            let mut data = issue_data(&issue);
            github_attributes(conn, c, &issue, &mut data, false)?;
            Ok(ReadOne::Found(make(
                conn,
                c,
                remote_id.into(),
                "issue",
                data,
                &issue,
                &body,
            )?))
        }
        ["issue-comment", n, id] if github => {
            let Some(parent_key) = parent(conn, &format!("issue:{n}"))? else {
                return Ok(ReadOne::Unsupported("comment parent is not mapped"));
            };
            let Some(note) = get(&format!("{path}/issues/comments/{id}"))? else {
                return Ok(ReadOne::Unsupported("remote comment not found"));
            };
            let body = text(&note, "body").to_string();
            Ok(ReadOne::Found(make(
                conn,
                c,
                remote_id.into(),
                "comment",
                json!({"parent":parent_key,"body":clean(&body),"path":null,"line":null,"commit_sha":null}),
                &note,
                &body,
            )?))
        }
        ["label", id] if github => {
            // GitHub reads labels by name only; the list is short.
            let found = client
                .list(&format!("{path}/labels"))?
                .into_iter()
                .find(|l| l["id"].as_u64().is_some_and(|n| id.parse() == Ok(n)));
            Ok(match found {
                Some(label) => ReadOne::Found(make(
                    conn,
                    c,
                    remote_id.into(),
                    "label",
                    label_data(&label),
                    &label,
                    "",
                )?),
                None => ReadOne::Absent,
            })
        }
        ["inline", n, id] if github => {
            let Some(parent_key) = parent(conn, &format!("pr:{n}"))? else {
                return Ok(ReadOne::Unsupported("comment parent is not mapped"));
            };
            let Some(note) = get(&format!("{path}/pulls/comments/{id}"))? else {
                return Ok(ReadOne::Unsupported("remote comment not found"));
            };
            let body = text(&note, "body").to_string();
            Ok(ReadOne::Found(make(
                conn,
                c,
                remote_id.into(),
                "comment",
                json!({"parent":parent_key,"body":clean(&body),"path":note["path"],"line":note.get("line").filter(|l|!l.is_null()).or_else(||note.get("original_line")),"commit_sha":note["commit_id"]}),
                &note,
                &body,
            )?))
        }
        ["review", n, id] if github => {
            let Some(parent_key) = parent(conn, &format!("pr:{n}"))? else {
                return Ok(ReadOne::Unsupported("review parent is not mapped"));
            };
            let Some(review) = get(&format!("{path}/pulls/{n}/reviews/{id}"))? else {
                return Ok(ReadOne::Unsupported("remote review not found"));
            };
            if text(&review, "state") == "PENDING" {
                return Ok(ReadOne::Unsupported("remote review is pending"));
            }
            let body = text(&review, "body").to_string();
            let state = match text(&review, "state") {
                "APPROVED" => "approved",
                "CHANGES_REQUESTED" => "changes_requested",
                _ => "comment",
            };
            Ok(ReadOne::Found(make(
                conn,
                c,
                remote_id.into(),
                "review",
                json!({"parent":parent_key,"body":clean(&body),"state":state,"head_sha":text(&review,"commit_id")}),
                &review,
                &body,
            )?))
        }
        ["status", sha, context] => {
            if !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(Error::invalid("status revision is not a hex id"));
            }
            let context = percent_encoding::percent_decode_str(context)
                .decode_utf8()
                .map_err(Error::internal)?
                .into_owned();
            let endpoint = if github {
                format!("{path}/commits/{sha}/statuses")
            } else {
                format!("{path}/repository/commits/{sha}/statuses?all=true")
            };
            let records = client.list(&endpoint)?;
            // Newest first, as in the full snapshot.
            let Some(status) = records.into_iter().find(|s| {
                s.get("context")
                    .or_else(|| s.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("default")
                    == context
            }) else {
                return Ok(ReadOne::Absent);
            };
            let state = match status
                .get("state")
                .or_else(|| status.get("status"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_lowercase()
                .as_str()
            {
                "success" => "success",
                "failed" | "failure" => "failure",
                "error" | "canceled" => "error",
                _ => "pending",
            };
            Ok(ReadOne::Found(make(
                conn,
                c,
                remote_id.into(),
                "status",
                json!({"sha":sha,"context":context,"state":state,"description":status["description"],"target_url":status["target_url"]}),
                &status,
                "",
            )?))
        }
        _ => Ok(ReadOne::Unsupported("record kind needs a full pass")),
    }
}
