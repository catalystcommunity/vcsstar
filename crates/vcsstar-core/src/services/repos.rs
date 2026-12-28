//! Repositories: metadata, grants, protections. VCS reads (log, tree, blob,
//! diff) arrive with the git backend in phase 1 and are not implemented yet.

use diesel::prelude::*;
use vcsstar_db::models::{Identity, NewRepo, Org as OrgRow, Repo as RepoRow};
use vcsstar_db::schema::{branch_protections, identities, repo_grants, repos, teams};
use vcsstar_db::DbConn;
use vcsstar_types::{
    BranchProtection, CreateRepoRequest, DeleteRepoRequest, EventPayload, GetRepoRequest, Grant,
    ListGrantsResponse, ListProtectionsResponse, ListReposRequest, Ok as WireOk,
    RemoveGrantRequest, RemoveProtectionRequest, Repo, RepoPage, SetGrantRequest,
    SetProtectionRequest, SettingsPayload, UpdateRepoRequest,
};

use crate::authz::{self, OrgRole, RepoRole};
use crate::outbox::{self, Emit};
use crate::principal::ReqCtx;
use crate::services::{check_name, parse_identity_key};
use crate::{to_ms, App, Error};

pub const VCS_TYPES: &[&str] = &["git"];
pub const VISIBILITIES: &[&str] = &["public", "org", "private"];
pub const MERGE_KINDS: &[&str] = &["merge", "squash", "rebase"];

/// Check a list of merge methods and give it sorted, without repeats.
pub fn merge_kinds(field: &str, kinds: &[String]) -> Result<Vec<String>, Error> {
    let mut out: Vec<String> = Vec::new();
    for k in kinds {
        if !MERGE_KINDS.contains(&k.as_str()) {
            return Err(Error::invalid(format!(
                "{field} entries must be merge, squash, or rebase"
            )));
        }
        if !out.contains(k) {
            out.push(k.clone());
        }
    }
    out.sort_by_key(|k| MERGE_KINDS.iter().position(|m| m == k));
    Ok(out)
}

pub fn to_wire(app: &App, org: &OrgRow, r: &RepoRow) -> Repo {
    Repo {
        org: org.name.clone(),
        name: r.name.clone(),
        vcs_type: r.vcs_type.clone(),
        visibility: r.visibility.clone(),
        default_branch: r.default_branch.clone(),
        description: r.description.clone(),
        fork_of: None,
        mirror_enabled: r.mirror_enabled,
        archived: r.archived,
        created_at: to_ms(r.created_at),
        https_url: format!(
            "{}/{}/{}.git",
            app.config.public_url.trim_end_matches('/'),
            org.name,
            r.name
        ),
        ssh_url: crate::vcs::ssh_url(app, org, r),
        viewer_role: None,
        pushed_at: None,
        pr_base_follows_branch: Some(r.pr_base_follows_branch),
        allowed_merge_kinds: Some(r.allowed_merge_kinds.clone()),
    }
}

/// Time of the last ref change of each repository (`Repo.pushed_at`).
fn last_push(
    conn: &mut DbConn,
    ids: &[uuid::Uuid],
) -> Result<std::collections::HashMap<uuid::Uuid, time::OffsetDateTime>, Error> {
    use vcsstar_db::schema::repo_refs;
    if ids.is_empty() {
        return Ok(Default::default());
    }
    let rows: Vec<(uuid::Uuid, Option<time::OffsetDateTime>)> = repo_refs::table
        .filter(repo_refs::repo_id.eq_any(ids))
        .group_by(repo_refs::repo_id)
        .select((repo_refs::repo_id, diesel::dsl::max(repo_refs::updated_at)))
        .load(conn)?;
    Ok(rows
        .into_iter()
        .filter_map(|(id, at)| Some((id, at?)))
        .collect())
}

fn settings_event<'a>(
    org: &OrgRow,
    repo: &RepoRow,
    ctx: &ReqCtx,
    kind: &'a str,
    changed: Vec<String>,
) -> Emit<'a> {
    Emit {
        lane: outbox::lane_for_repo(&org.name, &repo.name),
        kind,
        repo_id: Some(repo.id),
        org_id: Some(org.id),
        actor_id: ctx.actor_id(),
        actor: ctx.principal.as_ref().map(|p| p.to_wire()),
        repo: Some(vcsstar_types::RepoRef {
            instance: None,
            org: org.name.clone(),
            name: repo.name.clone(),
        }),
        org: Some(org.name.clone()),
        subject: None,
        payload: EventPayload::Variant5(SettingsPayload { changed }),
    }
}

