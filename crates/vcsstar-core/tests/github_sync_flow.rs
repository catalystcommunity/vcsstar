//! GitHub -> vcsstar: webhook payloads become pull requests, reviews,
//! comments, and statuses, with shadow actors the dispatcher never echoes.
//! A local bare repository stands in for GitHub's git side
//! (`VCSSTAR__GITHUB_GIT_BASE=file://...`). Runs only when DATABASE_URL
//! points at a migrated dev database and `git` is installed.

use liblinkkeys::timestamp::Rfc3339 as _;
use std::process::Command;

use diesel::prelude::*;
use serde_json::{json, Value as Json};
use vcsstar_core::github_sync;
use vcsstar_core::principal::{CredentialKind, Principal, ReqCtx};
use vcsstar_core::services::{mirror, orgs, prs};
use vcsstar_core::{App, Config};
use vcsstar_db::models::{Identity, NewIdentity};
use vcsstar_db::schema::{events, identities, pr_comments, pr_reviews, pull_requests, statuses};
use vcsstar_store::refs;
use vcsstar_transport::Peer;

fn git(dir: &std::path::Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "A")
        .env("GIT_AUTHOR_EMAIL", "a@x")
        .env("GIT_COMMITTER_NAME", "A")
        .env("GIT_COMMITTER_EMAIL", "a@x")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn app(root: &std::path::Path) -> Option<App> {
    app_opts(root, None)
}

/// `app` with the REST base pointed at a fake server.
fn app_with_api(root: &std::path::Path, base: &str) -> Option<App> {
    app_opts(root, Some(base))
}

fn app_opts(root: &std::path::Path, api_base: Option<&str>) -> Option<App> {
    // The environment is process-wide and `Config::from_env` reads it:
    // two tests building their apps at once would read each other's roots.
    static ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _env = ENV.lock().unwrap_or_else(|p| p.into_inner());
    match api_base {
        Some(b) => std::env::set_var("VCSSTAR__GITHUB_API_BASE", b),
        None => std::env::remove_var("VCSSTAR__GITHUB_API_BASE"),
    }
    let url = std::env::var("DATABASE_URL").ok()?;
    if Command::new("git").arg("--version").output().is_err() {
        return None;
    }
    std::env::set_var("VCSSTAR__DATABASE_URL", &url);
    std::env::set_var("VCSSTAR__PUBLIC_URL", "http://test.local");
    std::env::set_var("VCSSTAR__REPO_CACHE_DIR", root.join("cache"));
    std::env::set_var(
        "VCSSTAR__HOOK_SOCKET",
        root.join("h.sock").display().to_string(),
    );
    std::env::set_var(
        "VCSSTAR__GITHUB_GIT_BASE",
        format!("file://{}", root.join("github").display()),
    );
    std::env::set_var(
        "VCSSTAR__INSTANCE_ADMINS",
        "0193a000-0000-7000-8000-00000000d0d0@test.local",
    );
    // A sealing key, so linked-account tokens can be kept (a throwaway).
    std::env::set_var(
        "SECRET_VCSSTAR__CREDENTIAL_KEY",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
    );
    let config = Config::from_env().ok()?;
    let db = vcsstar_db::pool(&url, 2).ok()?;
    vcsstar_db::run_migrations(&mut *db.get().ok()?).ok()?;
    Some(App::new(config, db))
}

fn principal(app: &App) -> Principal {
    let mut conn = app.db.get().unwrap();
    let user_id = uuid::Uuid::parse_str("0193a000-0000-7000-8000-00000000d0d0").unwrap();
    // Tests of one file run in parallel threads: the insert gives way to a
    // sibling that made the row first, then the row is read back.
    diesel::insert_into(identities::table)
        .values(NewIdentity {
            id: vcsstar_db::new_id(),
            lk_user_id: user_id,
            lk_domain: "test.local",
            handle: "syncadmin",
            display_name: None,
            email: None,
            email_verified: false,
        })
        .on_conflict_do_nothing()
        .execute(&mut conn)
        .unwrap();
    let identity: Identity = identities::table
        .filter(identities::lk_user_id.eq(user_id))
        .filter(identities::lk_domain.eq("test.local"))
        .select(Identity::as_select())
        .first(&mut conn)
        .unwrap();
    Principal {
        identity,
        scopes: vec!["*".into()],
        kind: CredentialKind::Session,
        acting_via: None,
        credential_id: None,
        expires_at: None,
        instance_role: None,
    }
}

fn wire_ctx() -> vcsstar_types::Ctx {
    vcsstar_types::Ctx {
        request_id: "t".into(),
        deadline_ms: None,
        contract_version: None,
        contract_digest: None,
    }
}

/// A GitHub-like bare repository `<root>/github/<owner>/<name>.git` with
/// `main` (one commit) and `feat` (one more), plus `refs/pull/1/head`.
fn fake_github(
    root: &std::path::Path,
    owner: &str,
    name: &str,
) -> (std::path::PathBuf, String, String) {
    let bare = root.join("github").join(owner).join(format!("{name}.git"));
    std::fs::create_dir_all(&bare).unwrap();
    git(&bare, &["init", "--bare", "-q", "-b", "main"]);
    let work = root.join("work");
    std::fs::create_dir_all(&work).unwrap();
    git(&work, &["init", "-q", "-b", "main"]);
    std::fs::write(work.join("README"), "one\n").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "one"]);
    let main = git(&work, &["rev-parse", "HEAD"]);
    git(&work, &["checkout", "-q", "-b", "feat"]);
    std::fs::write(work.join("feat.txt"), "feature\n").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "feature"]);
    let feat = git(&work, &["rev-parse", "HEAD"]);
    let url = bare.display().to_string();
    git(
        &work,
        &[
            "push",
            "-q",
            &url,
            "main:refs/heads/main",
            "feat:refs/heads/feat",
        ],
    );
    git(&work, &["push", "-q", &url, "feat:refs/pull/1/head"]);
    (work, main, feat)
}

fn pull_json(number: i64, full: &str, head: &str, base: &str, state: &str, merged: bool) -> Json {
    json!({
        "number": number,
        "title": "Add feature",
        "body": "Please merge",
        "state": state,
        "merged": merged,
        "merge_commit_sha": if merged { Json::String(base.to_string()) } else { Json::Null },
        "merged_by": if merged { json!({"id": 501, "login": "merger"}) } else { Json::Null },
        "user": {"id": 500, "login": "octo"},
        "head": {"sha": head, "ref": "feat", "repo": {"full_name": full}},
        "base": {"sha": base, "ref": "main"},
    })
}

/// `import-repo` queues the import; run the task here as a worker would.
fn import_now(
    app: &App,
    r: Result<vcsstar_types::Repo, vcsstar_core::Error>,
) -> Result<vcsstar_types::Repo, vcsstar_core::Error> {
    use vcsstar_core::mirror_import::{self, Outcome};
    let mut repo = r?;
    let mut conn = app.conn().unwrap();
    let id: uuid::Uuid = vcsstar_db::schema::repos::table
        .inner_join(vcsstar_db::schema::orgs::table)
        .filter(vcsstar_db::schema::orgs::name.eq(&repo.org))
        .filter(vcsstar_db::schema::repos::name.eq(&repo.name))
        .select(vcsstar_db::schema::repos::id)
        .first(&mut conn)
        .unwrap();
    drop(conn);
    match mirror_import::run(app, id)? {
        Outcome::Done { .. } => {}
        other => panic!("import did not finish: {other:?}"),
    }
    repo.mirror_enabled = true;
    Ok(repo)
}

fn event_kinds(conn: &mut PgConnection, lane: &str, after: i64) -> Vec<String> {
    events::table
        .filter(events::lane.eq(lane))
        .filter(events::seq.gt(after))
        .order(events::seq.asc())
        .select(events::kind)
        .load(conn)
        .unwrap()
}

fn last_seq(conn: &mut PgConnection, lane: &str) -> i64 {
    events::table
        .filter(events::lane.eq(lane))
        .select(diesel::dsl::max(events::seq))
        .first::<Option<i64>>(conn)
        .unwrap()
        .unwrap_or(0)
}

#[test]
fn github_pull_request_life_cycle_is_imported_without_echo() {
    let tmp = tempfile::tempdir().unwrap();
    let Some(app) = app(tmp.path()) else {
        eprintln!("DATABASE_URL unset or git missing; skipping");
        return;
    };
    let p = principal(&app);
    let ctx = ReqCtx {
        request_id: "t".into(),
        principal: Some(p.clone()),
        peer: Peer::default(),
    };
    let suffix = uuid::Uuid::now_v7().simple().to_string();
    let org_name = format!("ghsync{}", &suffix[suffix.len() - 8..]);
    let full = format!("{org_name}-gh/thing");
    let (work, main, feat) = fake_github(tmp.path(), &format!("{org_name}-gh"), "thing");
    orgs::create(
        &app,
        &ctx,
        vcsstar_types::CreateOrgRequest {
            ctx: wire_ctx(),
            name: org_name.clone(),
            display_name: None,
            github_owner: Some(format!("{org_name}-gh")),
        },
    )
    .expect("org");
    import_now(
        &app,
        mirror::import_repo(
            &app,
            &ctx,
            vcsstar_types::ImportRequest {
                provider: None,
                host: None,
                ctx: wire_ctx(),
                org: org_name.clone(),
                name: "thing".into(),
                github_repo: full.clone(),
                mode: Some("import_drift".into()),
                visibility: Some("public".into()),
            },
        ),
    )
    .expect("import");
    let mut conn = app.conn().unwrap();
    // A failed earlier run may have left GitHub account 503 linked to an
    // identity of that run; the ingests below must see its shadow first.
    diesel::delete(
        vcsstar_db::schema::github_links::table
            .filter(vcsstar_db::schema::github_links::github_id.eq(503)),
    )
    .execute(&mut conn)
    .unwrap();
    let (org, repo, _) =
        vcsstar_core::authz::load_repo_visible(&app, &mut conn, &ctx, &org_name, "thing").unwrap();
    let state = vcsstar_core::mirror::state_for(&mut conn, repo.id)
        .unwrap()
        .unwrap();
    let lane = format!("{org_name}/thing");
    let before = last_seq(&mut conn, &lane);

    // opened: a vcsstar PR appears with a shadow author and a head snapshot.
    let opened = json!({
        "action": "opened",
        "sender": {"id": 500, "login": "octo"},
        "pull_request": pull_json(1, &full, &feat, &main, "open", false),
    });
    let note = github_sync::ingest(
        &app,
        &mut conn,
        &org,
        &repo,
        &state,
        "pull_request",
        &opened,
    )
    .expect("opened");
    assert!(note.contains("pr_opened"), "{note}");
    let pr: prs::PrRow = pull_requests::table
        .filter(pull_requests::repo_id.eq(repo.id))
        .filter(pull_requests::github_number.eq(1))
        .select(prs::PrRow::as_select())
        .first(&mut conn)
        .unwrap();
    assert_eq!(pr.state, "open");
    assert_eq!(pr.head_sha, feat);
    assert_eq!(pr.head_ref, "refs/heads/feat");
    assert_eq!(pr.body.as_deref(), Some("Please merge"));
    assert_eq!(
        refs::get(&mut conn, repo.id, &prs::head_ref_name(pr.number))
            .unwrap()
            .map(|r| r.0),
        Some(feat.clone())
    );
    assert_eq!(pr.mergeable, "clean", "trial merge ran");
    let author: Identity = identities::table
        .find(pr.author_identity_id)
        .select(Identity::as_select())
        .first(&mut conn)
        .unwrap();
    assert_eq!(author.lk_domain, github_sync::SHADOW_DOMAIN);
    assert_eq!(author.handle, "octo");
    assert!(github_sync::is_shadow_actor(&mut conn, Some(author.id)).unwrap());
    assert!(!github_sync::is_shadow_actor(&mut conn, Some(p.identity.id)).unwrap());
    let kinds = event_kinds(&mut conn, &lane, before);
    assert!(kinds.contains(&"pr_opened".to_string()), "{kinds:?}");
    // The event's actor is the shadow, so the dispatcher skips the mirror.
    let actor: Option<uuid::Uuid> = events::table
        .filter(events::lane.eq(&lane))
        .filter(events::kind.eq("pr_opened"))
        .order(events::seq.desc())
        .select(events::actor)
        .first(&mut conn)
        .unwrap();
    assert!(github_sync::is_shadow_actor(&mut conn, actor).unwrap());

    // The same delivery again changes nothing and emits nothing.
    let before2 = last_seq(&mut conn, &lane);
    let note = github_sync::ingest(
        &app,
        &mut conn,
        &org,
        &repo,
        &state,
        "pull_request",
        &opened,
    )
    .expect("replay");
    assert!(note.contains("unchanged"), "{note}");
    assert!(event_kinds(&mut conn, &lane, before2).is_empty());

    // review + conversation comment + inline comment + status + check_run
    let review = json!({
        "action": "submitted",
        "sender": {"id": 502, "login": "rev"},
        "pull_request": pull_json(1, &full, &feat, &main, "open", false),
        "review": {"id": 9001, "user": {"id": 502, "login": "rev"}, "state": "approved",
                   "body": "LGTM", "commit_id": feat},
    });
    github_sync::ingest(
        &app,
        &mut conn,
        &org,
        &repo,
        &state,
        "pull_request_review",
        &review,
    )
    .expect("review");
    let reviews: i64 = pr_reviews::table
        .filter(pr_reviews::pr_id.eq(pr.id))
        .filter(pr_reviews::github_id.eq(9001))
        .filter(pr_reviews::state.eq("approved"))
        .count()
        .get_result(&mut conn)
        .unwrap();
    assert_eq!(reviews, 1);
    github_sync::ingest(
        &app,
        &mut conn,
        &org,
        &repo,
        &state,
        "pull_request_review",
        &review,
    )
    .expect("review replay");
    let reviews: i64 = pr_reviews::table
        .filter(pr_reviews::pr_id.eq(pr.id))
        .count()
        .get_result(&mut conn)
        .unwrap();
    assert_eq!(reviews, 1, "a replayed review is not duplicated");

    let comment = json!({
        "action": "created",
        "sender": {"id": 503, "login": "talker"},
        "issue": {"number": 1, "pull_request": {"url": "x"}},
        "comment": {"id": 7001, "user": {"id": 503, "login": "talker"}, "body": "nice\r\n"},
    });
    github_sync::ingest(
        &app,
        &mut conn,
        &org,
        &repo,
        &state,
        "issue_comment",
        &comment,
    )
    .expect("comment");
    let edited = json!({
        "action": "edited",
        "sender": {"id": 503, "login": "talker"},
        "issue": {"number": 1, "pull_request": {"url": "x"}},
        "comment": {"id": 7001, "user": {"id": 503, "login": "talker"}, "body": "nicer"},
    });
    github_sync::ingest(
        &app,
        &mut conn,
        &org,
        &repo,
        &state,
        "issue_comment",
        &edited,
    )
    .expect("edit");
    let inline = json!({
        "action": "created",
        "sender": {"id": 503, "login": "talker"},
        "pull_request": pull_json(1, &full, &feat, &main, "open", false),
        "comment": {"id": 7002, "user": {"id": 503, "login": "talker"}, "body": "here",
                    "path": "feat.txt", "line": 1, "commit_id": feat},
    });
    github_sync::ingest(
        &app,
        &mut conn,
        &org,
        &repo,
        &state,
        "pull_request_review_comment",
        &inline,
    )
    .expect("inline");
    type CommentView = (Option<i64>, String, Option<String>, Option<i32>);
    let rows: Vec<CommentView> = pr_comments::table
        .filter(pr_comments::pr_id.eq(pr.id))
        .order(pr_comments::created_at.asc())
        .select((
            pr_comments::github_id,
            pr_comments::body,
            pr_comments::path,
            pr_comments::line,
        ))
        .load(&mut conn)
        .unwrap();
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(rows[0].0, Some(7001));
    assert_eq!(rows[0].1, "nicer");
    assert_eq!(rows[1].2.as_deref(), Some("feat.txt"));
    assert_eq!(rows[1].3, Some(1));

    // A comment that carries vcsstar's own marker links instead of duplicating.
    let own_id = vcsstar_db::new_id();
    diesel::insert_into(pr_comments::table)
        .values((
            pr_comments::id.eq(own_id),
            pr_comments::pr_id.eq(pr.id),
            pr_comments::author.eq(p.identity.id),
            pr_comments::body.eq("from vcsstar"),
        ))
        .execute(&mut conn)
        .unwrap();
    let echo = json!({
        "action": "created",
        "sender": {"id": 1, "login": "mirror-bot"},
        "issue": {"number": 1, "pull_request": {"url": "x"}},
        "comment": {"id": 7003, "user": {"id": 1, "login": "mirror-bot"},
                    "body": format!("**x** commented:\n\nfrom vcsstar\n<!-- vcsstar:comment:{own_id} -->")},
    });
    let note = github_sync::ingest(&app, &mut conn, &org, &repo, &state, "issue_comment", &echo)
        .expect("echo");
    assert!(note.contains("linked"), "{note}");
    let linked: Option<i64> = pr_comments::table
        .find(own_id)
        .select(pr_comments::github_id)
        .first(&mut conn)
        .unwrap();
    assert_eq!(linked, Some(7003));

    let status = json!({
        "sender": {"id": 504, "login": "ci"},
        "sha": feat, "context": "ci/build", "state": "success",
        "target_url": "https://ci/1", "description": "ok",
    });
    github_sync::ingest(&app, &mut conn, &org, &repo, &state, "status", &status).expect("status");
    let before3 = last_seq(&mut conn, &lane);
    let note = github_sync::ingest(&app, &mut conn, &org, &repo, &state, "status", &status)
        .expect("status replay");
    assert!(note.contains("unchanged"), "{note}");
    assert!(event_kinds(&mut conn, &lane, before3).is_empty());
    let check = json!({
        "action": "completed",
        "sender": {"id": 504, "login": "ci"},
        "check_run": {"name": "unit", "status": "completed", "conclusion": "failure",
                      "head_sha": feat, "html_url": "https://ci/2",
                      "started_at": "2026-12-01T10:00:00Z", "completed_at": "2026-12-01T10:05:00Z",
                      "output": {"title": "3 failed"}},
    });
    github_sync::ingest(&app, &mut conn, &org, &repo, &state, "check_run", &check).expect("check");
    let st: Vec<(String, String)> = statuses::table
        .filter(statuses::repo_id.eq(repo.id))
        .filter(statuses::sha.eq(&feat))
        .order(statuses::context.asc())
        .select((statuses::context, statuses::state))
        .load(&mut conn)
        .unwrap();
    assert_eq!(
        st,
        vec![
            ("ci/build".to_string(), "success".to_string()),
            ("unit".to_string(), "failure".to_string())
        ]
    );

    // synchronize: a new head commit on GitHub moves the snapshot.
    std::fs::write(work.join("feat.txt"), "feature 2\n").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "feature 2"]);
    let feat2 = git(&work, &["rev-parse", "HEAD"]);
    let bare = tmp
        .path()
        .join("github")
        .join(format!("{org_name}-gh"))
        .join("thing.git")
        .display()
        .to_string();
    git(
        &work,
        &[
            "push",
            "-q",
            &bare,
            "feat:refs/heads/feat",
            "feat:refs/pull/1/head",
        ],
    );
    let sync = json!({
        "action": "synchronize",
        "sender": {"id": 500, "login": "octo"},
        "pull_request": pull_json(1, &full, &feat2, &main, "open", false),
    });
    let before4 = last_seq(&mut conn, &lane);
    let note = github_sync::ingest(&app, &mut conn, &org, &repo, &state, "pull_request", &sync)
        .expect("synchronize");
    assert!(note.contains("pr_head_moved"), "{note}");
    let pr: prs::PrRow = pull_requests::table
        .find(pr.id)
        .select(prs::PrRow::as_select())
        .first(&mut conn)
        .unwrap();
    assert_eq!(pr.head_sha, feat2);
    // import_drift: the head branch itself followed GitHub.
    assert_eq!(
        refs::get(&mut conn, repo.id, "refs/heads/feat")
            .unwrap()
            .map(|r| r.0),
        Some(feat2.clone())
    );
    let kinds = event_kinds(&mut conn, &lane, before4);
    assert!(kinds.contains(&"push".to_string()), "{kinds:?}");
    assert!(kinds.contains(&"pr_head_moved".to_string()), "{kinds:?}");

    // merged on GitHub: main moves there, the PR is merged here.
    git(&work, &["checkout", "-q", "main"]);
    git(
        &work,
        &["merge", "-q", "--no-ff", "-m", "Merge feat", "feat"],
    );
    let merged_sha = git(&work, &["rev-parse", "HEAD"]);
    git(&work, &["push", "-q", &bare, "main:refs/heads/main"]);
    let mut merged = pull_json(1, &full, &feat2, &main, "closed", true);
    merged["merge_commit_sha"] = json!(merged_sha);
    let closed = json!({
        "action": "closed",
        "sender": {"id": 501, "login": "merger"},
        "pull_request": merged,
    });
    let note = github_sync::ingest(
        &app,
        &mut conn,
        &org,
        &repo,
        &state,
        "pull_request",
        &closed,
    )
    .expect("merged");
    assert!(note.contains("pr_merged"), "{note}");
    let pr: prs::PrRow = pull_requests::table
        .find(pr.id)
        .select(prs::PrRow::as_select())
        .first(&mut conn)
        .unwrap();
    assert_eq!(pr.state, "merged");
    assert_eq!(pr.merged_commit_sha.as_deref(), Some(merged_sha.as_str()));
    assert!(
        refs::get(&mut conn, repo.id, &prs::head_ref_name(pr.number))
            .unwrap()
            .is_none()
    );
    let merger: Identity = identities::table
        .find(pr.merged_by.unwrap())
        .select(Identity::as_select())
        .first(&mut conn)
        .unwrap();
    assert_eq!(merger.handle, "merger");

    // A branch deleted on GitHub (the usual cleanup after a merge) is
    // deleted here too when vcsstar did not move it since the mirror.
    git(&work, &["push", "-q", &bare, ":refs/heads/feat"]);
    let before5 = last_seq(&mut conn, &lane);
    let dir = vcsstar_core::vcs::hydrate(&app, &mut conn, &repo).unwrap();
    let repush = vcsstar_core::mirror::note_drift(
        &app,
        &mut conn,
        &org,
        &repo,
        &state,
        &dir,
        None,
        "refs/heads/feat",
        None,
    )
    .expect("note_drift");
    assert!(!repush, "an unchanged branch is not pushed back");
    assert!(refs::get(&mut conn, repo.id, "refs/heads/feat")
        .unwrap()
        .is_none());
    let kinds = event_kinds(&mut conn, &lane, before5);
    assert!(kinds.contains(&"ref_delete".to_string()), "{kinds:?}");

    // Everything ingested so far was applied outside `with_origin`, so the
    // echo guard relied on shadow actors alone. From here on the test
    // applies deliveries the way the ingest worker does.
    let (seq_origin_before, talker_shadow) = {
        let talker: Identity = identities::table
            .inner_join(
                vcsstar_db::schema::github_identities::table
                    .on(vcsstar_db::schema::github_identities::identity_id.eq(identities::id)),
            )
            .filter(vcsstar_db::schema::github_identities::github_id.eq(503))
            .select(Identity::as_select())
            .first(&mut conn)
            .unwrap();
        (last_seq(&mut conn, &lane), talker)
    };
    // A vcsstar user links the GitHub account `talker` (id 503). The rows
    // its shadow owned move to the user, and later deliveries by that
    // account are attributed to the user, with the event stamped as
    // GitHub's own so the dispatcher does not mirror it back.
    let linked_user: Identity = diesel::insert_into(identities::table)
        .values(NewIdentity {
            id: vcsstar_db::new_id(),
            lk_user_id: uuid::Uuid::now_v7(),
            lk_domain: "test.local",
            handle: "talkerhuman",
            display_name: None,
            email: None,
            email_verified: false,
        })
        .returning(Identity::as_returning())
        .get_result(&mut conn)
        .unwrap();
    let tok = vcsstar_core::github::OauthTokens {
        access_token: "gho_test_token".into(),
        expires_at: Some(time::OffsetDateTime::now_utc() + time::Duration::hours(8)),
        refresh_token: Some("ghr_test_refresh".into()),
        refresh_expires_at: Some(time::OffsetDateTime::now_utc() + time::Duration::days(180)),
    };
    let link = vcsstar_core::github_link::store(
        &app,
        &mut conn,
        linked_user.id,
        503,
        "talker",
        "oauth",
        &tok,
    )
    .expect("link");
    assert_eq!(link.login, "talker");
    let moved: i64 = pr_comments::table
        .filter(pr_comments::author.eq(linked_user.id))
        .count()
        .get_result(&mut conn)
        .unwrap();
    assert!(moved >= 1, "the shadow's comments move to the linked user");
    let left: i64 = pr_comments::table
        .filter(pr_comments::author.eq(talker_shadow.id))
        .count()
        .get_result(&mut conn)
        .unwrap();
    assert_eq!(left, 0);
    // The actor's own token wins over the organization credential.
    let chosen = vcsstar_core::mirror::cred::token_for_actor(
        &app,
        &mut conn,
        org.id,
        repo.id,
        "mirror_api",
        Some(linked_user.id),
    )
    .expect("token for a linked actor");
    assert!(chosen.is_user());
    assert_eq!(chosen.value, "gho_test_token");
    assert_eq!(chosen.label(), "user:talker");
    // The same account comments again: the comment is the user's, and
    // the event carries origin `github`.
    let body = json!({
        "action": "created",
        "repository": {"full_name": full},
        "sender": {"id": 503, "login": "talker"},
        "issue": {"number": 1, "pull_request": {"url": "x"}},
        "comment": {"id": 7009, "user": {"id": 503, "login": "talker"}, "body": "as myself"},
    });
    let note = vcsstar_core::outbox::with_origin("github", || {
        github_sync::ingest(&app, &mut conn, &org, &repo, &state, "issue_comment", &body)
    })
    .expect("ingest as linked user");
    assert!(note.contains("imported"), "{note}");
    let author: uuid::Uuid = pr_comments::table
        .filter(pr_comments::pr_id.eq(pr.id))
        .filter(pr_comments::github_id.eq(7009))
        .select(pr_comments::author)
        .first(&mut conn)
        .unwrap();
    assert_eq!(author, linked_user.id, "attributed to the linked identity");
    let stamped: Vec<(String, Option<uuid::Uuid>, Option<String>)> = events::table
        .filter(events::lane.eq(&lane))
        .filter(events::seq.gt(seq_origin_before))
        .filter(events::kind.eq("pr_comment"))
        .select((events::kind, events::actor, events::origin))
        .load(&mut conn)
        .unwrap();
    assert_eq!(stamped.len(), 1, "{stamped:?}");
    assert_eq!(stamped[0].1, Some(linked_user.id));
    assert_eq!(stamped[0].2.as_deref(), Some("github"));
    assert!(
        !github_sync::is_shadow_actor(&mut conn, stamped[0].1).unwrap(),
        "a linked user is not a shadow; the origin stamp is what stops the echo"
    );
    // A broken link falls back to the organization credential.
    vcsstar_core::github_link::mark_broken(&mut conn, linked_user.id, "HTTP 401: Bad credentials");
    let fallback = vcsstar_core::mirror::cred::token_for_actor(
        &app,
        &mut conn,
        org.id,
        repo.id,
        "mirror_api",
        Some(linked_user.id),
    );
    assert!(
        !matches!(fallback, Ok(ref t) if t.is_user()),
        "a broken link must not be used: {fallback:?}"
    );
    assert!(vcsstar_core::github_link::unlink(&app, &mut conn, linked_user.id).unwrap());
    assert!(vcsstar_core::github_link::load(&mut conn, linked_user.id)
        .unwrap()
        .is_none());

    // The dispatcher's expansion would still produce nothing for the
    // earlier events: every one of them has a shadow actor.
    let shadowed: Vec<(String, Option<uuid::Uuid>)> = events::table
        .filter(events::lane.eq(&lane))
        .filter(events::seq.gt(before))
        .filter(events::seq.le(seq_origin_before))
        .filter(events::kind.like("pr_%"))
        .select((events::kind, events::actor))
        .load(&mut conn)
        .unwrap();
    assert!(!shadowed.is_empty());
    for (kind, actor) in shadowed {
        assert!(
            github_sync::is_shadow_actor(&mut conn, actor).unwrap(),
            "{kind} has a non-shadow actor"
        );
    }
}

