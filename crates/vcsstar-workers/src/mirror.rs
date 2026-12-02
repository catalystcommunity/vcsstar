//! The mirror worker role: claim one action wake-up at a time from the
//! `mirror:{org}/{repo}` queues, converge it, and schedule the periodic
//! reconcile pass (oldest `last_full_reconcile_at` first, a few per tick).
//! A second thread runs the history import (`crate::backfill`); two more
//! run repository imports (`crate::import`).

use liblinkkeys::timestamp::Rfc3339 as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use diesel::prelude::*;
use time::OffsetDateTime;
use vcsstar_core::github_health::{self as health, Lane};
use vcsstar_core::mirror::{self, Exec};
use vcsstar_core::App;
use vcsstar_db::schema::{mirror_state, orgs, repos};

use crate::queue::{Claimed, Queue};

const LEASE: Duration = Duration::from_secs(600);
/// Repositories whose pull requests are synced per pass, per node.
const PULL_SYNC_PER_PASS: i64 = 2;

pub fn run(app: App, stop: Arc<AtomicBool>) -> anyhow::Result<()> {
    // The history import runs beside the action loop, so a long import
    // never delays a push or a comment.
    let backfill = {
        let (app, stop) = (app.clone(), stop.clone());
        std::thread::Builder::new()
            .name("history-import".into())
            .spawn(move || {
                if let Err(e) = crate::backfill::run(app, stop) {
                    tracing::warn!(error = %e, "history import thread ended");
                }
            })?
    };
    // Repository imports (queue `import:github`) on their own threads, so
    // a long fetch never delays live mirror work. The first one also
    // sweeps for imports whose task was never submitted.
    let mut imports = Vec::new();
    for i in 0..crate::import::THREADS {
        let (app, stop) = (app.clone(), stop.clone());
        imports.push(
            std::thread::Builder::new()
                .name(format!("import-{i}"))
                .spawn(move || {
                    if let Err(e) = crate::import::run(app, stop, i == 0) {
                        tracing::warn!(error = %e, "import thread ended");
                    }
                })?,
        );
    }
    {
        let (app, stop) = (app.clone(), stop.clone());
        imports.push(
            std::thread::Builder::new()
                .name("connection-notifications".into())
                .spawn(move || {
                    if let Err(e) = crate::sync::drain_legacy(app, stop) {
                        tracing::warn!(error=%e,"connection notification thread ended");
                    }
                })?,
        );
    }
    // Pass workers read due connections from Postgres. Even-numbered ones
    // take the oldest due connection, so no connection waits forever;
    // odd-numbered ones take requested connections first.
    for i in 0..app.config.sync_pass_workers {
        let (app, stop) = (app.clone(), stop.clone());
        imports.push(
            std::thread::Builder::new()
                .name(format!("connection-sync-{i}"))
                .spawn(move || {
                    if let Err(e) = crate::sync::run(app, stop, i % 2 == 1) {
                        tracing::warn!(error=%e,"connection sync thread ended");
                    }
                })?,
        );
    }
    // Object workers export local changes and import webhook records.
    for i in 0..app.config.sync_item_workers {
        let (app, stop) = (app.clone(), stop.clone());
        imports.push(
            std::thread::Builder::new()
                .name(format!("sync-object-{i}"))
                .spawn(move || {
                    if let Err(e) = crate::sync::run_items(app, stop) {
                        tracing::warn!(error=%e,"sync object thread ended");
                    }
                })?,
        );
    }
    let result = run_actions(app, stop);
    let _ = backfill.join();
    for t in imports {
        let _ = t.join();
    }
    result
}

