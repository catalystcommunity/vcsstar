//! Connection sync tasks share the mirror-worker role.
use crate::queue::Queue;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use vcsstar_core::{star::engine, App};

pub fn run(app: App, stop: Arc<AtomicBool>, prefer_requested: bool) -> anyhow::Result<()> {
    while !stop.load(Ordering::SeqCst) {
        match engine::run_due(&app, prefer_requested) {
            Ok(true) => continue,
            Ok(false) => {}
            Err(e) => tracing::warn!(error=%e,"connection sync failed"),
        }
        crate::pause(&stop, Duration::from_secs(2));
    }
    Ok(())
}

/// Per-object sync: claim export tasks (`sync:item`) and webhook tasks
/// (`sync:webhook`) by priority, run one, and complete or park it.
pub fn run_items(app: App, stop: Arc<AtomicBool>) -> anyhow::Result<()> {
    use vcsstar_core::star::item;
    let queues = vec![
        item::ITEM_QUEUE.to_string(),
        item::WEBHOOK_QUEUE.to_string(),
    ];
    let mut queue: Option<Queue> = None;
    while !stop.load(Ordering::SeqCst) {
        if queue.is_none() {
            match Queue::connect(&app.config) {
                Ok(q) => queue = Some(q),
                Err(e) => {
                    tracing::warn!(error=%e,"sync object queue unavailable");
                    crate::pause(&stop, Duration::from_secs(5));
                    continue;
                }
            }
        }
        let q = queue.as_ref().expect("connected");
        match q.claim(&queues, ITEM_LEASE) {
            Ok(Some(claimed)) => {
                if let Err(e) = handle_item(&app, q, &claimed) {
                    tracing::warn!(error=%e,"sync object task failed");
                    queue = None;
                }
                continue;
            }
            Ok(None) => {}
            Err(e) => {
                tracing::warn!(error=%e,"sync object claim failed; reconnecting");
                queue = None;
            }
        }
        crate::pause(&stop, Duration::from_secs(1));
    }
    Ok(())
}

const ITEM_LEASE: Duration = Duration::from_secs(600);

fn handle_item(app: &App, q: &Queue, claimed: &crate::queue::Claimed) -> anyhow::Result<()> {
    use vcsstar_core::star::item::{self, Outcome};
    let label = if claimed.queue == item::WEBHOOK_QUEUE {
        "webhook"
    } else {
        "item"
    };
    let Some(mut task) = item::decode(&claimed.payload) else {
        q.complete(claimed)?;
        return Ok(());
    };
    let outcome = match item::run(app, &task) {
        Ok(outcome) => outcome,
        Err(e) if task.attempt + 1 >= item::MAX_ATTEMPTS => {
            tracing::warn!(connection=%task.connection_id, key=?task.key, error=%e.message, "sync object failed; requesting a pass");
            let mut conn = app.conn()?;
            vcsstar_core::star::store::wake_connection(&mut conn, task.connection_id)?;
            Outcome::DeferredFull(e.message)
        }
        Err(e) => {
            tracing::info!(connection=%task.connection_id, key=?task.key, error=%e.message, "sync object will retry");
            Outcome::Retry(Duration::from_secs(2u64 << task.attempt.min(6)))
        }
    };
    match outcome {
        Outcome::Retry(delay) => {
            task.attempt += 1;
            vcsstar_core::metrics::sync_item(label, "retry");
            q.park_with(claimed, delay, item::encode(&task), item::RETRY_PRIORITY)?;
        }
        other => {
            vcsstar_core::metrics::sync_item(
                label,
                match other {
                    Outcome::Synced => "synced",
                    Outcome::Unchanged => "unchanged",
                    Outcome::Waiting(_) => "waiting",
                    _ => "deferred",
                },
            );
            q.complete(claimed)?;
        }
    }
    Ok(())
}

// Older releases queued polls and authenticated webhook bodies together.
// The connection row already covers each poll. Preserve webhook bodies
// before acknowledging them, without waiting for a full repository pass.
pub fn drain_legacy(app: App, stop: Arc<AtomicBool>) -> anyhow::Result<()> {
    let mut queue = None;
    let mut scheduled = Instant::now() - Duration::from_secs(60);
    while !stop.load(Ordering::SeqCst) {
        if scheduled.elapsed() >= Duration::from_secs(10) {
            if let Err(e) = app
                .conn()
                .and_then(|mut conn| engine::adopt_legacy(&app, &mut conn, None))
            {
                tracing::warn!(error=%e,"legacy connection adoption failed");
            }
            scheduled = Instant::now();
        }
        if queue.is_none() {
            match Queue::connect(&app.config) {
                Ok(q) => queue = Some(q),
                Err(e) => {
                    tracing::warn!(error=%e,"connection queue unavailable");
                    crate::pause(&stop, Duration::from_secs(5));
                    continue;
                }
            }
        }
        let q = queue.as_ref().expect("connected");
        match q.claim(&[engine::QUEUE.into()], Duration::from_secs(1800)) {
            Ok(Some(claimed)) => {
                let result = match crate::decode::<engine::Task>(&claimed.payload) {
                    None => q.complete(&claimed),
                    Some(task) => match engine::receive_legacy(&app, &task) {
                        Ok(()) => q.complete(&claimed),
                        Err(e) => {
                            tracing::warn!(connection=%task.connection_id,error=%e,"legacy sync notification failed");
                            q.park(&claimed, Duration::from_secs(60))
                        }
                    },
                };
                if let Err(e) = result {
                    tracing::warn!(error=%e,"connection task acknowledgement failed; reconnecting");
                    queue = None;
                }
            }
            Ok(None) => crate::pause(&stop, Duration::from_secs(2)),
            Err(e) => {
                tracing::warn!(error=%e,"connection claim failed");
                queue = None;
                crate::pause(&stop, Duration::from_secs(3));
            }
        }
    }
    Ok(())
}
