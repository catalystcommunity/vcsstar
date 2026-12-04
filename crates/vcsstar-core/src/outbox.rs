//! Transactional outbox writer. Call inside the same transaction as the
//! state change the event describes.

use diesel::prelude::*;
use vcsstar_db::models::NewEvent;
use vcsstar_db::schema::events;
use vcsstar_types::{encode_event, Event, EventPayload, Identity, RepoRef};

use crate::{now_ms, Error};

thread_local! {
    static ORIGIN: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// Run `f` with every event it emits on this thread stamped with
/// `origin`. The ingest worker wraps the application of one GitHub
/// delivery in `with_origin("github", ..)`: whatever rows and events that
/// produces came from GitHub, whoever the actor is, and the dispatcher
/// must not mirror them back.
pub fn with_origin<T>(origin: &str, f: impl FnOnce() -> T) -> T {
    let previous = ORIGIN.with(|o| o.replace(Some(origin.to_string())));
    struct Reset(Option<String>);
    impl Drop for Reset {
        fn drop(&mut self) {
            let p = self.0.take();
            ORIGIN.with(|o| *o.borrow_mut() = p);
        }
    }
    let _reset = Reset(previous);
    f()
}

/// The origin events emitted on this thread carry right now.
pub fn current_origin() -> Option<String> {
    ORIGIN.with(|o| o.borrow().clone())
}

pub struct Emit<'a> {
    pub lane: String,
    pub kind: &'a str,
    pub repo_id: Option<uuid::Uuid>,
    pub org_id: Option<uuid::Uuid>,
    pub actor_id: Option<uuid::Uuid>,
    pub actor: Option<Identity>,
    pub repo: Option<RepoRef>,
    pub org: Option<String>,
    pub subject: Option<String>,
    pub payload: EventPayload,
}

pub fn lane_for_repo(org: &str, repo: &str) -> String {
    format!("{org}/{repo}")
}

pub fn lane_for_org(org: &str) -> String {
    org.to_string()
}

/// Append one event. Returns the per-lane sequence.
pub fn emit(conn: &mut PgConnection, mut e: Emit<'_>) -> Result<i64, Error> {
    match (e.repo_id, &mut e.payload) {
        (Some(repo_id), EventPayload::Variant2(p)) => {
            crate::services::prs::complete_payload(conn, repo_id, p)?
        }
        (Some(repo_id), EventPayload::Variant8(p)) => {
            crate::services::issues::complete_payload(conn, repo_id, p)?
        }
        _ => {}
    }
    let seq = vcsstar_db::next_lane_seq(conn, &e.lane)?;
    let event = Event {
        lane: e.lane.clone(),
        seq: seq as u64,
        kind: e.kind.to_string(),
        actor: e.actor,
        repo: e.repo,
        org: e.org,
        subject: e.subject.clone(),
        at: now_ms(),
        payload: e.payload,
    };
    let origin = current_origin();
    let row = NewEvent {
        lane: &e.lane,
        seq,
        repo_id: e.repo_id,
        org_id: e.org_id,
        kind: e.kind,
        actor: e.actor_id,
        subject: e.subject.as_deref(),
        payload_cbor: encode_event(&event).map_err(Error::internal)?,
        origin: origin.as_deref(),
    };
    diesel::insert_into(events::table)
        .values(&row)
        .execute(conn)?;
    if let Some(repo_id) = e.repo_id {
        // A change that a connection imported must not wake that same
        // connection: its pass already holds the result. Other connections
        // still receive the change. The dispatcher sends a change that
        // `star::item` can export as per-object tasks, so such an event
        // does not request a full pass.
        let source = origin
            .as_deref()
            .and_then(|o| uuid::Uuid::parse_str(o).ok());
        if !crate::star::item::covered(e.kind) {
            crate::star::store::wake_except(conn, repo_id, source)?;
        }
    }
    Ok(seq)
}

#[cfg(test)]
mod tests {
    use super::{current_origin, with_origin};

    #[test]
    fn origin_is_scoped_to_the_closure() {
        assert_eq!(current_origin(), None);
        let inner = with_origin("github", || {
            assert_eq!(current_origin(), Some("github".into()));
            with_origin("peer", current_origin)
        });
        assert_eq!(inner, Some("peer".into()));
        assert_eq!(current_origin(), None);
    }
    #[test]
    fn owned_origin_is_restored_after_a_panic() {
        let connection_id = uuid::Uuid::now_v7().to_string();
        let result = std::panic::catch_unwind(|| {
            with_origin(&connection_id, || {
                assert_eq!(current_origin().as_deref(), Some(connection_id.as_str()));
                panic!("rollback");
            })
        });
        assert!(result.is_err());
        assert_eq!(current_origin(), None);
    }
}
