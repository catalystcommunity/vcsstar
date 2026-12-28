//! Personal organizations: each identity can make one without an instance
//! role, and it gets nothing that an administrator decides for a shared
//! organization. Runs only when DATABASE_URL points at a migrated dev
//! database.

use std::sync::{Arc, Mutex};

use diesel::prelude::*;
use serde_json::{json, Value};
use uuid::Uuid;
use vcsstar_core::config::GithubAppConfig;
use vcsstar_core::mirror::{self, cred};
use vcsstar_core::principal::{CredentialKind, Principal, ReqCtx};
use vcsstar_core::services::{auth, hooks, mirror as mirror_svc, orgs, repos, service_accounts};
use vcsstar_core::star::{remote, service as star, store};
use vcsstar_core::{github_webhooks, personal, App, Code, Config};
use vcsstar_db::models::{Identity, NewIdentity};
use vcsstar_db::schema::{identities, mirror_state, repos as repos_table};
use vcsstar_transport::Peer;
use vcsstar_types as t;

const APP_KEY: &str = include_str!("fixtures/github-app-test-key.pem");

/// Requests that the fake GitHub got: `METHOD path token`.
type Asked = Arc<Mutex<Vec<String>>>;

/// A GitHub where `octo` owns `octo/mine`, everyone can read
/// `victim/thing`, and the instance App is installed on `victim`.
fn fake_github() -> (String, Asked) {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let asked: Asked = Default::default();
    let log = asked.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut s) = stream else { break };
            let mut reader = BufReader::new(&mut s);
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                continue;
            }
            let (mut token, mut length) = (String::new(), 0);
            for header in reader.by_ref().lines() {
                let header = header.unwrap();
                if header.is_empty() {
                    break;
                }
                let (name, value) = header.split_once(':').unwrap();
                match name.to_ascii_lowercase().as_str() {
                    "authorization" => token = value.trim().replace("Bearer ", ""),
                    "content-length" => length = value.trim().parse().unwrap(),
                    _ => {}
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let mut words = line.split_whitespace();
            let (method, target) = (words.next().unwrap(), words.next().unwrap());
            let path = target.split('?').next().unwrap();
            let jwt = token.starts_with("ey");
            log.lock().unwrap().push(format!("{method} {path} {token}"));
            let answer: Option<Value> = match (method, path) {
                ("GET", "/user") if token == "octo-token" => {
                    Some(json!({"id": 1, "login": "octo"}))
                }
                ("GET", "/repos/octo/mine") => Some(json!({
                    "full_name": "octo/mine", "permissions": {"push": token == "octo-token"}
                })),
                ("GET", "/repos/victim/thing") => Some(json!({
                    "full_name": "victim/thing", "permissions": {"push": false, "pull": true}
                })),
                ("GET", "/user/repos") => {
                    Some(json!([{"full_name": "octo/mine", "private": true}]))
                }
                ("GET", "/repos/victim/thing/installation" | "/orgs/victim/installation")
                    if jwt =>
                {
                    Some(json!({"id": 77}))
                }
                ("POST", "/app/installations/77/access_tokens") => Some(json!({
                    "token": "instance-app-token", "expires_at": "2099-01-01T00:00:00Z"
                })),
                _ => None,
            };
            let (status, body) = match answer {
                Some(j) => ("200 OK", j.to_string()),
                None => ("404 Not Found", "{\"message\":\"Not Found\"}".into()),
            };
            let _ = write!(
                s,
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (base, asked)
}

struct World {
    app: App,
    asked: Asked,
}

fn world() -> Option<World> {
    let Ok(url) = std::env::var("DATABASE_URL") else {
        eprintln!("DATABASE_URL unset; skipping");
        return None;
    };
    std::env::set_var("VCSSTAR__DATABASE_URL", &url);
    std::env::set_var("VCSSTAR__PUBLIC_URL", "http://test.local");
    let cache = std::env::temp_dir().join(format!("vcsstar-personal-{}", std::process::id()));
    std::env::set_var("VCSSTAR__REPO_CACHE_DIR", &cache);
    let mut config = Config::from_env().unwrap();
    let (base, asked) = fake_github();
    config.github_api_base = base;
    config.credential_key = Some([7; 32]);
    config.personal_repo_limit = 3;
    config.github_apps = vec![GithubAppConfig {
        app_id: "4242".into(),
        client_id: String::new(),
        client_secret: String::new(),
        private_key: APP_KEY.into(),
        slug: None,
        webhook_secret: None,
    }];
    let db = vcsstar_db::pool(&url, 3).unwrap();
    vcsstar_db::run_migrations(&mut db.get().unwrap()).unwrap();
    Some(World {
        app: App::new(config, db),
        asked,
    })
}

fn wire() -> t::Ctx {
    t::Ctx {
        request_id: "t".into(),
        deadline_ms: None,
        contract_version: None,
        contract_digest: None,
    }
}

/// A signed-in person with no role anywhere, and a unique handle.
fn person(app: &App, domain: &str) -> (ReqCtx, String, Uuid) {
    let handle = format!("Po{}", &Uuid::new_v4().simple().to_string()[..12]);
    let identity: Identity = diesel::insert_into(identities::table)
        .values(NewIdentity {
            id: vcsstar_db::new_id(),
            lk_user_id: Uuid::now_v7(),
            lk_domain: domain,
            handle: &handle,
            display_name: None,
            email: None,
            email_verified: false,
        })
        .returning(Identity::as_returning())
        .get_result(&mut app.db.get().unwrap())
        .unwrap();
    let id = identity.id;
    let ctx = ReqCtx {
        request_id: "t".into(),
        principal: Some(Principal {
            identity,
            scopes: vec!["*".into()],
            kind: CredentialKind::Session,
            acting_via: None,
            credential_id: None,
            expires_at: None,
            instance_role: None,
        }),
        peer: Peer::default(),
    };
    (ctx, handle, id)
}

fn make(app: &App, ctx: &ReqCtx, name: Option<&str>) -> Result<t::Org, vcsstar_core::Error> {
    personal::create(
        app,
        ctx,
        t::CreatePersonalOrgRequest {
            ctx: wire(),
            name: name.map(str::to_string),
        },
    )
}

fn repo(
    app: &App,
    ctx: &ReqCtx,
    org: &str,
    name: &str,
    visibility: Option<&str>,
    github: bool,
) -> Result<t::Repo, vcsstar_core::Error> {
    repos::create(
        app,
        ctx,
        t::CreateRepoRequest {
            ctx: wire(),
            org: org.into(),
            name: name.into(),
            vcs_type: None,
            visibility: visibility.map(str::to_string),
            default_branch: None,
            description: None,
            sync_to_github: Some(github),
        },
    )
}

fn repo_ref(org: &str, name: &str) -> t::RepoRef {
    t::RepoRef {
        org: org.into(),
        name: name.into(),
        instance: None,
    }
}

fn credential(
    app: &App,
    ctx: &ReqCtx,
    org: &str,
    provider: &str,
    host: &str,
    secret_ref: &str,
    secret: &str,
) -> Result<t::Credential, vcsstar_core::Error> {
    mirror_svc::set_credential(
        app,
        ctx,
        t::SetCredentialRequest {
            ctx: wire(),
            org: org.into(),
            repo: None,
            provider: provider.into(),
            purpose: "mirror_api".into(),
            auth_method: "pat".into(),
            host: host.into(),
            secret_ref: secret_ref.into(),
            secret: Some(secret.into()),
            enabled: None,
        },
    )
}

fn connect(
    app: &App,
    ctx: &ReqCtx,
    org: &str,
    name: &str,
    provider: &str,
    project: &str,
) -> Result<t::SyncConnection, vcsstar_core::Error> {
    star::connect(
        app,
        ctx,
        t::ConnectRemoteRequest {
            ctx: wire(),
            repo: repo_ref(org, name),
            provider: provider.into(),
            host: format!("{provider}.com"),
            project: project.into(),
            create_remote: None,
            automatic_webhook: None,
            inbound_enabled: Some(true),
            outbound_enabled: Some(true),
        },
    )
}

#[test]
fn a_person_makes_one_and_creates_public_and_private_repositories() {
    let Some(World { app, .. }) = world() else {
        return;
    };
    let (ctx, handle, _) = person(&app, "test.local");
    let (other, other_handle, _) = person(&app, "elsewhere.test");
    let shared = orgs::create(
        &app,
        &ctx,
        t::CreateOrgRequest {
            ctx: wire(),
            name: "shared".into(),
            display_name: None,
            github_owner: None,
        },
    );
    assert_eq!(shared.unwrap_err().code, Code::Forbidden);

    let org = make(&app, &ctx, None).unwrap();
    assert_eq!(org.name, handle);
    assert_eq!(org.personal, Some(true));
    assert_eq!(org.viewer_role.as_deref(), Some("owner"));
    let again = make(&app, &ctx, Some("another-name")).unwrap_err();
    assert_eq!(again.code, Code::AlreadyExists);
    // Reserved, and the same name in another case.
    for (name, code) in [
        ("Auth", Code::InvalidArgument),
        ("me", Code::InvalidArgument),
        (handle.to_uppercase().as_str(), Code::AlreadyExists),
    ] {
        assert_eq!(
            make(&app, &other, Some(name)).unwrap_err().code,
            code,
            "{name}"
        );
    }
    let whoami = |c: &ReqCtx| {
        auth::whoami(&app, c, t::Empty { ctx: wire() })
            .unwrap()
            .personal_org
    };
    assert_eq!(whoami(&ctx).as_deref(), Some(handle.as_str()));
    assert_eq!(whoami(&other), None);

    // "org" has no meaning with one member.
    let default = repo(&app, &ctx, &handle, "default", None, false).unwrap();
    assert_eq!(default.visibility, "private");
    // The owner can push to the default branch without a review.
    let rules = repos::list_protections(
        &app,
        &ctx,
        t::GetRepoRequest {
            ctx: wire(),
            repo: repo_ref(&handle, "default"),
        },
    )
    .unwrap()
    .protections;
    assert!(!rules.is_empty());
    assert!(rules.iter().all(|r| r.required_approvals == 0
        && r.require_pull_request == Some(false)
        && !r.allow_force_push));
    repo(&app, &ctx, &handle, "open", Some("public"), false).unwrap();
    repo(&app, &ctx, &handle, "closed", Some("private"), false).unwrap();
    let full = repo(&app, &ctx, &handle, "fourth", None, false).unwrap_err();
    assert_eq!(full.code, Code::ResourceExhausted);
    let seen = |c: &ReqCtx| -> Vec<String> {
        repos::list(
            &app,
            c,
            t::ListReposRequest {
                ctx: wire(),
                org: Some(handle.clone()),
                page: None,
            },
        )
        .unwrap()
        .repos
        .into_iter()
        .map(|r| r.name)
        .collect()
    };
    assert_eq!(seen(&ctx), ["closed", "default", "open"]);
    assert_eq!(seen(&other), ["open"]);
    let foreign = repo(&app, &other, &handle, "intruder", None, false).unwrap_err();
    assert_eq!(foreign.code, Code::Forbidden);

    // The list has only the caller's own personal organization.
    make(&app, &other, None).unwrap();
    let mut names = Vec::new();
    let mut cursor = None;
    loop {
        let page = orgs::list(
            &app,
            &ctx,
            t::ListOrgsRequest {
                ctx: wire(),
                page: Some(t::Page {
                    limit: Some(200),
                    cursor,
                }),
            },
        )
        .unwrap();
        names.extend(page.orgs.into_iter().map(|o| o.name));
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert!(names.contains(&handle) && !names.contains(&other_handle));

    let member = orgs::set_member(
        &app,
        &ctx,
        t::SetOrgMemberRequest {
            ctx: wire(),
            org: handle.clone(),
            identity: other.principal.as_ref().unwrap().key(),
            role: "member".into(),
        },
    );
    assert_eq!(member.unwrap_err().code, Code::PreconditionFailed);
    let (robot, _, _) = person(&app, &service_accounts::service_domain(&app));
    assert_eq!(make(&app, &robot, None).unwrap_err().code, Code::Forbidden);
}

#[test]
fn it_does_not_reach_secrets_or_queues_of_the_instance() {
    let Some(World { app, .. }) = world() else {
        return;
    };
    let (ctx, org, _) = person(&app, "test.local");
    make(&app, &ctx, None).unwrap();
    let env = credential(
        &app,
        &ctx,
        &org,
        "github",
        "github.com",
        "env:DATABASE_URL",
        "",
    );
    assert_eq!(env.unwrap_err().code, Code::Forbidden);
    let gitlab = credential(&app, &ctx, &org, "gitlab", "evil.test", "stored", "x");
    assert_eq!(gitlab.unwrap_err().code, Code::InvalidArgument);
    let queue = hooks::create_endpoint(
        &app,
        &ctx,
        t::CreateEndpointRequest {
            ctx: wire(),
            org: org.clone(),
            repo: None,
            kind: "corndogs".into(),
            url: None,
            corndogs_queue: Some("import:github".into()),
            secret: None,
            event_filter: vec![],
            content_type: None,
            unordered: None,
        },
    );
    assert_eq!(queue.unwrap_err().code, Code::Forbidden);
}

#[test]
fn it_syncs_only_with_repositories_that_its_own_credential_controls() {
    let Some(World { app, asked }) = world() else {
        return;
    };
    let (ctx, org, owner) = person(&app, "test.local");
    let (_, _, visitor) = person(&app, "test.local");
    make(&app, &ctx, None).unwrap();
    repo(&app, &ctx, &org, "mine", None, false).unwrap();
    let code = |project: &str| {
        connect(&app, &ctx, &org, "mine", "github", project)
            .unwrap_err()
            .code
    };
    // No credential: the instance App on `victim` does not stand in.
    assert_eq!(code("victim/thing"), Code::PreconditionFailed);
    credential(
        &app,
        &ctx,
        &org,
        "github",
        "github.com",
        "stored",
        "octo-token",
    )
    .unwrap();
    // A public repository is readable, and that is no proof.
    assert_eq!(code("victim/thing"), Code::Forbidden);
    let gitlab = connect(&app, &ctx, &org, "mine", "gitlab", "victim/thing").unwrap_err();
    assert_eq!(gitlab.code, Code::InvalidArgument);
    let import = mirror_svc::import_repo(
        &app,
        &ctx,
        t::ImportRequest {
            ctx: wire(),
            org: org.clone(),
            name: "thing".into(),
            github_repo: "victim/thing".into(),
            mode: None,
            visibility: None,
            provider: None,
            host: None,
        },
    );
    assert_eq!(import.unwrap_err().code, Code::Forbidden);
    let update = |github_owner: &str| {
        orgs::update(
            &app,
            &ctx,
            t::UpdateOrgRequest {
                ctx: wire(),
                org: org.clone(),
                display_name: None,
                github_owner: Some(github_owner.into()),
                default_merge_kinds: None,
                default_required_approvals: None,
            },
        )
        .unwrap()
    };
    update("victim");
    let created = repo(&app, &ctx, &org, "new", None, true).unwrap_err();
    assert_eq!(created.code, Code::Forbidden);

    let mut conn = app.db.get().unwrap();
    diesel::sql_query("DELETE FROM sync_connections WHERE provider='github' AND lower(project) IN ('octo/mine','octo/new')")
        .execute(&mut conn)
        .unwrap();
    diesel::delete(
        mirror_state::table.filter(mirror_state::github_repo.eq_any(["octo/mine", "octo/new"])),
    )
    .execute(&mut conn)
    .unwrap();
    let c = connect(&app, &ctx, &org, "mine", "github", "octo/mine").unwrap();
    update("octo");
    repo(&app, &ctx, &org, "new", None, true).unwrap();
    let listed = mirror_svc::list_github_repos(
        &app,
        &ctx,
        t::ListGithubReposRequest {
            ctx: wire(),
            org: org.clone(),
            page: None,
        },
    )
    .unwrap();
    assert_eq!(listed.repos[0].full_name, "octo/mine");
    assert!(listed.repos[0].private);

    // Nothing above used the instance App.
    let used_app = |asked: &Asked| {
        asked
            .lock()
            .unwrap()
            .iter()
            .any(|r| r.contains("/installation") || r.contains("instance-app-token"))
    };
    assert!(!used_app(&asked), "{:?}", asked.lock().unwrap());

    // A linked account acts only when it is the owner's. A visitor who
    // comments here must not write to the remote with their own token.
    for (who, token) in [(owner, "owner-link"), (visitor, "visitor-link")] {
        diesel::sql_query("INSERT INTO sync_links(identity_id,provider,host,remote_user_id,login,token) VALUES($1,'github','github.com',$1::text,'x',$2)")
            .bind::<diesel::sql_types::Uuid, _>(who)
            .bind::<diesel::sql_types::Binary, _>(cred::seal(&app, token.as_bytes()).unwrap())
            .execute(&mut conn)
            .unwrap();
    }
    let row = store::connection(&mut conn, Uuid::parse_str(&c.id).unwrap()).unwrap();
    for (actor, expected) in [
        (Some(owner), "owner-link"),
        (Some(visitor), "octo-token"),
        (None, "octo-token"),
    ] {
        let client = remote::client(&app, &mut conn, &row, actor).unwrap();
        client.call("GET", "/repos/octo/mine", None).unwrap();
        let last = asked.lock().unwrap().last().cloned().unwrap();
        assert!(last.ends_with(expected), "{actor:?}: {last}");
    }
    assert!(!used_app(&asked));
    // The receiver drops an App delivery for a repository marked so.
    let target = github_webhooks::target(&mut conn, "octo/mine")
        .unwrap()
        .unwrap();
    assert!(target.personal);
}

#[test]
fn a_shared_organization_still_uses_the_instance_app() {
    let Some(World { app, .. }) = world() else {
        return;
    };
    let mut conn = app.db.get().unwrap();
    let id = vcsstar_db::new_id();
    diesel::sql_query("INSERT INTO orgs(id,name) VALUES($1,$2)")
        .bind::<diesel::sql_types::Uuid, _>(id)
        .bind::<diesel::sql_types::Text, _>(id.to_string())
        .execute(&mut conn)
        .unwrap();
    let (token, _) = cred::token_for_owner(&app, &mut conn, id, "victim", None).unwrap();
    assert_eq!(token.value, "instance-app-token");
    let (ctx, org, _) = person(&app, "test.local");
    make(&app, &ctx, None).unwrap();
    let personal_id = vcsstar_core::authz::load_org(&mut conn, &org).unwrap().id;
    assert!(cred::token_for_owner(&app, &mut conn, personal_id, "victim", None).is_err());
    // The path of a mirror action, before a mirror becomes a connection.
    repo(&app, &ctx, &org, "legacy", None, false).unwrap();
    let repo_id: Uuid = repos_table::table
        .filter(repos_table::org_id.eq(personal_id))
        .select(repos_table::id)
        .first(&mut conn)
        .unwrap();
    let name = format!("victim/{}", repo_id.simple());
    diesel::insert_into(mirror_state::table)
        .values((
            mirror_state::repo_id.eq(repo_id),
            mirror_state::github_repo.eq(&name),
            mirror_state::provider.eq("github"),
            mirror_state::host.eq("github.com"),
            mirror_state::mode.eq("import_drift"),
        ))
        .execute(&mut conn)
        .unwrap();
    let refused = cred::token_for_actor(&app, &mut conn, personal_id, repo_id, "mirror_api", None);
    assert!(refused.is_err());
    let configure = mirror_svc::configure(
        &app,
        &ctx,
        t::ConfigureMirrorRequest {
            ctx: wire(),
            repo: repo_ref(&org, "legacy"),
            github_repo: name,
            mode: None,
            enabled: None,
            provider: None,
            host: None,
        },
    );
    assert_eq!(configure.unwrap_err().code, Code::PreconditionFailed);
    assert!(mirror::state_for(&mut conn, repo_id).unwrap().is_some());
}
