//! Rocket mount: the CSIL-RPC envelope-in-body carrier, health, and
//! readiness. Rocket runs on its own thread with its own runtime. Handlers
//! that touch Postgres, corndogs, git, or the network run their body through
//! [`blocking`], so a slow operation never stalls the async workers (and with
//! them `/healthz`).

use std::sync::Arc;

use rocket::http::{ContentType, Status as HttpStatus};
use rocket::request::{FromRequest, Outcome, Request};
use rocket::{get, post, routes, State};
use vcsstar_core::App;
use vcsstar_transport::server::handle_envelope;
use vcsstar_transport::{Carrier, CredentialSource, Dispatcher, Peer};

use crate::shutdown;

/// Runs blocking work from a Rocket handler. Rocket 0.5 polls a sync
/// handler on an async worker thread; without this, a few slow requests
/// (an `import-repo` fetch, a LinkKeys round trip, a pool wait) take every
/// worker and the liveness probe times out.
pub(crate) fn blocking<T>(f: impl FnOnce() -> T) -> T {
    rocket::tokio::task::block_in_place(f)
}

struct Shared {
    app: App,
    dispatcher: Arc<dyn Dispatcher>,
    shutdown: shutdown::State,
    webhook_secrets: Arc<std::sync::RwLock<Option<Arc<vcsstar_core::github_webhooks::Secrets>>>>,
}

/// Carrier facts pulled from the HTTP request.
pub(crate) struct HttpPeer(pub(crate) Peer);

#[rocket::async_trait]
impl<'r> FromRequest<'r> for HttpPeer {
    type Error = ();
    async fn from_request(req: &'r Request<'_>) -> Outcome<Self, ()> {
        let mut peer = Peer {
            carrier: Carrier::Http,
            ..Peer::default()
        };
        peer.remote = req
            .headers()
            .get_one("X-Forwarded-For")
            .map(|s| s.split(',').next().unwrap_or("").trim().to_string())
            .or_else(|| req.client_ip().map(|ip| ip.to_string()))
            .unwrap_or_default();
        if let Some(h) = req.headers().get_one("Authorization") {
            peer.credential = Some(h.to_string());
            peer.credential_source = CredentialSource::Header;
        } else if let Some(c) = req.cookies().get(crate::auth_pages::SESSION_COOKIE) {
            // Cookie credentials need a same-origin check; browsers send the
            // custom header below only from our own origin.
            if req.headers().get_one("X-Vcsstar-Csrf").is_some() {
                peer.credential = Some(c.value().to_string());
                peer.credential_source = CredentialSource::Cookie;
            }
        }
        Outcome::Success(HttpPeer(peer))
    }
}

#[post("/csil/v1/rpc", data = "<body>")]
fn rpc(shared: &State<Shared>, peer: HttpPeer, body: Vec<u8>) -> (ContentType, Vec<u8>) {
    crate::http::blocking(|| {
        let ct = ContentType::new("application", "cbor");
        (
            ct,
            handle_envelope(shared.dispatcher.as_ref(), &body, peer.0),
        )
    })
}

#[get("/healthz")]
fn healthz() -> &'static str {
    "ok"
}

/// Prometheus text exposition for this process.
#[get("/metrics")]
fn metrics(app: &State<App>) -> (ContentType, String) {
    crate::http::blocking(|| {
        // Backlog gauges come from Postgres at scrape time, so every node
        // reports the same numbers and no worker has to be the one scraped.
        if let Ok(mut conn) = app.conn() {
            if let Err(e) = vcsstar_core::metrics::refresh_backlog(&mut conn) {
                tracing::warn!(error = %e, "backlog gauges not refreshed");
            }
        }
        vcsstar_core::metrics::refresh_rate_limits();
        (
            ContentType::new("text", "plain; version=0.0.4"),
            vcsstar_core::metrics::render(),
        )
    })
}

/// Client-side routes of the SPA: anything no other route claimed gets
/// index.html. Git paths carry `.git` and match their own routes first.
#[get("/<path..>", rank = 40)]
async fn spa_fallback(app: &State<App>, path: std::path::PathBuf) -> Option<rocket::fs::NamedFile> {
    let dir = app.config.ui_dir.as_ref()?;
    if path.components().count() > 0 && path.to_string_lossy().contains(".git") {
        return None;
    }
    rocket::fs::NamedFile::open(dir.join("index.html"))
        .await
        .ok()
}