// ---------------------------------------------------------------------
// Pull-based sync (no webhooks)
// ---------------------------------------------------------------------

type Routes = std::sync::Arc<std::sync::Mutex<Vec<(String, Json)>>>;

/// A tiny GitHub REST stand-in: answers each registered path (query
/// ignored) with its JSON and rate limit headers, 404 otherwise, and
/// records every path asked. One request per connection.
fn fake_api(routes: Routes, asked: std::sync::Arc<std::sync::Mutex<Vec<String>>>) -> String {
    fake_api_with_methods(routes, asked, Default::default())
}
fn fake_api_with_methods(
    routes: Routes,
    asked: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    methods: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
) -> String {
    fake_api_responder(move |method, target, _| {
        methods.lock().unwrap().push(method.into());
        asked.lock().unwrap().push(target.into());
        let path = target.split('?').next().unwrap();
        let routes = routes.lock().unwrap();
        if let Some((_, j)) = routes.iter().find(|(p, _)| p == path) {
            return (200, j.clone());
        }
        // No labels unless a test names them.
        if path.ends_with("/labels") {
            return (200, json!([]));
        }
        // The repository-wide comment lists, built from the per-request
        // routes, with the URL that names each comment's request.
        for (list, field, kind) in [
            ("/issues/comments", "issue_url", "issues"),
            ("/pulls/comments", "pull_request_url", "pulls"),
        ] {
            let Some(repo) = path.strip_suffix(list) else {
                continue;
            };
            let mut all = vec![];
            for (p, j) in routes.iter() {
                let Some(n) = p
                    .strip_prefix(&format!("{repo}/{kind}/"))
                    .and_then(|rest| rest.strip_suffix("/comments"))
                    .filter(|n| n.parse::<u64>().is_ok())
                else {
                    continue;
                };
                for c in j.as_array().into_iter().flatten() {
                    let mut c = c.clone();
                    c[field] = json!(format!("https://api.github.test{repo}/{kind}/{n}"));
                    all.push(c);
                }
            }
            return (200, Json::Array(all));
        }
        (404, json!({"message":"Not Found"}))
    })
}

fn fake_api_responder(
    respond: impl Fn(&str, &str, Json) -> (u16, Json) + Send + 'static,
) -> String {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut s) = stream else { break };
            let mut reader = BufReader::new(&mut s);
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap() == 0 {
                continue;
            }
            let mut request = line.split_whitespace();
            let method = request.next().unwrap();
            let target = request.next().unwrap();
            let mut length = 0;
            for header in reader.by_ref().lines() {
                let header = header.unwrap();
                if header.is_empty() {
                    break;
                }
                if let Some((name, value)) = header.split_once(':') {
                    if name.eq_ignore_ascii_case("content-length") {
                        length = value.trim().parse().unwrap();
                    }
                }
            }
            let mut bytes = vec![0; length];
            reader.read_exact(&mut bytes).unwrap();
            let payload = if bytes.is_empty() {
                Json::Null
            } else {
                serde_json::from_slice(&bytes).unwrap()
            };
            let (status, body) = respond(method, target, payload);
            let body = body.to_string();
            let reset = time::OffsetDateTime::now_utc().unix_timestamp() + 3600;
            let resp = format!(
                "HTTP/1.1 {status} Mock\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\nX-RateLimit-Limit: 5000\r\nX-RateLimit-Remaining: 4321\r\nX-RateLimit-Reset: {reset}\r\n\r\n{body}",
                body.len()
            );
            let _ = s.write_all(resp.as_bytes());
            let _ = s.flush();
        }
    });
    base
}

#[test]
fn github_exports_real_prs_and_converts_old_issues_in_place() {
    use uuid::Uuid;
    use vcsstar_core::star::{remote, store, Item};
    if std::env::var("DATABASE_URL").is_err() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let captured = requests.clone();
    let base = fake_api_responder(move |method, path, data| {
        captured
            .lock()
            .unwrap()
            .push((method.to_owned(), path.to_owned(), data.clone()));
        match (method, path) {
            ("GET", "/repos/acme/repo/branches/topic") => (200, json!({"commit":{"sha":"abc"}})),
            ("POST", "/repos/acme/repo/pulls") if data["head"] == "bad" => (422, json!({})),
            ("POST", "/repos/acme/repo/pulls") => (
                201,
                json!({"number":data["issue"].as_u64().unwrap_or(15),"state":"open"}),
            ),
            ("PATCH", "/repos/acme/repo/pulls/12" | "/repos/acme/repo/pulls/15") => (
                200,
                json!({"state":data["state"],"title":data["title"],"body":data["body"]}),
            ),
            _ => (404, json!({})),
        }
    });
    let app = app_with_api(tmp.path(), &base).unwrap();
    let now = time::OffsetDateTime::now_utc();
    let c = store::Connection {
        id: Uuid::now_v7(),
        repo_id: Uuid::now_v7(),
        provider: "github".into(),
        host: "github.com".into(),
        project: "acme/repo".into(),
        paused: false,
        inbound_enabled: true,
        outbound_enabled: true,
        create_remote: false,
        provision_pending: false,
        created_at: now,
        automatic_webhook: false,
        setup_done: true,
        webhook_secret: vec![],
        requested: 0,
        completed: 0,
        poll_after: now,
        last_success_at: None,
        last_error: None,
        pulls_watermark: None,
        full_pass_after: None,
    };
    let client = remote::Client::new(&app, &c, String::new(), false);
    let key = format!("pr:{}", Uuid::now_v7());
    let mut pr = Item {
        kind: "pr".into(),
        data: json!({"title":"Review","body":"Discussion","state":"open","head_ref":"refs/heads/topic","base_ref":"refs/heads/main","head_sha":"abc","base_sha":"base","head_remote":"github:contributor/fork","merge_sha":""}),
        actor: None,
        author: "author".into(),
        created_at: 0,
        url: None,
    };
    let write = |pr: &Item, current: Option<&remote::RemoteItem>| {
        remote::write(&app, &c, &client, tmp.path(), &key, Some(pr), current, None)
    };
    assert_eq!(write(&pr, None).unwrap().id.as_deref(), Some("pr:15"));
    let take = || std::mem::take(&mut *requests.lock().unwrap());
    let calls = take();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].2["head"], "contributor:topic");
    assert_eq!(calls[0].2["head_repo"], "fork");
    pr.data["head_remote"] = json!("");
    pr.data["state"] = json!("merged");
    pr.data["merge_sha"] = json!("merged-sha");
    for legacy in [false, true] {
        let mut issue = pr.clone();
        issue.kind = "summary".into();
        let old = remote::RemoteItem {
            id: "summary:12".into(),
            key: Some(key.clone()),
            item: issue,
            raw: Json::Null,
        };
        let result = write(&pr, legacy.then_some(&old)).unwrap();
        let number = if legacy { 12 } else { 15 };
        assert_eq!(result.id.unwrap(), format!("pr:{number}"));
        assert_eq!(result.remote.unwrap().data["state"], "closed");
        let calls = take();
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[1].0, "POST");
        assert_eq!(calls[1].1, "/repos/acme/repo/pulls");
        if legacy {
            assert_eq!(calls[1].2, json!({"issue":12,"base":"main","head":"topic"}));
        }
        assert_eq!(calls[2].0, "PATCH");
        assert_eq!(calls[2].1, format!("/repos/acme/repo/pulls/{number}"));
        assert_eq!(calls[2].2["title"], "Review");
        assert_eq!(calls[2].2["state"], "closed");
        assert!(calls[2].2["body"].as_str().unwrap().contains("merged-sha"));
    }
    pr.data["head_sha"] = json!("unrelated");
    assert_eq!(
        write(&pr, None).err().unwrap().code,
        vcsstar_core::Code::PreconditionFailed
    );
    assert_eq!(take().len(), 1);
    pr.data["head_ref"] = json!("refs/heads/bad");
    pr.data["state"] = json!("open");
    assert_eq!(
        write(&pr, None).err().unwrap().code,
        vcsstar_core::Code::PreconditionFailed
    );
    let calls = take();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].1, "/repos/acme/repo/pulls");
}

#[test]
fn pull_based_sync_imports_what_webhooks_missed() {
    let tmp = tempfile::tempdir().unwrap();
    let routes: Routes = Default::default();
    let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let base = fake_api(routes.clone(), asked.clone());
    let Some(app) = app_with_api(tmp.path(), &base) else {
        eprintln!("DATABASE_URL unset or git missing; skipping");
        return;
    };
    let p = principal(&app);
    let ctx = ReqCtx {
        request_id: "t".into(),
        principal: Some(p.clone()),
        peer: Peer::default(),
    };
    let suffix = uuid::Uuid::now_v7().simple().to_string();
    let org_name = format!("ghpull{}", &suffix[suffix.len() - 8..]);
    let full = format!("{org_name}-gh/thing");
    let (_work, main, feat) = fake_github(tmp.path(), &format!("{org_name}-gh"), "thing");
    orgs::create(
        &app,
        &ctx,
        vcsstar_types::CreateOrgRequest {
            ctx: wire_ctx(),
            name: org_name.clone(),
            display_name: None,
            github_owner: Some(format!("{org_name}-gh")),
        },
    )
    .expect("org");
    // The pass needs an API credential; a stored PAT of the organization.
    mirror::set_credential(
        &app,
        &ctx,
        vcsstar_types::SetCredentialRequest {
            ctx: wire_ctx(),
            org: org_name.clone(),
            repo: None,
            provider: "github".into(),
            purpose: "mirror_api".into(),
            auth_method: "pat".into(),
            host: "github.com".into(),
            secret_ref: "stored".into(),
            secret: Some("ghp_test_not_real".into()),
            enabled: Some(true),
        },
    )
    .expect("credential");
    import_now(
        &app,
        mirror::import_repo(
            &app,
            &ctx,
            vcsstar_types::ImportRequest {
                provider: None,
                host: None,
                ctx: wire_ctx(),
                org: org_name.clone(),
                name: "thing".into(),
                github_repo: full.clone(),
                mode: Some("import_drift".into()),
                visibility: Some("public".into()),
            },
        ),
    )
    .expect("import");
    let mut conn = app.conn().unwrap();
    let (org, repo, _) =
        vcsstar_core::authz::load_repo_visible(&app, &mut conn, &ctx, &org_name, "thing").unwrap();
    let state = vcsstar_core::mirror::state_for(&mut conn, repo.id)
        .unwrap()
        .unwrap();
    assert!(state.last_pull_sync_at.is_none());
    let lane = format!("{org_name}/thing");
    let before = last_seq(&mut conn, &lane);

    // What GitHub holds that no webhook told us about: one open PR with
    // an approval, a conversation comment, and a CI status.
    let t_open = time::OffsetDateTime::now_utc() - time::Duration::minutes(30);
    let mut pr1 = pull_json(1, &full, &feat, &main, "open", false);
    pr1["updated_at"] = json!(t_open.to_rfc3339());
    {
        let mut r = routes.lock().unwrap();
        r.push((format!("/repos/{full}/pulls"), json!([pr1.clone()])));
        r.push((
            format!("/repos/{full}/pulls/1/reviews"),
            json!([{"id": 9001, "state": "APPROVED", "body": "LGTM", "user": {"id": 502, "login": "rev"}, "commit_id": feat}]),
        ));
        r.push((
            format!("/repos/{full}/issues/1/comments"),
            json!([{"id": 9101, "body": "written during the outage", "user": {"id": 500, "login": "octo"}}]),
        ));
        r.push((format!("/repos/{full}/pulls/1/comments"), json!([])));
        r.push((
            format!("/repos/{full}/commits/{feat}/status"),
            json!({"statuses": [{"context": "ci/x", "state": "success", "target_url": "https://ci/1", "creator": {"id": 600, "login": "ci"}}]}),
        ));
        r.push((
            format!("/repos/{full}/commits/{feat}/check-runs"),
            json!({"check_runs": []}),
        ));
    }
    let out =
        github_sync::reconcile_pulls(&app, &mut conn, &org, &repo, &state, 150).expect("pass 1");
    assert!(out.complete, "{out:?}");
    assert_eq!(out.checked, 1);
    assert!(out.changed >= 4, "pr, review, comment, status: {out:?}");
    assert!(
        asked
            .lock()
            .unwrap()
            .iter()
            .any(|p| p.contains("state=open")),
        "first pass lists open PRs"
    );
    let pr: prs::PrRow = pull_requests::table
        .filter(pull_requests::repo_id.eq(repo.id))
        .filter(pull_requests::github_number.eq(1))
        .select(prs::PrRow::as_select())
        .first(&mut conn)
        .unwrap();
    assert_eq!(pr.state, "open");
    assert_eq!(pr.head_sha, feat);
    let review_count: i64 = pr_reviews::table
        .filter(pr_reviews::pr_id.eq(pr.id))
        .filter(pr_reviews::github_id.eq(9001))
        .count()
        .get_result(&mut conn)
        .unwrap();
    assert_eq!(review_count, 1);
    let comment_body: String = pr_comments::table
        .filter(pr_comments::pr_id.eq(pr.id))
        .filter(pr_comments::github_id.eq(9101))
        .select(pr_comments::body)
        .first(&mut conn)
        .unwrap();
    assert_eq!(comment_body, "written during the outage");
    let status_state: String = statuses::table
        .filter(statuses::repo_id.eq(repo.id))
        .filter(statuses::sha.eq(&feat))
        .filter(statuses::context.eq("ci/x"))
        .select(statuses::state)
        .first(&mut conn)
        .unwrap();
    assert_eq!(status_state, "success");
    // Everything the pass wrote carries origin github: nothing goes back.
    let origins: Vec<Option<String>> = events::table
        .filter(events::lane.eq(&lane))
        .filter(events::seq.gt(before))
        .select(events::origin)
        .load(&mut conn)
        .unwrap();
    assert!(!origins.is_empty());
    assert!(
        origins.iter().all(|o| o.as_deref() == Some("github")),
        "{origins:?}"
    );
    let kinds = event_kinds(&mut conn, &lane, before);
    for k in ["pr_opened", "pr_review", "pr_comment", "status_set"] {
        assert!(kinds.contains(&k.to_string()), "{k} in {kinds:?}");
    }
    // The watermark is set and the rate limit headers were noted.
    let state = vcsstar_core::mirror::state_for(&mut conn, repo.id)
        .unwrap()
        .unwrap();
    let watermark = state.last_pull_sync_at.expect("watermark");
    let (_, rates) = vcsstar_core::github_health::snapshot();
    assert!(
        rates
            .iter()
            .any(|r| r.token == "mirror_api" && r.remaining == 4321 && !r.held),
        "{rates:?}"
    );

    // Nothing newer than the watermark: a pass changes nothing.
    let after_first = last_seq(&mut conn, &lane);
    let out =
        github_sync::reconcile_pulls(&app, &mut conn, &org, &repo, &state, 150).expect("pass 2");
    assert!(out.complete);
    assert_eq!(out.checked, 0, "{out:?}");
    assert_eq!(last_seq(&mut conn, &lane), after_first, "no events");
    assert!(
        asked
            .lock()
            .unwrap()
            .iter()
            .any(|p| p.contains("state=all")),
        "later passes list all states"
    );

    // GitHub closed the PR while we were not listening.
    let mut closed = pull_json(1, &full, &feat, &main, "closed", false);
    closed["updated_at"] = json!((watermark + time::Duration::seconds(5)).to_rfc3339());
    routes
        .lock()
        .unwrap()
        .retain(|(p, _)| *p != format!("/repos/{full}/pulls"));
    routes
        .lock()
        .unwrap()
        .push((format!("/repos/{full}/pulls"), json!([closed])));
    let out =
        github_sync::reconcile_pulls(&app, &mut conn, &org, &repo, &state, 150).expect("pass 3");
    assert_eq!(out.checked, 1);
    assert!(out.changed >= 1, "{out:?}");
    let pr: prs::PrRow = pull_requests::table
        .find(pr.id)
        .select(prs::PrRow::as_select())
        .first(&mut conn)
        .unwrap();
    assert_eq!(pr.state, "closed");
    let kinds = event_kinds(&mut conn, &lane, after_first);
    assert!(kinds.contains(&"pr_closed".to_string()), "{kinds:?}");
    let state = vcsstar_core::mirror::state_for(&mut conn, repo.id)
        .unwrap()
        .unwrap();
    assert!(
        state.last_pull_sync_at.unwrap() > watermark,
        "watermark advanced"
    );

    // A one-call budget lists but cannot go on: not complete, watermark kept.
    let mut again = pull_json(1, &full, &feat, &main, "closed", false);
    again["updated_at"] =
        json!((time::OffsetDateTime::now_utc() + time::Duration::seconds(5)).to_rfc3339());
    routes
        .lock()
        .unwrap()
        .retain(|(p, _)| *p != format!("/repos/{full}/pulls"));
    routes
        .lock()
        .unwrap()
        .push((format!("/repos/{full}/pulls"), json!([again])));
    let wm = state.last_pull_sync_at.unwrap();
    let out =
        github_sync::reconcile_pulls(&app, &mut conn, &org, &repo, &state, 1).expect("pass 4");
    assert!(!out.complete, "{out:?}");
    let state = vcsstar_core::mirror::state_for(&mut conn, repo.id)
        .unwrap()
        .unwrap();
    assert_eq!(state.last_pull_sync_at.unwrap(), wm, "watermark kept");
}