pub fn create(app: &App, ctx: &ReqCtx, req: CreateRepoRequest) -> Result<Repo, Error> {
    let p = ctx.require()?;
    p.require_scope("repo:admin")?;
    check_name("repository", &req.name)?;
    let vcs_type = req.vcs_type.as_deref().unwrap_or("git");
    if !VCS_TYPES.contains(&vcs_type) {
        return Err(Error::invalid(format!(
            "vcs_type must be one of {VCS_TYPES:?}"
        )));
    }
    let visibility = req.visibility.as_deref().unwrap_or("org");
    if !VISIBILITIES.contains(&visibility) {
        return Err(Error::invalid(format!(
            "visibility must be one of {VISIBILITIES:?}"
        )));
    }
    let default_branch = req.default_branch.as_deref().unwrap_or("main");
    if default_branch.is_empty()
        || default_branch.contains(char::is_whitespace)
        || default_branch.starts_with("refs/")
    {
        return Err(Error::invalid("default_branch must be a short branch name"));
    }
    let mut conn = app.conn()?;
    let org = authz::load_org(&mut conn, &req.org)?;
    let role = authz::require_org_role(app, &mut conn, &org, p, OrgRole::Member)?;
    let visibility = crate::personal::visibility(&org, visibility);
    let github_owner = if req.sync_to_github.unwrap_or(false) {
        p.require_scope("mirror:manage")?;
        Some(org.github_owner.as_deref().filter(|o| !o.is_empty()).ok_or_else(||
            Error::invalid("the organization needs a GitHub owner before it can create a GitHub repository"))?)
    } else {
        None
    };
    if let Some(owner) = github_owner {
        crate::personal::check_new_remote(app, &mut conn, &org, owner)?;
    }
    let repo = conn.transaction::<RepoRow, Error, _>(|conn| {
        crate::personal::admit_repo(app, conn, &org)?;
        let row = NewRepo {
            id: vcsstar_db::new_id(),
            org_id: org.id,
            name: &req.name,
            visibility,
            vcs_type,
            default_branch,
            description: req.description.as_deref(),
        };
        let mut repo: RepoRow = diesel::insert_into(repos::table)
            .values(&row)
            .returning(RepoRow::as_returning())
            .get_result(conn)?;
        if role == OrgRole::Member {
            diesel::insert_into(repo_grants::table)
                .values((
                    repo_grants::repo_id.eq(repo.id),
                    repo_grants::grantee_kind.eq("identity"),
                    repo_grants::grantee_id.eq(p.identity.id),
                    repo_grants::role.eq("write"),
                ))
                .execute(conn)?;
        }
        if let Some(owner) = github_owner {
            let connection = vcsstar_types::ConnectRemoteRequest {
                ctx: req.ctx.clone(),
                repo: crate::vcs::repo_ref(&org, &repo),
                provider: "github".into(),
                host: "github.com".into(),
                project: format!("{owner}/{}", repo.name),
                create_remote: None,
                automatic_webhook: None,
                inbound_enabled: Some(true),
                outbound_enabled: Some(true),
            };
            crate::star::service::insert_connection(
                app,
                conn,
                ctx,
                &org,
                &repo,
                &connection,
                true,
            )?;
            repo.mirror_enabled = true;
        }
        outbox::emit(
            conn,
            settings_event(&org, &repo, ctx, "repo_created", vec!["created".into()]),
        )?;
        Ok(repo)
    })?;
    app.store.ensure(repo.id)?;
    Ok(to_wire(app, &org, &repo))
}

pub fn get(app: &App, ctx: &ReqCtx, req: GetRepoRequest) -> Result<Repo, Error> {
    let mut conn = app.conn()?;
    let (org, repo, role) =
        authz::load_repo_visible(app, &mut conn, ctx, &req.repo.org, &req.repo.name)?;
    let mut out = to_wire(app, &org, &repo);
    out.viewer_role = Some(role.as_str().into());
    out.fork_of = fork_ref(&mut conn, &repo)?;
    out.pushed_at = last_push(&mut conn, &[repo.id])?
        .get(&repo.id)
        .map(|t| to_ms(*t));
    Ok(out)
}