/// GitHub webhook receiver. Ingest-first: authenticate the sender, capture
/// the raw item into corndogs, acknowledge. No processing happens here.
#[post("/hooks/github", data = "<body>")]
fn github_hook(shared: &State<Shared>, req: GithubHeaders, body: Vec<u8>) -> (HttpStatus, String) {
    crate::http::blocking(|| {
        use diesel::Connection;
        use vcsstar_core::github_webhooks as hooks;
        let app = &shared.app;
        let unauthorized = || {
            vcsstar_core::metrics::github_webhook("unknown", "unauthorized");
            (
                HttpStatus::Unauthorized,
                "invalid webhook signature or scope\n".into(),
            )
        };
        let Some(sig) = req.signature.as_deref() else {
            return unauthorized();
        };
        let by_app = vcsstar_core::github::signed_by_app(&app.config.github_apps, &body, sig);
        let Ok(parsed) = serde_json::from_slice::<serde_json::Value>(&body) else {
            return if by_app {
                (HttpStatus::BadRequest, "invalid webhook JSON\n".into())
            } else {
                unauthorized()
            };
        };
        let name = parsed
            .pointer("/repository/full_name")
            .and_then(|v| v.as_str());
        let scope = if by_app {
            None
        } else {
            let snapshot = shared
                .webhook_secrets
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            let Some(scope) = name.and_then(|name| snapshot.as_ref()?.verify(name, &body, sig))
            else {
                return unauthorized();
            };
            Some(scope)
        };
        let Some(delivery) = req
            .delivery
            .as_deref()
            .filter(|s| !s.trim().is_empty() && s.len() <= 255)
        else {
            return (
                HttpStatus::BadRequest,
                "missing or invalid X-GitHub-Delivery\n".into(),
            );
        };
        let event = hooks::classify(&parsed);
        if event != Some(&req.event) {
            if event.is_none() && !hooks::supported(&req.event) {
                return (HttpStatus::Accepted, "ignored event\n".into());
            }
            return (
                HttpStatus::BadRequest,
                "webhook event and payload disagree\n".into(),
            );
        }
        if req.event == "ping" {
            return (HttpStatus::Accepted, "accepted\n".into());
        }
        let Some(name) = name else {
            return (HttpStatus::BadRequest, "missing repository\n".into());
        };
        let capture = (|| -> Result<_, vcsstar_core::Error> {
            let mut conn = app.conn()?;
            let found = hooks::target(&mut conn, name)?.filter(|t| !(by_app && t.personal));
            let Some(target) = found else {
                return Ok(if by_app {
                    vcsstar_core::metrics::github_webhook(&req.event, "not_mirrored");
                    (HttpStatus::Accepted, "ignored\n".into())
                } else {
                    unauthorized()
                });
            };
            if scope.is_some_and(|ids| ids != (target.repo_id, target.org_id)) {
                return Ok(unauthorized());
            }
            let hash = hooks::body_key(&body);
            // Unique constraints serialize both identities. The receipt becomes
            // visible only after queue acceptance. A failed submission rolls back.
            let captured = conn.transaction::<_, vcsstar_core::Error, _>(|conn| {
                let Some(generation) =
                    hooks::reserve(conn, delivery, &hash, target.repo_id, name, &req.event)?
                else {
                    return Ok(false);
                };
                let item = vcsstar_workers::ingest::GithubInbound {
                    delivery_id: delivery.to_owned(),
                    event: req.event.clone(),
                    repo_id: Some(target.repo_id),
                    body,
                    received_at_ms: vcsstar_core::now_ms(),
                    attempts: 0,
                    generation,
                };
                let mut payload = Vec::new();
                ciborium::ser::into_writer(&item, &mut payload)
                    .map_err(vcsstar_core::Error::internal)?;
                app.submit_task(
                    vcsstar_workers::ingest::QUEUE,
                    &format!("github:{hash}:{generation}"),
                    payload,
                    5,
                )?;
                Ok(true)
            });
            let outcome = match captured {
                Ok(true) => "captured",
                Ok(false) => "duplicate",
                Err(e) if e.code == vcsstar_core::Code::AlreadyExists => "duplicate",
                Err(e) => return Err(e),
            };
            vcsstar_core::metrics::github_webhook(&req.event, outcome);
            Ok((HttpStatus::Accepted, format!("{outcome}\n")))
        })();
        capture.unwrap_or_else(|e| {
            vcsstar_core::metrics::github_webhook(&req.event, "rejected");
            tracing::warn!(error=%e,"GitHub webhook capture failed");
            (
                HttpStatus::ServiceUnavailable,
                "webhook capture unavailable\n".into(),
            )
        })
    })
}