#[test]
fn history_import_brings_every_pull_request_with_github_numbers_and_times() {
    let tmp = tempfile::tempdir().unwrap();
    let routes: Routes = Default::default();
    let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let base = fake_api(routes.clone(), asked.clone());
    let Some(app) = app_with_api(tmp.path(), &base) else {
        eprintln!("DATABASE_URL unset or git missing; skipping");
        return;
    };
    let p = principal(&app);
    let ctx = ReqCtx {
        request_id: "t".into(),
        principal: Some(p.clone()),
        peer: Peer::default(),
    };
    let suffix = uuid::Uuid::now_v7().simple().to_string();
    let org_name = format!("ghback{}", &suffix[suffix.len() - 8..]);
    let owner = format!("{org_name}-gh");
    let full = format!("{owner}/thing");
    let (work, main, feat) = fake_github(tmp.path(), &owner, "thing");
    // An old pull request whose branch is gone: only refs/pull/7/head
    // still holds its head on GitHub.
    let bare = tmp.path().join("github").join(&owner).join("thing.git");
    let bare_url = bare.display().to_string();
    git(&work, &["checkout", "-q", "-b", "old", &main]);
    std::fs::write(work.join("old.txt"), "old work\n").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "old work"]);
    let old = git(&work, &["rev-parse", "HEAD"]);
    git(&work, &["push", "-q", &bare_url, "old:refs/pull/7/head"]);
    git(&work, &["push", "-q", &bare_url, "feat:refs/pull/9/head"]);
    orgs::create(
        &app,
        &ctx,
        vcsstar_types::CreateOrgRequest {
            ctx: wire_ctx(),
            name: org_name.clone(),
            display_name: None,
            github_owner: Some(owner.clone()),
        },
    )
    .expect("org");
    mirror::set_credential(
        &app,
        &ctx,
        vcsstar_types::SetCredentialRequest {
            ctx: wire_ctx(),
            org: org_name.clone(),
            repo: None,
            provider: "github".into(),
            purpose: "mirror_api".into(),
            auth_method: "pat".into(),
            host: "github.com".into(),
            secret_ref: "stored".into(),
            secret: Some("ghp_test_not_real".into()),
            enabled: Some(true),
        },
    )
    .expect("credential");
    import_now(
        &app,
        mirror::import_repo(
            &app,
            &ctx,
            vcsstar_types::ImportRequest {
                provider: None,
                host: None,
                ctx: wire_ctx(),
                org: org_name.clone(),
                name: "thing".into(),
                github_repo: full.clone(),
                mode: Some("import_drift".into()),
                visibility: Some("public".into()),
            },
        ),
    )
    .expect("import");
    let mut conn = app.conn().unwrap();
    let (org, repo, _) =
        vcsstar_core::authz::load_repo_visible(&app, &mut conn, &ctx, &org_name, "thing").unwrap();
    let state = vcsstar_core::mirror::state_for(&mut conn, repo.id)
        .unwrap()
        .unwrap();
    assert!(
        state.backfill_done_at.is_none(),
        "a new mirror has its history to import"
    );

    let mut pr7 = pull_json(7, &full, &old, &main, "closed", true);
    pr7["head"]["ref"] = json!("old");
    pr7["created_at"] = json!("2022-03-01T10:00:00Z");
    pr7["updated_at"] = json!("2022-03-02T10:00:00Z");
    pr7["closed_at"] = json!("2022-03-02T10:00:00Z");
    pr7["merged_at"] = json!("2022-03-02T10:00:00Z");
    // No merge commit here (the fake base is a root commit): the merge
    // base comes from GitHub's base of the time.
    pr7["merge_commit_sha"] = Json::Null;
    let mut pr9 = pull_json(9, &full, &feat, &main, "open", false);
    pr9["created_at"] = json!("2024-01-01T00:00:00Z");
    pr9["updated_at"] = json!("2024-01-02T00:00:00Z");
    {
        let mut r = routes.lock().unwrap();
        r.push((
            format!("/repos/{full}/pulls"),
            json!([pr7.clone(), pr9.clone()]),
        ));
        r.push((
            format!("/repos/{full}/pulls/7/reviews"),
            json!([{"id": 7001, "state": "APPROVED", "body": "ship it", "user": {"id": 502, "login": "rev"}, "commit_id": old, "submitted_at": "2022-03-01T12:00:00Z"}]),
        ));
        r.push((
            format!("/repos/{full}/issues/7/comments"),
            json!([{"id": 7101, "body": "an old remark", "user": {"id": 500, "login": "octo"}, "created_at": "2022-03-01T11:00:00Z", "updated_at": "2022-03-01T11:00:00Z"}]),
        ));
        r.push((format!("/repos/{full}/pulls/7/comments"), json!([])));
        r.push((format!("/repos/{full}/pulls/9/reviews"), json!([])));
        r.push((format!("/repos/{full}/issues/9/comments"), json!([])));
        r.push((format!("/repos/{full}/pulls/9/comments"), json!([])));
        r.push((
            format!("/repos/{full}/commits/{feat}/status"),
            json!({"statuses": []}),
        ));
        r.push((
            format!("/repos/{full}/commits/{feat}/check-runs"),
            json!({"check_runs": []}),
        ));
    }
    let lane = format!("{org_name}/thing");
    let out =
        github_sync::backfill_pulls(&app, &mut conn, &org, &repo, &state, 300).expect("backfill");
    assert!(out.done, "{out:?}");
    assert_eq!(out.pulls, 2, "{out:?}");
    assert!(
        asked
            .lock()
            .unwrap()
            .iter()
            .any(|p| p.contains("sort=created")),
        "the import lists in creation order"
    );
    let rows: Vec<prs::PrRow> = pull_requests::table
        .filter(pull_requests::repo_id.eq(repo.id))
        .order(pull_requests::number.asc())
        .select(prs::PrRow::as_select())
        .load(&mut conn)
        .unwrap();
    let numbers: Vec<(i32, Option<i32>)> =
        rows.iter().map(|r| (r.number, r.github_number)).collect();
    assert_eq!(
        numbers,
        vec![(7, Some(7)), (9, Some(9))],
        "GitHub's numbers are kept"
    );
    let r7 = &rows[0];
    assert_eq!(r7.state, "merged");
    assert_eq!(
        r7.base_sha, main,
        "GitHub's base of the time, not today's branch"
    );
    assert!(
        r7.merge_base_sha.is_some(),
        "a history pull request gets its merge base, so its Files view is right"
    );
    assert_eq!(r7.created_at.to_rfc3339(), "2022-03-01T10:00:00+00:00");
    assert_eq!(
        r7.closed_at.map(|t| t.to_rfc3339()).as_deref(),
        Some("2022-03-02T10:00:00+00:00")
    );
    let review_at: time::OffsetDateTime = pr_reviews::table
        .filter(pr_reviews::pr_id.eq(r7.id))
        .select(pr_reviews::created_at)
        .first(&mut conn)
        .unwrap();
    assert_eq!(review_at.to_rfc3339(), "2022-03-01T12:00:00+00:00");
    let comment_at: time::OffsetDateTime = pr_comments::table
        .filter(pr_comments::pr_id.eq(r7.id))
        .select(pr_comments::created_at)
        .first(&mut conn)
        .unwrap();
    assert_eq!(comment_at.to_rfc3339(), "2022-03-01T11:00:00+00:00");
    // The old head came with the bulk fetch; its deleted branch did not
    // come back (it would be pushed to GitHub again).
    let dir = app.store.repo_dir(repo.id);
    git(&dir, &["cat-file", "-e", &old]);
    assert!(
        refs::get(&mut conn, repo.id, "refs/heads/old")
            .unwrap()
            .is_none(),
        "no branch for a closed pull request"
    );
    let state = vcsstar_core::mirror::state_for(&mut conn, repo.id)
        .unwrap()
        .unwrap();
    assert!(state.backfill_done_at.is_some());
    assert!(state.backfill_heads_at.is_some());
    assert_eq!(state.backfill_pulls, 2);
    let next: i32 = vcsstar_db::schema::pr_counters::table
        .find(repo.id)
        .select(vcsstar_db::schema::pr_counters::next_number)
        .first(&mut conn)
        .unwrap();
    assert_eq!(
        next, 10,
        "vcsstar's own numbers continue after the imported ones"
    );

    // Again from the start: everything matches, nothing is emitted.
    github_sync::restart_backfill(&mut conn, repo.id).unwrap();
    let state = vcsstar_core::mirror::state_for(&mut conn, repo.id)
        .unwrap()
        .unwrap();
    let before = last_seq(&mut conn, &lane);
    let out = github_sync::backfill_pulls(&app, &mut conn, &org, &repo, &state, 300)
        .expect("backfill again");
    assert!(out.done);
    assert_eq!(
        out.changed,
        0,
        "{out:?} {:?}",
        event_kinds(&mut conn, &lane, before)
    );
    assert_eq!(
        last_seq(&mut conn, &lane),
        before,
        "no events the second time"
    );

    // A budget too small for one pull request keeps the position.
    github_sync::restart_backfill(&mut conn, repo.id).unwrap();
    let state = vcsstar_core::mirror::state_for(&mut conn, repo.id)
        .unwrap()
        .unwrap();
    let out =
        github_sync::backfill_pulls(&app, &mut conn, &org, &repo, &state, 3).expect("short pass");
    assert!(!out.done);
    let state = vcsstar_core::mirror::state_for(&mut conn, repo.id)
        .unwrap()
        .unwrap();
    assert!(state.backfill_done_at.is_none());
    assert_eq!((state.backfill_page, state.backfill_index), (1, 0));
    let out = github_sync::backfill_pulls(&app, &mut conn, &org, &repo, &state, 300).expect("rest");
    assert!(out.done, "{out:?}");
}

#[test]
fn stale_snapshots_do_not_overwrite_newer_state() {
    let tmp = tempfile::tempdir().unwrap();
    let Some(app) = app(tmp.path()) else {
        eprintln!("DATABASE_URL unset or git missing; skipping");
        return;
    };
    let p = principal(&app);
    let ctx = ReqCtx {
        request_id: "t".into(),
        principal: Some(p.clone()),
        peer: Peer::default(),
    };
    let suffix = uuid::Uuid::now_v7().simple().to_string();
    let org_name = format!("ghstale{}", &suffix[suffix.len() - 8..]);
    let full = format!("{org_name}-gh/thing");
    let (_work, main, feat) = fake_github(tmp.path(), &format!("{org_name}-gh"), "thing");
    orgs::create(
        &app,
        &ctx,
        vcsstar_types::CreateOrgRequest {
            ctx: wire_ctx(),
            name: org_name.clone(),
            display_name: None,
            github_owner: Some(format!("{org_name}-gh")),
        },
    )
    .expect("org");
    import_now(
        &app,
        mirror::import_repo(
            &app,
            &ctx,
            vcsstar_types::ImportRequest {
                provider: None,
                host: None,
                ctx: wire_ctx(),
                org: org_name.clone(),
                name: "thing".into(),
                github_repo: full.clone(),
                mode: Some("import_drift".into()),
                visibility: Some("public".into()),
            },
        ),
    )
    .expect("import");
    let mut conn = app.conn().unwrap();
    let (org, repo, _) =
        vcsstar_core::authz::load_repo_visible(&app, &mut conn, &ctx, &org_name, "thing").unwrap();
    let state = vcsstar_core::mirror::state_for(&mut conn, repo.id)
        .unwrap()
        .unwrap();
    let lane = format!("{org_name}/thing");
    let t1 = time::OffsetDateTime::now_utc() - time::Duration::minutes(10);
    let t2 = t1 + time::Duration::minutes(1);
    let stamped = |mut j: Json, t: time::OffsetDateTime| {
        j["updated_at"] = json!(t.to_rfc3339());
        j
    };

    // Newer snapshot first: the PR is closed with title "v2".
    let mut newer = pull_json(1, &full, &feat, &main, "closed", false);
    newer["title"] = json!("v2");
    github_sync::ingest(
        &app,
        &mut conn,
        &org,
        &repo,
        &state,
        "pull_request",
        &json!({"action": "closed", "sender": {"id": 500, "login": "octo"}, "pull_request": stamped(newer, t2)}),
    )
    .expect("newer");
    let before = last_seq(&mut conn, &lane);
    // Then the older one arrives (open, title "v1"): ignored.
    let mut older = pull_json(1, &full, &feat, &main, "open", false);
    older["title"] = json!("v1");
    github_sync::ingest(
        &app,
        &mut conn,
        &org,
        &repo,
        &state,
        "pull_request",
        &json!({"action": "opened", "sender": {"id": 500, "login": "octo"}, "pull_request": stamped(older, t1)}),
    )
    .expect("older");
    let pr: prs::PrRow = pull_requests::table
        .filter(pull_requests::repo_id.eq(repo.id))
        .filter(pull_requests::github_number.eq(1))
        .select(prs::PrRow::as_select())
        .first(&mut conn)
        .unwrap();
    assert_eq!(pr.state, "closed");
    assert_eq!(pr.title, "v2");
    assert_eq!(
        last_seq(&mut conn, &lane),
        before,
        "the stale snapshot emits nothing"
    );

    // Comments: an edit with an older updated_at never wins.
    let comment = |body: &str, t: time::OffsetDateTime| {
        json!({
            "action": "edited",
            "sender": {"id": 500, "login": "octo"},
            "issue": {"number": 1, "pull_request": {}},
            "comment": {"id": 7777, "body": body, "user": {"id": 500, "login": "octo"}, "updated_at": t.to_rfc3339()},
        })
    };
    github_sync::ingest(
        &app,
        &mut conn,
        &org,
        &repo,
        &state,
        "issue_comment",
        &comment("second", t2),
    )
    .expect("comment");
    let note = github_sync::ingest(
        &app,
        &mut conn,
        &org,
        &repo,
        &state,
        "issue_comment",
        &comment("first", t1),
    )
    .expect("stale comment");
    assert!(note.contains("older"), "{note}");
    let body: String = pr_comments::table
        .filter(pr_comments::pr_id.eq(pr.id))
        .filter(pr_comments::github_id.eq(7777))
        .select(pr_comments::body)
        .first(&mut conn)
        .unwrap();
    assert_eq!(body, "second");
    // A later edit still applies.
    github_sync::ingest(
        &app,
        &mut conn,
        &org,
        &repo,
        &state,
        "issue_comment",
        &comment("third", t2 + time::Duration::seconds(1)),
    )
    .expect("later comment");
    let body: String = pr_comments::table
        .filter(pr_comments::pr_id.eq(pr.id))
        .filter(pr_comments::github_id.eq(7777))
        .select(pr_comments::body)
        .first(&mut conn)
        .unwrap();
    assert_eq!(body, "third");
}

#[test]
fn late_status_and_check_run_reports_do_not_win() {
    let tmp = tempfile::tempdir().unwrap();
    let Some(app) = app(tmp.path()) else {
        eprintln!("DATABASE_URL unset or git missing; skipping");
        return;
    };
    let p = principal(&app);
    let ctx = ReqCtx {
        request_id: "t".into(),
        principal: Some(p.clone()),
        peer: Peer::default(),
    };
    let suffix = uuid::Uuid::now_v7().simple().to_string();
    let org_name = format!("ghclock{}", &suffix[suffix.len() - 8..]);
    let full = format!("{org_name}-gh/thing");
    let (_work, _main, feat) = fake_github(tmp.path(), &format!("{org_name}-gh"), "thing");
    orgs::create(
        &app,
        &ctx,
        vcsstar_types::CreateOrgRequest {
            ctx: wire_ctx(),
            name: org_name.clone(),
            display_name: None,
            github_owner: Some(format!("{org_name}-gh")),
        },
    )
    .expect("org");
    import_now(
        &app,
        mirror::import_repo(
            &app,
            &ctx,
            vcsstar_types::ImportRequest {
                provider: None,
                host: None,
                ctx: wire_ctx(),
                org: org_name.clone(),
                name: "thing".into(),
                github_repo: full.clone(),
                mode: Some("import_drift".into()),
                visibility: Some("public".into()),
            },
        ),
    )
    .expect("import");
    let mut conn = app.conn().unwrap();
    let (org, repo, _) =
        vcsstar_core::authz::load_repo_visible(&app, &mut conn, &ctx, &org_name, "thing").unwrap();
    let state = vcsstar_core::mirror::state_for(&mut conn, repo.id)
        .unwrap()
        .unwrap();
    let t0 = time::OffsetDateTime::now_utc() - time::Duration::hours(1);
    let at = |m: i64| {
        (t0 + time::Duration::minutes(m))
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap()
    };
    let sender = json!({"id": 600, "login": "ci"});
    let mut send = |event: &str, body: Json| {
        github_sync::ingest(&app, &mut conn, &org, &repo, &state, event, &body).expect(event)
    };
    let status = |id: i64, st: &str, t: &str| json!({"id": id, "sha": feat, "context": "ci/x", "state": st, "updated_at": t, "sender": sender});
    let row_state = |conn: &mut PgConnection, ctx: &str| -> String {
        statuses::table
            .filter(statuses::repo_id.eq(repo.id))
            .filter(statuses::sha.eq(&feat))
            .filter(statuses::context.eq(ctx))
            .select(statuses::state)
            .first(conn)
            .unwrap()
    };

    // Older failure, newer success, then the failure is delivered again.
    send("status", status(1, "failure", &at(0)));
    send("status", status(2, "success", &at(10)));
    let note = send("status", status(1, "failure", &at(0)));
    assert!(note.contains("older"), "{note}");
    // An identical report moves the clock: one dated between the first
    // success and this one is older than both.
    send("status", status(4, "success", &at(30)));
    let note = send("status", status(3, "failure", &at(20)));
    assert!(note.contains("older"), "{note}");
    drop(send);
    assert_eq!(row_state(&mut conn, "ci/x"), "success");

    // One check run: completed, then its queued body. It stays finished.
    let run =
        |st: &str, conclusion: Option<&str>, started: Option<String>, completed: Option<String>| {
            json!({"action": st, "sender": sender, "check_run": {
            "id": 77, "name": "build", "head_sha": feat, "status": st, "conclusion": conclusion,
            "started_at": started, "completed_at": completed,
            "check_suite": {"created_at": at(0), "updated_at": at(1)}}})
        };
    let mut send = |event: &str, body: Json| {
        github_sync::ingest(&app, &mut conn, &org, &repo, &state, event, &body).expect(event)
    };
    send(
        "check_run",
        run("completed", Some("success"), Some(at(2)), Some(at(5))),
    );
    let note = send("check_run", run("queued", None, None, None));
    assert!(note.contains("older"), "{note}");
    // A check run with no time at all is not a shape GitHub sends.
    let note = send(
        "check_run",
        json!({"action": "queued", "sender": sender, "check_run": {
            "id": 78, "name": "lint", "head_sha": feat, "status": "queued"}}),
    );
    assert!(note.contains("without a time"), "{note}");
    drop(send);
    assert_eq!(row_state(&mut conn, "build"), "success");

    // A local set clears the clock: the next GitHub report owns the row.
    vcsstar_core::services::statuses::set(
        &app,
        &ctx,
        vcsstar_types::SetStatusRequest {
            ctx: wire_ctx(),
            repo: vcsstar_types::RepoRef {
                instance: None,
                org: org_name.clone(),
                name: "thing".into(),
            },
            sha: feat.clone(),
            context: "ci/y".into(),
            state: "failure".into(),
            target_url: None,
            description: None,
            base_sha: None,
        },
    )
    .expect("local set");
    let clock: (Option<i64>, Option<String>) = statuses::table
        .filter(statuses::repo_id.eq(repo.id))
        .filter(statuses::sha.eq(&feat))
        .filter(statuses::context.eq("ci/y"))
        .select((statuses::report_id, statuses::report_source))
        .first(&mut conn)
        .unwrap();
    assert_eq!(clock, (None, None));
}

