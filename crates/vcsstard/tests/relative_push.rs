//! A successful smart HTTP push must update the durable ref, including on
//! a node with a cache directory created by a previous server version.
use diesel::prelude::*;
use diesel::sql_types::{Text, Uuid as SqlUuid};
use std::{
    net::{TcpListener, TcpStream},
    process::{Child, Command, Stdio},
    thread,
    time::Duration,
};
use uuid::Uuid;

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn smart_http_push_repairs_cached_settings_and_commits_ref() {
    let Ok(database) = std::env::var("DATABASE_URL") else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let user = format!("{}@test.local", Uuid::new_v4());
    let org = format!("push{}", Uuid::new_v4().simple());
    let repo = Uuid::new_v4();
    let addr = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let server = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_vcsstard"));
        cmd.current_dir(tmp.path())
            .env("RUST_LOG", "warn")
            .env("VCSSTAR__DATABASE_URL", &database)
            .env("VCSSTAR__INSTANCE_ADMINS", &user)
            .env("VCSSTAR__REPO_CACHE_DIR", "cache")
            .env("VCSSTAR__HOOK_SOCKET", "hooks.sock")
            .env("VCSSTAR__CACHE_WARM", "false")
            .env("VCSSTAR__LISTEN_HTTP", addr.to_string())
            .env("VCSSTAR__LISTEN_RPC", "127.0.0.1:0")
            .env_remove("VCSSTAR__OBJECT_STORE_ENDPOINT");
        cmd
    };
    let token = server()
        .args(["bootstrap-token", "--identity", &user, "--scopes", "*"])
        .output()
        .unwrap();
    assert!(
        token.status.success(),
        "{}",
        String::from_utf8_lossy(&token.stderr)
    );
    let token = String::from_utf8(token.stdout).unwrap();
    let mut conn = PgConnection::establish(&database).unwrap();
    diesel::sql_query("WITH org AS (INSERT INTO orgs(id,name) VALUES($1,$2) RETURNING id)
        INSERT INTO repos(id,org_id,name,visibility,vcs_type,default_branch) SELECT $3,id,'test','private','git','main' FROM org")
        .bind::<SqlUuid,_>(Uuid::new_v4()).bind::<Text,_>(&org).bind::<SqlUuid,_>(repo).execute(&mut conn).unwrap();
    let _server = Server(
        server()
            .args(["serve", "--roles", "api"])
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    for _ in 0..200 {
        if TcpStream::connect(addr).is_ok() && tmp.path().join("hooks.sock").exists() {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(tmp.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "http.extraHeader")
            .env(
                "GIT_CONFIG_VALUE_0",
                format!("Authorization: Bearer {}", token.trim()),
            )
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q", "-b", "main"]);
    let remote = format!("http://{addr}/{org}/test.git");
    for message in ["first", "second"] {
        git(&[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.org",
            "commit",
            "--allow-empty",
            "-qm",
            message,
        ]);
        git(&["push", &remote, "HEAD:refs/heads/topic"]);
        let head = git(&["rev-parse", "HEAD"]);
        assert_eq!(
            vcsstar_store::refs::get(&mut conn, repo, "refs/heads/topic")
                .unwrap()
                .unwrap()
                .0,
            head
        );
        if message == "first" {
            let store = vcsstar_store::LocalStore::new(
                tmp.path().join("cache"),
                std::sync::Arc::new(vcsstar_vcs::GitBackend::default()),
            );
            let config = store.repo_dir(repo);
            git(&[
                "-C",
                config.to_str().unwrap(),
                "config",
                "core.hooksPath",
                "old/relative/hooks",
            ]);
        }
    }
}