/// The parent of a fork, as a reference (`Repo.fork_of`).
fn fork_ref(conn: &mut DbConn, r: &RepoRow) -> Result<Option<vcsstar_types::RepoRef>, Error> {
    let Some(parent) = r.fork_of_repo_id else {
        return Ok(None);
    };
    let found: Option<(String, String)> = repos::table
        .inner_join(vcsstar_db::schema::orgs::table)
        .filter(repos::id.eq(parent))
        .select((vcsstar_db::schema::orgs::name, repos::name))
        .first(conn)
        .optional()?;
    Ok(found.map(|(org, name)| vcsstar_types::RepoRef {
        org,
        name,
        instance: None,
    }))
}

/// Direct forks of a repository that the caller can see.
pub fn list_forks(app: &App, ctx: &ReqCtx, req: GetRepoRequest) -> Result<RepoPage, Error> {
    let mut conn = app.conn()?;
    let (org, repo, _role) =
        authz::load_repo_visible(app, &mut conn, ctx, &req.repo.org, &req.repo.name)?;
    let rows: Vec<(RepoRow, OrgRow)> = repos::table
        .inner_join(vcsstar_db::schema::orgs::table)
        .filter(repos::fork_of_repo_id.eq(repo.id))
        .order((vcsstar_db::schema::orgs::name.asc(), repos::name.asc()))
        .select((RepoRow::as_select(), OrgRow::as_select()))
        .limit(500)
        .load(&mut conn)?;
    let parent = vcsstar_types::RepoRef {
        org: org.name.clone(),
        name: repo.name.clone(),
        instance: None,
    };
    let pushed = last_push(
        &mut conn,
        &rows.iter().map(|(f, _)| f.id).collect::<Vec<_>>(),
    )?;
    let mut out = Vec::new();
    for (fork, fork_org) in rows {
        let Some(role) =
            authz::repo_role(app, &mut conn, &fork_org, &fork, ctx.principal.as_ref())?
        else {
            continue;
        };
        let mut r = to_wire(app, &fork_org, &fork);
        r.viewer_role = Some(role.as_str().into());
        r.fork_of = Some(parent.clone());
        r.pushed_at = pushed.get(&fork.id).map(|t| to_ms(*t));
        out.push(r);
    }
    Ok(RepoPage {
        repos: out,
        next_cursor: None,
    })
}

pub fn list(app: &App, ctx: &ReqCtx, req: ListReposRequest) -> Result<RepoPage, Error> {
    let mut conn = app.conn()?;
    let limit = req
        .page
        .as_ref()
        .and_then(|p| p.limit)
        .unwrap_or(50)
        .clamp(1, 200) as usize;
    let mut q = repos::table
        .inner_join(vcsstar_db::schema::orgs::table)
        .into_boxed();
    if let Some(org) = &req.org {
        q = q.filter(vcsstar_db::schema::orgs::name.eq(org));
    }
    if let Some(cursor) = req.page.as_ref().and_then(|p| p.cursor.clone()) {
        // Cursor is "org/name" of the last row returned.
        if let Some((o, n)) = cursor.split_once('/') {
            let (o, n) = (o.to_string(), n.to_string());
            q = q.filter(
                vcsstar_db::schema::orgs::name
                    .gt(o.clone())
                    .or(vcsstar_db::schema::orgs::name.eq(o).and(repos::name.gt(n))),
            );
        }
    }
    let rows: Vec<(RepoRow, OrgRow)> = q
        .order((vcsstar_db::schema::orgs::name.asc(), repos::name.asc()))
        .select((RepoRow::as_select(), OrgRow::as_select()))
        .load(&mut conn)?;
    // Visibility filtering happens per row; the page fills from visible rows.
    let mut out = Vec::new();
    let mut ids = Vec::new();
    let mut next_cursor = None;
    for (repo, org) in rows {
        let Some(role) = authz::repo_role(app, &mut conn, &org, &repo, ctx.principal.as_ref())?
        else {
            continue;
        };
        if out.len() == limit {
            next_cursor = out.last().map(|r: &Repo| format!("{}/{}", r.org, r.name));
            break;
        }
        let mut r = to_wire(app, &org, &repo);
        r.viewer_role = Some(role.as_str().into());
        r.fork_of = fork_ref(&mut conn, &repo)?;
        ids.push(repo.id);
        out.push(r);
    }
    let pushed = last_push(&mut conn, &ids)?;
    for (r, id) in out.iter_mut().zip(&ids) {
        r.pushed_at = pushed.get(id).map(|t| to_ms(*t));
    }
    Ok(RepoPage {
        repos: out,
        next_cursor,
    })
}

