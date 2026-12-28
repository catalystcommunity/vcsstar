//! Personal organizations: one identity owns one, without an instance role.
//!
//! Any person who can sign in can own one, so it never gets what an
//! administrator decides for a shared organization: the instance's GitHub
//! Apps, another person's linked account, the environment of the server, or
//! an internal queue. A GitHub repository maps to one repository here, so
//! the owner must also prove control of it with their own credential.

use diesel::prelude::*;
use uuid::Uuid;
use vcsstar_db::models::Org;
use vcsstar_db::schema::{credentials, orgs, repos};
use vcsstar_types::CreatePersonalOrgRequest;

use crate::github::{self, Failure};
use crate::mirror::{self, CredentialRow};
use crate::principal::{Principal, ReqCtx};
use crate::services::{check_name, orgs as org_svc, service_accounts};
use crate::{App, Code, Error};

/// First path segments that the server or the web UI uses, and names that
/// look like a part of the product.
const RESERVED: &[&str] = &[
    "about",
    "account",
    "admin",
    "api",
    "assets",
    "auth",
    "csil",
    "explore",
    "favicon.svg",
    "healthz",
    "help",
    "hooks",
    "index.html",
    "instance",
    "issues",
    "login",
    "logo.svg",
    "logout",
    "me",
    "metrics",
    "new",
    "notifications",
    "org",
    "orgs",
    "pulls",
    "readyz",
    "search",
    "settings",
    "static",
    "support",
    "system",
    "user",
    "users",
    "vcsstar",
];

/// The caller's personal organization, when they have one.
pub fn of(conn: &mut PgConnection, identity: Uuid) -> Result<Option<Org>, Error> {
    Ok(orgs::table
        .filter(orgs::personal_identity_id.eq(identity))
        .select(Org::as_select())
        .first(conn)
        .optional()?)
}

/// The identity that owns a personal organization; `None` for a shared one.
pub fn owner_of(conn: &mut PgConnection, org_id: Uuid) -> Result<Option<Uuid>, Error> {
    Ok(orgs::table
        .find(org_id)
        .select(orgs::personal_identity_id)
        .first(conn)?)
}

/// Whose linked account a mirror operation may use. The owner of a personal
/// organization selects the remote, so another person's token must not go
/// there.
pub fn linked_actor(personal_owner: Option<Uuid>, actor: Option<Uuid>) -> Option<Uuid> {
    match personal_owner {
        Some(owner) => actor.filter(|a| *a == owner),
        None => actor,
    }
}

pub fn create(
    app: &App,
    ctx: &ReqCtx,
    req: CreatePersonalOrgRequest,
) -> Result<vcsstar_types::Org, Error> {
    let p = ctx.require()?;
    p.require_scope("org:admin")?;
    if app.config.personal_repo_limit <= 0 {
        return Err(Error::forbidden(
            "this instance does not have personal organizations",
        ));
    }
    if p.identity.lk_domain == service_accounts::service_domain(app) {
        return Err(Error::forbidden(
            "a service account cannot have a personal organization",
        ));
    }
    let name = req.name.as_deref().unwrap_or(&p.identity.handle);
    check_name("organization", name)?;
    if RESERVED.contains(&name.to_ascii_lowercase().as_str()) {
        return Err(Error::invalid(format!(
            "the name {name} is reserved; choose another name"
        )));
    }
    let mut conn = app.conn()?;
    if let Some(org) = of(&mut conn, p.identity.id)? {
        return Err(Error::new(
            Code::AlreadyExists,
            format!("you already have the personal organization {}", org.name),
        ));
    }
    // A name that differs only in case would pass for the other one.
    let taken: i64 = orgs::table
        .filter(
            diesel::dsl::sql::<diesel::sql_types::Text>("lower(name)")
                .eq(name.to_ascii_lowercase()),
        )
        .count()
        .get_result(&mut conn)?;
    if taken > 0 {
        return Err(Error::new(
            Code::AlreadyExists,
            format!("the name {name} is in use; choose another name"),
        ));
    }
    org_svc::insert(&mut conn, p, name, None, None, true)
}

/// Refuse an operation that only a shared organization has.
pub fn refuse(org: &Org, message: &str) -> Result<(), Error> {
    if org.personal_identity_id.is_some() {
        return Err(Error::new(Code::PreconditionFailed, message));
    }
    Ok(())
}

/// A personal organization has one member, so "org" is "private" there.
pub fn visibility<'a>(org: &Org, visibility: &'a str) -> &'a str {
    if org.personal_identity_id.is_some() && visibility == "org" {
        "private"
    } else {
        visibility
    }
}

/// Check the repository limit. Call it in the transaction that makes the
/// repository: the row lock makes concurrent requests count one by one.
pub fn admit_repo(app: &App, conn: &mut PgConnection, org: &Org) -> Result<(), Error> {
    if org.personal_identity_id.is_none() {
        return Ok(());
    }
    orgs::table
        .find(org.id)
        .select(orgs::id)
        .for_update()
        .first::<Uuid>(conn)?;
    let have: i64 = repos::table
        .filter(repos::org_id.eq(org.id))
        .count()
        .get_result(conn)?;
    if have >= app.config.personal_repo_limit {
        return Err(Error::new(
            Code::ResourceExhausted,
            format!(
                "a personal organization can have {} repositories on this instance",
                app.config.personal_repo_limit
            ),
        ));
    }
    Ok(())
}