#[test]
fn several_github_apps_share_the_load_by_rate_room() {
    let tmp = tempfile::tempdir().unwrap();
    let routes: Routes = Default::default();
    let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let base = fake_api(routes.clone(), asked);
    let Some(app) = app_with_api(tmp.path(), &base) else {
        eprintln!("DATABASE_URL unset or git missing; skipping");
        return;
    };
    // Two Apps with ids no other test uses, both installed for the repo.
    let n = uuid::Uuid::now_v7().as_u128() % 1_000_000_000;
    let (a, b) = (
        format!("{}", 1_000_000_000 + n),
        format!("{}", 2_000_000_000 + n),
    );
    let key = include_str!("fixtures/github-app-test-key.pem");
    let list = json!([
        {"app_id": a, "client_id": "Iv1.a", "client_secret": "sa", "private_key": key},
        {"app_id": b, "client_id": "Iv1.b", "client_secret": "sb", "private_key": key},
    ]);
    let mut cfg = (*app.config).clone();
    cfg.github_apps = vcsstar_core::config::parse_github_apps(&list.to_string());
    assert_eq!(cfg.github_apps.len(), 2);
    let app = App::new(cfg, app.db.clone());
    let full = format!("multi{n}/thing");
    {
        let mut r = routes.lock().unwrap();
        r.push((format!("/repos/{full}/installation"), json!({"id": 4242})));
        r.push((
            "/app/installations/4242/access_tokens".into(),
            json!({"token": "ghs_not_real", "expires_at": (time::OffsetDateTime::now_utc() + time::Duration::hours(1)).to_rfc3339()}),
        ));
    }
    let reset = time::OffsetDateTime::now_utc() + time::Duration::hours(1);
    let (la, lb) = (format!("app:{a}/4242"), format!("app:{b}/4242"));
    // App A is below its reserve: B is used.
    vcsstar_core::github_health::note_rate_limit(&la, 10, 5000, reset);
    let t = vcsstar_core::mirror::cred::instance_app_token_for(&app, &full)
        .expect("lookup")
        .expect("installed");
    assert_eq!(t.label(), lb);
    // B has spent most of its window, A has room again: A is used.
    vcsstar_core::github_health::note_rate_limit(&la, 4000, 5000, reset);
    vcsstar_core::github_health::note_rate_limit(&lb, 300, 5000, reset);
    let t = vcsstar_core::mirror::cred::instance_app_token_for(&app, &full)
        .expect("lookup")
        .expect("installed");
    assert_eq!(t.label(), la);
    // The scrape shows both, with the App id as a label.
    vcsstar_core::metrics::refresh_rate_limits();
    let text = vcsstar_core::metrics::render();
    assert!(
        text.contains(&format!("vcsstar_github_rate_limit_remaining{{app_id=\"{a}\",installation=\"4242\",token=\"{la}\"}} 4000")),
        "{text}"
    );
    assert!(
        text.contains(&format!("vcsstar_github_rate_limit_limit{{app_id=\"{b}\"")),
        "{text}"
    );
}

#[test]
fn import_continues_an_unfinished_import_and_sends_nothing_back() {
    use vcsstar_db::schema::{mirror_state, orgs as orgs_t, repos};
    let tmp = tempfile::tempdir().unwrap();
    let Some(app) = app(tmp.path()) else {
        eprintln!("DATABASE_URL unset or git missing; skipping");
        return;
    };
    let p = principal(&app);
    let ctx = ReqCtx {
        request_id: "t".into(),
        principal: Some(p.clone()),
        peer: Peer::default(),
    };
    let suffix = uuid::Uuid::now_v7().simple().to_string();
    let org_name = format!("ghresume{}", &suffix[suffix.len() - 8..]);
    let full = format!("{org_name}-gh/thing");
    let (_work, _main, _feat) = fake_github(tmp.path(), &format!("{org_name}-gh"), "thing");
    orgs::create(
        &app,
        &ctx,
        vcsstar_types::CreateOrgRequest {
            ctx: wire_ctx(),
            name: org_name.clone(),
            display_name: None,
            github_owner: Some(format!("{org_name}-gh")),
        },
    )
    .expect("org");
    let mut conn = app.conn().unwrap();
    // What an import leaves when the pod stops during its fetch: the row,
    // its paused mirror state, no refs, mirror not enabled.
    let org_id: uuid::Uuid = orgs_t::table
        .filter(orgs_t::name.eq(&org_name))
        .select(orgs_t::id)
        .first(&mut conn)
        .unwrap();
    let stub_id = vcsstar_db::new_id();
    diesel::insert_into(repos::table)
        .values(&vcsstar_db::models::NewRepo {
            id: stub_id,
            org_id,
            name: "thing",
            visibility: "public",
            vcs_type: "git",
            default_branch: "main",
            description: None,
        })
        .execute(&mut conn)
        .unwrap();
    diesel::insert_into(mirror_state::table)
        .values((
            mirror_state::repo_id.eq(stub_id),
            mirror_state::github_repo.eq(&full),
            mirror_state::mode.eq("import_drift"),
            mirror_state::paused.eq(true),
        ))
        .execute(&mut conn)
        .unwrap();
    let lane = format!("{org_name}/thing");
    let before = last_seq(&mut conn, &lane);
    let repo = import_now(
        &app,
        mirror::import_repo(
            &app,
            &ctx,
            vcsstar_types::ImportRequest {
                provider: None,
                host: None,
                ctx: wire_ctx(),
                org: org_name.clone(),
                name: "thing".into(),
                github_repo: full.clone(),
                mode: Some("import_drift".into()),
                visibility: Some("public".into()),
            },
        ),
    )
    .expect("the import continues");
    assert!(repo.mirror_enabled);
    let (id, enabled): (uuid::Uuid, bool) = repos::table
        .filter(repos::org_id.eq(org_id))
        .filter(repos::name.eq("thing"))
        .select((repos::id, repos::mirror_enabled))
        .first(&mut conn)
        .unwrap();
    assert_eq!(id, stub_id, "the stub row is used, not a second one");
    assert!(enabled);
    assert!(!refs::load(&mut conn, stub_id).unwrap().is_empty());
    assert!(
        event_kinds(&mut conn, &lane, before)
            .iter()
            .all(|k| k != "repo_created"),
        "a continued import emits no second repo_created"
    );

    // A fresh import: its repo_created mirrors GitHub, so it carries origin
    // `github` and the dispatcher plans no settings action from it.
    std::fs::remove_dir_all(tmp.path().join("work")).unwrap();
    let (_w2, _m2, _f2) = fake_github(tmp.path(), &format!("{org_name}-gh"), "other");
    import_now(
        &app,
        mirror::import_repo(
            &app,
            &ctx,
            vcsstar_types::ImportRequest {
                provider: None,
                host: None,
                ctx: wire_ctx(),
                org: org_name.clone(),
                name: "other".into(),
                github_repo: format!("{org_name}-gh/other"),
                mode: Some("import_drift".into()),
                visibility: Some("public".into()),
            },
        ),
    )
    .expect("import");
    let origins: Vec<Option<String>> = events::table
        .filter(events::lane.eq(format!("{org_name}/other")))
        .filter(events::kind.eq("repo_created"))
        .select(events::origin)
        .load(&mut conn)
        .unwrap();
    assert_eq!(origins, vec![Some("github".to_string())]);
}

#[test]
fn queued_import_finishes_once_and_schedule_is_per_repository() {
    use vcsstar_core::mirror_import::{self, Outcome};
    let tmp = tempfile::tempdir().unwrap();
    let Some(app) = app(tmp.path()) else {
        eprintln!("DATABASE_URL unset or git missing; skipping");
        return;
    };
    let p = principal(&app);
    let ctx = ReqCtx {
        request_id: "t".into(),
        principal: Some(p.clone()),
        peer: Peer::default(),
    };
    let suffix = uuid::Uuid::now_v7().simple().to_string();
    let org_name = format!("ghqueue{}", &suffix[suffix.len() - 8..]);
    let full = format!("{org_name}-gh/thing");
    let _gh = fake_github(tmp.path(), &format!("{org_name}-gh"), "thing");
    orgs::create(
        &app,
        &ctx,
        vcsstar_types::CreateOrgRequest {
            ctx: wire_ctx(),
            name: org_name.clone(),
            display_name: None,
            github_owner: Some(format!("{org_name}-gh")),
        },
    )
    .expect("org");
    let req = || vcsstar_types::ImportRequest {
        provider: None,
        host: None,
        ctx: wire_ctx(),
        org: org_name.clone(),
        name: "thing".into(),
        github_repo: full.clone(),
        mode: Some("import_drift".into()),
        visibility: Some("public".into()),
    };
    let repo = mirror::import_repo(&app, &ctx, req()).expect("queued");
    assert!(!repo.mirror_enabled, "the answer comes before the fetch");
    let get = || vcsstar_types::GetRepoRequest {
        ctx: wire_ctx(),
        repo: vcsstar_types::RepoRef {
            org: org_name.clone(),
            name: "thing".into(),
            instance: None,
        },
    };
    let s = mirror::status(&app, &ctx, get()).unwrap();
    assert_eq!(s.import_state.as_deref(), Some("queued"));
    // A second request while queued changes nothing and is no error.
    mirror::import_repo(&app, &ctx, req()).expect("still queued");
    let id = {
        let mut conn = app.conn().unwrap();
        vcsstar_db::schema::repos::table
            .inner_join(vcsstar_db::schema::orgs::table)
            .filter(vcsstar_db::schema::orgs::name.eq(&org_name))
            .select(vcsstar_db::schema::repos::id)
            .first::<uuid::Uuid>(&mut conn)
            .unwrap()
    };
    assert!(matches!(mirror_import::run(&app, id).unwrap(), Outcome::Done { refs } if refs >= 2));
    // The task given out again (lease expiry) does nothing more.
    assert_eq!(
        mirror_import::run(&app, id).unwrap(),
        Outcome::Done { refs: 0 }
    );
    let s = mirror::status(&app, &ctx, get()).unwrap();
    assert_eq!(s.import_state.as_deref(), Some("done"));
    assert!(!s.paused);
    assert_eq!(
        (s.pull_sync_interval_s, s.ref_reconcile_interval_s),
        (900, 900)
    );
    // A finished import of the name is refused.
    let again = mirror::import_repo(&app, &ctx, req()).unwrap_err();
    assert_eq!(again.code, vcsstar_core::Code::AlreadyExists);

    let sched = |pull: Option<u64>, refs_s: Option<u64>| {
        mirror::set_schedule(
            &app,
            &ctx,
            vcsstar_types::SetMirrorScheduleRequest {
                ctx: wire_ctx(),
                repo: get().repo,
                pull_sync_interval_s: pull,
                ref_reconcile_interval_s: refs_s,
            },
        )
    };
    assert!(sched(Some(30), None).is_err(), "below the minimum");
    let s = sched(Some(120), Some(3600)).unwrap();
    assert_eq!(
        (s.pull_sync_interval_s, s.ref_reconcile_interval_s),
        (120, 3600)
    );
    let s = sched(Some(0), None).unwrap();
    assert_eq!(
        (s.pull_sync_interval_s, s.ref_reconcile_interval_s),
        (900, 3600)
    );
}

#[test]
fn mirror_drift_survives_a_cold_cache() {
    use std::sync::Arc;
    use vcsstar_store::{segments, LocalStore};

    let tmp = tempfile::tempdir().unwrap();
    let Some(mut app) = app(tmp.path()) else {
        return;
    };
    let store = Arc::new(segments::MemoryStore::default());
    let backend = Arc::new(vcsstar_vcs::GitBackend::new(None));
    app.store = Arc::new(
        LocalStore::new(tmp.path().join("warm"), backend.clone()).with_segments(store.clone()),
    );
    let ctx = ReqCtx {
        request_id: "drift".into(),
        principal: Some(principal(&app)),
        peer: Peer::default(),
    };
    let org = format!("drift{}", uuid::Uuid::now_v7().simple());
    let full = format!("{org}/thing");
    let (work, _, _) = fake_github(tmp.path(), &org, "thing");
    orgs::create(
        &app,
        &ctx,
        vcsstar_types::CreateOrgRequest {
            ctx: wire_ctx(),
            name: org.clone(),
            github_owner: Some(org.clone()),
            display_name: None,
        },
    )
    .unwrap();
    import_now(
        &app,
        mirror::import_repo(
            &app,
            &ctx,
            vcsstar_types::ImportRequest {
                ctx: wire_ctx(),
                org: org.clone(),
                name: "thing".into(),
                github_repo: full.clone(),
                mode: Some("import_drift".into()),
                visibility: Some("public".into()),
                provider: None,
                host: None,
            },
        ),
    )
    .unwrap();

    git(&work, &["checkout", "feat"]);
    std::fs::write(work.join("new-file"), "after initial import").unwrap();
    git(&work, &["add", "new-file"]);
    git(&work, &["commit", "-qm", "advance feature branch"]);
    git(&work, &["tag", "-a", "v2", "-m", "annotated release"]);
    let remote = tmp.path().join("github").join(format!("{full}.git"));
    git(
        &work,
        &["push", remote.to_str().unwrap(), "feat", "refs/tags/v2"],
    );
    let mut conn = app.conn().unwrap();
    let (_, repo, _) =
        vcsstar_core::authz::load_repo_visible(&app, &mut conn, &ctx, &org, "thing").unwrap();
    vcsstar_core::mirror::reconcile(&app, &mut conn, repo.id).unwrap();
    let manifest = segments::manifest(&mut conn, repo.id).unwrap();
    let recorded = refs::load(&mut conn, repo.id).unwrap();
    let cold = LocalStore::new(tmp.path().join("cold"), backend).with_segments(store);
    let dir = cold
        .materialize(repo.id, &recorded, "main", &manifest)
        .unwrap();
    for name in ["refs/heads/feat", "refs/tags/v2"] {
        assert_eq!(
            git(&dir, &["rev-parse", "--verify", name]),
            git(&work, &["rev-parse", name])
        );
    }
    assert_eq!(git(&dir, &["cat-file", "-t", "v2"]), "tag");
    assert_eq!(
        git(&dir, &["show", "feat:new-file"]),
        "after initial import"
    );
    git(&dir, &["fsck", "--full"]);
    for (name, target) in recorded {
        assert_eq!(git(&dir, &["rev-parse", "--verify", &name]), target.0);
    }
}

#[test]
fn a_fork_in_another_org_is_listed_and_opens_a_pull_request_back() {
    use vcsstar_core::services::{repos as repo_svc, vcs_ops};
    let tmp = tempfile::tempdir().unwrap();
    let Some(app) = app(tmp.path()) else {
        eprintln!("DATABASE_URL unset or git missing; skipping");
        return;
    };
    let p = principal(&app);
    let ctx = ReqCtx {
        request_id: "t".into(),
        principal: Some(p.clone()),
        peer: Peer::default(),
    };
    let suffix = uuid::Uuid::now_v7().simple().to_string();
    let up = format!("ghup{}", &suffix[suffix.len() - 8..]);
    let down = format!("ghdown{}", &suffix[suffix.len() - 8..]);
    let _gh = fake_github(tmp.path(), &format!("{up}-gh"), "thing");
    for (name, owner) in [(&up, Some(format!("{up}-gh"))), (&down, None)] {
        orgs::create(
            &app,
            &ctx,
            vcsstar_types::CreateOrgRequest {
                ctx: wire_ctx(),
                name: name.clone(),
                display_name: None,
                github_owner: owner,
            },
        )
        .expect("org");
    }
    import_now(
        &app,
        mirror::import_repo(
            &app,
            &ctx,
            vcsstar_types::ImportRequest {
                provider: None,
                host: None,
                ctx: wire_ctx(),
                org: up.clone(),
                name: "thing".into(),
                github_repo: format!("{up}-gh/thing"),
                mode: Some("import_drift".into()),
                visibility: Some("public".into()),
            },
        ),
    )
    .expect("import");
    let source = vcsstar_types::RepoRef {
        org: up.clone(),
        name: "thing".into(),
        instance: None,
    };
    let fork = vcs_ops::fork(
        &app,
        &ctx,
        vcsstar_types::ForkRequest {
            ctx: wire_ctx(),
            source: source.clone(),
            org: down.clone(),
            name: None,
        },
    )
    .expect("fork");
    let fork_ref = vcsstar_types::RepoRef {
        org: fork.org.clone(),
        name: fork.name.clone(),
        instance: None,
    };
    let got = repo_svc::get(
        &app,
        &ctx,
        vcsstar_types::GetRepoRequest {
            ctx: wire_ctx(),
            repo: fork_ref.clone(),
        },
    )
    .unwrap();
    assert_eq!(
        got.fork_of
            .as_ref()
            .map(|r| (r.org.as_str(), r.name.as_str())),
        Some((up.as_str(), "thing"))
    );
    let forks = repo_svc::list_forks(
        &app,
        &ctx,
        vcsstar_types::GetRepoRequest {
            ctx: wire_ctx(),
            repo: source.clone(),
        },
    )
    .unwrap();
    assert_eq!(
        forks
            .repos
            .iter()
            .map(|r| r.org.as_str())
            .collect::<Vec<_>>(),
        vec![down.as_str()]
    );
    // A pull request from the fork's branch, in the other organization,
    // into the source repository.
    let pr = prs::open(
        &app,
        &ctx,
        vcsstar_types::OpenPrRequest {
            draft: None,
            ctx: wire_ctx(),
            repo: source.clone(),
            title: "From the fork".into(),
            body: None,
            base_ref: "main".into(),
            head: vcsstar_types::PrHead {
                repo: fork_ref.clone(),
                r#ref: "feat".into(),
            },
        },
    )
    .expect("cross-org pull request");
    assert_eq!(
        (pr.head.repo.org.as_str(), pr.repo.org.as_str()),
        (down.as_str(), up.as_str())
    );
}