fn run_actions(app: App, stop: Arc<AtomicBool>) -> anyhow::Result<()> {
    let mut queue: Option<Queue> = None;
    let mut queues: Vec<String> = Vec::new();
    let mut refreshed = Instant::now() - Duration::from_secs(3600);
    let mut last_reconcile = Instant::now() - Duration::from_secs(3600);
    while !stop.load(Ordering::SeqCst) {
        if queue.is_none() {
            match Queue::connect(&app.config) {
                Ok(q) => {
                    tracing::info!("mirror worker connected to corndogs");
                    queue = Some(q);
                }
                Err(e) => {
                    tracing::warn!(error = %e, "mirror worker cannot reach corndogs");
                    crate::pause(&stop, Duration::from_secs(5));
                    continue;
                }
            }
        }
        if refreshed.elapsed() > Duration::from_secs(15) {
            match mirror_queues(&app) {
                Ok(qs) => queues = qs,
                Err(e) => tracing::warn!(error = %e, "mirror queue list failed"),
            }
            refreshed = Instant::now();
        }
        let mut drop_connection = false;
        {
            let q = queue.as_ref().expect("connected");
            match q.claim(&queues, LEASE) {
                Ok(Some(claimed)) => {
                    if let Err(e) = handle(&app, q, &claimed) {
                        tracing::warn!(error = %e, task = %claimed.uuid, "mirror task failed; lease will expire");
                    }
                    continue;
                }
                Ok(None) => {}
                Err(e) => {
                    tracing::warn!(error = %e, "mirror claim failed; reconnecting");
                    drop_connection = true;
                }
            }
            if last_reconcile.elapsed() > Duration::from_secs(60) {
                if let Err(e) = reconcile_pass(&app) {
                    tracing::warn!(error = %e, "reconcile pass failed");
                }
                if let Err(e) = pull_sync_pass(&app) {
                    tracing::warn!(error = %e, "pull sync pass failed");
                }
                last_reconcile = Instant::now();
            }
        }
        if drop_connection {
            queue = None;
        }
        crate::pause(&stop, Duration::from_secs(2));
    }
    Ok(())
}

fn mirror_queues(app: &App) -> anyhow::Result<Vec<String>> {
    let mut conn = app.conn()?;
    let rows: Vec<(String, String)> = mirror_state::table
        .inner_join(repos::table.inner_join(orgs::table))
        .filter(repos::mirror_enabled.eq(true))
        .select((orgs::name, repos::name))
        .load(&mut conn)?;
    Ok(rows.iter().map(|(o, r)| mirror::queue_name(o, r)).collect())
}

fn handle(app: &App, q: &Queue, claimed: &Claimed) -> anyhow::Result<()> {
    let Some(task) = mirror::decode_task(&claimed.payload) else {
        q.complete(claimed)?;
        return Ok(());
    };
    let action_id = uuid::Uuid::parse_str(&task.action_id)?;
    let mut conn = app.conn()?;
    match mirror::execute(app, &mut conn, action_id) {
        Ok(Exec::Applied) => {
            tracing::info!(action = %action_id, "mirror action applied");
            q.complete(claimed)?;
        }
        Ok(Exec::Skipped(why)) => {
            tracing::debug!(action = %action_id, why, "mirror action skipped");
            q.complete(claimed)?;
        }
        Ok(Exec::Blocked(reason)) => {
            tracing::warn!(action = %action_id, reason, "mirror action blocked");
            q.complete(claimed)?;
        }
        Ok(Exec::Transient(reason)) => {
            let attempts: i32 = vcsstar_db::schema::mirror_actions::table
                .find(action_id)
                .select(vcsstar_db::schema::mirror_actions::attempts)
                .first(&mut conn)
                .unwrap_or(1);
            // At least as long as any hold GitHub asked for (rate limit
            // reset, Retry-After) or the lane breaker imposes.
            let delay = mirror::backoff(attempts).max(health::longest_hold().unwrap_or_default());
            tracing::info!(action = %action_id, reason, retry_in = ?delay, "mirror action parked");
            q.park(claimed, delay)?;
        }
        Ok(Exec::Held(wait)) => {
            // Not attempted: the lane is open. Spread the wake-ups so a
            // backlog does not land on GitHub in one burst when it closes.
            let jitter = Duration::from_millis(u64::from(rand::random::<u16>()) % 10_000);
            let delay = wait.max(Duration::from_secs(5)) + jitter;
            tracing::debug!(action = %action_id, retry_in = ?delay, "mirror action held; GitHub lane is open");
            q.park(claimed, delay)?;
        }
        Err(e) if e.code == vcsstar_core::Code::NotFound => {
            // The action (or its repository) is gone: nothing to converge.
            tracing::info!(action = %action_id, "mirror action vanished; task completed");
            q.complete(claimed)?;
        }
        Err(e) => {
            tracing::error!(action = %action_id, error = %e.message, "mirror action errored");
            diesel::update(vcsstar_db::schema::mirror_actions::table.find(action_id))
                .set(vcsstar_db::schema::mirror_actions::updated_at.eq(OffsetDateTime::now_utc()))
                .execute(&mut conn)
                .ok();
            q.park(claimed, Duration::from_secs(60))?;
        }
    }
    Ok(())
}

