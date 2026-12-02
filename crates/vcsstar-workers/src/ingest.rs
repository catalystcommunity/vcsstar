//! The ingest worker role: process raw inbound items that receivers captured
//! into corndogs (`ingest:github`). A GitHub push webhook is a hint to
//! verify one ref now; nothing in its payload is applied directly. Pull
//! request, review, comment, status, and check events are mirrored into
//! vcsstar rows by `github_sync` (the payload is the source there, as the
//! REST object it carries is what GitHub would answer).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use diesel::prelude::*;
use diesel::sql_types::{Integer, Text, Uuid as SqlUuid};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use vcsstar_core::github_webhooks as hooks;
use vcsstar_core::mirror::{self, ActionPayload, ActionSpec, EventRef};
use vcsstar_core::App;
use vcsstar_db::models::{Org, Repo};
use vcsstar_db::schema::mirror_refs;
use vcsstar_db::DbConn;
const LEASE: Duration = Duration::from_secs(120);
const MAX_ATTEMPTS: u32 = 10;

use crate::queue::{Claimed, Queue};

pub const QUEUE: &str = "ingest:github";

thread_local! {
    /// Webhook bodies stored for connections in this attempt. They are
    /// submitted as per-record tasks after the database commit.
    static STORED: std::cell::RefCell<Vec<(uuid::Uuid, String)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// What the receiver captured: the raw body plus the headers that matter.
#[derive(Debug, Serialize, Deserialize)]
pub struct GithubInbound {
    pub delivery_id: String,
    #[serde(default)]
    pub attempts: u32,
    #[serde(default)]
    pub generation: i32,
    #[serde(default)]
    pub repo_id: Option<uuid::Uuid>,
    pub event: String,
    pub body: Vec<u8>,
    pub received_at_ms: i64,
}

pub fn run(app: App, stop: Arc<AtomicBool>) -> anyhow::Result<()> {
    let mut queue: Option<Queue> = None;
    let queues = vec![QUEUE.to_string()];
    while !stop.load(Ordering::SeqCst) {
        if queue.is_none() {
            match Queue::connect(&app.config) {
                Ok(q) => {
                    tracing::info!("ingest worker connected to corndogs");
                    queue = Some(q);
                }
                Err(e) => {
                    tracing::warn!(error = %e, "ingest worker cannot reach corndogs");
                    crate::pause(&stop, Duration::from_secs(5));
                    continue;
                }
            }
        }
        let mut drop_connection = false;
        {
            let q = queue.as_ref().expect("connected");
            match q.claim(&queues, LEASE) {
                Ok(Some(claimed)) => {
                    if let Err(e) = handle(&app, q, &claimed) {
                        tracing::warn!(error = %e, "ingest task failed");
                    }
                    continue;
                }
                Ok(None) => {}
                Err(e) => {
                    tracing::warn!(error = %e, "ingest claim failed; reconnecting");
                    drop_connection = true;
                }
            }
        }
        if drop_connection {
            queue = None;
        }
        crate::pause(&stop, Duration::from_secs(2));
    }
    Ok(())
}

fn handle(app: &App, q: &Queue, claimed: &Claimed) -> anyhow::Result<()> {
    let Some(mut item): Option<GithubInbound> = crate::decode(&claimed.payload) else {
        acknowledge(q.complete(claimed)?, claimed);
        return Ok(());
    };
    item.attempts = item.attempts.saturating_add(1);
    let Some(current) = q.rewrite_payload(claimed, crate::encode(&item), LEASE)? else {
        acknowledge(false, claimed);
        return Ok(());
    };
    let mut conn = app.conn()?;
    STORED.with(|s| s.borrow_mut().clear());
    let retry = conn.transaction::<_, anyhow::Error, _>(|conn| apply_attempt(app, conn, &item));
    let stored = STORED.with(|s| std::mem::take(&mut *s.borrow_mut()));
    let retry = retry?;
    // After the commit: a task names a stored body. A failed submission
    // requests a pass instead, which reads the same change.
    for (connection, digest) in stored {
        let task = vcsstar_core::star::item::Task {
            connection_id: connection,
            key: None,
            webhook: Some(digest.clone()),
            attempt: 0,
        };
        let submitted = q.submit(
            vcsstar_core::star::item::WEBHOOK_QUEUE,
            &vcsstar_core::star::item::webhook_submission_key(connection, &digest),
            vcsstar_core::star::item::encode(&task),
            vcsstar_core::star::item::WEBHOOK_PRIORITY,
        );
        if let Err(e) = submitted {
            tracing::warn!(error=%e, %connection, "webhook task submission failed; requesting a pass");
            vcsstar_core::star::store::wake_connection(&mut conn, connection)?;
        }
    }
    let held = if retry {
        q.park(
            &current,
            Duration::from_secs((60u64 << (item.attempts - 1).min(6)).min(3600)),
        )?
    } else {
        q.complete(&current)?
    };
    acknowledge(held, &current);
    Ok(())
}

fn acknowledge(held: bool, c: &Claimed) {
    if !held {
        vcsstar_core::metrics::github_ingest("queue", "lost_claim");
        tracing::warn!(task=%c.uuid,"GitHub ingest claim expired");
    }
}

// Serialize a receipt with its outcome. An expired or repeated claim sees
// the committed result before it can start work or mark a delivery failed.
fn apply_attempt(app: &App, conn: &mut DbConn, item: &GithubInbound) -> anyhow::Result<bool> {
    #[derive(QueryableByName)]
    struct Receipt {
        #[diesel(sql_type=Text)]
        state: String,
        #[diesel(sql_type=Integer)]
        generation: i32,
        #[diesel(sql_type=diesel::sql_types::Nullable<SqlUuid>)]
        repo_id: Option<uuid::Uuid>,
    }
    let hash = hooks::body_key(&item.body);
    let body: Result<serde_json::Value, _> = serde_json::from_slice(&item.body);
    let name = body
        .as_ref()
        .ok()
        .and_then(|v| v.pointer("/repository/full_name"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    hooks::insert_receipt(
        conn,
        &item.delivery_id,
        &hash,
        item.repo_id,
        name,
        &item.event,
    )?;
    let receipt = diesel::sql_query(
        "SELECT state,generation,repo_id FROM github_deliveries WHERE body_sha256=$1 AND delivery_id=$2 FOR UPDATE",
    )
    .bind::<Text, _>(&hash)
    .bind::<Text, _>(&item.delivery_id)
    .get_result::<Receipt>(conn)
    .optional()?;
    let Some(receipt) = receipt.filter(|r| r.generation == item.generation) else {
        return Ok(false);
    };
    // A queue acceptance can survive a lost database commit. Recover only
    // the generation that an operator authorized for the same receipt.
    if receipt.state == "redeliver" {
        diesel::sql_query(
            "UPDATE github_deliveries SET state='pending',attempts=0 WHERE body_sha256=$1",
        )
        .bind::<Text, _>(&hash)
        .execute(conn)?;
    } else if receipt.state != "pending" {
        return Ok(false);
    }
    if item.attempts > MAX_ATTEMPTS {
        diesel::sql_query("UPDATE github_deliveries SET state='failed',attempts=$2,first_failure_at=coalesce(first_failure_at,now()),last_failure_at=now(),last_error=coalesce(last_error,'attempt ended before its outcome was recorded') WHERE body_sha256=$1")
            .bind::<Text,_>(&hash).bind::<Integer,_>(MAX_ATTEMPTS as i32).execute(conn)?;
        vcsstar_core::metrics::github_ingest("queue", "failed");
        return Ok(false);
    }
    let result = conn.transaction::<_, anyhow::Error, _>(|conn| {
        let body = body?;
        vcsstar_core::outbox::with_origin("github", || {
            process(app, conn, item, receipt.repo_id, &body)
        })
    });
    let retry = match result {
        Ok(note) => {
            diesel::sql_query(
                "UPDATE github_deliveries SET state='succeeded',attempts=$2,resolved_at=CASE WHEN first_failure_at IS NOT NULL THEN now() END WHERE body_sha256=$1",
            )
            .bind::<Text, _>(&hash)
            .bind::<Integer, _>(item.attempts as i32)
            .execute(conn)?;
            vcsstar_core::metrics::github_ingest(
                &item.event,
                if note.starts_with("ignored") {
                    "ignored"
                } else {
                    "applied"
                },
            );
            tracing::info!(delivery=%item.delivery_id,note,"GitHub delivery processed");
            false
        }
        Err(e) => {
            let retry = item.attempts < MAX_ATTEMPTS;
            let error: String = e.to_string().chars().take(512).collect();
            diesel::sql_query("UPDATE github_deliveries SET state=$2,attempts=$3,first_failure_at=coalesce(first_failure_at,now()),last_failure_at=now(),last_error=$4 WHERE body_sha256=$1")
                .bind::<Text,_>(&hash).bind::<Text,_>(if retry{"pending"}else{"failed"}).bind::<Integer,_>(item.attempts as i32).bind::<Text,_>(&error).execute(conn)?;
            vcsstar_core::metrics::github_ingest(
                &item.event,
                if retry { "retry" } else { "failed" },
            );
            tracing::warn!(delivery=%item.delivery_id,attempts=item.attempts,retry,error,"GitHub delivery failed");
            retry
        }
    };
    Ok(retry)
}

fn process(
    app: &App,
    conn: &mut DbConn,
    item: &GithubInbound,
    captured_repo: Option<uuid::Uuid>,
    body: &serde_json::Value,
) -> anyhow::Result<String> {
    if hooks::classify(body) != Some(item.event.as_str()) {
        return Ok("ignored event shape".into());
    }
    let full = body
        .pointer("/repository/full_name")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow::anyhow!("missing GitHub repository name"))?;
    let repo_id = match captured_repo {
        Some(id) => id,
        None => match hooks::target(conn, full)? {
            Some(t) => t.repo_id,
            None => return Ok("ignored missing mirror".into()),
        },
    };
    let connections = diesel::sql_query(
        "SELECT * FROM sync_connections WHERE repo_id=$1 AND provider='github' AND lower(project)=lower($2)",
    )
    .bind::<SqlUuid, _>(repo_id)
    .bind::<Text, _>(full)
    .load::<vcsstar_core::star::store::Connection>(conn)?;
    if !connections.is_empty() {
        let mut fast = false;
        for c in connections {
            if app.config.sync_item_workers > 0
                && c.inbound_enabled
                && !c.paused
                && vcsstar_core::star::item::webhook_targets(&c, body).is_some()
            {
                let digest = vcsstar_core::star::store::archive_webhook(conn, c.id, body)?;
                STORED.with(|s| s.borrow_mut().push((c.id, digest)));
                fast = true;
            } else {
                vcsstar_core::star::store::receive_webhook(conn, c.id, body)?;
            }
        }
        return Ok(if fast {
            "connection record sync queued".into()
        } else {
            "connection sync requested".into()
        });
    }
    let Some(state) = mirror::state_for(conn, repo_id)?
        .filter(|s| s.provider == "github" && s.github_repo.eq_ignore_ascii_case(full))
    else {
        return Ok("ignored removed or remapped mirror".into());
    };
    let (org, repo) = vcsstar_core::star::local::load_repo(conn, repo_id)?;
    if item.event == "push" {
        return process_push(app, conn, &org, &repo, &state, body);
    }
    Ok(vcsstar_core::github_sync::ingest(
        app,
        conn,
        &org,
        &repo,
        &state,
        &item.event,
        body,
    )?)
}

fn process_push(
    app: &App,
    conn: &mut DbConn,
    org: &Org,
    repo: &Repo,
    state: &mirror::StateRow,
    body: &serde_json::Value,
) -> anyhow::Result<String> {
    let repo_id = repo.id;
    let r#ref = body
        .get("ref")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow::anyhow!("push payload without ref"))?;
    let after = body.get("after").and_then(|v| v.as_str()).unwrap_or("");
    let deleted = body
        .get("deleted")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let mirrored = mirror::mirrored_sha(conn, repo_id, r#ref)?;
    let github_now = if deleted { None } else { Some(after) };
    if mirrored.as_deref() == github_now {
        diesel::update(
            mirror_refs::table
                .filter(mirror_refs::repo_id.eq(repo_id))
                .filter(mirror_refs::ref_.eq(r#ref)),
        )
        .set(mirror_refs::last_verified_at.eq(OffsetDateTime::now_utc()))
        .execute(conn)?;
        return Ok(format!("{ref} verified"));
    }
    let dir = vcsstar_core::vcs::hydrate(app, conn, repo)?;
    let token = mirror::cred::token_for(app, conn, org.id, repo_id, "mirror_git_push")
        .ok()
        .map(|(_, t)| t);
    let push = mirror::note_drift(
        app,
        conn,
        org,
        repo,
        state,
        &dir,
        token.as_deref(),
        r#ref,
        github_now,
    )?;
    if !push {
        return Ok(format!("{ref} drifted; handled by mode {}", state.mode));
    }
    let spec = ActionSpec {
        kind: "git_push",
        object_key: r#ref.to_string(),
        purpose: "mirror_git_push",
        payload: ActionPayload::Push {
            r#ref: r#ref.to_string(),
        },
    };
    let ev = EventRef {
        repo_id,
        lane: &format!("{}/{}", org.name, repo.name),
        seq: 0,
        kind: "github_webhook",
        payload_cbor: &[],
    };
    let id = mirror::upsert_action(conn, &ev, &spec)?;
    mirror::submit_action(app, &org.name, &repo.name, id, 0)
        .map_err(|e| anyhow::anyhow!(e.message))?;
    Ok(format!("{ref} drifted; convergence scheduled"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_and_completed_receipts_survive_queue_reclaims() {
        let Ok(url) = std::env::var("DATABASE_URL") else {
            return;
        };
        let db = vcsstar_db::pool(&url, 2).unwrap();
        vcsstar_db::run_migrations(&mut db.get().unwrap()).unwrap();
        let app = App::new(vcsstar_core::Config::from_env().unwrap(), db);
        let mut conn = app.conn().unwrap();
        conn.test_transaction::<_,anyhow::Error,_>(|conn| {
            let id=uuid::Uuid::new_v4().to_string();
            let repo=uuid::Uuid::new_v4();
            let mut item=GithubInbound{delivery_id:id.clone(),repo_id:Some(repo),generation:0,attempts:1,event:"push".into(),
                body:serde_json::to_vec(&serde_json::json!({"ref":"r","after":"b","before":"a","fixture":id})).unwrap(),received_at_ms:0};
            let hash=hooks::body_key(&item.body);
            // A failed submission rolls its receipt back. A later submission can reserve it.
            let rolled_back = conn.transaction::<(), anyhow::Error, _>(|conn| {
                assert_eq!(hooks::reserve(conn, &id, &hash, repo, "fixture/repo", "push")?, Some(0));
                anyhow::bail!("submission unavailable")
            });
            assert!(rolled_back.is_err());
            assert_eq!(hooks::reserve(conn,&id,&hash,repo,"fixture/repo","push")?,Some(0));
            assert_eq!(hooks::reserve(conn,&id,"different",repo,"fixture/repo","push")?,None);
            assert_eq!(hooks::reserve(conn,"different",&hash,repo,"fixture/repo","push")?,None);
            assert!(apply_attempt(&app,conn,&item)?);
            item.attempts=MAX_ATTEMPTS+1;
            assert!(!apply_attempt(&app,conn,&item)?);
            #[derive(QueryableByName)]
            struct Outcome { #[diesel(sql_type=Text)] state:String, #[diesel(sql_type=Integer)] attempts:i32,
                #[diesel(sql_type=diesel::sql_types::Nullable<Text>)] last_error:Option<String> }
            let read=|c:&mut DbConn,h:&str| diesel::sql_query("SELECT state,attempts,last_error FROM github_deliveries WHERE body_sha256=$1")
                .bind::<Text,_>(h).get_result::<Outcome>(c);
            let failed=read(conn,&hash)?;
            assert_eq!(failed.state,"failed"); assert_eq!(failed.attempts,10);
            assert_eq!(failed.last_error.as_deref(),Some("missing GitHub repository name"));
            assert_eq!(hooks::reserve(conn,&id,&hash,repo,"fixture/repo","push")?,None);
            diesel::sql_query("UPDATE github_deliveries SET state='redeliver',generation=generation+1 WHERE body_sha256=$1")
                .bind::<Text,_>(&hash).execute(conn)?;
            assert_eq!(hooks::reserve(conn,&id,&hash,repo,"fixture/repo","push")?,Some(1));
            assert!(!apply_attempt(&app,conn,&item)?);
            assert_eq!(read(conn,&hash)?.state,"pending");
            item.generation=1; item.attempts=MAX_ATTEMPTS;
            assert!(!apply_attempt(&app,conn,&item)?);
            assert_eq!(read(conn,&hash)?.state,"failed");

            item.generation=0; item.attempts=1; item.delivery_id=uuid::Uuid::new_v4().to_string();
            item.body=serde_json::to_vec(&serde_json::json!({"ref":"r","before":"a","after":"b","repository":{"full_name":item.delivery_id}}))?;
            assert!(!apply_attempt(&app,conn,&item)?);
            item.attempts=MAX_ATTEMPTS+1;
            assert!(!apply_attempt(&app,conn,&item)?);
            let success=read(conn,&hooks::body_key(&item.body))?;
            assert_eq!(success.state,"succeeded"); assert_eq!(success.attempts,1);
            Ok(())
        });
    }
}