// The star engine uses separate connection baselines. These tests use real
// PostgreSQL and git, with a local REST server in place of each provider.
#[test]
fn star_sync_imports_history_resolves_one_item_and_keeps_permissions_local() {
    use vcsstar_core::services::repos as repo_svc;
    use vcsstar_core::star::{engine, local, service, store};
    use vcsstar_types as t;
    if std::env::var("DATABASE_URL").is_err() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let routes: Routes = Default::default();
    let asked: std::sync::Arc<std::sync::Mutex<Vec<String>>> = Default::default();
    let methods: std::sync::Arc<std::sync::Mutex<Vec<String>>> = Default::default();
    let base = fake_api_with_methods(routes.clone(), asked.clone(), methods.clone());
    let app = app_with_api(tmp.path(), &base)
        .expect("test database must be available and migrations must pass");
    let principal = principal(&app);
    let ctx = ReqCtx {
        request_id: "star".into(),
        principal: Some(principal.clone()),
        peer: Peer::default(),
    };
    let org = format!("star{}", &uuid::Uuid::now_v7().simple().to_string()[20..]);
    orgs::create(
        &app,
        &ctx,
        t::CreateOrgRequest {
            ctx: wire_ctx(),
            name: org.clone(),
            display_name: None,
            github_owner: None,
        },
    )
    .unwrap();
    let repo = t::RepoRef {
        org: org.clone(),
        name: "thing".into(),
        instance: None,
    };
    repo_svc::create(
        &app,
        &ctx,
        t::CreateRepoRequest {
            sync_to_github: None,
            ctx: wire_ctx(),
            org: org.clone(),
            name: repo.name.clone(),
            vcs_type: None,
            visibility: Some("private".into()),
            default_branch: None,
            description: Some("local description".into()),
        },
    )
    .unwrap();
    // This fixture tests unrestricted sync before it adds a protection below.
    let defaults = repo_svc::list_protections(
        &app,
        &ctx,
        t::GetRepoRequest {
            ctx: wire_ctx(),
            repo: repo.clone(),
        },
    )
    .unwrap();
    for rule in defaults.protections {
        repo_svc::remove_protection(
            &app,
            &ctx,
            t::RemoveProtectionRequest {
                ctx: wire_ctx(),
                repo: repo.clone(),
                ref_pattern: rule.ref_pattern,
            },
        )
        .unwrap();
    }
    let full = format!("{org}/thing");
    let (_, main, feat) = fake_github(tmp.path(), &org, "thing");
    let prefix = format!("/repos/{full}");
    let mut pull = pull_json(1, &full, &feat, &main, "closed", true);
    pull["merged_at"] = json!("2024-01-03T00:00:00Z");
    let note = json!({"id":12,"body":"historic comment","user":{"id":91,"login":"author"},"created_at":"2024-01-02T00:00:00Z"});
    routes.lock().unwrap().extend([
        (prefix.clone(),json!({"description":"remote description","default_branch":"main","archived":false,"private":false})),
        (format!("{prefix}/pulls"),json!([pull])),
        (format!("{prefix}/pulls/1/commits"),json!([{"sha":main},{"sha":feat}])),
        (format!("{prefix}/issues/1/comments"),json!([note])),
        (format!("{prefix}/pulls/1/comments"),json!([])),
        (format!("{prefix}/pulls/1/reviews"),json!([{"id":9,"state":"APPROVED","body":"historic review","commit_id":feat,"user":{"id":91,"login":"author"},"submitted_at":"2024-01-02T00:00:00Z"}])),
        (format!("{prefix}/issues"),json!([])),
        (format!("{prefix}/commits"),json!([{"sha":main},{"sha":feat}])),
        (format!("{prefix}/commits/{main}/statuses"),json!([])),
        (format!("{prefix}/commits/{feat}/statuses"),json!([{"id":3,"context":"ci / β","state":"success","creator":{"id":91,"login":"author"}}])),
    ]);
    let connected = service::connect(
        &app,
        &ctx,
        t::ConnectRemoteRequest {
            ctx: wire_ctx(),
            repo: repo.clone(),
            provider: "github".into(),
            host: "github.com".into(),
            project: full,
            create_remote: None,
            automatic_webhook: None,
            inbound_enabled: None,
            outbound_enabled: None,
        },
    )
    .unwrap();
    assert!(!connected.automatic_webhook);
    assert!(!connected.inbound_enabled);
    assert!(!connected.outbound_enabled);
    let set_directions = |inbound, outbound| {
        service::update(
            &app,
            &ctx,
            t::UpdateConnectionRequest {
                ctx: wire_ctx(),
                repo: repo.clone(),
                connection_id: connected.id.clone(),
                paused: None,
                automatic_webhook: None,
                inbound_enabled: inbound,
                outbound_enabled: outbound,
            },
        )
        .unwrap()
    };
    let id = uuid::Uuid::parse_str(&connected.id).unwrap();
    let initial = store::connection(&mut app.conn().unwrap(), id)
        .unwrap()
        .requested;
    engine::receive_legacy(
        &app,
        &engine::Task {
            connection_id: id,
            webhook: None,
        },
    )
    .unwrap();
    assert_eq!(
        store::connection(&mut app.conn().unwrap(), id)
            .unwrap()
            .requested,
        initial
    );
    engine::receive_legacy(
        &app,
        &engine::Task {
            connection_id: id,
            webhook: Some(b"{}".to_vec()),
        },
    )
    .unwrap();
    assert_eq!(
        store::connection(&mut app.conn().unwrap(), id)
            .unwrap()
            .requested,
        initial + 1
    );
    let run_webhook = || {
        let mut conn = app.conn().unwrap();
        store::receive_webhook(&mut conn, id, &json!({})).unwrap();
        let c = store::connection(&mut conn, id).unwrap();
        engine::run_connection(&app, &mut conn, &c)
    };
    // Even an explicit sync request or a queued webhook cannot enable sync.
    service::sync_now(
        &app,
        &ctx,
        t::SyncConnectionRef {
            ctx: wire_ctx(),
            repo: repo.clone(),
            connection_id: connected.id.clone(),
        },
    )
    .unwrap();
    assert!(run_webhook().unwrap());
    assert!(asked.lock().unwrap().is_empty());
    let mut conn = app.conn().unwrap();
    let connection = store::connection(&mut conn, id).unwrap();
    assert!(store::replicas(&mut conn, id).unwrap().is_empty());
    assert!(refs::get(&mut conn, connection.repo_id, "refs/heads/main")
        .unwrap()
        .is_none());
    drop(conn);
    // Outbound alone can read the destination, but cannot import its records.
    let flags = set_directions(None, Some(true));
    assert!(!flags.inbound_enabled && flags.outbound_enabled);
    run_webhook().unwrap();
    let mut conn = app.conn().unwrap();
    let (_, native) = local::load_repo(&mut conn, connection.repo_id).unwrap();
    assert!(!local::snapshot(&mut conn, &native)
        .unwrap()
        .values()
        .any(|i| i.kind == "pr"));
    assert!(refs::get(&mut conn, native.id, "refs/heads/main")
        .unwrap()
        .is_none());
    drop(conn);
    // Replay the webhook with the opposite direction enabled.
    // Automatic setup also waits for outbound permission.
    service::update(
        &app,
        &ctx,
        t::UpdateConnectionRequest {
            ctx: wire_ctx(),
            repo: repo.clone(),
            connection_id: connected.id.clone(),
            paused: None,
            automatic_webhook: Some(true),
            inbound_enabled: Some(true),
            outbound_enabled: Some(false),
        },
    )
    .unwrap();
    run_webhook().unwrap();
    assert!(methods.lock().unwrap().iter().all(|method| method == "GET"));
    let mut conn = app.conn().unwrap();
    let connection = store::connection(&mut conn, id).unwrap();
    assert!(
        connection.last_error.is_none(),
        "{:?}",
        connection.last_error
    );
    let (_, native) = local::load_repo(&mut conn, connection.repo_id).unwrap();
    assert_eq!(native.visibility, "private");
    let snapshot = local::snapshot(&mut conn, &native).unwrap();
    for (key, expected) in &snapshot {
        assert_eq!(
            local::current(&mut conn, &native, key).unwrap().as_ref(),
            Some(expected),
            "{key}"
        );
    }
    assert_eq!(
        snapshot
            .values()
            .filter(|i| i.kind == "pr" && i.data["state"] == "merged")
            .count(),
        1
    );
    assert_eq!(snapshot.values().filter(|i| i.kind == "comment").count(), 1);
    assert_eq!(snapshot.values().filter(|i| i.kind == "review").count(), 1);
    assert_eq!(snapshot.values().filter(|i| i.kind == "status").count(), 1);
    assert_eq!(
        refs::get(&mut conn, native.id, "refs/heads/main")
            .unwrap()
            .unwrap()
            .0,
        main
    );
    let conflicts = store::conflicts(&mut conn, native.id).unwrap();
    assert_eq!(conflicts.len(), 1, "only metadata should conflict");
    assert_eq!(conflicts[0].object_key, "settings");
    drop(conn);
    service::resolve(
        &app,
        &ctx,
        t::ResolveSyncConflictRequest {
            ctx: wire_ctx(),
            repo: repo.clone(),
            conflict_id: conflicts[0].id.to_string(),
            choice: "remote".into(),
        },
    )
    .unwrap();
    // Return to manual setup before allowing outbound writes.
    let manual = service::update(
        &app,
        &ctx,
        t::UpdateConnectionRequest {
            ctx: wire_ctx(),
            repo: repo.clone(),
            connection_id: connected.id.clone(),
            paused: None,
            automatic_webhook: Some(false),
            inbound_enabled: None,
            outbound_enabled: None,
        },
    )
    .unwrap();
    assert!(!manual.setup_done);
    // Resolver approval does not override a disabled direction.
    set_directions(Some(false), Some(true));
    run_webhook().unwrap();
    let mut conn = app.conn().unwrap();
    let (_, unchanged) = local::load_repo(&mut conn, native.id).unwrap();
    assert_eq!(unchanged.description.as_deref(), Some("local description"));
    assert_eq!(store::conflicts(&mut conn, native.id).unwrap().len(), 1);
    drop(conn);
    set_directions(Some(true), Some(false));
    run_webhook().unwrap();
    let mut conn = app.conn().unwrap();
    let (_, native) = local::load_repo(&mut conn, native.id).unwrap();
    assert_eq!(native.description.as_deref(), Some("remote description"));
    assert_eq!(native.visibility, "private");
    assert!(store::conflicts(&mut conn, native.id).unwrap().is_empty());
    // A second pass is idempotent and keeps the original historical time.
    drop(conn);
    run_webhook().unwrap();
    let mut conn = app.conn().unwrap();
    let before = local::snapshot(&mut conn, &native).unwrap();
    let (comment_key, comment) = before.iter().find(|(_, i)| i.kind == "comment").unwrap();
    assert_eq!(comment.created_at, 1704153600000);
    // A local edit stays pending while outbound is off, then exports once.
    diesel::update(vcsstar_db::schema::repos::table.find(native.id))
        .set(vcsstar_db::schema::repos::description.eq("updated locally"))
        .execute(&mut conn)
        .unwrap();
    drop(conn);
    methods.lock().unwrap().clear();
    run_webhook().unwrap();
    assert!(methods.lock().unwrap().iter().all(|method| method == "GET"));
    let mut conn = app.conn().unwrap();
    let saved = store::replicas(&mut conn, id)
        .unwrap()
        .into_iter()
        .find(|p| p.object_key == "settings")
        .unwrap();
    assert_eq!(
        saved.local_base.unwrap()["data"]["description"],
        "remote description"
    );
    drop(conn);
    let flags = set_directions(None, Some(true));
    assert!(flags.inbound_enabled && flags.outbound_enabled);
    run_webhook().unwrap();
    assert_eq!(
        methods
            .lock()
            .unwrap()
            .iter()
            .filter(|method| *method == "PATCH")
            .count(),
        1
    );
    // The fixture returns static JSON. Make its next read reflect the write.
    routes
        .lock()
        .unwrap()
        .iter_mut()
        .find(|(p, _)| p == &prefix)
        .unwrap()
        .1["description"] = json!("updated locally");
    set_directions(None, Some(false));
    // Remote deletion stays pending while inbound is off.
    routes
        .lock()
        .unwrap()
        .iter_mut()
        .find(|(p, _)| p == &format!("{prefix}/issues/1/comments"))
        .unwrap()
        .1 = json!([]);
    set_directions(Some(false), Some(true));
    run_webhook().unwrap();
    let mut conn = app.conn().unwrap();
    assert!(local::snapshot(&mut conn, &native)
        .unwrap()
        .contains_key(comment_key));
    drop(conn);
    // Enabling inbound applies the deletion and retains the full record.
    set_directions(Some(true), Some(false));
    run_webhook().unwrap();
    let mut conn = app.conn().unwrap();
    assert!(!local::snapshot(&mut conn, &native)
        .unwrap()
        .contains_key(comment_key));
    let archive = store::objects(&mut conn, native.id)
        .unwrap()
        .into_iter()
        .find(|o| &o.object_key == comment_key)
        .unwrap();
    assert!(archive.deleted);
    assert_eq!(archive.payload["data"]["body"], "historic comment");
    // A connection poll receives an older GitHub result after a local CI write.
    drop(conn);
    vcsstar_core::services::statuses::set(
        &app,
        &ctx,
        t::SetStatusRequest {
            ctx: wire_ctx(),
            repo: repo.clone(),
            sha: feat.clone(),
            context: "ci / β".into(),
            state: "success".into(),
            description: Some("tested locally".into()),
            target_url: None,
            base_sha: Some(main.clone()),
        },
    )
    .unwrap();
    routes
        .lock()
        .unwrap()
        .iter_mut()
        .find(|(p, _)| p == &format!("{prefix}/commits/{feat}/statuses"))
        .unwrap()
        .1[0]["state"] = json!("pending");
    run_webhook().unwrap();
    let mut conn = app.conn().unwrap();
    let status = vcsstar_core::services::statuses::for_sha(&mut conn, native.id, &feat)
        .unwrap()
        .into_iter()
        .find(|s| s.context == "ci / β")
        .unwrap();
    assert_eq!(status.state, "success");
    assert_eq!(status.reporter, Some(principal.identity.id));
    assert_eq!(status.base_sha.as_deref(), Some(main.as_str()));
    let replica = store::replicas(&mut conn, id)
        .unwrap()
        .into_iter()
        .find(|p| p.object_key == format!("status:{feat}:ci%20%2F%20%CE%B2"))
        .unwrap();
    assert_eq!(replica.outcome, "skipped");
    // A protected branch blocks only that branch. Other refs still import.
    diesel::sql_query("INSERT INTO branch_protections(id,repo_id,ref_pattern,required_approvals) VALUES($2,$1,'refs/heads/main',1)")
        .bind::<diesel::sql_types::Uuid,_>(native.id).bind::<diesel::sql_types::Uuid,_>(uuid::Uuid::now_v7()).execute(&mut conn).unwrap();
    let bare = tmp.path().join("github").join(&org).join("thing.git");
    git(&bare, &["update-ref", "refs/heads/main", &feat]);
    git(&bare, &["update-ref", "refs/tags/release", &feat]);
    drop(conn);
    run_webhook().unwrap();
    let mut conn = app.conn().unwrap();
    assert_eq!(
        refs::get(&mut conn, native.id, "refs/heads/main")
            .unwrap()
            .unwrap()
            .0,
        main
    );
    assert_eq!(
        refs::get(&mut conn, native.id, "refs/tags/release")
            .unwrap()
            .unwrap()
            .0,
        feat
    );
    assert!(store::connection(&mut conn, id)
        .unwrap()
        .last_error
        .unwrap()
        .contains("configured merge authority"));
    // A second provider is a separate connection and has a separate policy target.
    drop(conn);
    let second = service::connect(
        &app,
        &ctx,
        t::ConnectRemoteRequest {
            ctx: wire_ctx(),
            repo: repo.clone(),
            provider: "gitlab".into(),
            host: "gitlab.example.test".into(),
            project: format!("{org}/nested/thing"),
            create_remote: Some(true),
            automatic_webhook: None,
            inbound_enabled: None,
            outbound_enabled: None,
        },
    )
    .unwrap();
    assert_ne!(second.id, connected.id);
    assert_eq!(
        service::list(
            &app,
            &ctx,
            t::GetRepoRequest {
                ctx: wire_ctx(),
                repo: repo.clone()
            }
        )
        .unwrap()
        .connections
        .len(),
        2
    );
    // A token without management rights cannot add a connection.
    let mut limited = ReqCtx {
        request_id: "limited".into(),
        principal: ctx.principal.clone(),
        peer: Peer::default(),
    };
    limited.principal.as_mut().unwrap().scopes = vec!["repo:read".into()];
    assert_eq!(
        service::update(
            &app,
            &limited,
            t::UpdateConnectionRequest {
                ctx: wire_ctx(),
                repo: repo.clone(),
                connection_id: connected.id.clone(),
                paused: None,
                automatic_webhook: None,
                inbound_enabled: Some(true),
                outbound_enabled: Some(true),
            }
        )
        .unwrap_err()
        .code,
        vcsstar_core::Code::Forbidden
    );
    assert_eq!(
        service::connect(
            &app,
            &limited,
            t::ConnectRemoteRequest {
                ctx: wire_ctx(),
                repo,
                provider: "gitlab".into(),
                host: "gitlab.com".into(),
                project: "group/other".into(),
                create_remote: None,
                automatic_webhook: None,
                inbound_enabled: None,
                outbound_enabled: None,
            }
        )
        .unwrap_err()
        .code,
        vcsstar_core::Code::Forbidden
    );
}

#[test]
fn star_gitlab_reads_closed_history_and_updates_summaries_without_duplicates() {
    use vcsstar_core::services::repos as repo_svc;
    use vcsstar_core::star::{remote, service, store, Item};
    use vcsstar_types as t;
    if std::env::var("DATABASE_URL").is_err() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let routes: Routes = Default::default();
    let asked: std::sync::Arc<std::sync::Mutex<Vec<String>>> = Default::default();
    let base = fake_api(routes.clone(), asked.clone());
    let app = app_with_api(tmp.path(), &base).expect("test database and migrations");
    let principal = principal(&app);
    let ctx = ReqCtx {
        request_id: "gitlab".into(),
        principal: Some(principal.clone()),
        peer: Peer::default(),
    };
    let org = format!("glstar{}", &uuid::Uuid::now_v7().simple().to_string()[20..]);
    orgs::create(
        &app,
        &ctx,
        t::CreateOrgRequest {
            ctx: wire_ctx(),
            name: org.clone(),
            display_name: None,
            github_owner: None,
        },
    )
    .unwrap();
    let repo = t::RepoRef {
        org: org.clone(),
        name: "thing".into(),
        instance: None,
    };
    repo_svc::create(
        &app,
        &ctx,
        t::CreateRepoRequest {
            sync_to_github: None,
            ctx: wire_ctx(),
            org: org.clone(),
            name: repo.name.clone(),
            vcs_type: None,
            visibility: Some("private".into()),
            default_branch: None,
            description: None,
        },
    )
    .unwrap();
    let linked = service::connect(
        &app,
        &ctx,
        t::ConnectRemoteRequest {
            ctx: wire_ctx(),
            repo: repo.clone(),
            provider: "gitlab".into(),
            host: "gitlab.example.test:8443".into(),
            project: format!("{org}/nested/thing"),
            create_remote: None,
            automatic_webhook: None,
            inbound_enabled: None,
            outbound_enabled: None,
        },
    )
    .unwrap();
    let mut conn = app.conn().unwrap();
    let c = store::connection(&mut conn, uuid::Uuid::parse_str(&linked.id).unwrap()).unwrap();
    // Authentication and project binding are checked before queue submission.
    drop(conn);
    assert_eq!(
        vcsstar_core::star::engine::accept_webhook(
            &app,
            c.id,
            None,
            Some("wrong"),
            None,
            b"not-json"
        )
        .unwrap_err()
        .code,
        vcsstar_core::Code::Forbidden
    );
    let secret = vcsstar_core::mirror::cred::open(&app, &c.webhook_secret).unwrap();
    assert_eq!(
        vcsstar_core::star::engine::accept_webhook(
            &app,
            c.id,
            None,
            Some(&secret),
            None,
            br#"{"project":{"path_with_namespace":"wrong/project"}}"#
        )
        .unwrap_err()
        .code,
        vcsstar_core::Code::InvalidArgument
    );
    let mut conn = app.conn().unwrap();
    let mut client = remote::Client::new(&app, &c, "test-token".into(), false);
    client.base = base;
    let path = client.project_path(&c);
    assert!(path.contains("%2Fnested%2Fthing"));
    let main = "a".repeat(40);
    let feat = "b".repeat(40);
    let user = json!({"id":173,"username":"gl-author"});
    let mr = json!({"iid":3,"title":"Historical MR","description":"original body","state":"merged","source_branch":"old-branch","target_branch":"main","sha":feat,"diff_refs":{"base_sha":main},"merge_commit_sha":main,"source_project_id":5,"target_project_id":5,"author":user,"created_at":"2020-03-01T00:00:00Z"});
    routes.lock().unwrap().extend([
        (path.clone(),json!({"description":"GitLab","default_branch":"main","archived":false,"visibility":"public"})),
        (format!("{path}/merge_requests"),json!([mr])),
        (format!("{path}/merge_requests/3"),mr),
        (format!("{path}/merge_requests/3/commits"),json!([{"id":main},{"id":feat}])),
        (format!("{path}/merge_requests/3/notes"),json!([{"id":7,"body":"old discussion","author":user,"created_at":"2020-03-02T00:00:00Z"}])),
        (format!("{path}/merge_requests/3/discussions"),json!([])),
        (format!("{path}/merge_requests/3/approvals"),json!({"approved_by":[{"user":user}]})),
        (format!("{path}/issues"),json!([])),
        (format!("{path}/repository/commits/{main}/statuses"),json!([])),
        (format!("{path}/repository/commits/{feat}/statuses"),json!([{"id":15,"name":"ci","status":"failed","state":"failed","author":user},{"id":14,"name":"ci","status":"success","state":"success","author":user}])),
    ]);
    let snapshot = remote::snapshot_records(&mut conn, &c, &client, vec![]).unwrap();
    let pr = snapshot.iter().find(|r| r.id == "pr:3").unwrap();
    assert_eq!(pr.item.data["state"], "merged");
    assert_eq!(pr.item.data["base_sha"], main);
    assert_eq!(pr.item.author, "gl-author@gitlab.example.test:8443");
    assert_eq!(
        snapshot.iter().filter(|r| r.item.kind == "review").count(),
        1
    );
    assert_eq!(
        snapshot
            .iter()
            .find(|r| r.item.kind == "status")
            .unwrap()
            .item
            .data["state"],
        "failure"
    );
    assert!(asked
        .lock()
        .unwrap()
        .iter()
        .any(|p| p.contains("scope=all&state=all")));
    let review = Item {
        kind: "review".into(),
        data: json!({"parent":"pr:local","body":"keep this complete review","state":"changes_requested","head_sha":feat}),
        actor: Some(principal.identity.id),
        author: "reviewer@test".into(),
        created_at: 1,
        url: None,
    };
    let key = format!("review:{}", uuid::Uuid::now_v7());
    // GitLab cannot create an attributed historical review. It gets one
    // marked note; the next edit updates that note rather than posting again.
    routes
        .lock()
        .unwrap()
        .iter_mut()
        .find(|(p, _)| p == &format!("{path}/merge_requests/3/notes"))
        .unwrap()
        .1 = json!({"id":71});
    let written = remote::write(
        &app,
        &c,
        &client,
        tmp.path(),
        &key,
        Some(&review),
        None,
        Some("pr:3"),
    )
    .unwrap();
    assert_eq!(written.id.as_deref(), Some("comment:3:71"));
    let projection = written.remote.unwrap();
    assert!(projection.data["body"]
        .as_str()
        .unwrap()
        .contains("changes_requested"));
    assert_eq!(
        remote::expand_projection(&review, &projection)
            .unwrap()
            .data,
        review.data
    );
    routes.lock().unwrap().push((
        format!("{path}/merge_requests/3/notes/71"),
        json!({"id":71}),
    ));
    let old = remote::RemoteItem {
        id: written.id.unwrap(),
        key: Some(key.clone()),
        item: projection,
        raw: Json::Null,
    };
    let updated = remote::write(
        &app,
        &c,
        &client,
        tmp.path(),
        &key,
        Some(&review),
        Some(&old),
        Some("pr:3"),
    )
    .unwrap();
    assert_eq!(updated.id.as_deref(), Some("comment:3:71"));
    assert!(asked.lock().unwrap().last().unwrap().ends_with("/notes/71"));
    // The incoming projection never includes access-control fields.
    let settings = &snapshot
        .iter()
        .find(|r| r.id == "settings")
        .unwrap()
        .item
        .data;
    assert_eq!(settings.as_object().unwrap().len(), 3);
    assert!(settings.get("visibility").is_none());
    let history = snapshot.iter().find(|r| r.item.kind == "history").unwrap();
    assert_eq!(history.item.data["records"].as_array().unwrap().len(), 2);
    routes
        .lock()
        .unwrap()
        .iter_mut()
        .find(|(p, _)| p == &format!("{path}/issues"))
        .unwrap()
        .1 = json!({"iid":10});
    let copy = remote::write(
        &app,
        &c,
        &client,
        tmp.path(),
        &history.id,
        Some(&history.item),
        None,
        None,
    )
    .unwrap();
    assert_eq!(copy.id.as_deref(), Some("summary:10"));
    let restored = remote::expand_projection(&history.item, copy.remote.as_ref().unwrap()).unwrap();
    assert_eq!(restored.data["records"], history.item.data["records"]);
}

