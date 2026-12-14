//! Repository merge methods, organization defaults for new repositories,
//! and the trailer block of merged commits. Needs PostgreSQL.
use diesel::prelude::*;
use vcsstar_core::{
    principal::{self, CredentialKind, Principal, ReqCtx},
    services::{orgs, prs, repos},
    App, Code, Config,
};
use vcsstar_db::{
    models::{Identity, NewIdentity},
    schema::{branch_protections, identities},
};
use vcsstar_store::refs::{self, RefUpdate};
use vcsstar_transport::Peer;
use vcsstar_types as t;
use vcsstar_vcs::RevId;

fn wire() -> t::Ctx {
    t::Ctx {
        request_id: "test".into(),
        deadline_ms: None,
        contract_version: None,
        contract_digest: None,
    }
}
fn ctx(p: &Principal) -> ReqCtx {
    ReqCtx {
        request_id: "test".into(),
        principal: Some(p.clone()),
        peer: Peer::default(),
    }
}
fn setup() -> Option<(App, tempfile::TempDir, Principal)> {
    let url = std::env::var("DATABASE_URL").ok()?;
    std::env::set_var("VCSSTAR__DATABASE_URL", &url);
    let tmp = tempfile::tempdir().unwrap();
    let mut config = Config::from_env().unwrap();
    config.repo_cache_dir = tmp.path().join("cache");
    config.hook_socket = tmp.path().join("hook.sock");
    config.instance_admins = vec![];
    let db = vcsstar_db::pool(&url, 4).unwrap();
    vcsstar_db::run_migrations(&mut db.get().unwrap()).unwrap();
    let app = App::new(config, db);
    let i: Identity = diesel::insert_into(identities::table)
        .values(NewIdentity {
            id: uuid::Uuid::now_v7(),
            lk_user_id: uuid::Uuid::now_v7(),
            lk_domain: "test.invalid",
            handle: "merger",
            display_name: None,
            email: None,
            email_verified: false,
        })
        .returning(Identity::as_returning())
        .get_result(&mut app.conn().unwrap())
        .unwrap();
    let admin = Principal {
        identity: i,
        scopes: vec!["*".into()],
        kind: CredentialKind::Session,
        acting_via: None,
        credential_id: None,
        expires_at: None,
        instance_role: Some(principal::InstanceRole::Admin),
    };
    Some((app, tmp, admin))
}
fn git(dir: &std::path::Path, args: &[&str], input: Option<&str>) -> String {
    use std::io::Write;
    let mut c = std::process::Command::new("git");
    c.arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = c.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.unwrap_or("").as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().into()
}
fn new_repo(app: &App, actor: &ReqCtx, org: &str, name: &str) -> t::Repo {
    repos::create(
        app,
        actor,
        t::CreateRepoRequest {
            sync_to_github: None,
            ctx: wire(),
            org: org.into(),
            name: name.into(),
            vcs_type: None,
            visibility: Some("public".into()),
            default_branch: None,
            description: None,
        },
    )
    .unwrap()
}
fn update_org(
    org: &str,
    kinds: Option<Vec<String>>,
    approvals: Option<u64>,
) -> t::UpdateOrgRequest {
    t::UpdateOrgRequest {
        ctx: wire(),
        org: org.into(),
        display_name: None,
        github_owner: None,
        default_merge_kinds: kinds,
        default_required_approvals: approvals,
    }
}

