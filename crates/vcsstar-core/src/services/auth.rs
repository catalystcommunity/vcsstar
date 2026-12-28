//! Tokens, sessions, and identity introspection. The LinkKeys login flows
//! live in `linkkeys.rs` (phase 0, second half) and call into here.

use diesel::prelude::*;
use time::OffsetDateTime;
use vcsstar_db::models::{ApiToken as ApiTokenRow, NewApiToken};
use vcsstar_db::schema::{api_tokens, sessions};
use vcsstar_types::{
    ApiToken, CreateTokenRequest, Empty, GithubLink, ListTokensResponse, Ok as WireOk,
    RevokeTokenRequest, SetGithubTokenRequest, WhoAmI,
};

use crate::principal::{CredentialKind, ReqCtx};
use crate::tokens::{self, API_TOKEN_PREFIX};
use crate::{from_ms, to_ms, App, Error};

pub const KNOWN_SCOPES: &[&str] = &[
    "admin",
    "auth:write",
    "org:read",
    "org:admin",
    "repo:read",
    "repo:write",
    "repo:admin",
    "pr:read",
    "pr:write",
    "pr:review",
    "statuses:write",
    "hooks:manage",
    "mirror:manage",
    "tokens:manage",
];

pub fn check_scopes(scopes: &[String]) -> Result<(), Error> {
    if scopes.is_empty() {
        return Err(Error::invalid("at least one scope is required"));
    }
    for s in scopes {
        if !KNOWN_SCOPES.contains(&s.as_str()) {
            return Err(Error::invalid(format!("unknown scope {s}")));
        }
    }
    Ok(())
}

fn token_to_wire(t: &ApiTokenRow, secret: Option<String>) -> ApiToken {
    ApiToken {
        id: t.id.to_string(),
        name: t.name.clone(),
        scopes: t.scopes.iter().flatten().cloned().collect(),
        client_label: t.client_label.clone(),
        created_at: to_ms(t.created_at),
        expires_at: t.expires_at.map(to_ms),
        secret,
    }
}

pub fn whoami(app: &App, ctx: &ReqCtx, _req: Empty) -> Result<WhoAmI, Error> {
    let p = ctx.require()?;
    let personal_org = crate::personal::of(&mut *app.conn()?, p.identity.id)?.map(|o| o.name);
    Ok(WhoAmI {
        personal_org,
        instance_role: crate::authz::instance_role(app, p).map(|r| r.as_str().to_string()),
        identity: p.to_wire(),
        scopes: p.scopes.clone(),
        credential_kind: p.kind.as_str().to_string(),
        acting_via: p.acting_via.clone(),
        expires_at: p.expires_at.map(to_ms),
    })
}

/// Create an API token for the caller. A token can only carry scopes the
/// caller holds, so a scoped token never escalates.
pub fn create_token(app: &App, ctx: &ReqCtx, req: CreateTokenRequest) -> Result<ApiToken, Error> {
    let p = ctx.require()?;
    if p.kind == CredentialKind::ActAs {
        return Err(Error::forbidden("an act-as bearer cannot mint tokens"));
    }
    if p.kind == CredentialKind::ApiToken {
        p.require_scope("tokens:manage")?;
    }
    check_scopes(&req.scopes)?;
    for s in &req.scopes {
        if !p.has_scope(s) {
            return Err(Error::forbidden(format!("caller does not hold scope {s}")));
        }
    }
    if req.name.trim().is_empty() || req.name.len() > 100 {
        return Err(Error::invalid("token name must be 1-100 characters"));
    }
    let secret = tokens::new_secret(API_TOKEN_PREFIX);
    let expires_at = req.expires_at.map(from_ms);
    if let Some(exp) = expires_at {
        if exp <= OffsetDateTime::now_utc() {
            return Err(Error::invalid("expires_at is in the past"));
        }
    }
    let row = NewApiToken {
        id: vcsstar_db::new_id(),
        identity_id: p.identity.id,
        token_hash: tokens::hash(&secret),
        name: req.name.trim(),
        scopes: req.scopes.iter().cloned().map(Some).collect(),
        client_label: req.client_label.as_deref(),
        expires_at,
    };
    let mut conn = app.conn()?;
    let inserted: ApiTokenRow = diesel::insert_into(api_tokens::table)
        .values(&row)
        .returning(ApiTokenRow::as_returning())
        .get_result(&mut conn)?;
    Ok(token_to_wire(&inserted, Some(secret)))
}

pub fn revoke_token(app: &App, ctx: &ReqCtx, req: RevokeTokenRequest) -> Result<WireOk, Error> {
    let p = ctx.require()?;
    let id = uuid::Uuid::parse_str(&req.token_id)
        .map_err(|_| Error::invalid("token_id must be a UUID"))?;
    let mut conn = app.conn()?;
    let n = diesel::update(
        api_tokens::table
            .filter(api_tokens::id.eq(id))
            .filter(api_tokens::identity_id.eq(p.identity.id))
            .filter(api_tokens::revoked_at.is_null()),
    )
    .set(api_tokens::revoked_at.eq(OffsetDateTime::now_utc()))
    .execute(&mut conn)?;
    if n == 0 {
        return Err(Error::not_found("token"));
    }
    Ok(WireOk { ok: true })
}

