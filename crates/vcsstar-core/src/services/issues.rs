//! Issues and labels. Issues share the number sequence of pull requests
//! (`pr_counters`), as on GitHub. Labels and assignees belong to a pull
//! request or an issue; the helpers here serve both. Every change writes
//! the outbox in its transaction, and connection sync carries issues,
//! labels, assignees, requested reviewers, and draft state to GitHub.

use diesel::prelude::*;
use time::OffsetDateTime;
use uuid::Uuid;
use vcsstar_db::models::{Identity, Org as OrgRow, Repo as RepoRow};
use vcsstar_db::schema::{
    identities, issue_assignees, issue_comments, issue_labels, issues, labels, pr_assignees,
    pr_counters, pr_labels, pr_review_requests, pull_requests, repos,
};
use vcsstar_types::{
    Comment, CreateLabelRequest, EditCommentRequest, EventPayload, GetRepoRequest, Identities,
    Issue, IssueCommentRequest, IssuePage, IssuePayload, IssueRef, LabelList, LabelPayload,
    LabelRef, ListCommentsResponse, ListIssuesRequest, OpenIssueRequest, SetAssigneesRequest,
    SetLabelsRequest, UpdateIssueRequest, UpdateLabelRequest,
};

use crate::authz::{self, RepoRole};
use crate::outbox::{self, Emit};
use crate::principal::{identity_to_wire, Principal, ReqCtx};
use crate::services::parse_identity_key;
use crate::services::prs::{self, PrRow};
use crate::{to_ms, vcs, App, Code, Error};

/// GitHub's limit on assignees.
pub const MAX_ASSIGNEES: usize = 10;
/// The color of a label created without one (GitHub's default).
pub const DEFAULT_COLOR: &str = "ededed";

#[derive(Debug, Clone, Queryable, Selectable)]
#[diesel(table_name = labels)]
pub struct LabelRow {
    pub id: Uuid,
    pub repo_id: Uuid,
    pub name: String,
    pub color: String,
    pub description: Option<String>,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

#[derive(Debug, Clone, Queryable, Selectable)]
#[diesel(table_name = issues)]
pub struct IssueRow {
    pub id: Uuid,
    pub repo_id: Uuid,
    pub number: i32,
    pub title: String,
    pub body: Option<String>,
    pub author_identity_id: Uuid,
    pub state: String,
    pub closed_by: Option<Uuid>,
    pub github_number: Option<i32>,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
    pub closed_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, Queryable, Selectable)]
#[diesel(table_name = issue_comments)]
pub struct IssueCommentRow {
    pub id: Uuid,
    pub issue_id: Uuid,
    pub author: Uuid,
    pub body: String,
    pub created_at: OffsetDateTime,
    pub edited_at: Option<OffsetDateTime>,
}

/// The record that labels and assignees belong to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Pr(Uuid),
    Issue(Uuid),
}

pub fn label_wire(l: &LabelRow) -> vcsstar_types::Label {
    vcsstar_types::Label {
        id: l.id.to_string(),
        name: l.name.clone(),
        color: l.color.clone(),
        description: l.description.clone().filter(|d| !d.is_empty()),
    }
}

/// A label color: six hexadecimal digits, "#" allowed and removed.
pub fn check_color(c: &str) -> Result<String, Error> {
    let c = c.trim().trim_start_matches('#').to_ascii_lowercase();
    if c.len() != 6 || !c.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::invalid("color must be six hexadecimal digits"));
    }
    Ok(c)
}

pub fn check_label_name(n: &str) -> Result<String, Error> {
    let n = n.trim();
    if n.is_empty() || n.chars().count() > 50 || n.contains(',') {
        return Err(Error::invalid(
            "label name is required (max 50 characters, no comma)",
        ));
    }
    Ok(n.to_string())
}

pub fn repo_labels(conn: &mut PgConnection, repo_id: Uuid) -> Result<Vec<LabelRow>, Error> {
    Ok(labels::table
        .filter(labels::repo_id.eq(repo_id))
        .order(diesel::dsl::sql::<diesel::sql_types::Text>("lower(name)"))
        .select(LabelRow::as_select())
        .load(conn)?)
}

pub fn labels_of(conn: &mut PgConnection, t: Target) -> Result<Vec<LabelRow>, Error> {
    let mut rows: Vec<LabelRow> = match t {
        Target::Pr(id) => pr_labels::table
            .inner_join(labels::table)
            .filter(pr_labels::pr_id.eq(id))
            .select(LabelRow::as_select())
            .load(conn)?,
        Target::Issue(id) => issue_labels::table
            .inner_join(labels::table)
            .filter(issue_labels::issue_id.eq(id))
            .select(LabelRow::as_select())
            .load(conn)?,
    };
    rows.sort_by_key(|l| l.name.to_lowercase());
    Ok(rows)
}

pub fn assignees_of(conn: &mut PgConnection, t: Target) -> Result<Vec<Identity>, Error> {
    let mut rows: Vec<Identity> = match t {
        Target::Pr(id) => pr_assignees::table
            .inner_join(identities::table)
            .filter(pr_assignees::pr_id.eq(id))
            .select(Identity::as_select())
            .load(conn)?,
        Target::Issue(id) => issue_assignees::table
            .inner_join(identities::table)
            .filter(issue_assignees::issue_id.eq(id))
            .select(Identity::as_select())
            .load(conn)?,
    };
    rows.sort_by_key(|i| i.id);
    Ok(rows)
}

