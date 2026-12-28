//! Authentication, routing, and durable receipt metadata for GitHub deliveries.
use crate::{github, mirror, App, Error};
use diesel::prelude::*;
use diesel::sql_types::{Nullable, Text, Uuid as SqlUuid};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::Arc;
use uuid::Uuid;
use vcsstar_db::schema::credentials;

pub fn body_key(body: &[u8]) -> String {
    hex::encode(Sha256::digest(body))
}

const EVENTS: &[(&str, &[&str])] = &[
    ("push", &["ref", "before", "after"]),
    ("pull_request", &["pull_request"]),
    ("pull_request_review", &["pull_request", "review"]),
    ("pull_request_review_comment", &["pull_request", "comment"]),
    ("issue_comment", &["issue", "comment"]),
    ("issues", &["issue"]),
    ("check_run", &["check_run"]),
    ("status", &["sha", "context", "state"]),
    ("ping", &["zen", "hook_id"]),
];
pub fn supported(event: &str) -> bool {
    event == "label" || EVENTS.iter().any(|(name, _)| *name == event)
}

// These are the distinctive top-level fields of the events we consume.
// Require an exact combination so overlapping request and comment events
// cannot select a different reader. Optional null fields are absent.
pub fn classify(body: &Value) -> Option<&'static str> {
    const MARKERS: &[&str] = &[
        "ref",
        "before",
        "after",
        "pull_request",
        "review",
        "comment",
        "issue",
        "sha",
        "context",
        "state",
        "check_run",
        "thread",
        "check_suite",
        "zen",
        "hook_id",
    ];
    let has = |k: &str| body.get(k).is_some_and(|v| !v.is_null());
    // A label definition event has no other marker. Request and issue
    // events with a `label` field are `pull_request` and `issues`.
    if has("label") && body["action"].is_string() && MARKERS.iter().all(|key| !has(key)) {
        return Some("label");
    }
    EVENTS.iter().find_map(|(event, required)| {
        let synchronize = *event == "pull_request" && body["action"] == "synchronize";
        let matches = MARKERS.iter().all(|key| {
            (synchronize && matches!(*key, "before" | "after"))
                || has(key) == required.contains(key)
        });
        (matches && (matches!(*event, "push" | "ping" | "status") || body["action"].is_string()))
            .then_some(*event)
    })
}

#[derive(QueryableByName)]
pub struct Target {
    #[diesel(sql_type=SqlUuid)]
    pub repo_id: Uuid,
    #[diesel(sql_type=SqlUuid)]
    pub org_id: Uuid,
    /// In a personal organization: a delivery of an instance App does not
    /// go there.
    #[diesel(sql_type=diesel::sql_types::Bool)]
    pub personal: bool,
    #[diesel(sql_type=Text)]
    name: String,
}

const TARGETS: &str = "SELECT r.id AS repo_id,r.org_id,o.personal_identity_id IS NOT NULL AS personal,lower(m.github_repo) AS name FROM mirror_state m JOIN repos r ON r.id=m.repo_id JOIN orgs o ON o.id=r.org_id WHERE m.provider='github'
 UNION SELECT r.id,r.org_id,o.personal_identity_id IS NOT NULL,lower(c.project) FROM sync_connections c JOIN repos r ON r.id=c.repo_id JOIN orgs o ON o.id=r.org_id WHERE c.provider='github'";

pub fn target(conn: &mut PgConnection, name: &str) -> Result<Option<Target>, Error> {
    let mut rows = diesel::sql_query(format!(
        "SELECT * FROM ({TARGETS}) t WHERE name=lower($1) LIMIT 2"
    ))
    .bind::<Text, _>(name)
    .load::<Target>(conn)?;
    if rows.len() > 1 {
        return Err(Error::invalid("ambiguous GitHub mirror mapping"));
    }
    Ok(rows.pop())
}

struct Scope {
    repo: Uuid,
    org: Uuid,
    keys: Vec<Arc<str>>,
}
pub struct Secrets(HashMap<String, Scope>);