/// Limits on a stored credential of a personal organization.
pub fn check_credential(
    app: &App,
    p: &Principal,
    org: &Org,
    provider: &str,
    secret_ref: &str,
) -> Result<(), Error> {
    if org.personal_identity_id.is_none() || crate::authz::is_instance_admin(app, p) {
        return Ok(());
    }
    check_provider(provider)?;
    if secret_ref != "stored" {
        return Err(Error::forbidden(
            "a personal organization keeps its own secrets; use secret_ref stored",
        ));
    }
    Ok(())
}

fn check_provider(provider: &str) -> Result<(), Error> {
    if provider != "github" {
        return Err(Error::invalid(
            "a personal organization can sync with GitHub only",
        ));
    }
    Ok(())
}

/// The credentials that the sync workers can use for this organization.
fn own_credentials(
    conn: &mut PgConnection,
    org: &Org,
    repo: Option<Uuid>,
) -> Result<Vec<CredentialRow>, Error> {
    let rows: Vec<CredentialRow> = credentials::table
        .filter(credentials::org_id.eq(org.id))
        .filter(credentials::provider.eq("github"))
        .filter(credentials::host.eq("github.com"))
        .filter(credentials::purpose.ne("webhook_inbound"))
        .filter(credentials::enabled.eq(true))
        .select(CredentialRow::as_select())
        .load(conn)?;
    let rows: Vec<_> = rows
        .into_iter()
        .filter(|r| r.repo_id.is_none() || r.repo_id == repo)
        .collect();
    if rows.is_empty() {
        return Err(Error::new(
            Code::PreconditionFailed,
            "set a GitHub credential on your personal organization first: your own GitHub App, or a personal access token",
        ));
    }
    Ok(rows)
}

/// The App JWT and installation of a `github_app` credential.
fn app_of(row: &CredentialRow, secret: &str) -> Result<Option<(String, i64)>, Error> {
    if row.auth_method != "github_app" {
        return Ok(None);
    }
    let c = crate::github_app::AppCredential::parse(secret)?;
    let installation = c
        .installation_id
        .trim()
        .parse()
        .map_err(|_| Error::invalid("installation_id must be the numeric installation id"))?;
    Ok(Some((c.jwt()?, installation)))
}

/// True when one credential passes `test`. One that GitHub refuses does not
/// hide the others; its error is the answer when none passes.
fn any_credential(
    app: &App,
    rows: &[CredentialRow],
    test: impl Fn(&CredentialRow, &str) -> Result<bool, Error>,
) -> Result<bool, Error> {
    let mut first_err = None;
    for row in rows {
        match mirror::cred::value(app, row).and_then(|secret| test(row, &secret)) {
            Ok(true) => return Ok(true),
            Ok(false) => {}
            Err(e) => {
                first_err.get_or_insert(e);
            }
        }
    }
    first_err.map_or(Ok(false), Err)
}

/// A repository of a personal organization connects to a GitHub repository
/// only when the organization's own credential can write to it. A public
/// repository is readable by everyone, so a successful read is no proof.
pub fn check_remote(
    app: &App,
    conn: &mut PgConnection,
    org: &Org,
    repo: Option<Uuid>,
    provider: &str,
    project: &str,
) -> Result<(), Error> {
    if org.personal_identity_id.is_none() {
        return Ok(());
    }
    check_provider(provider)?;
    let base = &app.config.github_api_base;
    let rows = own_credentials(conn, org, repo)?;
    let controls = any_credential(app, &rows, |row, secret| {
        Ok(match app_of(row, secret)? {
            Some((jwt, installation)) => {
                github::installation_for_repo(base, &jwt, project)? == Some(installation)
            }
            None => github::Client::new(base, secret).can_push(project)?,
        })
    })?;
    if !controls {
        return Err(Error::forbidden(format!(
            "no GitHub credential of {} can write to {project}; install your GitHub App on that repository, or use a token with write access",
            org.name
        )));
    }
    Ok(())
}

/// Making a repository on GitHub needs a token of the account itself, or an
/// App on a GitHub organization: GitHub does not let an App make a
/// repository in a personal account.
pub fn check_new_remote(
    app: &App,
    conn: &mut PgConnection,
    org: &Org,
    owner: &str,
) -> Result<(), Error> {
    if org.personal_identity_id.is_none() {
        return Ok(());
    }
    let base = &app.config.github_api_base;
    let rows = own_credentials(conn, org, None)?;
    let can = any_credential(app, &rows, |row, secret| {
        Ok(match app_of(row, secret)? {
            Some((jwt, installation)) => {
                github::installation_for_org(base, &jwt, owner)? == Some(installation)
            }
            None => github::Client::new(base, secret)
                .whoami()?
                .eq_ignore_ascii_case(owner),
        })
    })?;
    if !can {
        return Err(Error::forbidden(format!(
            "your credentials cannot create a repository under {owner}. GitHub Apps cannot create one in a personal GitHub account: create it on GitHub, then enable it on the page of {}",
            org.name
        )));
    }
    Ok(())
}

/// The repositories a personal access token owns, private ones included,
/// or those of `owner` that it can see.
pub fn list_owned(
    gh: &github::Client,
    owner: &str,
    page: u32,
    per_page: usize,
) -> Result<(Vec<serde_json::Value>, bool), Failure> {
    if gh.whoami()?.eq_ignore_ascii_case(owner) {
        gh.list_own_repos(page, per_page)
    } else {
        gh.list_owner_repos(owner, page, per_page)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_owner_acts_with_a_linked_account() {
        let (owner, other) = (Uuid::from_u128(1), Uuid::from_u128(2));
        assert_eq!(linked_actor(None, Some(other)), Some(other));
        assert_eq!(linked_actor(Some(owner), Some(owner)), Some(owner));
        assert_eq!(linked_actor(Some(owner), Some(other)), None);
        assert_eq!(linked_actor(Some(owner), None), None);
    }
}