#[test]
fn repository_merge_kinds_apply_to_every_target_and_overrides_do_not_skip_them() {
    let Some((app, _tmp, admin)) = setup() else {
        eprintln!("DATABASE_URL unset; skipping");
        return;
    };
    let actor = ctx(&admin);
    let org = format!("mk{}", uuid::Uuid::now_v7().simple());
    orgs::create(
        &app,
        &actor,
        t::CreateOrgRequest {
            ctx: wire(),
            name: org.clone(),
            display_name: None,
            github_owner: None,
        },
    )
    .unwrap();
    // A repository made before the defaults keeps its settings.
    let before = new_repo(&app, &actor, &org, "before");
    assert_eq!(before.allowed_merge_kinds, Some(vec![]));

    assert_eq!(
        orgs::update(
            &app,
            &actor,
            update_org(&org, Some(vec!["bogus".into()]), None)
        )
        .unwrap_err()
        .code,
        Code::InvalidArgument
    );
    assert_eq!(
        orgs::update(&app, &actor, update_org(&org, None, Some(101)))
            .unwrap_err()
            .code,
        Code::InvalidArgument
    );
    let o = orgs::update(
        &app,
        &actor,
        update_org(&org, Some(vec!["rebase".into(), "rebase".into()]), Some(0)),
    )
    .unwrap();
    assert_eq!(o.default_merge_kinds, Some(vec!["rebase".to_string()]));
    assert_eq!(o.default_required_approvals, Some(0));

    let repo = new_repo(&app, &actor, &org, "r");
    assert_eq!(repo.allowed_merge_kinds, Some(vec!["rebase".to_string()]));
    let r = t::RepoRef {
        instance: None,
        org: org.clone(),
        name: "r".into(),
    };
    let rules = repos::list_protections(
        &app,
        &actor,
        t::GetRepoRequest {
            ctx: wire(),
            repo: r.clone(),
        },
    )
    .unwrap();
    assert!(!rules.protections.is_empty());
    assert!(rules.protections.iter().all(|p| p.required_approvals == 0));
    let older = repos::list_protections(
        &app,
        &actor,
        t::GetRepoRequest {
            ctx: wire(),
            repo: t::RepoRef {
                instance: None,
                org: org.clone(),
                name: "before".into(),
            },
        },
    )
    .unwrap();
    assert!(older.protections.iter().all(|p| p.required_approvals == 1));

    // History: main, a topic for main, and a nested topic branch as a
    // target with its own topic. The commit ends with a trailer block.
    let mut conn = app.conn().unwrap();
    let (_o, row, _) =
        vcsstar_core::authz::load_repo_visible(&app, &mut conn, &actor, &r.org, &r.name).unwrap();
    let dir = vcsstar_core::vcs::hydrate(&app, &mut conn, &row).unwrap();
    let tree = git(&dir, &["mktree"], None);
    let base = git(&dir, &["commit-tree", &tree, "-m", "main"], None);
    let a_blob = git(&dir, &["hash-object", "-w", "--stdin"], Some("a\n"));
    let a_tree = git(
        &dir,
        &["mktree"],
        Some(&format!("100644 blob {a_blob}\ta.txt\n")),
    );
    let msg = "Add a\n\nBody.\n\nCo-authored-by: A <a@example.local>\nSigned-off-by: B <b@example.local>\n";
    let topic = git(
        &dir,
        &["commit-tree", &a_tree, "-p", &base, "-F", "-"],
        Some(msg),
    );
    let b_blob = git(&dir, &["hash-object", "-w", "--stdin"], Some("b\n"));
    let b_tree = git(
        &dir,
        &["mktree"],
        Some(&format!("100644 blob {b_blob}\tb.txt\n")),
    );
    let nested = git(
        &dir,
        &["commit-tree", &b_tree, "-p", &base, "-m", "Add b"],
        None,
    );
    let updates: Vec<_> = [
        ("main", &base),
        ("topic", &topic),
        ("team/release/x", &base),
        ("nested", &nested),
    ]
    .into_iter()
    .map(|(branch, sha)| RefUpdate {
        name: format!("refs/heads/{branch}"),
        old: None,
        new: Some(RevId(sha.clone())),
    })
    .collect();
    refs::apply(&mut conn, row.id, &updates, Some(admin.identity.id)).unwrap();
    drop(conn);

    let open = |head: &str, base_ref: &str| {
        prs::open(
            &app,
            &actor,
            t::OpenPrRequest {
                draft: None,
                ctx: wire(),
                repo: r.clone(),
                title: head.into(),
                body: None,
                base_ref: base_ref.into(),
                head: t::PrHead {
                    repo: r.clone(),
                    r#ref: head.into(),
                },
            },
        )
        .unwrap()
    };
    let merge = |pr: &t::PullRequest, kind: &str| {
        prs::merge(
            &app,
            &actor,
            t::MergeRequest {
                ctx: wire(),
                repo: r.clone(),
                number: pr.number,
                merge_kind: kind.into(),
                expected_head_sha: pr.head_sha.clone(),
                message: None,
            },
        )
    };
    let get = |pr: &t::PullRequest| {
        prs::get(
            &app,
            &actor,
            t::PrRef {
                ctx: wire(),
                repo: r.clone(),
                number: pr.number,
            },
        )
        .unwrap()
    };
    let to_main = open("topic", "main");
    let to_nested = open("nested", "team/release/x");
    assert_eq!(
        get(&to_main).allowed_merge_kinds,
        Some(vec!["rebase".to_string()])
    );
    assert_eq!(
        get(&to_nested).allowed_merge_kinds,
        Some(vec!["rebase".to_string()])
    );

    // An override account on every branch rule still cannot skip the
    // repository's methods.
    diesel::update(branch_protections::table.filter(branch_protections::repo_id.eq(row.id)))
        .set(branch_protections::override_accounts.eq(vec![Some(admin.key())]))
        .execute(&mut app.conn().unwrap())
        .unwrap();
    for pr in [&to_main, &to_nested] {
        for kind in ["squash", "merge"] {
            let e = merge(pr, kind).unwrap_err();
            assert_eq!(e.code, Code::PreconditionFailed, "{kind}: {}", e.message);
            assert!(
                e.message.contains("not allowed in this repository"),
                "{}",
                e.message
            );
        }
    }
    let merged = merge(&to_main, "rebase").unwrap();
    assert_eq!(merged.pull_request.state, "merged");
    assert_eq!(
        merge(&to_nested, "rebase").unwrap().pull_request.state,
        "merged"
    );

    // The rebased commit keeps its trailer block and the VcsStar trailers
    // join it.
    let commit = merged.merged_commit.clone();
    let mut conn = app.conn().unwrap();
    let dir = vcsstar_core::vcs::hydrate(&app, &mut conn, &row).unwrap();
    let body = git(&dir, &["log", "-1", "--format=%B", &commit], None);
    let parsed = git(&dir, &["interpret-trailers", "--parse"], Some(&body));
    let keys: Vec<&str> = parsed
        .lines()
        .map(|l| l.split(':').next().unwrap())
        .collect();
    assert_eq!(
        &keys[..3],
        &["Co-authored-by", "Signed-off-by", "Vcsstar-Original-Commit"],
        "{body}"
    );
    assert!(keys.contains(&"Vcsstar-Pull-Request"), "{body}");
    drop(conn);

    // An empty list accepts every method again; the defaults do not touch
    // an existing repository.
    let cleared = repos::update(
        &app,
        &actor,
        t::UpdateRepoRequest {
            ctx: wire(),
            repo: r.clone(),
            description: None,
            default_branch: None,
            visibility: None,
            archived: None,
            new_name: None,
            pr_base_follows_branch: None,
            allowed_merge_kinds: Some(vec![]),
        },
    )
    .unwrap();
    assert_eq!(cleared.allowed_merge_kinds, Some(vec![]));
    assert_eq!(
        repos::update(
            &app,
            &actor,
            t::UpdateRepoRequest {
                ctx: wire(),
                repo: r.clone(),
                description: None,
                default_branch: None,
                visibility: None,
                archived: None,
                new_name: None,
                pr_base_follows_branch: None,
                allowed_merge_kinds: Some(vec!["fast-forward".into()]),
            },
        )
        .unwrap_err()
        .code,
        Code::InvalidArgument
    );
}