pub fn reviewers_of(conn: &mut PgConnection, pr: Uuid) -> Result<Vec<Identity>, Error> {
    let mut rows: Vec<Identity> = pr_review_requests::table
        .inner_join(identities::table.on(identities::id.eq(pr_review_requests::identity_id)))
        .filter(pr_review_requests::pr_id.eq(pr))
        .select(Identity::as_select())
        .load(conn)?;
    rows.sort_by_key(|i| i.id);
    Ok(rows)
}

/// The label with this name (case ignored), created with the default
/// color when the repository has none.
pub fn label_by_name(
    conn: &mut PgConnection,
    repo_id: Uuid,
    name: &str,
    create: bool,
) -> Result<Option<LabelRow>, Error> {
    let name = check_label_name(name)?;
    let found: Option<LabelRow> = labels::table
        .filter(labels::repo_id.eq(repo_id))
        .filter(
            diesel::dsl::sql::<diesel::sql_types::Bool>("lower(name) = lower(")
                .bind::<diesel::sql_types::Text, _>(&name)
                .sql(")"),
        )
        .select(LabelRow::as_select())
        .first(conn)
        .optional()?;
    if found.is_some() || !create {
        return Ok(found);
    }
    Ok(Some(
        diesel::insert_into(labels::table)
            .values((
                labels::id.eq(vcsstar_db::new_id()),
                labels::repo_id.eq(repo_id),
                labels::name.eq(&name),
                labels::color.eq(DEFAULT_COLOR),
            ))
            .returning(LabelRow::as_returning())
            .get_result(conn)?,
    ))
}

/// Replace the labels of `t` with `names`. Returns (added, removed).
pub fn set_labels(
    conn: &mut PgConnection,
    repo_id: Uuid,
    t: Target,
    names: &[String],
) -> Result<(Vec<LabelRow>, Vec<LabelRow>), Error> {
    let mut wanted: Vec<LabelRow> = Vec::new();
    for n in names {
        let l = label_by_name(conn, repo_id, n, true)?.expect("created");
        if !wanted.iter().any(|w| w.id == l.id) {
            wanted.push(l);
        }
    }
    if wanted.len() > 100 {
        return Err(Error::invalid("at most 100 labels"));
    }
    let current = labels_of(conn, t)?;
    let added: Vec<LabelRow> = wanted
        .iter()
        .filter(|w| !current.iter().any(|c| c.id == w.id))
        .cloned()
        .collect();
    let removed: Vec<LabelRow> = current
        .iter()
        .filter(|c| !wanted.iter().any(|w| w.id == c.id))
        .cloned()
        .collect();
    for l in &removed {
        match t {
            Target::Pr(id) => diesel::delete(pr_labels::table.find((id, l.id))).execute(conn)?,
            Target::Issue(id) => {
                diesel::delete(issue_labels::table.find((id, l.id))).execute(conn)?
            }
        };
    }
    for l in &added {
        match t {
            Target::Pr(id) => diesel::insert_into(pr_labels::table)
                .values((pr_labels::pr_id.eq(id), pr_labels::label_id.eq(l.id)))
                .on_conflict_do_nothing()
                .execute(conn)?,
            Target::Issue(id) => diesel::insert_into(issue_labels::table)
                .values((
                    issue_labels::issue_id.eq(id),
                    issue_labels::label_id.eq(l.id),
                ))
                .on_conflict_do_nothing()
                .execute(conn)?,
        };
    }
    Ok((added, removed))
}

/// Replace the assignees of `t`. Returns (added, removed).
pub fn set_assignees(
    conn: &mut PgConnection,
    t: Target,
    ids: &[Uuid],
) -> Result<(Vec<Identity>, Vec<Identity>), Error> {
    let mut wanted: Vec<Uuid> = ids.to_vec();
    wanted.sort();
    wanted.dedup();
    if wanted.len() > MAX_ASSIGNEES {
        return Err(Error::invalid(format!("at most {MAX_ASSIGNEES} assignees")));
    }
    let current = assignees_of(conn, t)?;
    let removed: Vec<Identity> = current
        .iter()
        .filter(|c| !wanted.contains(&c.id))
        .cloned()
        .collect();
    let mut added = Vec::new();
    for id in &wanted {
        if current.iter().any(|c| c.id == *id) {
            continue;
        }
        let i: Identity = identities::table
            .find(id)
            .select(Identity::as_select())
            .first(conn)?;
        added.push(i);
    }
    for i in &removed {
        match t {
            Target::Pr(id) => diesel::delete(pr_assignees::table.find((id, i.id))).execute(conn)?,
            Target::Issue(id) => {
                diesel::delete(issue_assignees::table.find((id, i.id))).execute(conn)?
            }
        };
    }
    for i in &added {
        match t {
            Target::Pr(id) => diesel::insert_into(pr_assignees::table)
                .values((
                    pr_assignees::pr_id.eq(id),
                    pr_assignees::identity_id.eq(i.id),
                ))
                .on_conflict_do_nothing()
                .execute(conn)?,
            Target::Issue(id) => diesel::insert_into(issue_assignees::table)
                .values((
                    issue_assignees::issue_id.eq(id),
                    issue_assignees::identity_id.eq(i.id),
                ))
                .on_conflict_do_nothing()
                .execute(conn)?,
        };
    }
    Ok((added, removed))
}