pub fn update(app: &App, ctx: &ReqCtx, req: UpdateRepoRequest) -> Result<Repo, Error> {
    let p = ctx.require()?;
    p.require_scope("repo:admin")?;
    let mut conn = app.conn()?;
    let (org, repo, role) =
        authz::load_repo_visible(app, &mut conn, ctx, &req.repo.org, &req.repo.name)?;
    authz::require_repo_role(role, RepoRole::Admin)?;
    if let Some(v) = &req.visibility {
        if !VISIBILITIES.contains(&v.as_str()) {
            return Err(Error::invalid(format!(
                "visibility must be one of {VISIBILITIES:?}"
            )));
        }
    }
    if let Some(n) = &req.new_name {
        check_name("repository", n)?;
    }
    let kinds = req
        .allowed_merge_kinds
        .as_deref()
        .map(|k| merge_kinds("allowed_merge_kinds", k))
        .transpose()?;
    let visibility = req
        .visibility
        .as_deref()
        .map(|v| crate::personal::visibility(&org, v));
    let mut changed = Vec::new();
    for (f, present) in [
        ("description", req.description.is_some()),
        ("default_branch", req.default_branch.is_some()),
        ("visibility", req.visibility.is_some()),
        ("archived", req.archived.is_some()),
        ("name", req.new_name.is_some()),
        (
            "pr_base_follows_branch",
            req.pr_base_follows_branch.is_some(),
        ),
        ("allowed_merge_kinds", kinds.is_some()),
    ] {
        if present {
            changed.push(f.to_string());
        }
    }
    let updated = conn.transaction::<RepoRow, Error, _>(|conn| {
        if kinds.is_some() {
            // A merge policy change waits for a merge in flight.
            crate::protection::lock(conn, repo.id)?;
        }
        let updated: RepoRow = diesel::update(repos::table.find(repo.id))
            .set((
                req.description.as_ref().map(|v| repos::description.eq(v)),
                req.default_branch
                    .as_ref()
                    .map(|v| repos::default_branch.eq(v)),
                visibility.map(|v| repos::visibility.eq(v)),
                req.archived.map(|v| repos::archived.eq(v)),
                req.new_name.as_ref().map(|v| repos::name.eq(v)),
                req.pr_base_follows_branch
                    .map(|v| repos::pr_base_follows_branch.eq(v)),
                kinds.as_ref().map(|v| repos::allowed_merge_kinds.eq(v)),
            ))
            .returning(RepoRow::as_returning())
            .get_result(conn)?;
        let kind = if req.new_name.is_some() {
            "repo_renamed"
        } else if req.archived == Some(true) {
            "repo_archived"
        } else {
            "repo_settings_changed"
        };
        outbox::emit(conn, settings_event(&org, &updated, ctx, kind, changed))?;
        Ok(updated)
    })?;
    Ok(to_wire(app, &org, &updated))
}

pub fn delete(app: &App, ctx: &ReqCtx, req: DeleteRepoRequest) -> Result<WireOk, Error> {
    let p = ctx.require()?;
    p.require_scope("repo:admin")?;
    if req.confirm_name != req.repo.name {
        return Err(Error::invalid(
            "confirm_name must equal the repository name",
        ));
    }
    let mut conn = app.conn()?;
    let (org, repo, role) =
        authz::load_repo_visible(app, &mut conn, ctx, &req.repo.org, &req.repo.name)?;
    authz::require_repo_role(role, RepoRole::Admin)?;
    conn.transaction::<(), Error, _>(|conn| {
        outbox::emit(
            conn,
            settings_event(&org, &repo, ctx, "repo_deleted", vec!["deleted".into()]),
        )?;
        diesel::delete(repos::table.find(repo.id)).execute(conn)?;
        Ok(())
    })?;
    if let Err(e) = app.store.remove(repo.id) {
        tracing::warn!(error = %e, "repo cache dir removal failed");
    }
    Ok(WireOk { ok: true })
}