#[test]
fn delayed_github_status_keeps_the_service_account_and_tested_base_for_merge() {
    use vcsstar_core::services::{repos, service_accounts, statuses as status_api};
    use vcsstar_db::schema::branch_protections as rules;
    use vcsstar_types as t;
    let tmp = tempfile::tempdir().unwrap();
    let Some(app) = app(tmp.path()) else { return };
    let admin = ReqCtx {
        request_id: "admin".into(),
        principal: Some(principal(&app)),
        peer: Peer::default(),
    };
    let org_name = format!("status{}", uuid::Uuid::now_v7().simple());
    orgs::create(
        &app,
        &admin,
        t::CreateOrgRequest {
            ctx: wire_ctx(),
            name: org_name.clone(),
            display_name: None,
            github_owner: Some(org_name.clone()),
        },
    )
    .unwrap();
    let (_, main, head) = fake_github(tmp.path(), &org_name, "project");
    let r = t::RepoRef {
        org: org_name.clone(),
        name: "project".into(),
        instance: None,
    };
    import_now(
        &app,
        mirror::import_repo(
            &app,
            &admin,
            t::ImportRequest {
                ctx: wire_ctx(),
                org: org_name.clone(),
                name: r.name.clone(),
                github_repo: format!("{org_name}/project"),
                mode: Some("import_drift".into()),
                visibility: Some("private".into()),
                provider: None,
                host: None,
            },
        ),
    )
    .unwrap();
    let account = service_accounts::create(
        &app,
        &admin,
        t::CreateServiceAccountRequest {
            ctx: wire_ctx(),
            org: org_name.clone(),
            name: "ci".into(),
            description: None,
        },
    )
    .unwrap();
    let key = format!("{}@{}", account.identity.user_id, account.identity.domain);
    let token = service_accounts::create_token(
        &app,
        &admin,
        t::CreateServiceAccountTokenRequest {
            ctx: wire_ctx(),
            org: org_name.clone(),
            name: "ci".into(),
            token_name: "checks".into(),
            scopes: vec!["statuses:write".into()],
            client_label: None,
            expires_at: None,
        },
    )
    .unwrap();
    let peer = Peer {
        credential: token.secret,
        ..Peer::default()
    };
    let ci = ReqCtx {
        request_id: "status".into(),
        principal: vcsstar_core::principal::resolve(&app, &peer).unwrap(),
        peer,
    };
    repos::set_grant(
        &app,
        &admin,
        t::SetGrantRequest {
            ctx: wire_ctx(),
            repo: r.clone(),
            grant: t::Grant {
                grantee_kind: "identity".into(),
                grantee: key.clone(),
                role: "write".into(),
            },
        },
    )
    .unwrap();
    let mut conn = app.conn().unwrap();
    let (org, repo, _) =
        vcsstar_core::authz::load_repo_visible(&app, &mut conn, &admin, &org_name, &r.name)
            .unwrap();
    let mirror = vcsstar_core::mirror::state_for(&mut conn, repo.id)
        .unwrap()
        .unwrap();
    let context = "Reactorcide Checks";
    diesel::update(rules::table.filter(rules::repo_id.eq(repo.id)))
        .set((
            rules::merge_authority.eq("local"),
            rules::required_approvals.eq(0),
            rules::required_checks.eq(vec![Some(context.to_owned())]),
            rules::require_base_approval.eq(true),
            rules::required_check_reporters.eq(vec![Some(key)]),
        ))
        .execute(&mut conn)
        .unwrap();
    let pr = prs::open(
        &app,
        &admin,
        t::OpenPrRequest {
            draft: None,
            ctx: wire_ctx(),
            repo: r.clone(),
            title: "check".into(),
            body: None,
            base_ref: "main".into(),
            head: t::PrHead {
                repo: r.clone(),
                r#ref: "feat".into(),
            },
        },
    )
    .unwrap();
    let merge = || t::MergeRequest {
        ctx: wire_ctx(),
        repo: r.clone(),
        number: pr.number,
        expected_head_sha: head.clone(),
        merge_kind: "merge".into(),
        message: None,
    };
    assert!(prs::merge(&app, &admin, merge()).is_err());
    for state in ["pending", "success"] {
        status_api::set(
            &app,
            &ci,
            t::SetStatusRequest {
                ctx: wire_ctx(),
                repo: r.clone(),
                sha: head.clone(),
                base_sha: Some(main.clone()),
                context: context.into(),
                state: state.into(),
                description: Some("native".into()),
                target_url: None,
            },
        )
        .unwrap();
    }
    let lane = format!("{org_name}/project");
    let before = last_seq(&mut conn, &lane);
    let mut echo = json!({"sha":head,"context":context,"state":"pending","description":"old echo","sender":{"id":6001,"login":"mirror"}});
    let note = github_sync::ingest(&app, &mut conn, &org, &repo, &mirror, "status", &echo).unwrap();
    assert!(note.contains("set by a local reporter"), "{note}");
    assert!(event_kinds(&mut conn, &lane, before).is_empty());
    let row = status_api::for_sha(&mut conn, repo.id, &head)
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(row.state, "success");
    assert_eq!(row.base_sha.as_deref(), Some(main.as_str()));
    assert_eq!(row.description.as_deref(), Some("native"));
    assert_eq!(row.reporter, ci.actor_id());
    echo["context"] = json!("github-only");
    for state in ["pending", "failure"] {
        echo["state"] = json!(state);
        github_sync::ingest(&app, &mut conn, &org, &repo, &mirror, "status", &echo).unwrap();
        let rows = status_api::for_sha(&mut conn, repo.id, &head).unwrap();
        let row = rows.iter().find(|r| r.context == "github-only").unwrap();
        assert_eq!(row.state, state);
        assert!(github_sync::is_shadow_actor(&mut conn, row.reporter).unwrap());
    }
    drop(conn);
    assert_eq!(
        prs::merge(&app, &admin, merge())
            .unwrap()
            .pull_request
            .state,
        "merged"
    );
}

#[test]
fn members_can_create_empty_github_repositories_and_sync_native_pr_events_once() {
    use vcsstar_core::services::{repos, vcs_ops};
    use vcsstar_core::star::{engine, service, store};
    use vcsstar_db::schema::{org_members, orgs as org_rows};
    use vcsstar_types as t;
    if std::env::var("DATABASE_URL").is_err() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let routes: Routes = Default::default();
    let methods = Default::default();
    let base = fake_api_with_methods(routes.clone(), Default::default(), methods);
    let app = app_with_api(tmp.path(), &base).unwrap();
    let p = principal(&app);
    let admin = ReqCtx {
        request_id: "native".into(),
        principal: Some(p.clone()),
        peer: Peer::default(),
    };
    let org = format!("native{}", uuid::Uuid::new_v4().simple());
    orgs::create(
        &app,
        &admin,
        t::CreateOrgRequest {
            ctx: wire_ctx(),
            name: org.clone(),
            display_name: None,
            github_owner: Some(org.clone()),
        },
    )
    .unwrap();
    mirror::set_credential(
        &app,
        &admin,
        t::SetCredentialRequest {
            ctx: wire_ctx(),
            org: org.clone(),
            repo: None,
            provider: "github".into(),
            purpose: "mirror_api".into(),
            auth_method: "pat".into(),
            host: "github.com".into(),
            secret_ref: "stored".into(),
            secret: Some("test-only".into()),
            enabled: Some(true),
        },
    )
    .unwrap();
    let mut db = app.conn().unwrap();
    let identity = diesel::insert_into(identities::table)
        .values(NewIdentity {
            id: uuid::Uuid::now_v7(),
            lk_user_id: uuid::Uuid::new_v4(),
            lk_domain: "test.local",
            handle: "member",
            display_name: None,
            email: None,
            email_verified: false,
        })
        .returning(Identity::as_returning())
        .get_result::<Identity>(&mut db)
        .unwrap();
    let who = identity.id;
    let member = ReqCtx {
        request_id: "member".into(),
        principal: Some(Principal { identity, ..p }),
        peer: Peer::default(),
    };
    let req = t::CreateRepoRequest {
        ctx: wire_ctx(),
        org: org.clone(),
        name: "thing".into(),
        description: None,
        default_branch: Some("trunk".into()),
        visibility: Some("private".into()),
        vcs_type: None,
        sync_to_github: Some(true),
    };
    assert_eq!(
        repos::create(&app, &member, req.clone()).unwrap_err().code,
        vcsstar_core::Code::Forbidden
    );
    let org_id = org_rows::table
        .filter(org_rows::name.eq(&org))
        .select(org_rows::id)
        .first::<uuid::Uuid>(&mut db)
        .unwrap();
    diesel::insert_into(org_members::table)
        .values((
            org_members::identity_id.eq(who),
            org_members::org_id.eq(org_id),
            org_members::role.eq("member"),
        ))
        .execute(&mut db)
        .unwrap();
    drop(db);
    let repo = t::RepoRef {
        org: org.clone(),
        name: "thing".into(),
        instance: None,
    };
    let get = t::GetRepoRequest {
        ctx: wire_ctx(),
        repo: repo.clone(),
    };
    assert!(repos::create(&app, &member, req).unwrap().mirror_enabled);
    assert_eq!(
        repos::get(&app, &member, get.clone())
            .unwrap()
            .viewer_role
            .as_deref(),
        Some("write")
    );
    let log = t::LogRequest {
        ctx: wire_ctx(),
        repo: repo.clone(),
        rev: "trunk".into(),
        path: None,
        page: None,
    };
    assert!(vcs_ops::log(&app, &member, log.clone())
        .unwrap()
        .commits
        .is_empty());
    assert_eq!(
        vcs_ops::log(
            &app,
            &member,
            t::LogRequest {
                rev: "unknown".into(),
                ..log
            }
        )
        .unwrap_err()
        .code,
        vcsstar_core::Code::NotFound
    );
    assert_eq!(
        vcs_ops::tree(
            &app,
            &member,
            t::TreeRequest {
                ctx: wire_ctx(),
                repo: repo.clone(),
                rev: "trunk".into(),
                path: None
            }
        )
        .unwrap_err()
        .code,
        vcsstar_core::Code::NotFound
    );
    let c = service::list(&app, &admin, get)
        .unwrap()
        .connections
        .remove(0);
    assert!(c.inbound_enabled && c.outbound_enabled);
    let id = uuid::Uuid::parse_str(&c.id).unwrap();
    let run = || {
        service::sync_now(
            &app,
            &admin,
            t::SyncConnectionRef {
                ctx: wire_ctx(),
                repo: repo.clone(),
                connection_id: c.id.clone(),
            },
        )
        .unwrap();
        // This fixture shares a database with other tests. Give its row the
        // oldest due time and exercise the worker's normal selection path.
        diesel::sql_query("UPDATE sync_connections SET poll_after='1900-01-01' WHERE id=$1")
            .bind::<diesel::sql_types::Uuid, _>(id)
            .execute(&mut app.conn().unwrap())
            .unwrap();
        engine::run_due(&app, true)
    };
    let full = format!("{org}/thing");
    let prefix = format!("/repos/{full}");
    routes
        .lock()
        .unwrap()
        .push((prefix.clone(), json!({"description":"pre-existing repo"})));
    assert_eq!(run().unwrap_err().code, vcsstar_core::Code::AlreadyExists);
    // Model successful creation followed by a brief 404 from the repository endpoint.
    routes.lock().unwrap().clear();
    routes
        .lock()
        .unwrap()
        .push((format!("/orgs/{org}/repos"), json!({"full_name":full})));
    assert!(run().is_err());
    assert!(
        !store::connection(&mut app.conn().unwrap(), id)
            .unwrap()
            .provision_pending
    );
    let bare = tmp.path().join("github").join(&org).join("thing.git");
    std::fs::create_dir_all(&bare).unwrap();
    git(&bare, &["init", "--bare", "-q", "-b", "main"]);
    routes.lock().unwrap().extend([
        (
            prefix.clone(),
            json!({"default_branch":"main","private":true}),
        ),
        (format!("{prefix}/pulls"), json!([])),
        (format!("{prefix}/issues"), json!([])),
    ]);
    run().unwrap();
    assert!(git(&bare, &["for-each-ref"]).is_empty());
    assert_eq!(
        repos::get(
            &app,
            &member,
            t::GetRepoRequest {
                ctx: wire_ctx(),
                repo: repo.clone()
            }
        )
        .unwrap()
        .default_branch,
        "trunk"
    );

    let (_, main, head) = fake_github(tmp.path(), &org, "thing");
    let mut pull = pull_json(1, &full, &head, &main, "open", false);
    let now = time::OffsetDateTime::now_utc().to_rfc3339();
    pull["created_at"] = json!(now);
    let user = json!({"id":927,"login":"reviewer"});
    let mut api = routes.lock().unwrap();
    api.iter_mut()
        .find(|(p, _)| p == &format!("{prefix}/pulls"))
        .unwrap()
        .1 = json!([pull]);
    api.extend([
        (format!("{prefix}/pulls/1/commits"),json!([])),
        (format!("{prefix}/pulls/1/comments"),json!([])),
        (format!("{prefix}/issues/1/comments"),json!([{"id":543,"body":"/reactorcide accept new","user":user,"created_at":now}])),
        (format!("{prefix}/pulls/1/reviews"),json!([{"id":542,"state":"APPROVED","body":"checked","user":user,"submitted_at":now,"commit_id":head}])),
        (format!("{prefix}/commits"),json!([])),
        (format!("{prefix}/commits/{main}/statuses"),json!([])),(format!("{prefix}/commits/{head}/statuses"),json!([])),
    ]);
    drop(api);
    run().unwrap();
    run().unwrap();
    let mut db = app.conn().unwrap();
    let read = |db: &mut PgConnection| {
        events::table
            .filter(events::lane.eq(&full))
            .filter(events::kind.like("pr_%"))
            .order(events::seq)
            .select((events::kind, events::origin, events::payload_cbor))
            .load::<(String, Option<String>, Vec<u8>)>(db)
            .unwrap()
    };
    let rows = read(&mut db);
    assert_eq!(
        rows.iter().map(|r| r.0.as_str()).collect::<Vec<_>>(),
        ["pr_opened", "pr_comment", "pr_review"]
    );
    for (kind, origin, bytes) in rows {
        assert_eq!(origin.as_deref(), Some(c.id.as_str()));
        let event = t::decode_event(&bytes).unwrap();
        assert!(event.actor.is_some());
        let t::EventPayload::Variant2(data) = &event.payload else {
            panic!("expected pull request event")
        };
        assert_eq!(data.head_sha.as_deref(), Some(head.as_str()));
        assert_eq!(data.comment_id.is_some(), kind == "pr_comment");
        assert_eq!(data.review_id.is_some(), kind == "pr_review");
        // The event carries the records, as a GitHub event does.
        let pr = data.pull_request.as_ref().expect("pull request record");
        assert_eq!(pr.title, "Add feature");
        assert!(pr.body.as_deref().unwrap_or("").contains("Please merge"));
        assert!(pr.head.r#ref.ends_with("feat"));
        assert_eq!(
            data.comment.as_ref().map(|c| c.body.as_str()),
            (kind == "pr_comment").then_some("/reactorcide accept new")
        );
        let review = data.review.as_ref();
        assert_eq!(review.is_some(), kind == "pr_review");
        if let Some(review) = review {
            assert_eq!(review.state, "approved");
            assert_eq!(review.body.as_deref(), Some("checked"));
        }
        let hook = vcsstar_core::events_json::event_to_json(&event);
        assert_eq!(hook["payload"]["pull_request"]["title"], "Add feature");
        assert!(hook["payload"]["pull_request"]["author"]["user_id"].is_string());
    }
    drop(db);
    // GitHub moves the target ref and closes the PR in the same merge. Ref
    // import runs first and updates the local open PR's base snapshot.
    git(&bare, &["update-ref", "refs/heads/main", &head, &main]);
    pull["state"] = json!("closed");
    pull["merged_at"] = json!(now);
    pull["merge_commit_sha"] = json!(head);
    routes
        .lock()
        .unwrap()
        .iter_mut()
        .find(|(p, _)| p == &format!("{prefix}/pulls"))
        .unwrap()
        .1 = json!([pull]);
    run().unwrap();
    run().unwrap();
    let rows = read(&mut app.conn().unwrap());
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[3].0, "pr_merged");
    let t::EventPayload::Variant2(data) = t::decode_event(&rows[3].2).unwrap().payload else {
        panic!("expected merge event")
    };
    assert_eq!(data.merge_sha.as_deref(), Some(head.as_str()));
    assert_eq!(data.base_sha.as_deref(), Some(main.as_str()));
}