/// Replace the requested reviewers of a pull request. Returns (added, removed).
pub fn set_reviewers(
    conn: &mut PgConnection,
    pr: Uuid,
    ids: &[Uuid],
    by: Option<Uuid>,
) -> Result<(Vec<Identity>, Vec<Identity>), Error> {
    let mut wanted: Vec<Uuid> = ids.to_vec();
    wanted.sort();
    wanted.dedup();
    if wanted.len() > 100 {
        return Err(Error::invalid("at most 100 requested reviewers"));
    }
    let current = reviewers_of(conn, pr)?;
    let removed: Vec<Identity> = current
        .iter()
        .filter(|c| !wanted.contains(&c.id))
        .cloned()
        .collect();
    let mut added = Vec::new();
    for id in &wanted {
        if current.iter().any(|c| c.id == *id) {
            continue;
        }
        added.push(
            identities::table
                .find(id)
                .select(Identity::as_select())
                .first::<Identity>(conn)?,
        );
    }
    for i in &removed {
        diesel::delete(pr_review_requests::table.find((pr, i.id))).execute(conn)?;
    }
    for i in &added {
        diesel::insert_into(pr_review_requests::table)
            .values((
                pr_review_requests::pr_id.eq(pr),
                pr_review_requests::identity_id.eq(i.id),
                pr_review_requests::requested_by.eq(by),
            ))
            .on_conflict_do_nothing()
            .execute(conn)?;
    }
    Ok((added, removed))
}

/// Identities from `user_id@domain` keys. The person must exist here.
pub fn identities_for(conn: &mut PgConnection, keys: &[String]) -> Result<Vec<Uuid>, Error> {
    let mut out = Vec::new();
    for key in keys {
        let (user_id, domain) = parse_identity_key(key.trim())?;
        let id: Uuid = identities::table
            .filter(identities::lk_user_id.eq(user_id))
            .filter(identities::lk_domain.eq(&domain))
            .select(identities::id)
            .first(conn)
            .optional()?
            .ok_or_else(|| Error::not_found(&format!("identity {key}")))?;
        out.push(id);
    }
    Ok(out)
}

// ---------------------------------------------------------------------
// Events
// ---------------------------------------------------------------------

fn base_emit<'a>(
    org: &OrgRow,
    repo: &RepoRow,
    actor: Option<&Principal>,
    kind: &'a str,
    subject: String,
    payload: EventPayload,
) -> Emit<'a> {
    Emit {
        lane: outbox::lane_for_repo(&org.name, &repo.name),
        kind,
        repo_id: Some(repo.id),
        org_id: Some(org.id),
        actor_id: actor.map(|p| p.identity.id),
        actor: actor.map(|p| p.to_wire()),
        repo: Some(vcs::repo_ref(org, repo)),
        org: Some(org.name.clone()),
        subject: Some(subject),
        payload,
    }
}

/// An issue event. `outbox::emit` adds the issue and comment records.
pub fn issue_event<'a>(
    org: &OrgRow,
    repo: &RepoRow,
    actor: Option<&Principal>,
    kind: &'a str,
    issue: &IssueRow,
    comment_id: Option<Uuid>,
) -> Emit<'a> {
    base_emit(
        org,
        repo,
        actor,
        kind,
        issue.number.to_string(),
        EventPayload::Variant8(IssuePayload {
            number: issue.number.max(0) as u64,
            issue: None,
            comment_id: comment_id.map(|id| id.to_string()),
            comment: None,
            label: None,
            assignee: None,
        }),
    )
}

pub fn label_event<'a>(
    org: &OrgRow,
    repo: &RepoRow,
    actor: Option<&Principal>,
    kind: &'a str,
    label: &LabelRow,
    old_name: Option<String>,
) -> Emit<'a> {
    base_emit(
        org,
        repo,
        actor,
        kind,
        label.name.clone(),
        EventPayload::Variant9(LabelPayload {
            label: label_wire(label),
            old_name,
        }),
    )
}