fn grantee_id(
    conn: &mut DbConn,
    org_id: uuid::Uuid,
    kind: &str,
    grantee: &str,
) -> Result<uuid::Uuid, Error> {
    match kind {
        "identity" => {
            let (user_id, domain) = parse_identity_key(grantee)?;
            identities::table
                .filter(identities::lk_user_id.eq(user_id))
                .filter(identities::lk_domain.eq(&domain))
                .select(identities::id)
                .first(conn)
                .optional()?
                .ok_or_else(|| Error::not_found("identity (the user must log in once first)"))
        }
        "team" => teams::table
            .filter(teams::org_id.eq(org_id))
            .filter(teams::name.eq(grantee))
            .select(teams::id)
            .first(conn)
            .optional()?
            .ok_or_else(|| Error::not_found("team")),
        _ => Err(Error::invalid("grantee_kind must be identity or team")),
    }
}

pub fn set_grant(app: &App, ctx: &ReqCtx, req: SetGrantRequest) -> Result<Grant, Error> {
    let p = ctx.require()?;
    p.require_scope("repo:admin")?;
    RepoRole::parse(&req.grant.role)
        .ok_or_else(|| Error::invalid("role must be admin, maintain, write, or read"))?;
    let mut conn = app.conn()?;
    let (org, repo, role) =
        authz::load_repo_visible(app, &mut conn, ctx, &req.repo.org, &req.repo.name)?;
    authz::require_repo_role(role, RepoRole::Admin)?;
    let gid = grantee_id(
        &mut conn,
        org.id,
        &req.grant.grantee_kind,
        &req.grant.grantee,
    )?;
    conn.transaction::<(), Error, _>(|conn| {
        diesel::insert_into(repo_grants::table)
            .values((
                repo_grants::repo_id.eq(repo.id),
                repo_grants::grantee_kind.eq(&req.grant.grantee_kind),
                repo_grants::grantee_id.eq(gid),
                repo_grants::role.eq(&req.grant.role),
            ))
            .on_conflict((
                repo_grants::repo_id,
                repo_grants::grantee_kind,
                repo_grants::grantee_id,
            ))
            .do_update()
            .set(repo_grants::role.eq(&req.grant.role))
            .execute(conn)?;
        outbox::emit(
            conn,
            settings_event(
                &org,
                &repo,
                ctx,
                "grant_changed",
                vec![format!("{}:{}", req.grant.grantee_kind, req.grant.grantee)],
            ),
        )?;
        Ok(())
    })?;
    Ok(req.grant)
}

pub fn remove_grant(app: &App, ctx: &ReqCtx, req: RemoveGrantRequest) -> Result<WireOk, Error> {
    let p = ctx.require()?;
    p.require_scope("repo:admin")?;
    let mut conn = app.conn()?;
    let (org, repo, role) =
        authz::load_repo_visible(app, &mut conn, ctx, &req.repo.org, &req.repo.name)?;
    authz::require_repo_role(role, RepoRole::Admin)?;
    let gid = grantee_id(&mut conn, org.id, &req.grantee_kind, &req.grantee)?;
    let n = conn.transaction::<usize, Error, _>(|conn| {
        let n = diesel::delete(
            repo_grants::table
                .filter(repo_grants::repo_id.eq(repo.id))
                .filter(repo_grants::grantee_kind.eq(&req.grantee_kind))
                .filter(repo_grants::grantee_id.eq(gid)),
        )
        .execute(conn)?;
        if n > 0 {
            outbox::emit(
                conn,
                settings_event(
                    &org,
                    &repo,
                    ctx,
                    "grant_changed",
                    vec![format!("{}:{}", req.grantee_kind, req.grantee)],
                ),
            )?;
        }
        Ok(n)
    })?;
    if n == 0 {
        return Err(Error::not_found("grant"));
    }
    Ok(WireOk { ok: true })
}