impl Secrets {
    pub fn load(app: &App) -> Result<Self, Error> {
        let mut conn = app.conn()?;
        conn.build_transaction()
            .read_only()
            .repeatable_read()
            .run(|conn| Self::read(app, conn))
    }
    fn read(app: &App, conn: &mut PgConnection) -> Result<Self, Error> {
        let rows = credentials::table
            .filter(credentials::provider.eq("github"))
            .filter(credentials::host.eq("github.com"))
            .filter(credentials::enabled.eq(true))
            .filter(credentials::purpose.eq("webhook_inbound"))
            .select(mirror::CredentialRow::as_select())
            .load::<mirror::CredentialRow>(conn)?;
        let mut sets: HashMap<(Uuid, Option<Uuid>), Vec<Arc<str>>> = HashMap::new();
        for row in rows {
            let secret = mirror::cred::value(app, &row)?;
            if secret.is_empty() {
                return Err(Error::invalid("empty webhook credential"));
            }
            sets.entry((row.org_id, row.repo_id))
                .or_default()
                .push(secret.into());
        }
        let mut targets = HashMap::new();
        for target in diesel::sql_query(TARGETS).load::<Target>(conn)? {
            if let Some(keys) = sets
                .get(&(target.org_id, Some(target.repo_id)))
                .or_else(|| sets.get(&(target.org_id, None)))
            {
                targets.insert(
                    target.name,
                    Scope {
                        repo: target.repo_id,
                        org: target.org_id,
                        keys: keys.clone(),
                    },
                );
            }
        }
        Ok(Self(targets))
    }
    pub fn verify(&self, name: &str, body: &[u8], sig: &str) -> Option<(Uuid, Uuid)> {
        let scope = self.0.get(&name.to_ascii_lowercase())?;
        scope
            .keys
            .iter()
            .any(|s| github::verify_webhook_signature(s.as_bytes(), body, sig))
            .then_some((scope.repo, scope.org))
    }
}

pub fn insert_receipt(
    conn: &mut PgConnection,
    delivery: &str,
    digest: &str,
    repo: Option<Uuid>,
    project: &str,
    event: &str,
) -> Result<bool, Error> {
    Ok(diesel::sql_query("INSERT INTO github_deliveries(delivery_id,body_sha256,repo_id,project,event) VALUES ($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING")
       .bind::<Text,_>(delivery).bind::<Text,_>(digest).bind::<Nullable<SqlUuid>,_>(repo)
       .bind::<Text,_>(project).bind::<Text,_>(event).execute(conn)?==1)
}