#[test]
fn sync_requests_keep_their_turn_in_large_organizations() {
    use diesel::sql_types::Uuid as SqlUuid;
    use uuid::Uuid;
    use vcsstar_core::star::store;

    if std::env::var("DATABASE_URL").is_err() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let app = app(tmp.path()).unwrap();
    let mut conn = app.conn().unwrap();
    conn.test_transaction::<_, vcsstar_core::Error,_>(|conn| {
        let org = Uuid::now_v7();
        diesel::sql_query("INSERT INTO orgs(id,name) VALUES ($1,$1::text)")
            .bind::<SqlUuid,_>(org).execute(conn)?;
        diesel::sql_query("INSERT INTO repos(id,org_id,name,visibility,vcs_type,default_branch)
            SELECT gen_random_uuid(),$1,n::text,'private','git','main' FROM generate_series(1,128) n")
            .bind::<SqlUuid,_>(org).execute(conn)?;
        let connections: Vec<store::Connection> = diesel::sql_query("INSERT INTO sync_connections
            (id,repo_id,provider,host,project,webhook_secret,inbound_enabled,requested,completed,poll_after)
            SELECT id,id,'github','github.com',id::text,''::bytea,true,1,1,
                timestamptz '1000-01-01' + name::int * interval '1 second' FROM repos WHERE org_id=$1
            RETURNING *").bind::<SqlUuid,_>(org).load(conn)?;
        let last = connections.iter().max_by_key(|c| c.poll_after).unwrap();
        let first = connections.iter().min_by_key(|c| c.poll_after).unwrap();
        let bits = first.repo_id.as_u128();
        let lock_key = (bits as u64 ^ (bits >> 64) as u64) as i64;
        diesel::sql_query("SELECT pg_advisory_xact_lock($1)").bind::<diesel::sql_types::BigInt,_>(lock_key).execute(conn)?;
        assert!(!vcsstar_core::star::engine::run_connection(&app,&mut app.conn()?,first)?);
        for n in 0..16 {
            store::receive_webhook(conn,last.id,&json!({"event":"push","sequence":n}))?;
            store::receive_webhook(conn,last.id,&json!({"event":"pull_request","sequence":n}))?;
            store::wake(conn,last.repo_id)?;
        }
        assert_eq!(store::connection(conn,last.id)?.poll_after,last.poll_after);
        assert_eq!(store::due(conn,true,&[])?[0].id,last.id);
        assert_eq!(store::due(conn,false,&[])?[0].id,first.id);
        let mut busy = Vec::new();
        while !busy.contains(&last.id) {
            let page = store::due(conn,false,&busy)?;
            assert!(!page.is_empty());
            busy.extend(page.iter().map(|c| c.id));
        }
        assert_eq!(busy.len(),128);
        Ok(())
    });
}

#[test]
fn an_import_does_not_wake_its_own_connection() {
    use diesel::sql_types::Uuid as SqlUuid;
    use uuid::Uuid;
    use vcsstar_core::outbox;
    use vcsstar_core::star::store;
    if std::env::var("DATABASE_URL").is_err() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let app = app(tmp.path()).unwrap();
    let mut conn = app.conn().unwrap();
    conn.test_transaction::<_, vcsstar_core::Error, _>(|conn| {
        let org = Uuid::now_v7();
        let repo = Uuid::now_v7();
        diesel::sql_query("INSERT INTO orgs(id,name) VALUES ($1,$1::text)")
            .bind::<SqlUuid, _>(org)
            .execute(conn)?;
        diesel::sql_query("INSERT INTO repos(id,org_id,name,visibility,vcs_type,default_branch) VALUES($1,$2,'r','private','git','main')")
            .bind::<SqlUuid, _>(repo).bind::<SqlUuid, _>(org).execute(conn)?;
        let connections: Vec<store::Connection> = diesel::sql_query("INSERT INTO sync_connections
            (id,repo_id,provider,host,project,webhook_secret,inbound_enabled,requested,completed,poll_after)
            SELECT gen_random_uuid(),$1,p,h,'o/r',''::bytea,true,1,1,now()+interval '1 hour'
            FROM (VALUES ('github','github.com'),('gitlab','gitlab.example')) v(p,h) RETURNING *")
            .bind::<SqlUuid, _>(repo)
            .load(conn)?;
        let (source, other) = (&connections[0], &connections[1]);
        let emit = |conn: &mut PgConnection, kind: &str| {
            outbox::emit(
                conn,
                outbox::Emit {
                    lane: format!("{org}/r"),
                    kind,
                    repo_id: Some(repo),
                    org_id: Some(org),
                    actor_id: None,
                    actor: None,
                    repo: None,
                    org: None,
                    subject: None,
                    payload: vcsstar_types::EventPayload::Variant5(vcsstar_types::SettingsPayload {
                        changed: vec![],
                    }),
                },
            )
        };
        outbox::with_origin(&source.id.to_string(), || emit(conn, "repo_settings_changed"))?;
        assert_eq!(store::connection(conn, source.id)?.requested, 1);
        assert_eq!(store::connection(conn, other.id)?.requested, 2);
        // A change that per-object tasks export requests no pass at all.
        emit(conn, "pr_comment")?;
        assert_eq!(store::connection(conn, source.id)?.requested, 1);
        assert_eq!(store::connection(conn, other.id)?.requested, 2);
        // A local change of another kind wakes every connection.
        emit(conn, "repo_settings_changed")?;
        assert_eq!(store::connection(conn, source.id)?.requested, 2);
        assert_eq!(store::connection(conn, other.id)?.requested, 3);
        Ok(())
    });
}

/// A stand-in for one GitHub repository whose issue comments change: a
/// POST adds a comment that later GETs return.
fn comment_api(
    prefix: String,
    pull: Json,
    main: String,
    feat: String,
    comments: std::sync::Arc<std::sync::Mutex<Vec<Json>>>,
    asked: std::sync::Arc<std::sync::Mutex<Vec<(String, String)>>>,
) -> String {
    fake_api_responder(move |method, target, payload| {
        asked.lock().unwrap().push((method.into(), target.into()));
        let path = target.split('?').next().unwrap();
        let rest = path.strip_prefix(&prefix).unwrap_or("/none");
        let mut comments = comments.lock().unwrap();
        match (method, rest) {
            ("GET", "") => (
                200,
                json!({"description":"","default_branch":"main","archived":false}),
            ),
            ("GET", "/pulls") => (200, json!([pull.clone()])),
            ("GET", "/pulls/1") => (200, pull.clone()),
            ("GET", "/pulls/1/commits") => (200, json!([{"sha":main},{"sha":feat}])),
            ("GET", "/pulls/1/comments" | "/pulls/1/reviews" | "/issues" | "/labels") => {
                (200, json!([]))
            }
            ("GET", "/commits") => (200, json!([{"sha":main},{"sha":feat}])),
            ("GET", "/issues/1/comments") => (200, Json::Array(comments.clone())),
            ("GET", "/issues/comments") => (
                200,
                Json::Array(
                    comments
                        .iter()
                        .map(|c| {
                            let mut c = c.clone();
                            c["issue_url"] =
                                json!(format!("https://api.github.test{prefix}/issues/1"));
                            c
                        })
                        .collect(),
                ),
            ),
            ("GET", "/pulls/comments") => (200, json!([])),
            ("POST", "/issues/1/comments") => {
                let created = json!({
                    "id": 900 + comments.len(),
                    "body": payload["body"],
                    "user": {"id": 91, "login": "author"},
                    "created_at": "2026-12-02T00:00:00Z",
                });
                comments.push(created.clone());
                (201, created)
            }
            ("GET", rest) if rest.starts_with("/issues/comments/") => {
                let id = rest.trim_start_matches("/issues/comments/");
                match comments
                    .iter()
                    .find(|c| c["id"].as_u64().map(|n| n.to_string()).as_deref() == Some(id))
                {
                    Some(c) => (200, c.clone()),
                    None => (404, json!({"message":"Not Found"})),
                }
            }
            ("GET", rest) if rest.starts_with("/commits/") && rest.ends_with("/statuses") => {
                (200, json!([]))
            }
            _ => (404, json!({"message":"Not Found"})),
        }
    })
}

#[test]
fn object_tasks_sync_one_record_and_passes_keep_it() {
    use vcsstar_core::services::repos as repo_svc;
    use vcsstar_core::star::{engine, item, service, store};
    use vcsstar_types as t;
    if std::env::var("DATABASE_URL").is_err() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let org = format!("obj{}", &uuid::Uuid::now_v7().simple().to_string()[20..]);
    let full = format!("{org}/thing");
    let (_, main, feat) = fake_github(tmp.path(), &org, "thing");
    let comments: std::sync::Arc<std::sync::Mutex<Vec<Json>>> = Default::default();
    let asked: std::sync::Arc<std::sync::Mutex<Vec<(String, String)>>> = Default::default();
    let mut pull = pull_json(1, &full, &feat, &main, "open", false);
    pull["updated_at"] = json!("2026-12-01T00:00:00Z");
    pull["created_at"] = json!("2026-12-01T00:00:00Z");
    let base = comment_api(
        format!("/repos/{full}"),
        pull,
        main.clone(),
        feat.clone(),
        comments.clone(),
        asked.clone(),
    );
    let app = app_with_api(tmp.path(), &base).unwrap();
    let ctx = ReqCtx {
        request_id: "objects".into(),
        principal: Some(principal(&app)),
        peer: Peer::default(),
    };
    orgs::create(
        &app,
        &ctx,
        t::CreateOrgRequest {
            ctx: wire_ctx(),
            name: org.clone(),
            display_name: None,
            github_owner: None,
        },
    )
    .unwrap();
    let repo = t::RepoRef {
        org: org.clone(),
        name: "thing".into(),
        instance: None,
    };
    repo_svc::create(
        &app,
        &ctx,
        t::CreateRepoRequest {
            sync_to_github: None,
            ctx: wire_ctx(),
            org: org.clone(),
            name: repo.name.clone(),
            vcs_type: None,
            visibility: Some("private".into()),
            default_branch: None,
            description: None,
        },
    )
    .unwrap();
    for rule in repo_svc::list_protections(
        &app,
        &ctx,
        t::GetRepoRequest {
            ctx: wire_ctx(),
            repo: repo.clone(),
        },
    )
    .unwrap()
    .protections
    {
        repo_svc::remove_protection(
            &app,
            &ctx,
            t::RemoveProtectionRequest {
                ctx: wire_ctx(),
                repo: repo.clone(),
                ref_pattern: rule.ref_pattern,
            },
        )
        .unwrap();
    }
    let connected = service::connect(
        &app,
        &ctx,
        t::ConnectRemoteRequest {
            ctx: wire_ctx(),
            repo: repo.clone(),
            provider: "github".into(),
            host: "github.com".into(),
            project: full.clone(),
            create_remote: None,
            automatic_webhook: None,
            inbound_enabled: Some(true),
            outbound_enabled: Some(true),
        },
    )
    .unwrap();
    let id = uuid::Uuid::parse_str(&connected.id).unwrap();
    let pass = |full_pass: bool| {
        let mut conn = app.conn().unwrap();
        diesel::sql_query(if full_pass {
            "UPDATE sync_connections SET poll_after='1900-01-01',full_pass_after='1900-01-01' WHERE id=$1"
        } else {
            "UPDATE sync_connections SET poll_after='1900-01-01',full_pass_after=now()+interval '1 day',pulls_watermark=now() WHERE id=$1"
        })
        .bind::<diesel::sql_types::Uuid, _>(id)
        .execute(&mut conn)
        .unwrap();
        let c = store::connection(&mut conn, id).unwrap();
        assert!(engine::run_connection(&app, &mut conn, &c).unwrap());
        let c = store::connection(&mut conn, id).unwrap();
        assert!(c.last_error.is_none(), "{:?}", c.last_error);
        c
    };
    let posts = |asked: &std::sync::Mutex<Vec<(String, String)>>| {
        asked
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, p)| m == "POST" && p.ends_with("/issues/1/comments"))
            .count()
    };
    // The first pass is full: it imports the open request.
    let first = pass(true);
    assert!(first.pulls_watermark.is_some());
    assert!(first
        .full_pass_after
        .is_some_and(|t| t > time::OffsetDateTime::now_utc()));
    // An import does not request another pass of the same connection.
    assert_eq!(first.requested, first.completed);
    let mut conn = app.conn().unwrap();
    let (_, native) = vcsstar_core::star::local::load_repo(&mut conn, first.repo_id).unwrap();
    let number = pull_requests::table
        .filter(pull_requests::repo_id.eq(native.id))
        .select(pull_requests::number)
        .first::<i32>(&mut conn)
        .unwrap();
    drop(conn);
    let written = prs::comment(
        &app,
        &ctx,
        t::CommentRequest {
            ctx: wire_ctx(),
            repo: repo.clone(),
            number: number as u64,
            body: "from vcsstar".into(),
            path: None,
            line: None,
            commit_sha: None,
        },
    )
    .unwrap();
    // The comment requests no pass: a per-object task exports it.
    let mut conn = app.conn().unwrap();
    assert_eq!(
        store::connection(&mut conn, id).unwrap().requested,
        first.requested
    );
    let lane = format!("{org}/thing");
    let (kind, payload): (String, Vec<u8>) = events::table
        .filter(events::lane.eq(&lane))
        .filter(events::kind.eq("pr_comment"))
        .select((events::kind, events::payload_cbor))
        .first(&mut conn)
        .unwrap();
    let keys = item::event_keys(&mut conn, native.id, &kind, &payload)
        .unwrap()
        .unwrap();
    assert_eq!(keys, vec![format!("comment:{}", written.id)]);
    drop(conn);
    assert_eq!(
        item::sync_key(&app, id, &keys[0], None, 0).unwrap(),
        item::Outcome::Synced
    );
    assert_eq!(posts(&asked), 1);
    assert!(comments.lock().unwrap()[0]["body"]
        .as_str()
        .unwrap()
        .contains("vcsstar-sync:"));
    // A repeated task reads the copy by id and changes nothing.
    assert_eq!(
        item::sync_key(&app, id, &keys[0], None, 1).unwrap(),
        item::Outcome::Unchanged
    );
    // Neither a full pass nor a partial pass writes the comment again.
    pass(true);
    asked.lock().unwrap().clear();
    pass(false);
    assert_eq!(posts(&asked), 0);
    assert!(
        !asked
            .lock()
            .unwrap()
            .iter()
            .any(|(_, p)| p.contains("/issues?") && !p.contains("sort=updated")),
        "a partial pass reads changed issues only and leaves summaries to the full pass"
    );
    let mut conn = app.conn().unwrap();
    let replica = store::replica(&mut conn, id, &keys[0]).unwrap().unwrap();
    assert_eq!(replica.outcome, "synced");
    assert_eq!(replica.remote_id.as_deref(), Some("comment:1:900"));
    // The partial pass did not read the request and did not delete it.
    assert_eq!(
        pull_requests::table
            .filter(pull_requests::repo_id.eq(native.id))
            .count()
            .get_result::<i64>(&mut conn)
            .unwrap(),
        1
    );
    // A comment written on GitHub arrives through its webhook.
    let remote = json!({
        "id": 950,
        "body": "from github",
        "user": {"id": 92, "login": "reviewer"},
        "created_at": "2026-12-02T00:01:00Z",
    });
    comments.lock().unwrap().push(remote.clone());
    let body = json!({
        "action": "created",
        "issue": {"number": 1, "pull_request": {"url": "https://api.github.com/x"}},
        "comment": remote,
        "repository": {"full_name": full},
    });
    let c = store::connection(&mut conn, id).unwrap();
    assert_eq!(
        item::webhook_targets(&c, &body),
        Some(vec!["comment:1:950".to_string()])
    );
    let digest = store::archive_webhook(&mut conn, id, &body).unwrap();
    drop(conn);
    let task = item::Task {
        connection_id: id,
        key: None,
        webhook: Some(digest),
        attempt: 0,
    };
    assert_eq!(item::run(&app, &task).unwrap(), item::Outcome::Synced);
    let mut conn = app.conn().unwrap();
    let imported = pr_comments::table
        .inner_join(pull_requests::table)
        .filter(pull_requests::repo_id.eq(native.id))
        .filter(pr_comments::body.eq("from github"))
        .count()
        .get_result::<i64>(&mut conn)
        .unwrap();
    assert_eq!(imported, 1);
    // The import is not sent back to GitHub.
    assert_eq!(posts(&asked), 0);
    // The test pool has two connections; the GitHub client takes one.
    drop(conn);
    assert_eq!(item::run(&app, &task).unwrap(), item::Outcome::Unchanged);
    // An export whose answer was lost leaves a placeholder. A task does
    // not write the record again; the pass looks for its marker.
    let second = prs::comment(
        &app,
        &ctx,
        t::CommentRequest {
            ctx: wire_ctx(),
            repo: repo.clone(),
            number: number as u64,
            body: "answer lost".into(),
            path: None,
            line: None,
            commit_sha: None,
        },
    )
    .unwrap();
    let key = format!("comment:{}", second.id);
    let mut conn = app.conn().unwrap();
    store::save_replica(
        &mut conn,
        id,
        &key,
        None,
        None,
        None,
        store::EXPORTING,
        None,
    )
    .unwrap();
    drop(conn);
    assert!(matches!(
        item::sync_key(&app, id, &key, None, 0).unwrap(),
        item::Outcome::DeferredFull(_)
    ));
    assert_eq!(posts(&asked), 0);
}

/// A GitHub stand-in with one draft pull request (#1), one issue (#2) with
/// a label, an assignee, and a comment, and one history stand-in (#3).
#[derive(Default)]
struct IssueHub {
    pull: Json,
    issues: Vec<Json>,
    labels: Vec<Json>,
    comments: Vec<(u64, Json)>,
    writes: Vec<(String, String, Json)>,
}

fn issue_api(prefix: String, hub: std::sync::Arc<std::sync::Mutex<IssueHub>>) -> String {
    fake_api_responder(move |method, target, payload| {
        let path = target.split('?').next().unwrap();
        let mut hub = hub.lock().unwrap();
        if method != "GET" {
            hub.writes
                .push((method.to_string(), target.to_string(), payload.clone()));
        }
        if path == "/graphql" {
            let ready = payload["query"]
                .as_str()
                .unwrap_or("")
                .contains("markPullRequestReadyForReview");
            hub.pull["draft"] = json!(!ready);
            return (
                200,
                json!({"data":{"x":{"pullRequest":{"isDraft":!ready}}}}),
            );
        }
        let rest = path.strip_prefix(&prefix).unwrap_or("/none").to_string();
        let label_objects = |hub: &IssueHub, names: &Json| -> Json {
            Json::Array(
                names
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|n| {
                        hub.labels
                            .iter()
                            .find(|l| {
                                l["name"].as_str().map(str::to_lowercase)
                                    == n.as_str().map(str::to_lowercase)
                            })
                            .cloned()
                            .unwrap_or_else(
                                || json!({"id":0,"name":n,"color":"ededed","description":null}),
                            )
                    })
                    .collect(),
            )
        };
        let users = |logins: &Json| -> Json {
            Json::Array(
                logins
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|l| json!({"id": if l == "octo" {500} else {600}, "login": l}))
                    .collect(),
            )
        };
        match (method, rest.as_str()) {
            ("GET", "") => (
                200,
                json!({"description":"","default_branch":"main","archived":false}),
            ),
            ("GET", "/pulls") => (200, json!([hub.pull.clone()])),
            ("GET", "/pulls/1") => (200, hub.pull.clone()),
            (
                "GET",
                "/pulls/1/commits" | "/pulls/1/comments" | "/pulls/1/reviews" | "/pulls/comments"
                | "/commits",
            ) => (200, json!([])),
            ("GET", "/issues") => {
                let mut all = vec![{
                    let mut p = hub.pull.clone();
                    p["pull_request"] = json!({"url":"x"});
                    p
                }];
                all.extend(hub.issues.iter().cloned());
                if target.contains("sort=updated") {
                    all.sort_by(|a, b| b["updated_at"].as_str().cmp(&a["updated_at"].as_str()));
                }
                (200, Json::Array(all))
            }
            ("GET", "/issues/comments") => (
                200,
                Json::Array(
                    hub.comments
                        .iter()
                        .map(|(n, c)| {
                            let mut c = c.clone();
                            c["issue_url"] =
                                json!(format!("https://api.github.test{prefix}/issues/{n}"));
                            c
                        })
                        .collect(),
                ),
            ),
            ("GET", "/labels") => (200, Json::Array(hub.labels.clone())),
            ("POST", "/labels") => {
                let label = json!({"id": 700 + hub.labels.len(), "name": payload["name"], "color": payload["color"], "description": payload["description"]});
                hub.labels.push(label.clone());
                (201, label)
            }
            ("POST", "/issues") => {
                let n = 10 + hub.issues.len() as u64;
                let labels = label_objects(&hub, &payload["labels"]);
                let issue = json!({"number": n, "title": payload["title"], "body": payload["body"], "state": "open",
                    "labels": labels, "assignees": [], "user": {"id": 91, "login": "author"},
                    "created_at": "2026-12-03T00:00:00Z", "updated_at": "2026-12-03T00:00:00Z"});
                hub.issues.push(issue.clone());
                (201, issue)
            }
            ("PATCH", "/pulls/1") => {
                for field in ["title", "body", "state"] {
                    if let Some(v) = payload.get(field) {
                        hub.pull[field] = v.clone();
                    }
                }
                (200, hub.pull.clone())
            }
            ("PATCH", r) if r.starts_with("/issues/") => {
                let n: u64 = r.trim_start_matches("/issues/").parse().unwrap();
                let labels = payload.get("labels").map(|l| label_objects(&hub, l));
                let assignees = payload.get("assignees").map(users);
                let target = if n == 1 {
                    &mut hub.pull
                } else {
                    match hub.issues.iter_mut().find(|i| i["number"] == n) {
                        Some(i) => i,
                        None => return (404, json!({"message":"Not Found"})),
                    }
                };
                for field in ["title", "body", "state"] {
                    if let Some(v) = payload.get(field) {
                        target[field] = v.clone();
                    }
                }
                if let Some(l) = labels {
                    target["labels"] = l;
                }
                if let Some(a) = assignees {
                    target["assignees"] = a;
                }
                (200, target.clone())
            }
            ("POST", r) if r.starts_with("/issues/") && r.ends_with("/comments") => {
                let n: u64 = r
                    .trim_start_matches("/issues/")
                    .trim_end_matches("/comments")
                    .parse()
                    .unwrap();
                let c = json!({"id": 950 + hub.comments.len(), "body": payload["body"], "user": {"id": 91, "login": "author"}, "created_at": "2026-12-03T00:00:00Z"});
                hub.comments.push((n, c.clone()));
                (201, c)
            }
            ("GET", r) if r.starts_with("/issues/") && r.ends_with("/comments") => {
                let n: u64 = r
                    .trim_start_matches("/issues/")
                    .trim_end_matches("/comments")
                    .parse()
                    .unwrap();
                (
                    200,
                    Json::Array(
                        hub.comments
                            .iter()
                            .filter(|(k, _)| *k == n)
                            .map(|(_, c)| c.clone())
                            .collect(),
                    ),
                )
            }
            ("GET", r) if r.starts_with("/issues/") => {
                let n: u64 = r.trim_start_matches("/issues/").parse().unwrap_or(0);
                match hub.issues.iter().find(|i| i["number"] == n) {
                    Some(i) => (200, i.clone()),
                    None => (404, json!({"message":"Not Found"})),
                }
            }
            ("GET", r) if r.starts_with("/commits/") && r.ends_with("/statuses") => {
                (200, json!([]))
            }
            _ => (404, json!({"message":"Not Found"})),
        }
    })
}

