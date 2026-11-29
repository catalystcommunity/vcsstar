//! The sweeper checks the UTC schedule independently of queue availability.
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use diesel::prelude::*;
use uuid::Uuid;
use vcsstar_core::{audit, App};
use vcsstar_db::schema::{repos, storage_audit_settings as config};

pub fn run(app: &App, stop: &AtomicBool) {
    let mut checked = None;
    thread::scope(|scope| {
        let mut active: Option<thread::ScopedJoinHandle<'_, ()>> = None;
        while !stop.load(Ordering::Relaxed) {
            if active
                .take_if(|task| task.is_finished())
                .is_some_and(|task| task.join().is_err())
            {
                tracing::error!("cold-storage audit worker panicked");
            }
            let slot = time::OffsetDateTime::now_utc().unix_timestamp() / 60;
            if checked != Some(slot) {
                match claim(app, slot) {
                    Ok(run) => {
                        checked = Some(slot);
                        if let Some((lock, multiplier)) = run {
                            active = Some(scope.spawn(move || {
                                let _lock = lock;
                                if let Err(error) = pass(app, multiplier, stop) {
                                    tracing::error!(%error, "cold-storage audit failed");
                                }
                            }));
                        }
                    }
                    Err(error) => {
                        tracing::error!(%error, "could not check cold-storage audit schedule")
                    }
                }
            }
            crate::pause(stop, Duration::from_secs(2));
        }
    });
}

/// Persist the occurrence before checking for overlap. Each replica observes
/// the same minute, but only its claimant can start or log a skipped pass.
fn claim(app: &App, slot: i64) -> anyhow::Result<Option<(PgConnection, usize)>> {
    let mut conn = app.conn()?;
    let settings = audit::settings(&mut conn)?;
    if !audit::due(&settings.schedule, slot)? {
        return Ok(None);
    }
    // A dedicated session releases its advisory lock on exit or process death.
    let mut lock = PgConnection::establish(&app.config.database_url)?;
    let acquired = claim_slot(&mut lock, &settings.schedule, slot)?;
    Ok(acquired.then_some((lock, settings.parallelism_multiplier as usize)))
}

fn claim_slot(lock: &mut PgConnection, schedule: &str, slot: i64) -> QueryResult<bool> {
    #[derive(QueryableByName)]
    struct Lock {
        #[diesel(sql_type = diesel::sql_types::Bool)]
        acquired: bool,
    }
    lock.transaction(|conn| {
        let updated = diesel::update(
            config::table
                .filter(config::schedule.eq(schedule))
                .filter(config::last_slot.is_null().or(config::last_slot.lt(slot))),
        )
        .set(config::last_slot.eq(slot))
        .execute(conn)?;
        if updated == 0 {
            return Ok(false);
        }
        let locked = diesel::sql_query("SELECT pg_try_advisory_lock(1448301395, 1) AS acquired")
            .get_result::<Lock>(conn)?
            .acquired;
        if !locked {
            tracing::error!(
                slot,
                "skipped cold-storage audit: previous pass is still running"
            );
        }
        Ok(locked)
    })
}

fn pass(app: &App, multiplier: usize, stop: &AtomicBool) -> anyhow::Result<()> {
    let app_count = app.config.github_apps.len();
    let repos = repos::table
        .select(repos::id)
        .order(repos::id)
        .load::<Uuid>(&mut app.conn()?)?;
    let workers = app_count.saturating_mul(multiplier).min(repos.len());
    anyhow::ensure!(
        repos.is_empty() || workers > 0,
        "no GitHub Apps configured: audit concurrency is zero"
    );
    tracing::info!(workers, repos = repos.len(), "starting cold-storage audit");
    let next = AtomicUsize::new(0);
    let completed = AtomicUsize::new(0);
    let failures = AtomicUsize::new(0);
    thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                while !stop.load(Ordering::Relaxed) {
                    let Some(&repo) = repos.get(next.fetch_add(1, Ordering::Relaxed)) else {
                        break;
                    };
                    if let Err(error) = audit::repository(app, repo) {
                        failures.fetch_add(1, Ordering::Relaxed);
                        tracing::error!(%repo, %error, "cold-storage repository audit failed");
                    }
                    completed.fetch_add(1, Ordering::Relaxed);
                }
            });
        }
    });
    let completed = completed.into_inner();
    let failures = failures.into_inner();
    tracing::info!(
        completed,
        failures,
        total = repos.len(),
        "finished cold-storage audit"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use diesel::connection::SimpleConnection;

    #[test]
    fn cluster_skips_an_overlap_and_consumes_the_skipped_occurrence() {
        let Ok(url) = std::env::var("DATABASE_URL") else {
            return;
        };
        let mut first = PgConnection::establish(&url).unwrap();
        let mut second = PgConnection::establish(&url).unwrap();
        let schema = format!("audit_test_{}", Uuid::now_v7().simple());
        first
            .batch_execute(&format!(
                "CREATE SCHEMA {schema}; SET search_path TO {schema}"
            ))
            .unwrap();
        second
            .batch_execute(&format!("SET search_path TO {schema}"))
            .unwrap();
        first
            .batch_execute(include_str!(
                "../../../migrations/2026112800000024_storage_audits/up.sql"
            ))
            .unwrap();
        let schedule = "0 6 * * 0";
        assert!(claim_slot(&mut first, schedule, 100).unwrap());
        assert!(!claim_slot(&mut second, schedule, 100).unwrap());
        assert!(!claim_slot(&mut second, schedule, 105).unwrap());
        drop(first);
        assert!(!claim_slot(&mut second, schedule, 105).unwrap());
        assert!(claim_slot(&mut second, schedule, 110).unwrap());
        second
            .batch_execute(&format!("DROP SCHEMA {schema} CASCADE"))
            .unwrap();
    }
}