/// Reserve one submission in the caller's transaction. An operator can
/// authorize a new generation of the same failed delivery for redelivery.
pub fn reserve(
    conn: &mut PgConnection,
    delivery: &str,
    hash: &str,
    repo: Uuid,
    project: &str,
    event: &str,
) -> Result<Option<i32>, Error> {
    if insert_receipt(conn, delivery, hash, Some(repo), project, event)? {
        return Ok(Some(0));
    }
    #[derive(QueryableByName)]
    struct Retry {
        #[diesel(sql_type=diesel::sql_types::Integer)]
        generation: i32,
    }
    let retry = diesel::sql_query(
        "UPDATE github_deliveries SET state='pending', attempts=0
         WHERE delivery_id=$1 AND body_sha256=$2 AND repo_id=$3 AND state='redeliver'
         RETURNING generation",
    )
    .bind::<Text, _>(delivery)
    .bind::<Text, _>(hash)
    .bind::<SqlUuid, _>(repo)
    .get_result::<Retry>(conn)
    .optional()?;
    Ok(retry.map(|r| r.generation))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn classify_supported_payloads_and_reject_ambiguous_fields() {
        let request = json!({"action":"opened","number":1,"pull_request":{"id":1}});
        let mut payload = request.clone();
        assert_eq!(classify(&payload), Some("pull_request"));
        payload["review"] = json!({"id":2});
        assert_eq!(classify(&payload), Some("pull_request_review"));
        payload["comment"] = json!({"id":3});
        assert_eq!(classify(&payload), None);
        payload["review"] = Value::Null;
        assert_eq!(classify(&payload), Some("pull_request_review_comment"));
        payload["pull_request"] = Value::Null;
        payload["issue"] = json!({"id":4});
        assert_eq!(classify(&payload), Some("issue_comment"));
        let mut sync = request;
        sync["action"] = json!("synchronize");
        sync["before"] = json!("a");
        sync["after"] = json!("b");
        assert_eq!(classify(&sync), Some("pull_request"));
        assert_eq!(
            classify(&json!({"before":"a","after":"b","ref":"refs/heads/main"})),
            Some("push")
        );
        assert_eq!(
            classify(&json!({"sha":"a","state":"success","context":"build"})),
            Some("status")
        );
        assert_eq!(
            classify(&json!({"action":"completed","check_run":{"id":1}})),
            Some("check_run")
        );
        assert_eq!(classify(&json!({"zen":"hello","hook_id":1})), Some("ping"));
        assert_eq!(
            classify(&json!({"action":"opened","issue":{"number":3}})),
            Some("issues")
        );
        assert_eq!(
            classify(&json!({"action":"labeled","issue":{"number":3},"label":{"id":9}})),
            Some("issues")
        );
        assert_eq!(
            classify(&json!({"action":"labeled","pull_request":{"id":1},"label":{"id":9}})),
            Some("pull_request")
        );
        assert_eq!(
            classify(&json!({"action":"edited","label":{"id":9,"name":"bug"}})),
            Some("label")
        );
        assert_eq!(classify(&json!({"action":"edited","repository":{}})), None);
        assert!(supported("label") && supported("issues"));
    }
    #[test]
    fn scoped_keys_and_current_mapping_are_independent() {
        let Ok(url) = std::env::var("DATABASE_URL") else {
            return;
        };
        let db = vcsstar_db::pool(&url, 2).unwrap();
        vcsstar_db::run_migrations(&mut db.get().unwrap()).unwrap();
        let app = App::new(crate::Config::from_env().unwrap(), db);
        let mut conn = app.conn().unwrap();
        conn.test_transaction::<_,Error,_>(|conn|{
            let org=Uuid::new_v4(); let repo=Uuid::new_v4();
            let name=format!("Org/{repo}");
            diesel::sql_query("INSERT INTO orgs(id,name) VALUES($1,$1::text)").bind::<SqlUuid,_>(org).execute(conn)?;
            diesel::sql_query("INSERT INTO repos(id,org_id,name,visibility,vcs_type,default_branch) VALUES($1,$2,'fixture','private','git','main')")
                .bind::<SqlUuid,_>(repo).bind::<SqlUuid,_>(org).execute(conn)?;
            diesel::sql_query("INSERT INTO mirror_state(repo_id,github_repo) VALUES($1,$2)").bind::<SqlUuid,_>(repo).bind::<Text,_>(&name).execute(conn)?;
            std::env::set_var("VCSSTAR_TEST_RECEIVER_SECRET","It's a Secret to Everybody");
            diesel::sql_query("INSERT INTO credentials(id,org_id,provider,host,purpose,auth_method,secret_ref) VALUES(gen_random_uuid(),$1,'github','github.com','webhook_inbound','pat','env:VCSSTAR_TEST_RECEIVER_SECRET')")
                .bind::<SqlUuid,_>(org).execute(conn)?;
            let snapshot=Secrets::read(&app,conn)?;
            let sig="sha256=757107ea0eb2509fc211221cce984b8a37570b6d7586c22c46f4379c8b043e17";
            assert_eq!(snapshot.verify(&name.to_uppercase(),b"Hello, World!",sig),Some((repo,org)));
            assert_eq!(target(conn,&name.to_lowercase())?.unwrap().repo_id,repo);
            diesel::sql_query("DELETE FROM mirror_state WHERE repo_id=$1").bind::<SqlUuid,_>(repo).execute(conn)?;
            assert!(target(conn,&name)?.is_none());
            assert!(snapshot.verify("absent/fixture",b"Hello, World!",sig).is_none());
            Ok(())
        });
    }

    #[test]
    fn digest_identifies_the_signed_bytes() {
        assert_ne!(body_key(br#"{"x":1}"#), body_key(br#"{ "x": 1 }"#));
    }
}
