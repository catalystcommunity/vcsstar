//! The pre-receive transaction records work. Post-receive consumes it after Git
//! promotes the objects. The sweeper retries interrupted or failed callbacks.
use diesel::prelude::*;
use diesel::sql_types::{Binary, Nullable, Text, Uuid as SqlUuid};
use uuid::Uuid;
use vcsstar_db::{
    models::{Identity, Org},
    schema::{identities, orgs, pr_snapshot_updates},
};
use vcsstar_store::{
    hook::HookRefUpdate,
    refs::{self, RefUpdate},
    target_bytes, target_from_bytes,
};
use vcsstar_vcs::Env;

use crate::{principal::Principal, protection, push::PushCtx, services::prs, App, Error};

pub(crate) fn enqueue(
    conn: &mut PgConnection,
    repo: Uuid,
    update: &RefUpdate,
    actor: Uuid,
) -> Result<(), Error> {
    if !update.name.starts_with("refs/heads/") {
        return Ok(());
    }
    diesel::sql_query(
        "INSERT INTO pr_snapshot_updates (repo_id, ref_name, target, actor)
         SELECT $1, $2, $3, $4 WHERE EXISTS (
             SELECT 1 FROM pull_requests WHERE state = 'open'
             AND ((repo_id = $1 AND base_ref = $2)
                 OR (head_remote IS NULL AND COALESCE(head_repo_id, repo_id) = $1 AND head_ref = $2)))
         ON CONFLICT (repo_id, ref_name) DO UPDATE SET
             target = EXCLUDED.target, actor = EXCLUDED.actor, retry_at = EXCLUDED.retry_at",
    )
    .bind::<SqlUuid, _>(repo)
    .bind::<Text, _>(&update.name)
    .bind::<Nullable<Binary>, _>(update.new.as_ref().map(target_bytes))
    .bind::<SqlUuid, _>(actor)
    .execute(conn)?;
    Ok(())
}

#[derive(QueryableByName, Queryable, Selectable)]
#[diesel(table_name = pr_snapshot_updates)]
struct Pending {
    #[diesel(sql_type=SqlUuid)]
    repo_id: Uuid,
    #[diesel(sql_type=Text)]
    ref_name: String,
    #[diesel(sql_type=Nullable<Binary>)]
    target: Option<Vec<u8>>,
    #[diesel(sql_type=Nullable<SqlUuid>)]
    actor: Option<Uuid>,
}

pub(crate) fn after_receive(
    app: &App,
    ctx: &PushCtx,
    updates: &[HookRefUpdate],
) -> Result<(), Error> {
    let mut conn = app.conn()?;
    for update in updates.iter().filter(|u| u.name.starts_with("refs/heads/")) {
        finish(
            app,
            &mut conn,
            ctx.repo.id,
            &update.name,
            &update.new,
            false,
        )?;
    }
    Ok(())
}

fn finish(
    app: &App,
    conn: &mut PgConnection,
    repo_id: Uuid,
    name: &str,
    expected: &str,
    recover: bool,
) -> Result<(), Error> {
    conn.transaction(|conn| {
        // Same lock order as pre-receive. An older callback must never rewind
        // a newer push, including a delete followed by a recreation.
        let repo = protection::lock(conn, repo_id)?;
        let Some(pending) = pr_snapshot_updates::table
            .find((repo_id, name))
            .for_update()
            .select(Pending::as_select())
            .first(conn)
            .optional()?
        else {
            return Ok(());
        };
        let new = pending.target.as_deref().map(target_from_bytes);
        let target = new
            .as_ref()
            .map(|r| r.0.as_str())
            .unwrap_or(vcsstar_store::hook::ZERO_ID);
        if expected != target {
            return Ok(());
        }
        if refs::get(conn, repo_id, name)? == new {
            // A replacement node may need the immutable packs from the push.
            // Materializing refs here could race a live receive-pack.
            if recover && app.store.has_segment_store() {
                let dir = app.store.ensure(repo_id)?;
                if new
                    .as_ref()
                    .is_none_or(|id| !app.store.backend().object_exists(&dir, id, &Env::new()))
                {
                    let manifest = vcsstar_store::segments::manifest(conn, repo_id)?;
                    app.store.hydrate_segments(&dir, &manifest)?;
                }
            }
            let org = orgs::table
                .find(repo.org_id)
                .select(Org::as_select())
                .first(conn)?;
            let actor = match pending.actor {
                Some(id) => {
                    let identity = identities::table
                        .find(id)
                        .select(Identity::as_select())
                        .first(conn)?;
                    Principal::for_role_lookup(conn, identity)?
                }
                None => None,
            };
            let update = RefUpdate {
                name: name.into(),
                old: None,
                new,
            };
            prs::on_push(app, conn, &org, &repo, actor.as_ref(), &[update])?;
        }
        diesel::delete(pr_snapshot_updates::table.find((repo_id, name))).execute(conn)?;
        Ok(())
    })
}

pub fn retry_due(app: &App) -> Result<(), Error> {
    let mut conn = app.conn()?;
    // Reserve a bounded batch. A failed attempt becomes eligible again after
    // a minute, without holding up unrelated branches.
    let pending = diesel::sql_query(
        "UPDATE pr_snapshot_updates SET retry_at=now()+interval '1 minute'
        WHERE (repo_id,ref_name) IN (SELECT repo_id,ref_name FROM pr_snapshot_updates
            WHERE retry_at<=now() ORDER BY retry_at LIMIT 32 FOR UPDATE SKIP LOCKED) RETURNING *",
    )
    .load::<Pending>(&mut conn)?;
    for row in pending {
        let target = row.target.as_deref().map(target_from_bytes);
        let expected = target
            .as_ref()
            .map(|id| id.0.as_str())
            .unwrap_or(vcsstar_store::hook::ZERO_ID);
        if let Err(error) = finish(app, &mut conn, row.repo_id, &row.ref_name, expected, true) {
            tracing::warn!(repo=%row.repo_id, branch=%row.ref_name, %error, "PR snapshot retry failed");
        }
    }
    Ok(())
}