pub fn list_tokens(app: &App, ctx: &ReqCtx, _req: Empty) -> Result<ListTokensResponse, Error> {
    let p = ctx.require()?;
    let mut conn = app.conn()?;
    let rows: Vec<ApiTokenRow> = api_tokens::table
        .filter(api_tokens::identity_id.eq(p.identity.id))
        .filter(api_tokens::revoked_at.is_null())
        .order(api_tokens::created_at.desc())
        .select(ApiTokenRow::as_select())
        .load(&mut conn)?;
    Ok(ListTokensResponse {
        tokens: rows.iter().map(|t| token_to_wire(t, None)).collect(),
    })
}

/// Revoke the credential used for this call.
pub fn logout(app: &App, ctx: &ReqCtx, _req: Empty) -> Result<WireOk, Error> {
    let p = ctx.require()?;
    let mut conn = app.conn()?;
    match (p.kind, p.credential_id) {
        (CredentialKind::Session, Some(id)) => {
            diesel::delete(sessions::table.find(id)).execute(&mut conn)?;
        }
        (CredentialKind::ApiToken, Some(id)) => {
            diesel::update(api_tokens::table.find(id))
                .set(api_tokens::revoked_at.eq(OffsetDateTime::now_utc()))
                .execute(&mut conn)?;
        }
        _ => return Err(Error::invalid("this credential cannot be revoked here")),
    }
    Ok(WireOk { ok: true })
}

// ---- GitHub account link -----------------------------------------------

/// The caller's GitHub link, and where to start one.
pub fn github_link_status(app: &App, ctx: &ReqCtx, _req: Empty) -> Result<GithubLink, Error> {
    let p = ctx.require()?;
    let mut conn = app.conn()?;
    crate::github_link::status(app, &mut conn, p.identity.id)
}

/// Link the caller to the GitHub account behind a personal access token.
/// Only a web session or a token-managing credential may do it: the
/// pasted token lets vcsstar act as the user on GitHub.
pub fn set_github_token(
    app: &App,
    ctx: &ReqCtx,
    req: SetGithubTokenRequest,
) -> Result<GithubLink, Error> {
    let p = ctx.require()?;
    if p.kind == CredentialKind::ActAs {
        return Err(Error::forbidden(
            "an act-as bearer cannot link a GitHub account",
        ));
    }
    if p.kind == CredentialKind::ApiToken {
        p.require_scope("tokens:manage")?;
    }
    let mut conn = app.conn()?;
    crate::mirror::cred::require_key(app)?;
    let row = crate::github_link::set_token(app, &mut conn, p.identity.id, &req.token)?;
    Ok(crate::github_link::to_wire(app, Some(&row)))
}

pub fn unlink_github(app: &App, ctx: &ReqCtx, _req: Empty) -> Result<WireOk, Error> {
    let p = ctx.require()?;
    if p.kind == CredentialKind::ActAs {
        return Err(Error::forbidden(
            "an act-as bearer cannot unlink a GitHub account",
        ));
    }
    if p.kind == CredentialKind::ApiToken {
        p.require_scope("tokens:manage")?;
    }
    let mut conn = app.conn()?;
    crate::github_link::unlink(app, &mut conn, p.identity.id)?;
    Ok(WireOk { ok: true })
}

/// Diff layouts a client can draw.
pub const DIFF_LAYOUTS: &[&str] = &["split", "unified"];

/// The caller's display preferences; the defaults when none are saved.
/// Account data like tokens and keys: no outbox event.
pub fn get_preferences(
    app: &App,
    ctx: &ReqCtx,
    _req: Empty,
) -> Result<vcsstar_types::Preferences, Error> {
    use vcsstar_db::schema::user_preferences;
    let p = ctx.require()?;
    let mut conn = app.conn()?;
    let layout: Option<String> = user_preferences::table
        .find(p.identity.id)
        .select(user_preferences::diff_layout)
        .first(&mut conn)
        .optional()?;
    Ok(vcsstar_types::Preferences {
        diff_layout: layout.unwrap_or_else(|| "split".into()),
    })
}

pub fn set_preferences(
    app: &App,
    ctx: &ReqCtx,
    req: vcsstar_types::SetPreferencesRequest,
) -> Result<vcsstar_types::Preferences, Error> {
    use vcsstar_db::schema::user_preferences;
    let p = ctx.require()?;
    if let Some(l) = &req.diff_layout {
        if !DIFF_LAYOUTS.contains(&l.as_str()) {
            return Err(Error::invalid(format!(
                "diff_layout must be one of {DIFF_LAYOUTS:?}"
            )));
        }
        let mut conn = app.conn()?;
        diesel::insert_into(user_preferences::table)
            .values((
                user_preferences::identity_id.eq(p.identity.id),
                user_preferences::diff_layout.eq(l),
            ))
            .on_conflict(user_preferences::identity_id)
            .do_update()
            .set((
                user_preferences::diff_layout.eq(l),
                user_preferences::updated_at.eq(OffsetDateTime::now_utc()),
            ))
            .execute(&mut conn)?;
    }
    get_preferences(app, ctx, Empty { ctx: req.ctx })
}