/// Events for label and assignee changes of a pull request or an issue,
/// and for requested reviewer changes of a pull request.
#[allow(clippy::too_many_arguments)]
pub fn emit_attribute_changes(
    conn: &mut PgConnection,
    org: &OrgRow,
    repo: &RepoRow,
    actor: Option<&Principal>,
    actor_identity: Option<&Identity>,
    t: Target,
    labels: (&[LabelRow], &[LabelRow]),
    assignees: (&[Identity], &[Identity]),
    reviewers: (&[Identity], &[Identity]),
) -> Result<(), Error> {
    let mut events: Vec<(&'static str, Option<&LabelRow>, Option<&Identity>)> = Vec::new();
    let (pr_kind, issue_kind) = (t.is_pr(), !t.is_pr());
    for l in labels.0 {
        events.push((
            if pr_kind {
                "pr_labeled"
            } else {
                "issue_labeled"
            },
            Some(l),
            None,
        ));
    }
    for l in labels.1 {
        events.push((
            if pr_kind {
                "pr_unlabeled"
            } else {
                "issue_unlabeled"
            },
            Some(l),
            None,
        ));
    }
    for i in assignees.0 {
        events.push((
            if pr_kind {
                "pr_assigned"
            } else {
                "issue_assigned"
            },
            None,
            Some(i),
        ));
    }
    for i in assignees.1 {
        events.push((
            if pr_kind {
                "pr_unassigned"
            } else {
                "issue_unassigned"
            },
            None,
            Some(i),
        ));
    }
    if pr_kind {
        for i in reviewers.0 {
            events.push(("pr_review_requested", None, Some(i)));
        }
        for i in reviewers.1 {
            events.push(("pr_review_request_removed", None, Some(i)));
        }
    }
    let _ = issue_kind;
    for (kind, label, person) in events {
        let mut e = match t {
            Target::Pr(id) => {
                let pr: PrRow = pull_requests::table
                    .find(id)
                    .select(PrRow::as_select())
                    .first(conn)?;
                prs::pr_event(org, repo, actor, kind, &pr)
            }
            Target::Issue(id) => {
                let issue: IssueRow = issues::table
                    .find(id)
                    .select(IssueRow::as_select())
                    .first(conn)?;
                issue_event(org, repo, actor, kind, &issue, None)
            }
        };
        if actor.is_none() {
            e.actor_id = actor_identity.map(|a| a.id);
            e.actor = actor_identity.map(identity_to_wire);
        }
        match &mut e.payload {
            EventPayload::Variant2(p) => {
                p.label = label.map(label_wire);
                if kind.contains("review_request") {
                    p.requested_reviewer = person.map(identity_to_wire);
                } else {
                    p.assignee = person.map(identity_to_wire);
                }
            }
            EventPayload::Variant8(p) => {
                p.label = label.map(label_wire);
                p.assignee = person.map(identity_to_wire);
            }
            _ => {}
        }
        outbox::emit(conn, e)?;
    }
    Ok(())
}

impl Target {
    pub fn is_pr(self) -> bool {
        matches!(self, Target::Pr(_))
    }
}

/// Add the issue and the comment that the event names. Runs in the
/// transaction of the change.
pub(crate) fn complete_payload(
    conn: &mut PgConnection,
    repo_id: Uuid,
    p: &mut IssuePayload,
) -> Result<(), Error> {
    if p.issue.is_some() {
        return Ok(());
    }
    let Some((repo, org)): Option<(RepoRow, OrgRow)> = repos::table
        .inner_join(vcsstar_db::schema::orgs::table)
        .filter(repos::id.eq(repo_id))
        .select((RepoRow::as_select(), OrgRow::as_select()))
        .first(conn)
        .optional()?
    else {
        return Ok(());
    };
    let Some(issue) = find_issue(conn, repo_id, p.number)? else {
        return Ok(());
    };
    p.issue = Some(issue_wire(conn, &org, &repo, &issue)?);
    if let Some(id) = p
        .comment_id
        .as_deref()
        .and_then(|s| Uuid::parse_str(s).ok())
    {
        let row: Option<IssueCommentRow> = issue_comments::table
            .find(id)
            .select(IssueCommentRow::as_select())
            .first(conn)
            .optional()?;
        if let Some(row) = row {
            p.comment = Some(comment_wire(conn, &issue, &row)?);
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------
// Wire records
// ---------------------------------------------------------------------

pub fn find_issue(
    conn: &mut PgConnection,
    repo_id: Uuid,
    number: u64,
) -> Result<Option<IssueRow>, Error> {
    Ok(issues::table
        .filter(issues::repo_id.eq(repo_id))
        .filter(issues::number.eq(number.min(i32::MAX as u64) as i32))
        .select(IssueRow::as_select())
        .first(conn)
        .optional()?)
}

pub fn issue_wire(
    conn: &mut PgConnection,
    org: &OrgRow,
    repo: &RepoRow,
    i: &IssueRow,
) -> Result<Issue, Error> {
    let comments: i64 = issue_comments::table
        .filter(issue_comments::issue_id.eq(i.id))
        .count()
        .get_result(conn)?;
    let closed_by = match i.closed_by {
        Some(id) => Some(prs::identity(conn, id)?),
        None => None,
    };
    Ok(Issue {
        repo: vcs::repo_ref(org, repo),
        number: i.number.max(0) as u64,
        title: i.title.clone(),
        body: i.body.clone(),
        author: prs::identity(conn, i.author_identity_id)?,
        state: i.state.clone(),
        labels: labels_of(conn, Target::Issue(i.id))?
            .iter()
            .map(label_wire)
            .collect(),
        assignees: assignees_of(conn, Target::Issue(i.id))?
            .iter()
            .map(identity_to_wire)
            .collect(),
        comments: comments.max(0) as u64,
        created_at: to_ms(i.created_at),
        updated_at: to_ms(i.updated_at),
        closed_at: i.closed_at.map(to_ms),
        closed_by,
        github_number: i.github_number.map(|n| n.max(0) as u64),
        github_url: None,
    })
}

pub fn comment_wire(
    conn: &mut PgConnection,
    issue: &IssueRow,
    c: &IssueCommentRow,
) -> Result<Comment, Error> {
    Ok(Comment {
        id: c.id.to_string(),
        number: issue.number.max(0) as u64,
        author: prs::identity(conn, c.author)?,
        body: c.body.clone(),
        path: None,
        line: None,
        commit_sha: None,
        created_at: to_ms(c.created_at),
        edited_at: c.edited_at.map(to_ms),
    })
}

/// The next number of the shared pull request and issue sequence.
pub fn next_number(conn: &mut PgConnection, repo_id: Uuid) -> Result<i32, Error> {
    Ok(diesel::insert_into(pr_counters::table)
        .values((
            pr_counters::repo_id.eq(repo_id),
            pr_counters::next_number.eq(2),
        ))
        .on_conflict(pr_counters::repo_id)
        .do_update()
        .set(pr_counters::next_number.eq(pr_counters::next_number + 1))
        .returning(pr_counters::next_number)
        .get_result::<i32>(conn)?
        - 1)
}

// ---------------------------------------------------------------------
// Issues service
// ---------------------------------------------------------------------

fn load_issue(
    app: &App,
    ctx: &ReqCtx,
    repo_ref: &vcsstar_types::RepoRef,
    number: u64,
) -> Result<(vcsstar_db::DbConn, OrgRow, RepoRow, IssueRow, RepoRole), Error> {
    let mut conn = app.conn()?;
    let (org, repo, role) =
        authz::load_repo_visible(app, &mut conn, ctx, &repo_ref.org, &repo_ref.name)?;
    authz::require_repo_role(role, RepoRole::Read)?;
    let issue = find_issue(&mut conn, repo.id, number)?.ok_or_else(|| Error::not_found("issue"))?;
    Ok((conn, org, repo, issue, role))
}

fn check_title(t: &str) -> Result<(), Error> {
    if t.trim().is_empty() || t.len() > 300 {
        return Err(Error::invalid("title is required (max 300 chars)"));
    }
    Ok(())
}
fn check_body(b: &str) -> Result<(), Error> {
    if b.len() > 65536 {
        return Err(Error::invalid("body is at most 64 KiB"));
    }
    Ok(())
}

pub fn open(app: &App, ctx: &ReqCtx, req: OpenIssueRequest) -> Result<Issue, Error> {
    let p = ctx.require()?;
    p.require_scope("pr:write")?;
    check_title(&req.title)?;
    check_body(req.body.as_deref().unwrap_or(""))?;
    let mut conn = app.conn()?;
    let (org, repo, role) =
        authz::load_repo_visible(app, &mut conn, ctx, &req.repo.org, &req.repo.name)?;
    authz::require_repo_role(role, RepoRole::Read)?;
    let wants_triage = req.labels.as_ref().is_some_and(|l| !l.is_empty())
        || req.assignees.as_ref().is_some_and(|a| !a.is_empty());
    if wants_triage {
        authz::require_repo_role(role, RepoRole::Write)?;
    }
    let assignees = identities_for(&mut conn, req.assignees.as_deref().unwrap_or(&[]))?;
    let issue = conn.transaction::<IssueRow, Error, _>(|conn| {
        let number = next_number(conn, repo.id)?;
        let issue: IssueRow = diesel::insert_into(issues::table)
            .values((
                issues::id.eq(vcsstar_db::new_id()),
                issues::repo_id.eq(repo.id),
                issues::number.eq(number),
                issues::title.eq(req.title.trim()),
                issues::body.eq(req.body.as_deref()),
                issues::author_identity_id.eq(p.identity.id),
            ))
            .returning(IssueRow::as_returning())
            .get_result(conn)?;
        let t = Target::Issue(issue.id);
        set_labels(conn, repo.id, t, req.labels.as_deref().unwrap_or(&[]))?;
        set_assignees(conn, t, &assignees)?;
        outbox::emit(
            conn,
            issue_event(&org, &repo, Some(p), "issue_opened", &issue, None),
        )?;
        Ok(issue)
    })?;
    issue_wire(&mut conn, &org, &repo, &issue)
}

pub fn get(app: &App, ctx: &ReqCtx, req: IssueRef) -> Result<Issue, Error> {
    let (mut conn, org, repo, issue, _) = load_issue(app, ctx, &req.repo, req.number)?;
    issue_wire(&mut conn, &org, &repo, &issue)
}

pub fn list(app: &App, ctx: &ReqCtx, req: ListIssuesRequest) -> Result<IssuePage, Error> {
    let mut conn = app.conn()?;
    let (org, repo, role) =
        authz::load_repo_visible(app, &mut conn, ctx, &req.repo.org, &req.repo.name)?;
    authz::require_repo_role(role, RepoRole::Read)?;
    let limit = req
        .page
        .as_ref()
        .and_then(|p| p.limit)
        .unwrap_or(30)
        .clamp(1, 200) as i64;
    let mut q = issues::table
        .filter(issues::repo_id.eq(repo.id))
        .into_boxed();
    match req.state.as_deref() {
        None | Some("open") => q = q.filter(issues::state.eq("open")),
        Some("all") => {}
        Some("closed") => q = q.filter(issues::state.eq("closed")),
        Some(_) => return Err(Error::invalid("state must be open, closed, or all")),
    }
    if let Some(name) = req.label.as_deref().filter(|n| !n.trim().is_empty()) {
        let Some(label) = label_by_name(&mut conn, repo.id, name, false)? else {
            return Ok(IssuePage {
                issues: vec![],
                next_cursor: None,
            });
        };
        q = q.filter(
            issues::id.eq_any(
                issue_labels::table
                    .filter(issue_labels::label_id.eq(label.id))
                    .select(issue_labels::issue_id),
            ),
        );
    }
    if let Some(c) = req.page.as_ref().and_then(|p| p.cursor.as_deref()) {
        let n: i32 = c.parse().map_err(|_| Error::invalid("cursor"))?;
        q = q.filter(issues::number.lt(n));
    }
    let rows: Vec<IssueRow> = q
        .order(issues::number.desc())
        .limit(limit + 1)
        .select(IssueRow::as_select())
        .load(&mut conn)?;
    let next_cursor =
        (rows.len() as i64 > limit).then(|| rows[limit as usize - 1].number.to_string());
    let mut out = Vec::new();
    for r in rows.iter().take(limit as usize) {
        out.push(issue_wire(&mut conn, &org, &repo, r)?);
    }
    Ok(IssuePage {
        issues: out,
        next_cursor,
    })
}

pub fn update(app: &App, ctx: &ReqCtx, req: UpdateIssueRequest) -> Result<Issue, Error> {
    let p = ctx.require()?;
    p.require_scope("pr:write")?;
    let (mut conn, org, repo, issue, role) = load_issue(app, ctx, &req.repo, req.number)?;
    if issue.author_identity_id != p.identity.id && role < RepoRole::Write {
        return Err(Error::forbidden("only the author or a writer may edit"));
    }
    if let Some(t) = &req.title {
        check_title(t)?;
    }
    if let Some(b) = &req.body {
        check_body(b)?;
    }
    let updated = conn.transaction::<IssueRow, Error, _>(|conn| {
        let u: IssueRow = diesel::update(issues::table.find(issue.id))
            .set((
                req.title
                    .as_ref()
                    .map(|t| issues::title.eq(t.trim().to_string())),
                req.body.as_ref().map(|b| issues::body.eq(b)),
                issues::updated_at.eq(OffsetDateTime::now_utc()),
            ))
            .returning(IssueRow::as_returning())
            .get_result(conn)?;
        outbox::emit(
            conn,
            issue_event(&org, &repo, Some(p), "issue_updated", &u, None),
        )?;
        Ok(u)
    })?;
    issue_wire(&mut conn, &org, &repo, &updated)
}

fn set_state(app: &App, ctx: &ReqCtx, req: IssueRef, to: &str) -> Result<Issue, Error> {
    let p = ctx.require()?;
    p.require_scope("pr:write")?;
    let (mut conn, org, repo, issue, role) = load_issue(app, ctx, &req.repo, req.number)?;
    if issue.author_identity_id != p.identity.id && role < RepoRole::Write {
        return Err(Error::forbidden(
            "only the author or a writer may change the state",
        ));
    }
    if issue.state == to {
        return Err(Error::new(
            Code::PreconditionFailed,
            format!("issue is {to}"),
        ));
    }
    let closing = to == "closed";
    let updated = conn.transaction::<IssueRow, Error, _>(|conn| {
        let u: IssueRow = diesel::update(issues::table.find(issue.id))
            .set((
                issues::state.eq(to),
                issues::closed_at.eq(closing.then(OffsetDateTime::now_utc)),
                issues::closed_by.eq(closing.then_some(p.identity.id)),
                issues::updated_at.eq(OffsetDateTime::now_utc()),
            ))
            .returning(IssueRow::as_returning())
            .get_result(conn)?;
        let kind = if closing {
            "issue_closed"
        } else {
            "issue_reopened"
        };
        outbox::emit(conn, issue_event(&org, &repo, Some(p), kind, &u, None))?;
        Ok(u)
    })?;
    issue_wire(&mut conn, &org, &repo, &updated)
}

pub fn close(app: &App, ctx: &ReqCtx, req: IssueRef) -> Result<Issue, Error> {
    set_state(app, ctx, req, "closed")
}
pub fn reopen(app: &App, ctx: &ReqCtx, req: IssueRef) -> Result<Issue, Error> {
    set_state(app, ctx, req, "open")
}

pub fn comment(app: &App, ctx: &ReqCtx, req: IssueCommentRequest) -> Result<Comment, Error> {
    let p = ctx.require()?;
    p.require_scope("pr:write")?;
    if req.body.trim().is_empty() || req.body.len() > 65536 {
        return Err(Error::invalid("body is required (max 64 KiB)"));
    }
    let (mut conn, org, repo, issue, _) = load_issue(app, ctx, &req.repo, req.number)?;
    let row = conn.transaction::<IssueCommentRow, Error, _>(|conn| {
        let row: IssueCommentRow = diesel::insert_into(issue_comments::table)
            .values((
                issue_comments::id.eq(vcsstar_db::new_id()),
                issue_comments::issue_id.eq(issue.id),
                issue_comments::author.eq(p.identity.id),
                issue_comments::body.eq(&req.body),
            ))
            .returning(IssueCommentRow::as_returning())
            .get_result(conn)?;
        diesel::update(issues::table.find(issue.id))
            .set(issues::updated_at.eq(OffsetDateTime::now_utc()))
            .execute(conn)?;
        outbox::emit(
            conn,
            issue_event(&org, &repo, Some(p), "issue_comment", &issue, Some(row.id)),
        )?;
        Ok(row)
    })?;
    comment_wire(&mut conn, &issue, &row)
}

pub fn list_comments(
    app: &App,
    ctx: &ReqCtx,
    req: IssueRef,
) -> Result<ListCommentsResponse, Error> {
    let (mut conn, _org, _repo, issue, _) = load_issue(app, ctx, &req.repo, req.number)?;
    let rows: Vec<IssueCommentRow> = issue_comments::table
        .filter(issue_comments::issue_id.eq(issue.id))
        .order(issue_comments::created_at.asc())
        .select(IssueCommentRow::as_select())
        .load(&mut conn)?;
    let mut comments = Vec::new();
    for c in &rows {
        comments.push(comment_wire(&mut conn, &issue, c)?);
    }
    Ok(ListCommentsResponse { comments })
}

pub fn edit_comment(app: &App, ctx: &ReqCtx, req: EditCommentRequest) -> Result<Comment, Error> {
    let p = ctx.require()?;
    p.require_scope("pr:write")?;
    if req.body.trim().is_empty() || req.body.len() > 65536 {
        return Err(Error::invalid("body is required (max 64 KiB)"));
    }
    let (mut conn, org, repo, issue, role) = load_issue(app, ctx, &req.repo, req.number)?;
    let id = Uuid::parse_str(&req.comment_id).map_err(|_| Error::invalid("comment id"))?;
    let old: IssueCommentRow = issue_comments::table
        .find(id)
        .filter(issue_comments::issue_id.eq(issue.id))
        .select(IssueCommentRow::as_select())
        .first(&mut conn)?;
    if old.author != p.identity.id && role < RepoRole::Maintain {
        return Err(Error::forbidden(
            "only the author or a maintainer can edit a comment",
        ));
    }
    let row = conn.transaction::<IssueCommentRow, Error, _>(|conn| {
        let row = diesel::update(issue_comments::table.find(id))
            .set((
                issue_comments::body.eq(req.body),
                issue_comments::edited_at.eq(OffsetDateTime::now_utc()),
            ))
            .returning(IssueCommentRow::as_returning())
            .get_result(conn)?;
        outbox::emit(
            conn,
            issue_event(
                &org,
                &repo,
                Some(p),
                "issue_comment_edited",
                &issue,
                Some(id),
            ),
        )?;
        Ok(row)
    })?;
    comment_wire(&mut conn, &issue, &row)
}

pub fn delete_comment(
    app: &App,
    ctx: &ReqCtx,
    req: vcsstar_types::DeleteCommentRequest,
) -> Result<vcsstar_types::Ok, Error> {
    let p = ctx.require()?;
    p.require_scope("pr:write")?;
    let (mut conn, org, repo, issue, role) = load_issue(app, ctx, &req.repo, req.number)?;
    let id = Uuid::parse_str(&req.comment_id).map_err(|_| Error::invalid("comment id"))?;
    conn.transaction::<(), Error, _>(|conn| {
        let old: IssueCommentRow = issue_comments::table
            .find(id)
            .filter(issue_comments::issue_id.eq(issue.id))
            .for_update()
            .select(IssueCommentRow::as_select())
            .first(conn)?;
        if old.author != p.identity.id && role < RepoRole::Maintain {
            return Err(Error::forbidden(
                "only the author or a maintainer can delete a comment",
            ));
        }
        let key = format!("comment:{id}");
        if let Some(item) = crate::star::local::current(conn, &repo, &key)? {
            crate::star::store::save_object(conn, repo.id, &key, Some(&item), "local")?;
        }
        crate::star::store::save_object(conn, repo.id, &key, None, "local")?;
        diesel::delete(issue_comments::table.find(id)).execute(conn)?;
        outbox::emit(
            conn,
            issue_event(
                &org,
                &repo,
                Some(p),
                "issue_comment_deleted",
                &issue,
                Some(id),
            ),
        )?;
        Ok(())
    })?;
    Ok(vcsstar_types::Ok { ok: true })
}

// ---------------------------------------------------------------------
// Labels service
// ---------------------------------------------------------------------

fn label_repo(
    app: &App,
    ctx: &ReqCtx,
    r: &vcsstar_types::RepoRef,
    min: RepoRole,
) -> Result<(vcsstar_db::DbConn, OrgRow, RepoRow), Error> {
    let mut conn = app.conn()?;
    let (org, repo, role) = authz::load_repo_visible(app, &mut conn, ctx, &r.org, &r.name)?;
    authz::require_repo_role(role, min)?;
    Ok((conn, org, repo))
}

pub fn list_labels(app: &App, ctx: &ReqCtx, req: GetRepoRequest) -> Result<LabelList, Error> {
    let (mut conn, _org, repo) = label_repo(app, ctx, &req.repo, RepoRole::Read)?;
    Ok(LabelList {
        labels: repo_labels(&mut conn, repo.id)?
            .iter()
            .map(label_wire)
            .collect(),
    })
}

pub fn create_label(
    app: &App,
    ctx: &ReqCtx,
    req: CreateLabelRequest,
) -> Result<vcsstar_types::Label, Error> {
    let p = ctx.require()?;
    p.require_scope("pr:write")?;
    let name = check_label_name(&req.name)?;
    let color = match req.color.as_deref() {
        Some(c) => check_color(c)?,
        None => DEFAULT_COLOR.to_string(),
    };
    let (mut conn, org, repo) = label_repo(app, ctx, &req.repo, RepoRole::Write)?;
    let row = conn.transaction::<LabelRow, Error, _>(|conn| {
        if label_by_name(conn, repo.id, &name, false)?.is_some() {
            return Err(Error::new(Code::Conflict, "a label with this name exists"));
        }
        let row: LabelRow = diesel::insert_into(labels::table)
            .values((
                labels::id.eq(vcsstar_db::new_id()),
                labels::repo_id.eq(repo.id),
                labels::name.eq(&name),
                labels::color.eq(&color),
                labels::description.eq(req.description.as_deref().filter(|d| !d.is_empty())),
            ))
            .returning(LabelRow::as_returning())
            .get_result(conn)?;
        outbox::emit(
            conn,
            label_event(&org, &repo, Some(p), "label_created", &row, None),
        )?;
        Ok(row)
    })?;
    Ok(label_wire(&row))
}

fn find_label(conn: &mut PgConnection, repo_id: Uuid, id: &str) -> Result<LabelRow, Error> {
    let id = Uuid::parse_str(id).map_err(|_| Error::invalid("label id"))?;
    labels::table
        .find(id)
        .filter(labels::repo_id.eq(repo_id))
        .select(LabelRow::as_select())
        .first(conn)
        .optional()?
        .ok_or_else(|| Error::not_found("label"))
}

pub fn update_label(
    app: &App,
    ctx: &ReqCtx,
    req: UpdateLabelRequest,
) -> Result<vcsstar_types::Label, Error> {
    let p = ctx.require()?;
    p.require_scope("pr:write")?;
    let (mut conn, org, repo) = label_repo(app, ctx, &req.repo, RepoRole::Write)?;
    let name = req.name.as_deref().map(check_label_name).transpose()?;
    let color = req.color.as_deref().map(check_color).transpose()?;
    let row = conn.transaction::<LabelRow, Error, _>(|conn| {
        let old = find_label(conn, repo.id, &req.id)?;
        if let Some(n) = &name {
            if let Some(other) = label_by_name(conn, repo.id, n, false)? {
                if other.id != old.id {
                    return Err(Error::new(Code::Conflict, "a label with this name exists"));
                }
            }
        }
        let row: LabelRow = diesel::update(labels::table.find(old.id))
            .set((
                name.as_ref().map(|n| labels::name.eq(n)),
                color.as_ref().map(|c| labels::color.eq(c)),
                req.description
                    .as_ref()
                    .map(|d| labels::description.eq((!d.is_empty()).then_some(d))),
                labels::updated_at.eq(OffsetDateTime::now_utc()),
            ))
            .returning(LabelRow::as_returning())
            .get_result(conn)?;
        let old_name = (old.name != row.name).then(|| old.name.clone());
        outbox::emit(
            conn,
            label_event(&org, &repo, Some(p), "label_updated", &row, old_name),
        )?;
        Ok(row)
    })?;
    Ok(label_wire(&row))
}

pub fn delete_label(app: &App, ctx: &ReqCtx, req: LabelRef) -> Result<vcsstar_types::Ok, Error> {
    let p = ctx.require()?;
    p.require_scope("pr:write")?;
    let (mut conn, org, repo) = label_repo(app, ctx, &req.repo, RepoRole::Write)?;
    conn.transaction::<(), Error, _>(|conn| {
        let old = find_label(conn, repo.id, &req.id)?;
        let key = format!("label:{}", old.id);
        if let Some(item) = crate::star::local::current(conn, &repo, &key)? {
            crate::star::store::save_object(conn, repo.id, &key, Some(&item), "local")?;
        }
        crate::star::store::save_object(conn, repo.id, &key, None, "local")?;
        diesel::delete(labels::table.find(old.id)).execute(conn)?;
        outbox::emit(
            conn,
            label_event(&org, &repo, Some(p), "label_deleted", &old, None),
        )?;
        Ok(())
    })?;
    Ok(vcsstar_types::Ok { ok: true })
}

/// The pull request or issue with this number.
fn target_for(
    conn: &mut PgConnection,
    repo_id: Uuid,
    number: u64,
) -> Result<(Target, Uuid), Error> {
    let n = number.min(i32::MAX as u64) as i32;
    if let Some((id, author)) = pull_requests::table
        .filter(pull_requests::repo_id.eq(repo_id))
        .filter(pull_requests::number.eq(n))
        .select((pull_requests::id, pull_requests::author_identity_id))
        .first::<(Uuid, Uuid)>(conn)
        .optional()?
    {
        return Ok((Target::Pr(id), author));
    }
    if let Some((id, author)) = issues::table
        .filter(issues::repo_id.eq(repo_id))
        .filter(issues::number.eq(n))
        .select((issues::id, issues::author_identity_id))
        .first::<(Uuid, Uuid)>(conn)
        .optional()?
    {
        return Ok((Target::Issue(id), author));
    }
    Err(Error::not_found("pull request or issue"))
}

fn touch(conn: &mut PgConnection, t: Target) -> Result<(), Error> {
    let now = OffsetDateTime::now_utc();
    match t {
        Target::Pr(id) => diesel::update(pull_requests::table.find(id))
            .set(pull_requests::updated_at.eq(now))
            .execute(conn)?,
        Target::Issue(id) => diesel::update(issues::table.find(id))
            .set(issues::updated_at.eq(now))
            .execute(conn)?,
    };
    Ok(())
}

pub fn set_labels_op(app: &App, ctx: &ReqCtx, req: SetLabelsRequest) -> Result<LabelList, Error> {
    let p = ctx.require()?;
    p.require_scope("pr:write")?;
    let (mut conn, org, repo) = label_repo(app, ctx, &req.repo, RepoRole::Write)?;
    let rows = conn.transaction::<Vec<LabelRow>, Error, _>(|conn| {
        let (t, _) = target_for(conn, repo.id, req.number)?;
        let (added, removed) = set_labels(conn, repo.id, t, &req.labels)?;
        if !added.is_empty() || !removed.is_empty() {
            touch(conn, t)?;
            emit_attribute_changes(
                conn,
                &org,
                &repo,
                Some(p),
                None,
                t,
                (&added, &removed),
                (&[], &[]),
                (&[], &[]),
            )?;
        }
        labels_of(conn, t)
    })?;
    Ok(LabelList {
        labels: rows.iter().map(label_wire).collect(),
    })
}

pub fn set_assignees_op(
    app: &App,
    ctx: &ReqCtx,
    req: SetAssigneesRequest,
) -> Result<Identities, Error> {
    let p = ctx.require()?;
    p.require_scope("pr:write")?;
    let (mut conn, org, repo) = label_repo(app, ctx, &req.repo, RepoRole::Write)?;
    let ids = identities_for(&mut conn, &req.assignees)?;
    let rows = conn.transaction::<Vec<Identity>, Error, _>(|conn| {
        let (t, _) = target_for(conn, repo.id, req.number)?;
        let (added, removed) = set_assignees(conn, t, &ids)?;
        if !added.is_empty() || !removed.is_empty() {
            touch(conn, t)?;
            emit_attribute_changes(
                conn,
                &org,
                &repo,
                Some(p),
                None,
                t,
                (&[], &[]),
                (&added, &removed),
                (&[], &[]),
            )?;
        }
        assignees_of(conn, t)
    })?;
    Ok(Identities {
        identities: rows.iter().map(identity_to_wire).collect(),
    })
}