#[test]
fn issues_labels_assignees_and_drafts_sync_both_ways() {
    use vcsstar_core::services::{issues, repos as repo_svc};
    use vcsstar_core::star::{engine, item, service, store};
    use vcsstar_types as t;
    if std::env::var("DATABASE_URL").is_err() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let org = format!("iss{}", &uuid::Uuid::now_v7().simple().to_string()[20..]);
    let full = format!("{org}/thing");
    let (_, main, feat) = fake_github(tmp.path(), &org, "thing");
    let mut pull = pull_json(1, &full, &feat, &main, "open", false);
    pull["draft"] = json!(true);
    pull["node_id"] = json!("PR_node_1");
    pull["labels"] = json!([]);
    pull["assignees"] = json!([]);
    pull["requested_reviewers"] = json!([]);
    pull["created_at"] = json!("2026-12-01T00:00:00Z");
    pull["updated_at"] = json!("2026-12-01T00:00:00Z");
    let bug = json!({"id":77,"name":"bug","color":"d73a4a","description":"Something is broken"});
    let hub = std::sync::Arc::new(std::sync::Mutex::new(IssueHub {
        pull,
        issues: vec![
            json!({"number":2,"title":"Bug","body":"It is broken","state":"open","labels":[bug.clone()],
                "assignees":[{"id":500,"login":"octo"}],"user":{"id":500,"login":"octo"},
                "created_at":"2026-12-01T00:00:00Z","updated_at":"2026-12-01T00:00:00Z"}),
            json!({"number":3,"title":"[VCSStar history] Old request","body":"history","state":"closed",
                "labels":[],"assignees":[],"user":{"id":91,"login":"author"},
                "created_at":"2026-12-01T00:00:00Z","updated_at":"2026-12-01T00:00:00Z"}),
        ],
        labels: vec![bug],
        comments: vec![(
            2,
            json!({"id":601,"body":"Seen it too","user":{"id":500,"login":"octo"},"created_at":"2026-12-01T00:00:00Z"}),
        )],
        writes: vec![],
    }));
    let base = issue_api(format!("/repos/{full}"), hub.clone());
    let app = app_with_api(tmp.path(), &base).unwrap();
    let ctx = ReqCtx {
        request_id: "issues".into(),
        principal: Some(principal(&app)),
        peer: Peer::default(),
    };
    orgs::create(
        &app,
        &ctx,
        t::CreateOrgRequest {
            ctx: wire_ctx(),
            name: org.clone(),
            display_name: None,
            github_owner: None,
        },
    )
    .unwrap();
    let repo = t::RepoRef {
        org: org.clone(),
        name: "thing".into(),
        instance: None,
    };
    repo_svc::create(
        &app,
        &ctx,
        t::CreateRepoRequest {
            sync_to_github: None,
            ctx: wire_ctx(),
            org: org.clone(),
            name: repo.name.clone(),
            vcs_type: None,
            visibility: Some("private".into()),
            default_branch: None,
            description: None,
        },
    )
    .unwrap();
    for rule in repo_svc::list_protections(
        &app,
        &ctx,
        t::GetRepoRequest {
            ctx: wire_ctx(),
            repo: repo.clone(),
        },
    )
    .unwrap()
    .protections
    {
        repo_svc::remove_protection(
            &app,
            &ctx,
            t::RemoveProtectionRequest {
                ctx: wire_ctx(),
                repo: repo.clone(),
                ref_pattern: rule.ref_pattern,
            },
        )
        .unwrap();
    }
    let connected = service::connect(
        &app,
        &ctx,
        t::ConnectRemoteRequest {
            ctx: wire_ctx(),
            repo: repo.clone(),
            provider: "github".into(),
            host: "github.com".into(),
            project: full.clone(),
            create_remote: None,
            automatic_webhook: None,
            inbound_enabled: Some(true),
            outbound_enabled: Some(true),
        },
    )
    .unwrap();
    let id = uuid::Uuid::parse_str(&connected.id).unwrap();
    let pass = |full_pass: bool| {
        let mut conn = app.conn().unwrap();
        diesel::sql_query(if full_pass {
            "UPDATE sync_connections SET poll_after='1900-01-01',full_pass_after='1900-01-01' WHERE id=$1"
        } else {
            "UPDATE sync_connections SET poll_after='1900-01-01',full_pass_after=now()+interval '1 day',pulls_watermark=now()-interval '1 hour' WHERE id=$1"
        })
        .bind::<diesel::sql_types::Uuid, _>(id)
        .execute(&mut conn)
        .unwrap();
        let c = store::connection(&mut conn, id).unwrap();
        assert!(engine::run_connection(&app, &mut conn, &c).unwrap());
        let c = store::connection(&mut conn, id).unwrap();
        assert!(c.last_error.is_none(), "{:?}", c.last_error);
    };
    let lane = format!("{org}/thing");
    // Export the work behind the newest event of `kind`.
    let export = |kind: &str| {
        let mut conn = app.conn().unwrap();
        let repo_id = store::connection(&mut conn, id).unwrap().repo_id;
        let (_, native) = vcsstar_core::star::local::load_repo(&mut conn, repo_id).unwrap();
        let payload: Vec<u8> = events::table
            .filter(events::lane.eq(&lane))
            .filter(events::kind.eq(kind))
            .order(events::seq.desc())
            .select(events::payload_cbor)
            .first(&mut conn)
            .unwrap_or_else(|_| panic!("no {kind} event"));
        let keys = item::event_keys(&mut conn, native.id, kind, &payload)
            .unwrap()
            .unwrap();
        drop(conn);
        for key in keys {
            let outcome = item::sync_key(&app, id, &key, None, 0).unwrap();
            assert!(
                matches!(outcome, item::Outcome::Synced | item::Outcome::Unchanged),
                "{kind} {key}: {outcome:?}"
            );
        }
    };
    let writes = |hub: &std::sync::Mutex<IssueHub>| hub.lock().unwrap().writes.len();

    // The first pass imports the draft request, the issue with its label,
    // assignee, and comment, and the label. The stand-in stays out.
    pass(true);
    let pr = prs::list(
        &app,
        &ctx,
        t::ListPrRequest {
            ctx: wire_ctx(),
            repo: repo.clone(),
            state: Some("all".into()),
            page: None,
        },
    )
    .unwrap()
    .pull_requests
    .remove(0);
    assert_eq!(pr.draft, Some(true));
    let list = issues::list(
        &app,
        &ctx,
        t::ListIssuesRequest {
            ctx: wire_ctx(),
            repo: repo.clone(),
            state: Some("all".into()),
            label: None,
            page: None,
        },
    )
    .unwrap();
    assert_eq!(list.issues.len(), 1, "{:?}", list.issues);
    let imported = &list.issues[0];
    assert_eq!(imported.title, "Bug");
    assert_ne!(
        imported.number, pr.number,
        "requests and issues share numbers"
    );
    assert_eq!(
        imported
            .labels
            .iter()
            .map(|l| l.name.as_str())
            .collect::<Vec<_>>(),
        vec!["bug"]
    );
    assert_eq!(imported.labels[0].color, "d73a4a");
    assert_eq!(imported.assignees.len(), 1);
    assert_eq!(imported.comments, 1);
    let octo = format!(
        "{}@{}",
        imported.assignees[0].user_id, imported.assignees[0].domain
    );
    assert_eq!(writes(&hub), 0, "an import writes nothing back");

    // A draft cannot merge.
    let refused = prs::merge(
        &app,
        &ctx,
        t::MergeRequest {
            ctx: wire_ctx(),
            repo: repo.clone(),
            number: pr.number,
            merge_kind: "merge".into(),
            expected_head_sha: pr.head_sha.clone(),
            message: None,
        },
    )
    .unwrap_err();
    assert!(refused.message.contains("draft"), "{}", refused.message);

    // Ready for review goes to GitHub through GraphQL.
    let ready = prs::set_draft(
        &app,
        &ctx,
        t::SetDraftRequest {
            ctx: wire_ctx(),
            repo: repo.clone(),
            number: pr.number,
            draft: false,
        },
    )
    .unwrap();
    assert_eq!(ready.draft, Some(false));
    export("pr_ready_for_review");
    assert_eq!(hub.lock().unwrap().pull["draft"], json!(false));
    assert!(hub
        .lock()
        .unwrap()
        .writes
        .iter()
        .any(|(_, p, b)| p == "/graphql"
            && b["variables"]["id"] == "PR_node_1"
            && b["query"]
                .as_str()
                .unwrap()
                .contains("markPullRequestReadyForReview")));

    // Labels and assignees of the request: one PATCH of the issue.
    issues::set_labels_op(
        &app,
        &ctx,
        t::SetLabelsRequest {
            ctx: wire_ctx(),
            repo: repo.clone(),
            number: pr.number,
            labels: vec!["Bug".into(), "ux".into()],
        },
    )
    .unwrap();
    issues::set_assignees_op(
        &app,
        &ctx,
        t::SetAssigneesRequest {
            ctx: wire_ctx(),
            repo: repo.clone(),
            number: pr.number,
            assignees: vec![octo.clone()],
        },
    )
    .unwrap();
    export("pr_assigned");
    {
        let hub = hub.lock().unwrap();
        let mut names: Vec<&str> = hub.pull["labels"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| l["name"].as_str().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, vec!["bug", "ux"]);
        assert_eq!(hub.pull["assignees"][0]["login"], "octo");
    }
    let mut conn = app.conn().unwrap();
    let kinds = event_kinds(&mut conn, &lane, 0);
    drop(conn);
    for k in ["pr_ready_for_review", "pr_labeled", "pr_assigned"] {
        assert!(kinds.iter().any(|x| x == k), "{k} in {kinds:?}");
    }

    // A local issue and its comment are created at GitHub with a marker.
    let local = issues::open(
        &app,
        &ctx,
        t::OpenIssueRequest {
            ctx: wire_ctx(),
            repo: repo.clone(),
            title: "Local issue".into(),
            body: Some("Found here".into()),
            labels: Some(vec!["bug".into()]),
            assignees: None,
        },
    )
    .unwrap();
    export("issue_opened");
    issues::comment(
        &app,
        &ctx,
        t::IssueCommentRequest {
            ctx: wire_ctx(),
            repo: repo.clone(),
            number: local.number,
            body: "first".into(),
        },
    )
    .unwrap();
    export("issue_comment");
    {
        let hub = hub.lock().unwrap();
        let created = hub
            .issues
            .iter()
            .find(|i| i["title"] == "Local issue")
            .expect("issue created");
        assert!(created["body"].as_str().unwrap().contains("vcsstar-sync:"));
        assert_eq!(created["labels"][0]["name"], "bug");
        let n = created["number"].as_u64().unwrap();
        assert!(hub
            .comments
            .iter()
            .any(|(k, c)| *k == n && c["body"].as_str().unwrap().starts_with("first")));
    }

    // GitHub closes the imported issue and removes its label. A partial
    // pass brings both and writes the events.
    {
        let mut hub = hub.lock().unwrap();
        let issue = hub.issues.iter_mut().find(|i| i["number"] == 2).unwrap();
        issue["state"] = json!("closed");
        issue["labels"] = json!([]);
        issue["updated_at"] = json!(time::OffsetDateTime::now_utc().to_rfc3339());
    }
    pass(false);
    let now = issues::get(
        &app,
        &ctx,
        t::IssueRef {
            ctx: wire_ctx(),
            repo: repo.clone(),
            number: imported.number,
        },
    )
    .unwrap();
    assert_eq!(now.state, "closed");
    assert!(now.labels.is_empty());
    let mut conn = app.conn().unwrap();
    let kinds = event_kinds(&mut conn, &lane, 0);
    drop(conn);
    for k in ["issue_closed", "issue_unlabeled"] {
        assert!(kinds.iter().any(|x| x == k), "{k} in {kinds:?}");
    }

    // A full pass exports the label that only exists here, and then two
    // full passes write nothing more.
    pass(true);
    assert!(hub.lock().unwrap().labels.iter().any(|l| l["name"] == "ux"));
    pass(true);
    let settled = writes(&hub);
    pass(true);
    pass(false);
    assert_eq!(
        writes(&hub),
        settled,
        "{:?}",
        &hub.lock().unwrap().writes[settled..]
    );
}

/// One repository with a GitHub connection, `main` with authority `local`,
/// a required check, and rebase merges only. Request 1 is open and synced.
struct Landing {
    tmp: tempfile::TempDir,
    app: App,
    ctx: ReqCtx,
    repo: vcsstar_types::RepoRef,
    repo_id: uuid::Uuid,
    connection: uuid::Uuid,
    pull: std::sync::Arc<std::sync::Mutex<Json>>,
    main: String,
    feat: String,
}

impl Landing {
    fn new() -> Option<Self> {
        use vcsstar_core::services::repos as repo_svc;
        use vcsstar_core::star::{service, store};
        use vcsstar_db::schema::branch_protections as rules;
        use vcsstar_types as t;
        if std::env::var("DATABASE_URL").is_err() {
            return None;
        }
        let tmp = tempfile::tempdir().unwrap();
        let org = format!("land{}", &uuid::Uuid::now_v7().simple().to_string()[20..]);
        let full = format!("{org}/thing");
        let (_, main, feat) = fake_github(tmp.path(), &org, "thing");
        let mut first = pull_json(1, &full, &feat, &main, "open", false);
        first["created_at"] = json!("2026-12-01T00:00:00Z");
        first["updated_at"] = json!("2026-12-01T00:00:00Z");
        let pull = std::sync::Arc::new(std::sync::Mutex::new(first));
        let shared = pull.clone();
        let prefix = format!("/repos/{full}");
        let base = fake_api_responder(move |method, target, _| {
            let path = target.split('?').next().unwrap();
            let pull = shared.lock().unwrap().clone();
            match (method, path.strip_prefix(&prefix).unwrap_or("/none")) {
                ("GET", "") => (
                    200,
                    json!({"description":"","default_branch":"main","archived":false}),
                ),
                ("GET", "/pulls") => (200, json!([pull])),
                ("GET", "/pulls/1") => (200, pull),
                ("GET", _) => (200, json!([])),
                _ => (404, json!({"message":"Not Found"})),
            }
        });
        let app = app_with_api(tmp.path(), &base).unwrap();
        let ctx = ReqCtx {
            request_id: "landing".into(),
            principal: Some(principal(&app)),
            peer: Peer::default(),
        };
        orgs::create(
            &app,
            &ctx,
            t::CreateOrgRequest {
                ctx: wire_ctx(),
                name: org.clone(),
                display_name: None,
                github_owner: None,
            },
        )
        .unwrap();
        let repo = t::RepoRef {
            org: org.clone(),
            name: "thing".into(),
            instance: None,
        };
        repo_svc::create(
            &app,
            &ctx,
            t::CreateRepoRequest {
                sync_to_github: None,
                ctx: wire_ctx(),
                org,
                name: repo.name.clone(),
                vcs_type: None,
                visibility: Some("private".into()),
                default_branch: None,
                description: None,
            },
        )
        .unwrap();
        let connected = service::connect(
            &app,
            &ctx,
            t::ConnectRemoteRequest {
                ctx: wire_ctx(),
                repo: repo.clone(),
                provider: "github".into(),
                host: "github.com".into(),
                project: full,
                create_remote: None,
                automatic_webhook: None,
                inbound_enabled: Some(true),
                outbound_enabled: None,
            },
        )
        .unwrap();
        let connection = uuid::Uuid::parse_str(&connected.id).unwrap();
        let mut conn = app.conn().unwrap();
        let repo_id = store::connection(&mut conn, connection).unwrap().repo_id;
        // The connection supplies the first refs, then `local` takes over.
        let reporter = ctx.principal.as_ref().unwrap().key();
        let authority = |conn: &mut PgConnection, authority: &str| {
            diesel::update(rules::table.filter(rules::repo_id.eq(repo_id)))
                .set((
                    rules::merge_authority.eq(authority),
                    rules::required_approvals.eq(0),
                    rules::allowed_merge_kinds.eq(vec![Some("rebase".to_owned())]),
                    rules::required_checks.eq(vec![Some("ci".to_owned())]),
                    rules::require_base_approval.eq(true),
                    rules::required_check_reporters.eq(vec![Some(reporter.clone())]),
                ))
                .execute(conn)
                .unwrap();
        };
        authority(&mut conn, &connected.id);
        drop(conn);
        let fixture = Self {
            tmp,
            app,
            ctx,
            repo,
            repo_id,
            connection,
            pull,
            main,
            feat,
        };
        assert_eq!(fixture.pass(), None);
        authority(&mut fixture.app.conn().unwrap(), "local");
        assert_eq!(fixture.pr().state, "open");
        assert_eq!(fixture.tip(), fixture.main);
        Some(fixture)
    }

    /// A commit made on GitHub: the tree of `tree` on `parents`.
    fn commit(&self, tree: &str, parents: &[&str]) -> String {
        let tree = format!("{tree}^{{tree}}");
        let mut args = vec!["commit-tree", tree.as_str(), "-m", "made on GitHub"];
        for p in parents {
            args.extend(["-p", p]);
        }
        git(&self.tmp.path().join("work"), &args)
    }

    /// GitHub merges request 1 as `merged` and moves its `main`.
    fn merge_on_github(&self, merged: &str) {
        let bare = self
            .tmp
            .path()
            .join("github")
            .join(&self.repo.org)
            .join("thing.git");
        git(
            &self.tmp.path().join("work"),
            &[
                "push",
                "-q",
                "-f",
                &bare.display().to_string(),
                &format!("{merged}:refs/heads/main"),
            ],
        );
        let mut pull = self.pull.lock().unwrap();
        pull["state"] = json!("closed");
        pull["merged"] = json!(true);
        pull["merged_at"] = json!("2026-12-31T00:00:00Z");
        pull["updated_at"] = json!("2026-12-31T00:00:00Z");
        pull["merge_commit_sha"] = json!(merged);
    }

    fn check_passes(&self) {
        vcsstar_core::services::statuses::set(
            &self.app,
            &self.ctx,
            vcsstar_types::SetStatusRequest {
                ctx: wire_ctx(),
                repo: self.repo.clone(),
                sha: self.feat.clone(),
                base_sha: Some(self.main.clone()),
                context: "ci".into(),
                state: "success".into(),
                description: None,
                target_url: None,
            },
        )
        .unwrap();
    }

    /// Run a full pass and return the error of the connection.
    fn pass(&self) -> Option<String> {
        use vcsstar_core::star::{engine, store};
        let mut conn = self.app.conn().unwrap();
        diesel::sql_query("UPDATE sync_connections SET poll_after='1900-01-01',full_pass_after='1900-01-01' WHERE id=$1")
            .bind::<diesel::sql_types::Uuid, _>(self.connection)
            .execute(&mut conn)
            .unwrap();
        let c = store::connection(&mut conn, self.connection).unwrap();
        assert!(engine::run_connection(&self.app, &mut conn, &c).unwrap());
        store::connection(&mut conn, self.connection)
            .unwrap()
            .last_error
    }

    fn pr(&self) -> vcsstar_types::PullRequest {
        prs::get(
            &self.app,
            &self.ctx,
            vcsstar_types::PrRef {
                ctx: wire_ctx(),
                repo: self.repo.clone(),
                number: 1,
            },
        )
        .unwrap()
    }

    fn tip(&self) -> String {
        refs::get(
            &mut self.app.conn().unwrap(),
            self.repo_id,
            "refs/heads/main",
        )
        .unwrap()
        .unwrap()
        .0
    }

    /// The push and merge events after `seq`, in order.
    fn merge_events(&self, seq: i64) -> Vec<String> {
        let lane = format!("{}/thing", self.repo.org);
        event_kinds(&mut self.app.conn().unwrap(), &lane, seq)
            .into_iter()
            .filter(|k| k == "push" || k == "pr_merged")
            .collect()
    }

    fn seq(&self) -> i64 {
        let lane = format!("{}/thing", self.repo.org);
        last_seq(&mut self.app.conn().unwrap(), &lane)
    }

    /// The merge stays refused: no branch move, no event, a reason on the
    /// open request.
    fn assert_refused(&self, reason: &str) {
        let seq = self.seq();
        let error = self.pass().expect("a refused merge is a problem");
        assert!(error.contains(reason), "{error}");
        assert_eq!(self.tip(), self.main);
        assert!(self.merge_events(seq).is_empty());
        let pr = self.pr();
        assert_eq!(pr.state, "open");
        assert!(pr.sync_error.unwrap().contains(reason));
    }
}

#[test]
fn a_github_merge_moves_a_local_branch_only_after_the_checks_pass() {
    let Some(f) = Landing::new() else { return };
    let merged = f.commit(&f.feat, &[&f.main]);
    assert_ne!(merged, f.feat);
    f.merge_on_github(&merged);
    f.assert_refused("required check ci has not reported");
    f.check_passes();
    let seq = f.seq();
    assert_eq!(f.pass(), None);
    assert_eq!(f.tip(), merged);
    let pr = f.pr();
    assert_eq!(pr.state, "merged");
    assert_eq!(pr.merged_commit.as_deref(), Some(merged.as_str()));
    assert_eq!(pr.sync_error, None);
    assert_eq!(f.merge_events(seq), ["push", "pr_merged"]);
    // The next pass changes nothing and has no conflict.
    let seq = f.seq();
    assert_eq!(f.pass(), None);
    assert!(f.merge_events(seq).is_empty());
}

#[test]
fn a_github_merge_of_other_content_or_method_stays_refused() {
    let Some(f) = Landing::new() else { return };
    f.check_passes();
    // Content that no check saw.
    f.merge_on_github(&f.commit(&f.main, &[&f.main]));
    f.assert_refused("is not the content of head");
    // A merge commit, where the rule permits a rebase only.
    f.merge_on_github(&f.commit(&f.feat, &[&f.main, &f.feat]));
    f.assert_refused("merge kind merge is not allowed");
    // The checked content, but not on the branch tip.
    f.merge_on_github(&f.commit(&f.feat, &[]));
    f.assert_refused("is not a fast-forward");
}

#[test]
fn a_branch_behind_a_recorded_merge_catches_up_after_the_checks_pass() {
    let Some(f) = Landing::new() else { return };
    let merged = f.commit(&f.feat, &[&f.main]);
    f.merge_on_github(&merged);
    // An older version recorded the merge and left the branch behind.
    diesel::update(pull_requests::table.filter(pull_requests::repo_id.eq(f.repo_id)))
        .set((
            pull_requests::state.eq("merged"),
            pull_requests::merged_commit_sha.eq(&merged),
        ))
        .execute(&mut f.app.conn().unwrap())
        .unwrap();
    let error = f.pass().unwrap();
    assert!(
        error.contains("required check ci has not reported"),
        "{error}"
    );
    assert_eq!(f.tip(), f.main);
    f.check_passes();
    let seq = f.seq();
    assert_eq!(f.pass(), None);
    assert_eq!(f.tip(), merged);
    // The merge event went out before; it is not sent again.
    assert_eq!(f.merge_events(seq), ["push"]);
}

#[test]
fn webhook_tasks_of_a_github_merge_can_run_in_any_order() {
    use vcsstar_core::star::{item, store};
    let Some(f) = Landing::new() else { return };
    f.check_passes();
    let merged = f.commit(&f.feat, &[&f.main]);
    f.merge_on_github(&merged);
    let pr_key = store::key_for_remote(&mut f.app.conn().unwrap(), f.connection, "pr:1")
        .unwrap()
        .unwrap();
    let run = |key: &str| item::sync_key(&f.app, f.connection, key, None, 0).unwrap();
    // The push arrives first: the request is not known as merged yet.
    let seq = f.seq();
    assert!(matches!(
        run("ref:refs/heads/main"),
        item::Outcome::Retry(_)
    ));
    assert_eq!(f.tip(), f.main);
    assert_eq!(run(&pr_key), item::Outcome::Synced);
    assert_eq!(f.tip(), merged);
    assert_eq!(f.merge_events(seq), ["push", "pr_merged"]);
    assert_eq!(run("ref:refs/heads/main"), item::Outcome::Unchanged);
    assert_eq!(f.pass(), None);
}