pub fn get_role(
    app: &App,
    ctx: &ReqCtx,
    req: vcsstar_types::GetRoleRequest,
) -> Result<vcsstar_types::RepoRoleResponse, Error> {
    ctx.require()?.require_scope("repo:read")?;
    let mut conn = app.conn()?;
    let (org, repo, _) =
        authz::load_repo_visible(app, &mut conn, ctx, &req.repo.org, &req.repo.name)?;
    let (id, domain) = parse_identity_key(&req.identity)?;
    let identity = identities::table
        .filter(identities::lk_user_id.eq(id))
        .filter(identities::lk_domain.eq(&domain))
        .select(Identity::as_select())
        .first(&mut conn)
        .optional()?;
    let subject = match identity {
        Some(identity) => crate::principal::Principal::for_role_lookup(&mut conn, identity)?,
        None => None,
    };
    let role = match subject {
        Some(p) => {
            authz::repo_role(app, &mut conn, &org, &repo, Some(&p))?.map(|r| r.as_str().to_owned())
        }
        None => None,
    };
    Ok(vcsstar_types::RepoRoleResponse {
        identity: format!("{id}@{domain}"),
        role,
    })
}

pub fn list_grants(
    app: &App,
    ctx: &ReqCtx,
    req: GetRepoRequest,
) -> Result<ListGrantsResponse, Error> {
    let mut conn = app.conn()?;
    let (org, repo, role) =
        authz::load_repo_visible(app, &mut conn, ctx, &req.repo.org, &req.repo.name)?;
    authz::require_repo_role(role, RepoRole::Maintain)?;
    let rows: Vec<(String, uuid::Uuid, String)> = repo_grants::table
        .filter(repo_grants::repo_id.eq(repo.id))
        .select((
            repo_grants::grantee_kind,
            repo_grants::grantee_id,
            repo_grants::role,
        ))
        .load(&mut conn)?;
    let mut grants = Vec::with_capacity(rows.len());
    for (kind, gid, role) in rows {
        let grantee = match kind.as_str() {
            "identity" => {
                let i: Option<Identity> = identities::table
                    .find(gid)
                    .select(Identity::as_select())
                    .first(&mut conn)
                    .optional()?;
                match i {
                    Some(i) => format!("{}@{}", i.lk_user_id, i.lk_domain),
                    None => continue,
                }
            }
            _ => {
                let t: Option<String> = teams::table
                    .filter(teams::id.eq(gid))
                    .filter(teams::org_id.eq(org.id))
                    .select(teams::name)
                    .first(&mut conn)
                    .optional()?;
                match t {
                    Some(t) => t,
                    None => continue,
                }
            }
        };
        grants.push(Grant {
            grantee_kind: kind,
            grantee,
            role,
        });
    }
    Ok(ListGrantsResponse { grants })
}

#[derive(Debug, Clone, Queryable, Selectable)]
#[diesel(table_name = branch_protections)]
pub struct ProtectionRow {
    pub ref_pattern: String,
    pub required_approvals: i32,
    pub dismiss_stale: bool,
    pub required_signature_level: String,
    pub required_checks: Vec<Option<String>>,
    pub allowed_merge_kinds: Vec<Option<String>>,
    pub allow_force_push: bool,
    pub allow_delete: bool,
    pub require_pull_request: bool,
    pub merge_authority: String,
    pub override_accounts: Vec<Option<String>>,
    pub allow_self_approval: bool,
    pub require_base_approval: bool,
    pub allowed_approvers: Vec<Option<String>>,
    pub required_check_reporters: Vec<Option<String>>,
    pub allow_delegated_approval: bool,
    pub block_changes_requested: bool,
}

pub fn protections_for(
    conn: &mut PgConnection,
    repo_id: uuid::Uuid,
) -> Result<Vec<ProtectionRow>, Error> {
    Ok(branch_protections::table
        .filter(branch_protections::repo_id.eq(repo_id))
        .select(ProtectionRow::as_select())
        .load(conn)?)
}