struct SyncHeaders {
    signature: Option<String>,
    token: Option<String>,
    delivery: Option<String>,
}
#[rocket::async_trait]
impl<'r> FromRequest<'r> for SyncHeaders {
    type Error = ();
    async fn from_request(req: &'r Request<'_>) -> Outcome<Self, ()> {
        Outcome::Success(Self {
            signature: req
                .headers()
                .get_one("X-Hub-Signature-256")
                .map(str::to_owned),
            token: req.headers().get_one("X-Gitlab-Token").map(str::to_owned),
            delivery: req
                .headers()
                .get_one("X-GitHub-Delivery")
                .or_else(|| req.headers().get_one("X-Gitlab-Event-UUID"))
                .map(str::to_owned),
        })
    }
}
// The Git POST routes also match /hooks/sync/git-{upload,receive}-pack.
#[post("/hooks/sync/<id>", data = "<body>", rank = 1)]
fn sync_hook(
    shared: &State<Shared>,
    id: &str,
    headers: SyncHeaders,
    body: Vec<u8>,
) -> (HttpStatus, String) {
    blocking(|| {
        let Ok(id) = uuid::Uuid::parse_str(id) else {
            return (HttpStatus::BadRequest, "invalid connection id".into());
        };
        match vcsstar_core::star::engine::accept_webhook(
            &shared.app,
            id,
            headers.signature.as_deref(),
            headers.token.as_deref(),
            headers.delivery.as_deref(),
            &body,
        ) {
            Ok(()) => (HttpStatus::Accepted, "accepted".into()),
            Err(e) => (
                match e.code {
                    vcsstar_core::Code::Forbidden => HttpStatus::Unauthorized,
                    vcsstar_core::Code::InvalidArgument => HttpStatus::BadRequest,
                    vcsstar_core::Code::NotFound => HttpStatus::NotFound,
                    _ => HttpStatus::ServiceUnavailable,
                },
                e.message,
            ),
        }
    })
}

struct GithubHeaders {
    event: String,
    delivery: Option<String>,
    signature: Option<String>,
}

#[rocket::async_trait]
impl<'r> FromRequest<'r> for GithubHeaders {
    type Error = ();
    async fn from_request(req: &'r Request<'_>) -> Outcome<Self, ()> {
        Outcome::Success(GithubHeaders {
            event: req
                .headers()
                .get_one("X-GitHub-Event")
                .unwrap_or("unknown")
                .to_string(),
            delivery: req
                .headers()
                .get_one("X-GitHub-Delivery")
                .map(str::to_string),
            signature: req
                .headers()
                .get_one("X-Hub-Signature-256")
                .map(str::to_string),
        })
    }
}

#[get("/readyz")]
fn readyz(shared: &State<Shared>) -> (HttpStatus, &'static str) {
    crate::http::blocking(|| {
        if shared.shutdown.stopping() {
            return (HttpStatus::ServiceUnavailable, "stopping");
        }
        match shared.app.db.get() {
            Ok(_) => (HttpStatus::Ok, "ready"),
            Err(_) => (HttpStatus::ServiceUnavailable, "database unavailable"),
        }
    })
}

/// One access line a request: method, route template, status, latency to
/// the start of the response (a streamed clone goes on after it), and peer. Nothing from inside the request: no header (credentials), no
/// query string, no body. The route template names the route, not the
/// caller's parameters. Probes and metrics log at debug, a 5xx at warn.
pub struct AccessLog;

struct Started(std::time::Instant);

#[rocket::async_trait]
impl rocket::fairing::Fairing for AccessLog {
    fn info(&self) -> rocket::fairing::Info {
        rocket::fairing::Info {
            name: "access log",
            kind: rocket::fairing::Kind::Request | rocket::fairing::Kind::Response,
        }
    }

    async fn on_request(&self, req: &mut Request<'_>, _: &mut rocket::Data<'_>) {
        req.local_cache(|| Started(std::time::Instant::now()));
    }