/// Reconcile the repos whose last full pass is oldest, up to three per
/// minute. Webhook-verified refs make each pass cheap. Also resubmit a
/// wake-up for pending actions nothing touched for two minutes: a lost
/// submission or a deduplicated replay self-heals here.
fn reconcile_pass(app: &App) -> anyhow::Result<()> {
    let mut conn = app.conn()?;
    {
        use vcsstar_db::schema::mirror_actions;
        let stale: Vec<(uuid::Uuid, String, String)> = mirror_actions::table
            .inner_join(repos::table.inner_join(orgs::table))
            .filter(mirror_actions::state.eq("pending"))
            .filter(
                mirror_actions::updated_at
                    .lt(OffsetDateTime::now_utc() - time::Duration::minutes(2)),
            )
            .filter(repos::mirror_enabled.eq(true))
            .select((mirror_actions::id, orgs::name, repos::name))
            .limit(100)
            .load(&mut conn)?;
        let minute = OffsetDateTime::now_utc().unix_timestamp() / 60;
        for (id, org, repo) in stale {
            if let Err(e) = mirror::submit_action(app, &org, &repo, id, minute) {
                tracing::warn!(error = %e.message, "stale action resubmit failed");
            }
            diesel::update(mirror_actions::table.find(id))
                .set(mirror_actions::updated_at.eq(OffsetDateTime::now_utc()))
                .execute(&mut conn)?;
        }
    }
    // A repository is due on its own schedule (`ref_reconcile_interval_s`,
    // default 15 minutes), or when its last pass predates the moment the
    // git lane came back from an outage.
    let recovered = health::recovered_at(Lane::Git);
    let due: Vec<(uuid::Uuid, String, String)> = mirror_state::table
        .inner_join(repos::table.inner_join(orgs::table))
        .filter(repos::mirror_enabled.eq(true))
        .filter(mirror_state::paused.eq(false))
        .filter(diesel::dsl::sql::<diesel::sql_types::Bool>("NOT EXISTS (SELECT 1 FROM sync_connections sc WHERE sc.repo_id = mirror_state.repo_id)"))
        .filter(mirror_state::provider.ne("github").or(
            diesel::dsl::sql::<diesel::sql_types::Bool>(if health::is_open(Lane::Git) {
                "FALSE"
            } else {
                "TRUE"
            }),
        ))
        .filter(due_filter(
            "last_full_reconcile_at",
            "ref_reconcile_interval_s",
            recovered,
        ))
        .order(mirror_state::last_full_reconcile_at.asc().nulls_first())
        .limit(3)
        .select((repos::id, orgs::name, repos::name))
        .load(&mut conn)?;
    for (repo_id, org, repo) in due {
        // Claim the pass: with several worker nodes only the one whose
        // update lands runs it (`reconcile` stamps the time again at the end).
        let claimed = diesel::update(mirror_state::table.find(repo_id).filter(due_filter(
            "last_full_reconcile_at",
            "ref_reconcile_interval_s",
            recovered,
        )))
        .set(mirror_state::last_full_reconcile_at.eq(OffsetDateTime::now_utc()))
        .execute(&mut conn)?;
        if claimed == 0 {
            continue;
        }
        match mirror::reconcile(app, &mut conn, repo_id) {
            Ok(o) => {
                for id in &o.scheduled {
                    if let Err(e) = mirror::submit_action(app, &org, &repo, *id, 0) {
                        tracing::warn!(error = %e.message, "reconcile submit failed");
                    }
                }
                tracing::info!(repo = %format!("{org}/{repo}"), checked = o.refs_checked, scheduled = o.scheduled.len(), drift = o.drift.len(), "reconciled");
            }
            Err(e) => {
                tracing::warn!(repo = %format!("{org}/{repo}"), error = %e.message, "reconcile failed");
                // Stamp anyway so one broken repo does not starve the others.
                diesel::update(mirror_state::table.find(repo_id))
                    .set((
                        mirror_state::last_full_reconcile_at.eq(OffsetDateTime::now_utc()),
                        mirror_state::last_error.eq(&e.message),
                    ))
                    .execute(&mut conn)?;
            }
        }
    }
    Ok(())
}