fn protection_to_wire(r: ProtectionRow) -> BranchProtection {
    BranchProtection {
        require_pull_request: Some(r.require_pull_request),
        merge_authority: Some(r.merge_authority),
        override_accounts: Some(r.override_accounts.into_iter().flatten().collect()),
        allow_self_approval: Some(r.allow_self_approval),
        require_base_approval: Some(r.require_base_approval),
        allowed_approvers: Some(r.allowed_approvers.into_iter().flatten().collect()),
        required_check_reporters: Some(r.required_check_reporters.into_iter().flatten().collect()),
        allow_delegated_approval: Some(r.allow_delegated_approval),
        block_changes_requested: Some(r.block_changes_requested),
        ref_pattern: r.ref_pattern,
        required_approvals: r.required_approvals.max(0) as u64,
        dismiss_stale: r.dismiss_stale,
        required_signature_level: r.required_signature_level,
        required_checks: r.required_checks.into_iter().flatten().collect(),
        allowed_merge_kinds: r.allowed_merge_kinds.into_iter().flatten().collect(),
        allow_force_push: r.allow_force_push,
        allow_delete: r.allow_delete,
    }
}

pub fn set_protection(
    app: &App,
    ctx: &ReqCtx,
    req: SetProtectionRequest,
) -> Result<BranchProtection, Error> {
    let p = ctx.require()?;
    p.require_scope("repo:admin")?;
    let pr = &req.protection;
    if pr.ref_pattern.is_empty() {
        return Err(Error::invalid("ref_pattern is required"));
    }
    if !["none", "any", "attested"].contains(&pr.required_signature_level.as_str()) {
        return Err(Error::invalid(
            "required_signature_level must be none, any, or attested",
        ));
    }
    for k in &pr.allowed_merge_kinds {
        if !["merge", "squash", "rebase"].contains(&k.as_str()) {
            return Err(Error::invalid(
                "allowed_merge_kinds entries must be merge, squash, or rebase",
            ));
        }
    }
    let mut conn = app.conn()?;
    let (org, repo, role) =
        authz::load_repo_visible(app, &mut conn, ctx, &req.repo.org, &req.repo.name)?;
    authz::require_repo_role(role, RepoRole::Admin)?;
    let authority = pr.merge_authority.as_deref().unwrap_or("local");
    if authority != "local" {
        let id = uuid::Uuid::parse_str(authority)
            .map_err(|_| Error::invalid("merge_authority must be local or a connection UUID"))?;
        let c = crate::star::store::connection(&mut conn, id)?;
        if c.repo_id != repo.id {
            return Err(Error::invalid("authority belongs to another repository"));
        }
    }
    for account in pr
        .override_accounts
        .iter()
        .flatten()
        .chain(pr.allowed_approvers.iter().flatten())
        .chain(pr.required_check_reporters.iter().flatten())
    {
        parse_identity_key(account)?;
    }
    if !pr.required_checks.is_empty()
        && pr
            .required_check_reporters
            .as_ref()
            .is_none_or(Vec::is_empty)
    {
        return Err(Error::invalid(
            "required checks need at least one trusted reporter account",
        ));
    }
    let checks: Vec<Option<String>> = pr.required_checks.iter().cloned().map(Some).collect();
    let kinds: Vec<Option<String>> = pr.allowed_merge_kinds.iter().cloned().map(Some).collect();
    conn.transaction::<(), Error, _>(|conn| {
        crate::protection::lock(conn, repo.id)?;
        diesel::insert_into(branch_protections::table)
            .values((
                branch_protections::id.eq(vcsstar_db::new_id()),
                branch_protections::repo_id.eq(repo.id),
                branch_protections::ref_pattern.eq(&pr.ref_pattern),
                branch_protections::required_approvals
                    .eq(pr.required_approvals.min(i32::MAX as u64) as i32),
                branch_protections::dismiss_stale.eq(pr.dismiss_stale),
                branch_protections::required_signature_level.eq(&pr.required_signature_level),
                branch_protections::required_checks.eq(&checks),
                branch_protections::allowed_merge_kinds.eq(&kinds),
                branch_protections::allow_force_push.eq(pr.allow_force_push),
                branch_protections::allow_delete.eq(pr.allow_delete),
            ))
            .on_conflict((branch_protections::repo_id, branch_protections::ref_pattern))
            .do_update()
            .set((
                branch_protections::required_approvals
                    .eq(pr.required_approvals.min(i32::MAX as u64) as i32),
                branch_protections::dismiss_stale.eq(pr.dismiss_stale),
                branch_protections::required_signature_level.eq(&pr.required_signature_level),
                branch_protections::required_checks.eq(&checks),
                branch_protections::allowed_merge_kinds.eq(&kinds),
                branch_protections::allow_force_push.eq(pr.allow_force_push),
                branch_protections::allow_delete.eq(pr.allow_delete),
            ))
            .execute(conn)?;
        diesel::update(
            branch_protections::table
                .filter(branch_protections::repo_id.eq(repo.id))
                .filter(branch_protections::ref_pattern.eq(&pr.ref_pattern)),
        )
        .set((
            branch_protections::require_pull_request.eq(pr.require_pull_request.unwrap_or(true)),
            branch_protections::merge_authority
                .eq(pr.merge_authority.as_deref().unwrap_or("local")),
            branch_protections::override_accounts.eq(pr
                .override_accounts
                .clone()
                .unwrap_or_default()
                .into_iter()
                .map(Some)
                .collect::<Vec<_>>()),
            branch_protections::allow_self_approval.eq(pr.allow_self_approval.unwrap_or(false)),
            branch_protections::require_base_approval.eq(pr.require_base_approval.unwrap_or(true)),
            branch_protections::allowed_approvers.eq(pr
                .allowed_approvers
                .clone()
                .unwrap_or_default()
                .into_iter()
                .map(Some)
                .collect::<Vec<_>>()),
            branch_protections::required_check_reporters.eq(pr
                .required_check_reporters
                .clone()
                .unwrap_or_default()
                .into_iter()
                .map(Some)
                .collect::<Vec<_>>()),
            branch_protections::block_changes_requested
                .eq(pr.block_changes_requested.unwrap_or(true)),
            branch_protections::allow_delegated_approval
                .eq(pr.allow_delegated_approval.unwrap_or(false)),
        ))
        .execute(conn)?;
        outbox::emit(
            conn,
            settings_event(
                &org,
                &repo,
                ctx,
                "protection_changed",
                vec![pr.ref_pattern.clone()],
            ),
        )?;
        Ok(())
    })?;
    Ok(req.protection)
}