    async fn on_response<'r>(&self, req: &'r Request<'_>, res: &mut rocket::Response<'r>) {
        let ms = req
            .local_cache(|| Started(std::time::Instant::now()))
            .0
            .elapsed()
            .as_millis() as u64;
        let route = req
            .route()
            .map(|r| r.uri.as_str().to_string())
            .unwrap_or_else(|| "(unmatched)".into());
        let method = req.method().as_str();
        let status = res.status().code;
        let peer = req.client_ip().map(|ip| ip.to_string()).unwrap_or_default();
        let quiet = matches!(route.as_str(), "/healthz" | "/readyz" | "/metrics");
        if status >= 500 {
            tracing::warn!(target: "vcsstard::access", method, route, status, ms, peer, "request");
        } else if quiet {
            tracing::debug!(target: "vcsstard::access", method, route, status, ms, peer, "request");
        } else {
            tracing::info!(target: "vcsstard::access", method, route, status, ms, peer, "request");
        }
    }
}

/// Body limits: a whole RPC frame, and a login callback form with a
/// post-quantum sealed token (the Rocket default is 32 KiB).
pub(crate) fn with_limits(figment: rocket::figment::Figment) -> rocket::figment::Figment {
    figment
        .merge(("limits.bytes", vcsstar_transport::MAX_FRAME as u64))
        .merge(("limits.form", 256 * 1024))
}

pub fn serve(
    app: App,
    dispatcher: Arc<dyn Dispatcher>,
    shutdown: shutdown::State,
) -> anyhow::Result<()> {
    let (host, port) = app
        .config
        .listen_http
        .rsplit_once(':')
        .map(|(h, p)| (h.to_string(), p.parse::<u16>().unwrap_or(8080)))
        .unwrap_or_else(|| ("127.0.0.1".into(), 8080));
    let figment = with_limits(rocket::Config::figment())
        .merge(("address", host))
        .merge(("port", port))
        .merge(("shutdown.ctrlc", false))
        .merge(("keep_alive", app.config.http_keep_alive_s))
        // Has no effect: the tracing-log bridge holds the process logger
        // before Rocket starts. The filter in `telemetry::init` is what
        // drops Rocket's request lines. Kept so Rocket does not try.
        .merge(("log_level", "off"));
    let app_state = app.clone();
    let app_ui_dir = app.config.ui_dir.clone();
    let webhook_secrets = Arc::new(std::sync::RwLock::new(None));
    {
        let snapshot = Arc::clone(&webhook_secrets);
        let app = app.clone();
        let stop = shutdown.clone();
        std::thread::Builder::new()
            .name("webhook-credentials".into())
            .spawn(move || {
                while !stop.stopping() {
                    match vcsstar_core::github_webhooks::Secrets::load(&app) {
                        Ok(keys) => {
                            *snapshot.write().unwrap_or_else(|e| e.into_inner()) =
                                Some(Arc::new(keys))
                        }
                        Err(e) => tracing::warn!(error=%e,"webhook credential refresh failed"),
                    }
                    for _ in 0..30 {
                        if stop.stopping() {
                            return;
                        }
                        std::thread::sleep(std::time::Duration::from_secs(1));
                    }
                }
            })?;
    }
    let shared = Shared {
        webhook_secrets,
        app,
        dispatcher,
        shutdown: shutdown.clone(),
    };
    let rt = rocket::tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()?;
    rt.block_on(async move {
        let ui_dir = app_ui_dir.clone();
        let mut rocket = rocket::custom(figment)
            .attach(AccessLog)
            .manage(shared)
            .manage(app_state);
        if let Some(dir) = &ui_dir {
            tracing::info!(dir = %dir.display(), "serving the web UI");
            rocket = rocket
                .mount("/", rocket::fs::FileServer::from(dir).rank(30))
                .mount("/", routes![spa_fallback]);
        }
        let rocket = rocket
            .mount(
                "/",
                routes![rpc, healthz, readyz, metrics, github_hook, sync_hook],
            )
            .mount("/", crate::auth_pages::routes())
            .mount("/", crate::gitwire::routes())
            .mount("/", crate::events_ws::routes())
            .ignite()
            .await?;
        let handle = rocket.shutdown();
        rocket::tokio::spawn(async move {
            loop {
                if shutdown.stopping() {
                    handle.notify();
                    break;
                }
                rocket::tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        });
        rocket.launch().await?;
        Ok::<(), rocket::Error>(())
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_pack_posts_take_precedence_over_sync_webhook_ids() {
        let webhook = routes![sync_hook].pop().unwrap();
        for route in crate::gitwire::routes() {
            if route.method == rocket::http::Method::Post {
                assert!(route.rank < webhook.rank, "{route} overlaps {webhook}");
            }
        }
    }
}