/// Ask GitHub for the pull requests (reviews, comments, statuses) of a few
/// repositories per minute, oldest pass first, so what webhooks missed is
/// caught up within the cadence. Every repository is due again as soon as
/// the API lane recovers from an outage. The clock is
/// `mirror_state.last_pull_pass_at`, claimed with a conditional update,
/// so any number of worker nodes share the schedule without overlap.
fn pull_sync_pass(app: &App) -> anyhow::Result<()> {
    if health::is_open(Lane::Api) {
        tracing::debug!("pull sync pass skipped; the GitHub api lane is open");
        return Ok(());
    }
    let mut conn = app.conn()?;
    let recovered = health::recovered_at(Lane::Api);
    let due: Vec<(uuid::Uuid, String, String)> = mirror_state::table
        .inner_join(repos::table.inner_join(orgs::table))
        .filter(repos::mirror_enabled.eq(true))
        .filter(mirror_state::provider.eq("github"))
        .filter(mirror_state::paused.eq(false))
        .filter(diesel::dsl::sql::<diesel::sql_types::Bool>("NOT EXISTS (SELECT 1 FROM sync_connections sc WHERE sc.repo_id = mirror_state.repo_id)"))
        .filter(due_filter(
            "last_pull_pass_at",
            "pull_sync_interval_s",
            recovered,
        ))
        .order(mirror_state::last_pull_pass_at.asc().nulls_first())
        .limit(PULL_SYNC_PER_PASS)
        .select((repos::id, orgs::name, repos::name))
        .load(&mut conn)?;
    for (repo_id, org_name, repo_name) in due {
        let claimed = diesel::update(mirror_state::table.find(repo_id).filter(due_filter(
            "last_pull_pass_at",
            "pull_sync_interval_s",
            recovered,
        )))
        .set(mirror_state::last_pull_pass_at.eq(OffsetDateTime::now_utc()))
        .execute(&mut conn)?;
        if claimed == 0 {
            continue;
        }
        let org: vcsstar_db::models::Org = orgs::table
            .filter(orgs::name.eq(&org_name))
            .select(vcsstar_db::models::Org::as_select())
            .first(&mut conn)?;
        let repo: vcsstar_db::models::Repo = repos::table
            .find(repo_id)
            .select(vcsstar_db::models::Repo::as_select())
            .first(&mut conn)?;
        let Some(state) = mirror::state_for(&mut conn, repo_id)? else {
            continue;
        };
        match vcsstar_core::github_sync::reconcile_pulls(
            app,
            &mut conn,
            &org,
            &repo,
            &state,
            vcsstar_core::github_sync::PULL_SYNC_BUDGET,
        ) {
            Ok(o) => {
                tracing::info!(repo = %format!("{org_name}/{repo_name}"), checked = o.checked, changed = o.changed, calls = o.calls, complete = o.complete, "pull sync pass");
                if !o.complete {
                    // Continue in about a minute, not after the full interval.
                    let every = mirror::pull_sync_interval(&state);
                    diesel::update(mirror_state::table.find(repo_id))
                        .set(
                            mirror_state::last_pull_pass_at
                                .eq(OffsetDateTime::now_utc() - every + time::Duration::seconds(60)),
                        )
                        .execute(&mut conn)?;
                }
            }
            Err(e) => {
                vcsstar_core::metrics::github_pull_sync("error");
                tracing::warn!(repo = %format!("{org_name}/{repo_name}"), error = %e.message, "pull sync failed");
                diesel::update(mirror_state::table.find(repo_id))
                    .set(mirror_state::last_error.eq(format!("pull sync: {}", e.message)))
                    .execute(&mut conn)?;
            }
        }
    }
    Ok(())
}

/// SQL condition "this pass is due": never ran, or ran longer ago than the
/// repository's interval (`mirror::DEFAULT_PASS_INTERVAL_S` when NULL),
/// or ran before the lane came back from an outage. The column names are
/// constants of this file and the time is our own value, never input.
fn due_filter(
    last: &'static str,
    interval: &'static str,
    recovered: Option<OffsetDateTime>,
) -> diesel::expression::SqlLiteral<diesel::sql_types::Bool> {
    let recovered = recovered
        .map(|t| {
            format!(
                " OR mirror_state.{last} < '{}'::timestamptz",
                t.to_rfc3339()
            )
        })
        .unwrap_or_default();
    diesel::dsl::sql::<diesel::sql_types::Bool>(&format!(
        "(mirror_state.{last} IS NULL \
         OR mirror_state.{last} < now() - make_interval(secs => COALESCE(mirror_state.{interval}, {})){recovered})",
        mirror::DEFAULT_PASS_INTERVAL_S
    ))
}