pub fn remove_protection(
    app: &App,
    ctx: &ReqCtx,
    req: RemoveProtectionRequest,
) -> Result<WireOk, Error> {
    let p = ctx.require()?;
    p.require_scope("repo:admin")?;
    let mut conn = app.conn()?;
    let (org, repo, role) =
        authz::load_repo_visible(app, &mut conn, ctx, &req.repo.org, &req.repo.name)?;
    authz::require_repo_role(role, RepoRole::Admin)?;
    let n = conn.transaction::<usize, Error, _>(|conn| {
        crate::protection::lock(conn, repo.id)?;
        let n = diesel::delete(
            branch_protections::table
                .filter(branch_protections::repo_id.eq(repo.id))
                .filter(branch_protections::ref_pattern.eq(&req.ref_pattern)),
        )
        .execute(conn)?;
        if n > 0 {
            outbox::emit(
                conn,
                settings_event(
                    &org,
                    &repo,
                    ctx,
                    "protection_changed",
                    vec![req.ref_pattern.clone()],
                ),
            )?;
        }
        Ok(n)
    })?;
    if n == 0 {
        return Err(Error::not_found("protection"));
    }
    Ok(WireOk { ok: true })
}

pub fn list_protections(
    app: &App,
    ctx: &ReqCtx,
    req: GetRepoRequest,
) -> Result<ListProtectionsResponse, Error> {
    let mut conn = app.conn()?;
    let (_org, repo, _role) =
        authz::load_repo_visible(app, &mut conn, ctx, &req.repo.org, &req.repo.name)?;
    let rows: Vec<ProtectionRow> = branch_protections::table
        .filter(branch_protections::repo_id.eq(repo.id))
        .order(branch_protections::ref_pattern.asc())
        .select(ProtectionRow::as_select())
        .load(&mut conn)?;
    Ok(ListProtectionsResponse {
        protections: rows.into_iter().map(protection_to_wire).collect(),
    })
}
