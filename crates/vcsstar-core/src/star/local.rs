//! Read and update the local collaboration records. Remote access settings
//! are never part of the synchronized representation.
use super::{store, text, Item};
use crate::services::{
    issues::{self as iss, IssueCommentRow, IssueRow, LabelRow, Target},
    prs::{CommentRow, PrRow, ReviewRow},
    statuses::StatusRow,
};
use crate::{outbox, push, vcs, App, Error};
use diesel::prelude::*;
use diesel::sql_types::{Jsonb, Text, Uuid as SqlUuid};
use liblinkkeys::timestamp::Rfc3339 as _;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use uuid::Uuid;
use vcsstar_db::{
    models::{Identity, NewIdentity, Org, Repo},
    schema::{
        identities, issue_comments, issues, labels, pr_comments, pr_reviews, pull_requests, repos,
        statuses,
    },
};
use vcsstar_store::refs::{self, RefUpdate};
use vcsstar_vcs::RevId;

/// Label names of a request or an issue, sorted with case ignored.
fn label_names(conn: &mut PgConnection, t: Target) -> Result<Vec<String>, Error> {
    Ok(iss::labels_of(conn, t)?
        .into_iter()
        .map(|l| l.name)
        .collect())
}
/// Identity ids, sorted: the provider-neutral form of people.
fn people(ids: Vec<Identity>) -> Vec<String> {
    let mut v: Vec<String> = ids.into_iter().map(|i| i.id.to_string()).collect();
    v.sort();
    v
}
fn uuids(v: &Value) -> Vec<Uuid> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(|s| Uuid::parse_str(s).ok())
        .collect()
}
fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}
/// Apply the attributes that the record carries. A provider without
/// them (GitLab) sends none, and the local values stay.
fn apply_attributes(
    conn: &mut PgConnection,
    repo: &Repo,
    t: Target,
    data: &Value,
) -> Result<(), Error> {
    if let Some(v) = data.get("labels") {
        iss::set_labels(conn, repo.id, t, &strings(v))?;
    }
    if let Some(v) = data.get("assignees") {
        let mut ids = uuids(v);
        ids.truncate(iss::MAX_ASSIGNEES);
        iss::set_assignees(conn, t, &ids)?;
    }
    if let Target::Pr(id) = t {
        if let Some(v) = data.get("reviewers") {
            iss::set_reviewers(conn, id, &uuids(v), None)?;
        }
        if let Some(d) = data.get("draft").and_then(Value::as_bool) {
            diesel::update(pull_requests::table.find(id))
                .set(pull_requests::draft.eq(d))
                .execute(conn)?;
        }
    }
    Ok(())
}

pub fn load_repo(conn: &mut PgConnection, id: Uuid) -> Result<(Org, Repo), Error> {
    Ok(repos::table
        .inner_join(vcsstar_db::schema::orgs::table)
        .filter(repos::id.eq(id))
        .select((Org::as_select(), Repo::as_select()))
        .first(conn)?)
}
fn author(conn: &mut PgConnection, id: Option<Uuid>) -> Result<String, Error> {
    match id {
        Some(id) => {
            let i: Identity = identities::table
                .find(id)
                .select(Identity::as_select())
                .first(conn)?;
            Ok(format!("{}@{}", i.handle, i.lk_domain))
        }
        None => Ok("vcsstar".into()),
    }
}
fn row(
    conn: &mut PgConnection,
    kind: &str,
    data: Value,
    actor: Option<Uuid>,
    at: i64,
) -> Result<Item, Error> {
    Ok(Item {
        kind: kind.into(),
        data,
        actor,
        author: author(conn, actor)?,
        created_at: at,
        url: None,
    })
}
pub fn snapshot(conn: &mut PgConnection, repo: &Repo) -> Result<BTreeMap<String, Item>, Error> {
    read_items(conn, repo, None)
}

pub fn current(conn: &mut PgConnection, repo: &Repo, key: &str) -> Result<Option<Item>, Error> {
    Ok(read_items(conn, repo, Some(key))?.remove(key))
}

// Both paths use the same representation and attribution rules. For a
// recheck, restrict each query to the native primary key and repository.
fn read_items(
    conn: &mut PgConnection,
    repo: &Repo,
    key: Option<&str>,
) -> Result<BTreeMap<String, Item>, Error> {
    use vcsstar_db::schema::repo_refs;
    let raw = key.unwrap_or_default();
    let (kind, suffix) = raw.split_once(':').unwrap_or((raw, ""));
    let wants = |name: &str| key.is_none() || kind == name;
    let mut items = BTreeMap::new();
    if wants("settings") {
        items.insert("settings".into(),row(conn,"settings",json!({"description":repo.description.clone().unwrap_or_default(),"default_branch":repo.default_branch,"archived":repo.archived}),None,crate::to_ms(repo.created_at))?);
    }
    if wants("ref") {
        let mut query = repo_refs::table
            .filter(repo_refs::repo_id.eq(repo.id))
            .select((repo_refs::name, repo_refs::target, repo_refs::updated_by))
            .into_boxed();
        if key.is_some() {
            query = query.filter(repo_refs::name.eq(suffix));
        }
        for (name, target, actor) in query.load::<(String, Vec<u8>, Option<Uuid>)>(conn)? {
            if name.starts_with("refs/heads/") || name.starts_with("refs/tags/") {
                items.insert(
                    format!("ref:{name}"),
                    row(
                        conn,
                        "ref",
                        json!({"sha":vcsstar_store::target_from_bytes(&target).0}),
                        actor,
                        0,
                    )?,
                );
            }
        }
    }
    if wants("pr") {
        let mut query = pull_requests::table
            .filter(pull_requests::repo_id.eq(repo.id))
            .select(PrRow::as_select())
            .into_boxed();
        if let Some(key) = key {
            query = query.filter(pull_requests::id.eq(key_id(key)?));
        }
        for pr in query.load::<PrRow>(conn)? {
            let t = Target::Pr(pr.id);
            let labels = label_names(conn, t)?;
            let assignees = people(iss::assignees_of(conn, t)?);
            let reviewers = people(iss::reviewers_of(conn, pr.id)?);
            items.insert(format!("pr:{}",pr.id),row(conn,"pr",json!({"title":pr.title,"body":pr.body.unwrap_or_default(),"head_ref":pr.head_ref,"base_ref":pr.base_ref,"head_sha":pr.head_sha,"base_sha":pr.base_sha,"state":pr.state,"merge_sha":pr.merged_commit_sha.unwrap_or_default(),"head_remote":pr.head_remote.unwrap_or_default(),"draft":pr.draft,"labels":labels,"assignees":assignees,"reviewers":reviewers}),Some(pr.author_identity_id),crate::to_ms(pr.created_at))?);
        }
    }
    if wants("issue") {
        let mut query = issues::table
            .filter(issues::repo_id.eq(repo.id))
            .select(IssueRow::as_select())
            .into_boxed();
        if let Some(key) = key {
            query = query.filter(issues::id.eq(key_id(key)?));
        }
        for i in query.load::<IssueRow>(conn)? {
            let t = Target::Issue(i.id);
            let labels = label_names(conn, t)?;
            let assignees = people(iss::assignees_of(conn, t)?);
            items.insert(format!("issue:{}",i.id),row(conn,"issue",json!({"title":i.title,"body":i.body.unwrap_or_default(),"state":i.state,"labels":labels,"assignees":assignees}),Some(i.author_identity_id),crate::to_ms(i.created_at))?);
        }
    }
    if wants("label") {
        let mut query = labels::table
            .filter(labels::repo_id.eq(repo.id))
            .select(LabelRow::as_select())
            .into_boxed();
        if let Some(key) = key {
            query = query.filter(labels::id.eq(key_id(key)?));
        }
        for l in query.load::<LabelRow>(conn)? {
            items.insert(format!("label:{}",l.id),row(conn,"label",json!({"name":l.name,"color":l.color,"description":l.description.unwrap_or_default()}),None,crate::to_ms(l.created_at))?);
        }
    }
    if wants("comment") {
        let mut query = pr_comments::table
            .inner_join(pull_requests::table)
            .filter(pull_requests::repo_id.eq(repo.id))
            .select(CommentRow::as_select())
            .into_boxed();
        if let Some(key) = key {
            query = query.filter(pr_comments::id.eq(key_id(key)?));
        }
        for c in query.load::<CommentRow>(conn)? {
            items.insert(format!("comment:{}",c.id),row(conn,"comment",json!({"parent":format!("pr:{}",c.pr_id),"body":c.body,"path":c.path,"line":c.line,"commit_sha":c.commit_sha}),Some(c.author),crate::to_ms(c.created_at))?);
        }
        let mut query = issue_comments::table
            .inner_join(issues::table)
            .filter(issues::repo_id.eq(repo.id))
            .select(IssueCommentRow::as_select())
            .into_boxed();
        if let Some(key) = key {
            query = query.filter(issue_comments::id.eq(key_id(key)?));
        }
        for c in query.load::<IssueCommentRow>(conn)? {
            items.insert(format!("comment:{}",c.id),row(conn,"comment",json!({"parent":format!("issue:{}",c.issue_id),"body":c.body,"path":null,"line":null,"commit_sha":null}),Some(c.author),crate::to_ms(c.created_at))?);
        }
    }
    if wants("review") {
        let mut query = pr_reviews::table
            .inner_join(pull_requests::table)
            .filter(pull_requests::repo_id.eq(repo.id))
            .select(ReviewRow::as_select())
            .into_boxed();
        if let Some(key) = key {
            query = query.filter(pr_reviews::id.eq(key_id(key)?));
        }
        for r in query.load::<ReviewRow>(conn)? {
            items.insert(format!("review:{}",r.id),row(conn,"review",json!({"parent":format!("pr:{}",r.pr_id),"body":r.body.unwrap_or_default(),"state":r.state,"head_sha":r.head_sha_at_review}),Some(r.reviewer),crate::to_ms(r.created_at))?);
        }
    }
    if wants("status") {
        let mut query = statuses::table
            .filter(statuses::repo_id.eq(repo.id))
            .select(StatusRow::as_select())
            .into_boxed();
        if key.is_some() {
            let (sha, context) = suffix
                .split_once(':')
                .ok_or_else(|| Error::invalid("invalid status key"))?;
            let context = percent_encoding::percent_decode_str(context)
                .decode_utf8()
                .map_err(Error::internal)?;
            query = query
                .filter(statuses::sha.eq(sha))
                .filter(statuses::context.eq(context.into_owned()));
        }
        for s in query.load::<StatusRow>(conn)? {
            items.insert(format!("status:{}:{}",s.sha,super::encoded(&s.context)),row(conn,"status",json!({"sha":s.sha,"context":s.context,"state":s.state,"target_url":s.target_url,"description":s.description}),s.reporter,crate::to_ms(s.created_at))?);
        }
    }
    // Keep imported attribution, timestamps, and source links. Content is
    // always read from the native tables so local edits remain authoritative.
    let saved = match key {
        Some(key) => store::object(conn, repo.id, key)?.into_iter().collect(),
        None => store::objects(conn, repo.id)?,
    };
    for saved in saved {
        let original: Item = serde_json::from_value(saved.payload).map_err(Error::internal)?;
        if original.kind == "history" && !saved.deleted {
            items.insert(saved.object_key, original);
            continue;
        }
        if let Some(item) = items.get_mut(&saved.object_key) {
            if item.actor == original.actor {
                item.author = original.author;
                item.created_at = original.created_at;
                item.url = original.url;
            }
        }
    }
    Ok(items)
}
pub fn identity(
    conn: &mut PgConnection,
    c: &store::Connection,
    user: &Value,
) -> Result<Identity, Error> {
    let remote_id = user
        .get("id")
        .map(|v| {
            v.as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| v.to_string())
        })
        .ok_or_else(|| Error::invalid("remote author has no id"))?;
    #[derive(QueryableByName)]
    struct Linked {
        #[diesel(sql_type=SqlUuid)]
        identity_id: Uuid,
    }
    let linked: Option<Linked> = diesel::sql_query(
        "SELECT identity_id FROM sync_links WHERE provider=$1 AND host=$2 AND remote_user_id=$3",
    )
    .bind::<Text, _>(&c.provider)
    .bind::<Text, _>(&c.host)
    .bind::<Text, _>(&remote_id)
    .get_result(conn)
    .optional()?;
    if let Some(link) = linked {
        return Ok(identities::table
            .find(link.identity_id)
            .select(Identity::as_select())
            .first(conn)?);
    }
    if c.provider == "github" {
        return crate::github_link::identity_for_user(conn, user);
    }
    let uid = Uuid::new_v5(
        &Uuid::NAMESPACE_URL,
        format!("https://{}/users/{remote_id}", c.host).as_bytes(),
    );
    let login = user
        .get("username")
        .or_else(|| user.get("login"))
        .and_then(Value::as_str)
        .unwrap_or("remote-user");
    diesel::insert_into(identities::table)
        .values(&NewIdentity {
            id: Uuid::now_v7(),
            lk_user_id: uid,
            lk_domain: &c.host,
            handle: login,
            display_name: Some(login),
            email: None,
            email_verified: false,
        })
        .on_conflict((identities::lk_user_id, identities::lk_domain))
        .do_update()
        .set(identities::handle.eq(login))
        .execute(conn)?;
    Ok(identities::table
        .filter(identities::lk_user_id.eq(uid))
        .filter(identities::lk_domain.eq(&c.host))
        .select(Identity::as_select())
        .first(conn)?)
}
fn key_id(key: &str) -> Result<Uuid, Error> {
    key.split_once(':')
        .and_then(|(_, id)| Uuid::parse_str(id).ok())
        .ok_or_else(|| Error::invalid("invalid sync object key"))
}

/// A poll does not identify the pusher. When the matching GitHub push
/// delivery arrived, use its sender to attribute the PR head event.
pub(super) fn push_sender(
    conn: &mut PgConnection,
    c: &store::Connection,
    update: &RefUpdate,
) -> Result<Option<crate::principal::Principal>, Error> {
    if c.provider != "github" {
        return Ok(None);
    }
    #[derive(QueryableByName)]
    struct Sender {
        #[diesel(sql_type=Jsonb)]
        sender: Value,
    }
    let sha = |target: &Option<RevId>| {
        target
            .as_ref()
            .map(|r| r.0.clone())
            .unwrap_or_else(|| vcsstar_store::hook::ZERO_ID.into())
    };
    let sender = diesel::sql_query("SELECT payload->'sender' AS sender FROM sync_history
        WHERE connection_id=$1 AND remote_id='webhook' AND payload->>'ref'=$2
            AND payload->>'before'=$3 AND payload->>'after'=$4 AND payload->'sender'->>'id' IS NOT NULL
        ORDER BY received_at DESC LIMIT 1")
        .bind::<SqlUuid,_>(c.id).bind::<Text,_>(&update.name).bind::<Text,_>(sha(&update.old))
        .bind::<Text,_>(sha(&update.new)).get_result::<Sender>(conn).optional()?;
    match sender {
        Some(sender) => {
            let author = identity(conn, c, &sender.sender)?;
            crate::principal::Principal::for_role_lookup(conn, author)
        }
        None => Ok(None),
    }
}

/// Apply under a transaction. The engine locks the affected native row and
/// rechecks its value before calling this function.
pub fn apply(
    app: &App,
    conn: &mut PgConnection,
    org: &Org,
    repo: &Repo,
    key: &str,
    item: Option<&Item>,
    connection: &store::Connection,
) -> Result<(), Error> {
    let origin = connection.id.to_string();
    let source = origin.as_str();
    let kind = key.split(':').next().unwrap_or(key);
    outbox::with_origin(source, || {
        conn.transaction::<(),Error,_>(|conn| {
        crate::protection::lock(conn,repo.id)?;
        if kind=="history" {
            store::save_object(conn,repo.id,key,item,source)?;
            emit(conn,org,repo,"sync_applied",key,item.and_then(|i|i.actor))?;
            return Ok(());
        }
        if kind=="ref" {
            let name=key.strip_prefix("ref:").ok_or_else(||Error::invalid("ref key"))?;
            vcsstar_vcs::check_ref_name(name)?;
            if !name.starts_with("refs/heads/") && !name.starts_with("refs/tags/") { return Err(Error::invalid("only branches and tags can sync")); }
            let update=RefUpdate{name:name.into(),old:refs::get(conn,repo.id,name)?,new:item.map(|i|RevId(text(&i.data,"sha").into()))};
            let forced = push::check_sync_ref(app,conn,repo,&update)?;
            let from = super::landing::ref_source(app,conn,repo,&update,connection,source)?;
            push::apply_ref_change(conn,org,repo,None,&update,forced,vec![],from)?;
            let sender = push_sender(conn,connection,&update)?;
            crate::services::prs::on_push(app,conn,org,repo,sender.as_ref(),std::slice::from_ref(&update))?;
        } else if let Some(item)=item {
            if item.kind != kind { return Err(Error::invalid("a destination summary cannot replace the full record")); }
            let mut data=item.data.clone();
            data["id"]=json!(if kind=="settings" {repo.id} else if kind=="status" {Uuid::now_v7()} else {key_id(key)?});
            data["actor"]=json!(item.actor);
            data["created_at"]=json!(crate::from_ms(item.created_at).to_rfc3339());
            if matches!(kind,"pr"|"comment"|"review"|"issue") && item.actor.is_none() {return Err(Error::invalid("collaboration record has no author"));}
            let issue_parent = kind=="comment" && text(&data,"parent").starts_with("issue:");
            let sql=match kind {
                "settings" => "UPDATE repos SET description=$2->>'description',default_branch=$2->>'default_branch',archived=($2->>'archived')::boolean WHERE id=$1",
                "pr" => {
                    let id=key_id(key)?;
                    let number:Option<i32>=pull_requests::table.find(id).select(pull_requests::number).first(conn).optional()?;
                    let number=match number {Some(n)=>n,None=>{
                        #[derive(QueryableByName)] struct N {#[diesel(sql_type=diesel::sql_types::Integer)] number:i32}
                        diesel::sql_query("INSERT INTO pr_counters(repo_id,next_number) VALUES($1,2) ON CONFLICT(repo_id) DO UPDATE SET next_number=pr_counters.next_number+1 RETURNING next_number-1 AS number").bind::<SqlUuid,_>(repo.id).get_result::<N>(conn)?.number
                    }};
                    data["number"]=json!(number);
                    "INSERT INTO pull_requests(id,repo_id,number,title,body,author_identity_id,head_repo_id,head_remote,head_ref,base_ref,head_sha,base_sha,state,merged_commit_sha,created_at,closed_at) VALUES(($2->>'id')::uuid,$1,($2->>'number')::integer,$2->>'title',$2->>'body',($2->>'actor')::uuid,$1,NULLIF($2->>'head_remote',''),$2->>'head_ref',$2->>'base_ref',$2->>'head_sha',$2->>'base_sha',$2->>'state',NULLIF($2->>'merge_sha',''),($2->>'created_at')::timestamptz,CASE WHEN $2->>'state'='open' THEN NULL ELSE now() END) ON CONFLICT(id) DO UPDATE SET title=EXCLUDED.title,body=EXCLUDED.body,head_ref=EXCLUDED.head_ref,base_ref=EXCLUDED.base_ref,head_sha=EXCLUDED.head_sha,base_sha=EXCLUDED.base_sha,state=EXCLUDED.state,merged_commit_sha=EXCLUDED.merged_commit_sha,merge_base_sha=CASE WHEN pull_requests.head_sha<>EXCLUDED.head_sha OR pull_requests.base_sha<>EXCLUDED.base_sha THEN NULL ELSE pull_requests.merge_base_sha END,updated_at=now(),closed_at=EXCLUDED.closed_at WHERE pull_requests.repo_id=$1"
                },
                "issue" => {
                    let id=key_id(key)?;
                    let number:Option<i32>=issues::table.find(id).select(issues::number).first(conn).optional()?;
                    let number=match number {Some(n)=>n,None=>iss::next_number(conn,repo.id)?};
                    data["number"]=json!(number);
                    "INSERT INTO issues(id,repo_id,number,title,body,author_identity_id,state,created_at,closed_at) VALUES(($2->>'id')::uuid,$1,($2->>'number')::integer,$2->>'title',$2->>'body',($2->>'actor')::uuid,$2->>'state',($2->>'created_at')::timestamptz,CASE WHEN $2->>'state'='open' THEN NULL ELSE now() END) ON CONFLICT(id) DO UPDATE SET title=EXCLUDED.title,body=EXCLUDED.body,state=EXCLUDED.state,updated_at=now(),closed_at=CASE WHEN EXCLUDED.state='open' THEN NULL ELSE COALESCE(issues.closed_at,now()) END,closed_by=CASE WHEN EXCLUDED.state='open' THEN NULL ELSE issues.closed_by END WHERE issues.repo_id=$1"
                },
                "label" => {
                    let name=iss::check_label_name(text(&data,"name"))?;
                    let color=iss::check_color(text(&data,"color")).unwrap_or_else(|_|iss::DEFAULT_COLOR.into());
                    if let Some(other)=iss::label_by_name(conn,repo.id,&name,false)? {
                        if other.id!=key_id(key)? {return Err(Error::new(crate::Code::Conflict,format!("label {name} exists here with another identity")));}
                    }
                    data["name"]=json!(name);
                    data["color"]=json!(color);
                    "INSERT INTO labels(id,repo_id,name,color,description) VALUES(($2->>'id')::uuid,$1,$2->>'name',$2->>'color',NULLIF($2->>'description','')) ON CONFLICT(id) DO UPDATE SET name=EXCLUDED.name,color=EXCLUDED.color,description=EXCLUDED.description,updated_at=now() WHERE labels.repo_id=$1"
                },
                "comment" if issue_parent => {
                    let parent=key_id(text(&data,"parent"))?;
                    let valid=issues::table.find(parent).filter(issues::repo_id.eq(repo.id)).select(issues::id).first::<Uuid>(conn).optional()?.is_some();
                    if !valid {return Err(Error::invalid("parent issue is not in this repository"));}
                    data["parent_id"]=json!(parent);
                    "INSERT INTO issue_comments(id,issue_id,author,body,created_at) VALUES(($2->>'id')::uuid,($2->>'parent_id')::uuid,($2->>'actor')::uuid,$2->>'body',($2->>'created_at')::timestamptz) ON CONFLICT(id) DO UPDATE SET body=EXCLUDED.body,edited_at=now() WHERE issue_comments.issue_id IN (SELECT id FROM issues WHERE repo_id=$1)"
                },
                "comment"|"review"=>{
                    let parent=key_id(text(&data,"parent"))?;
                    let valid=pull_requests::table.find(parent).filter(pull_requests::repo_id.eq(repo.id)).select(pull_requests::id).first::<Uuid>(conn).optional()?.is_some();
                    if !valid {return Err(Error::invalid("parent request is not in this repository"));}
                    data["parent_id"]=json!(parent);
                    if kind=="comment" {"INSERT INTO pr_comments(id,pr_id,author,body,path,line,commit_sha,created_at) VALUES(($2->>'id')::uuid,($2->>'parent_id')::uuid,($2->>'actor')::uuid,$2->>'body',$2->>'path',($2->>'line')::integer,$2->>'commit_sha',($2->>'created_at')::timestamptz) ON CONFLICT(id) DO UPDATE SET body=EXCLUDED.body,path=EXCLUDED.path,line=EXCLUDED.line,commit_sha=EXCLUDED.commit_sha,edited_at=now() WHERE pr_comments.pr_id IN (SELECT id FROM pull_requests WHERE repo_id=$1)"}
                    else {"INSERT INTO pr_reviews(id,pr_id,reviewer,state,head_sha_at_review,body,created_at) VALUES(($2->>'id')::uuid,($2->>'parent_id')::uuid,($2->>'actor')::uuid,$2->>'state',$2->>'head_sha',$2->>'body',($2->>'created_at')::timestamptz) ON CONFLICT(id) DO UPDATE SET state=EXCLUDED.state,body=EXCLUDED.body,head_sha_at_review=EXCLUDED.head_sha_at_review,base_sha_at_review=NULL,approval_scope=NULL WHERE pr_reviews.pr_id IN (SELECT id FROM pull_requests WHERE repo_id=$1)"}
                },
                "status"=>"INSERT INTO statuses(id,repo_id,sha,context,state,target_url,description,reporter,created_at) VALUES(($2->>'id')::uuid,$1,$2->>'sha',$2->>'context',$2->>'state',$2->>'target_url',$2->>'description',($2->>'actor')::uuid,($2->>'created_at')::timestamptz) ON CONFLICT(repo_id,sha,context) DO UPDATE SET state=EXCLUDED.state,target_url=EXCLUDED.target_url,description=EXCLUDED.description,reporter=EXCLUDED.reporter,created_at=EXCLUDED.created_at,base_sha=NULL,reported_at=NULL,report_id=NULL,report_source=NULL",
                _=>return Err(Error::invalid("unsupported sync kind"))
            };
            diesel::sql_query(sql).bind::<SqlUuid,_>(repo.id).bind::<Jsonb,_>(data).execute(conn)?;
            match kind {
                "pr" => apply_attributes(conn,repo,Target::Pr(key_id(key)?),&item.data)?,
                "issue" => apply_attributes(conn,repo,Target::Issue(key_id(key)?),&item.data)?,
                _ => {}
            }
            if kind == "pr" {
                let pr: PrRow = pull_requests::table.find(key_id(key)?).select(PrRow::as_select()).first(conn)?;
                let dir = app.store.repo_dir(repo.id);
                let head = RevId(pr.head_sha.clone());
                if app.store.backend().object_exists(&dir,&head,&vec![]) {
                    let name = crate::services::prs::head_ref_name(pr.number);
                    let old = refs::get(conn,repo.id,&name)?;
                    refs::apply(conn,repo.id,&[RefUpdate { old, name, new: Some(head) }],item.actor)?;
                    if pr.state == "open" {
                        crate::services::prs::trial_merge(app,conn,repo,&dir,&pr)?;
                    } else {
                        crate::services::prs::settle_history_base(app,conn,&dir,&pr)?;
                    }
                }
            }
        } else {
            // Keep complete records before a native delete cascades to children.
            let mut deleted = vec![key.to_owned()];
            if kind == "pr" {
                let parent = key_id(key)?;
                let comments = pr_comments::table.filter(pr_comments::pr_id.eq(parent))
                    .select(pr_comments::id).load::<Uuid>(conn)?;
                deleted.extend(comments.into_iter().map(|id| format!("comment:{id}")));
                let reviews = pr_reviews::table.filter(pr_reviews::pr_id.eq(parent))
                    .select(pr_reviews::id).load::<Uuid>(conn)?;
                deleted.extend(reviews.into_iter().map(|id| format!("review:{id}")));
            }
            if kind == "issue" {
                let comments = issue_comments::table.filter(issue_comments::issue_id.eq(key_id(key)?))
                    .select(issue_comments::id).load::<Uuid>(conn)?;
                deleted.extend(comments.into_iter().map(|id| format!("comment:{id}")));
            }
            for deleted_key in deleted {
                if let Some(saved) = current(conn, repo, &deleted_key)? {
                    store::save_object(conn,repo.id,&deleted_key,Some(&saved),source)?;
                    store::save_object(conn,repo.id,&deleted_key,None,source)?;
                }
            }
            let sql=match kind {
                "comment"=>"WITH a AS (DELETE FROM pr_comments WHERE id=$2 AND pr_id IN (SELECT id FROM pull_requests WHERE repo_id=$1)) DELETE FROM issue_comments WHERE id=$2 AND issue_id IN (SELECT id FROM issues WHERE repo_id=$1)",
                "issue"=>"DELETE FROM issues WHERE repo_id=$1 AND id=$2",
                "label"=>"DELETE FROM labels WHERE repo_id=$1 AND id=$2",
                "review"=>"DELETE FROM pr_reviews WHERE id=$2 AND pr_id IN (SELECT id FROM pull_requests WHERE repo_id=$1)",
                "pr"=>"DELETE FROM pull_requests WHERE repo_id=$1 AND id=$2",
                _=>return Ok(())
            };
            diesel::sql_query(sql).bind::<SqlUuid,_>(repo.id).bind::<SqlUuid,_>(key_id(key)?).execute(conn)?;
        }
        store::save_object(conn,repo.id,key,item,source)?;
        emit(conn,org,repo,"sync_applied",key,item.and_then(|i|i.actor))?;
        Ok(())
    })
    })
}
/// Emit only transitions in native state. The caller commits these events,
/// the local mutation, and the replica baseline in one transaction.
pub(super) fn emit_collaboration_change(
    conn: &mut PgConnection,
    org: &Org,
    repo: &Repo,
    c: &store::Connection,
    key: &str,
    before: Option<&Item>,
    after: Option<&Item>,
) -> Result<(), Error> {
    let Some(item) = after.or(before) else {
        return Ok(());
    };
    if !matches!(
        item.kind.as_str(),
        "pr" | "comment" | "review" | "issue" | "label"
    ) || before.zip(after).is_some_and(|(a, b)| a.equivalent(b))
    {
        return Ok(());
    }
    // A first snapshot can contain years of commands and closed PRs. Import
    // their records without presenting historical commands as new actions.
    if before.is_none() && item.created_at / 1000 < c.created_at.unix_timestamp() {
        return Ok(());
    }
    let actor = after
        .and_then(|i| i.actor)
        .map(|id| {
            identities::table
                .find(id)
                .select(Identity::as_select())
                .first(conn)
        })
        .transpose()?;
    let id = key_id(key)?;
    if item.kind == "label" {
        let kind = match (before, after) {
            (_, None) => "label_deleted",
            (None, _) => "label_created",
            _ => "label_updated",
        };
        let label = match after {
            Some(a) => LabelRow {
                id,
                repo_id: repo.id,
                name: text(&a.data, "name").to_string(),
                color: text(&a.data, "color").to_string(),
                description: Some(text(&a.data, "description").to_string()),
                created_at: time::OffsetDateTime::now_utc(),
                updated_at: time::OffsetDateTime::now_utc(),
            },
            None => LabelRow {
                id,
                repo_id: repo.id,
                name: text(&item.data, "name").to_string(),
                color: text(&item.data, "color").to_string(),
                description: None,
                created_at: time::OffsetDateTime::now_utc(),
                updated_at: time::OffsetDateTime::now_utc(),
            },
        };
        let old_name = before
            .zip(after)
            .map(|(b, _)| text(&b.data, "name").to_string())
            .filter(|n| *n != label.name);
        return outbox::with_origin(&c.id.to_string(), || {
            outbox::emit(
                conn,
                iss::label_event(org, repo, None, kind, &label, old_name),
            )?;
            Ok(())
        });
    }
    let parent_key = if matches!(item.kind.as_str(), "pr" | "issue") {
        key.to_string()
    } else {
        text(&item.data, "parent").to_string()
    };
    let on_issue = parent_key.starts_with("issue:");
    let parent = key_id(&parent_key)?;
    let mut kinds: Vec<&'static str> = Vec::new();
    match item.kind.as_str() {
        "pr" | "issue" => {
            let Some(new) = after else { return Ok(()) };
            let state = text(&new.data, "state");
            if before.is_none_or(|old| text(&old.data, "state") != state) {
                kinds.push(match (on_issue, state) {
                    (false, "open") if before.is_some() => "pr_reopened",
                    (false, "open") => "pr_opened",
                    (false, "merged") => "pr_merged",
                    (false, "closed") => "pr_closed",
                    (true, "open") if before.is_some() => "issue_reopened",
                    (true, "open") => "issue_opened",
                    (true, "closed") => "issue_closed",
                    _ => return Err(Error::invalid("unknown state")),
                });
            }
            if let Some(old) = before.map(|b| &b.data) {
                if !on_issue && state == "open" && old["head_sha"] != new.data["head_sha"] {
                    kinds.push("pr_head_moved");
                }
                if !on_issue && state == "open" && old["base_ref"] != new.data["base_ref"] {
                    kinds.push("pr_retargeted");
                }
                if old["title"] != new.data["title"] || old["body"] != new.data["body"] {
                    kinds.push(if on_issue {
                        "issue_updated"
                    } else {
                        "pr_updated"
                    });
                }
                let draft = |d: &Value| d["draft"].as_bool().unwrap_or(false);
                if !on_issue && draft(old) != draft(&new.data) {
                    kinds.push(if draft(&new.data) {
                        "pr_converted_to_draft"
                    } else {
                        "pr_ready_for_review"
                    });
                }
            }
        }
        "comment" => kinds.push(match (before, after, on_issue) {
            (_, None, false) => "pr_comment_deleted",
            (None, _, false) => "pr_comment",
            (_, _, false) => "pr_comment_edited",
            (_, None, true) => "issue_comment_deleted",
            (None, _, true) => "issue_comment",
            (_, _, true) => "issue_comment_edited",
        }),
        "review"
            if after.is_some()
                && before.is_none_or(|old| old.data["state"] != item.data["state"]) =>
        {
            kinds.push("pr_review")
        }
        _ => {}
    }
    outbox::with_origin(&c.id.to_string(), || {
        for kind in &kinds {
            let mut event = if on_issue {
                let issue = issues::table
                    .find(parent)
                    .filter(issues::repo_id.eq(repo.id))
                    .select(IssueRow::as_select())
                    .first(conn)?;
                iss::issue_event(
                    org,
                    repo,
                    None,
                    kind,
                    &issue,
                    (item.kind == "comment").then_some(id),
                )
            } else {
                let pr = pull_requests::table
                    .find(parent)
                    .filter(pull_requests::repo_id.eq(repo.id))
                    .select(PrRow::as_select())
                    .first(conn)?;
                crate::services::prs::pr_event_about(
                    org,
                    repo,
                    None,
                    kind,
                    &pr,
                    (item.kind == "comment").then_some(id),
                    (item.kind == "review").then_some(id),
                )
            };
            event.actor_id = actor.as_ref().map(|a| a.id);
            event.actor = actor.as_ref().map(crate::principal::identity_to_wire);
            outbox::emit(conn, event)?;
        }
        // Label, assignee, and reviewer changes of a request or an issue.
        if let (Some(new), true) = (after, matches!(item.kind.as_str(), "pr" | "issue")) {
            let empty = Value::Null;
            let old = before.map(|b| &b.data).unwrap_or(&empty);
            let t = if on_issue {
                Target::Issue(parent)
            } else {
                Target::Pr(parent)
            };
            let diff = |field: &str, lower: bool| {
                let norm = |v: &Value| -> Vec<String> {
                    strings(v)
                        .into_iter()
                        .map(|s| if lower { s.to_lowercase() } else { s })
                        .collect()
                };
                let (o, n) = (norm(&old[field]), norm(&new.data[field]));
                let added: Vec<String> = n.iter().filter(|x| !o.contains(x)).cloned().collect();
                let removed: Vec<String> = o.iter().filter(|x| !n.contains(x)).cloned().collect();
                (added, removed)
            };
            let (la, lr) = diff("labels", true);
            let mut labels_added = Vec::new();
            for n in la {
                labels_added.extend(iss::label_by_name(conn, repo.id, &n, false)?);
            }
            let mut labels_removed = Vec::new();
            for n in lr {
                labels_removed.extend(iss::label_by_name(conn, repo.id, &n, false)?);
            }
            let mut people = |ids: Vec<String>| -> Result<Vec<Identity>, Error> {
                let mut out = Vec::new();
                for id in ids.iter().filter_map(|s| Uuid::parse_str(s).ok()) {
                    out.extend(
                        identities::table
                            .find(id)
                            .select(Identity::as_select())
                            .first(conn)
                            .optional()?,
                    );
                }
                Ok(out)
            };
            let (aa, ar) = diff("assignees", false);
            let (aa, ar) = (people(aa)?, people(ar)?);
            let (ra, rr) = diff("reviewers", false);
            let (ra, rr) = (people(ra)?, people(rr)?);
            if before.is_some() || !labels_added.is_empty() || !aa.is_empty() || !ra.is_empty() {
                iss::emit_attribute_changes(
                    conn,
                    org,
                    repo,
                    None,
                    actor.as_ref(),
                    t,
                    (&labels_added, &labels_removed),
                    (&aa, &ar),
                    (&ra, &rr),
                )?;
            }
        }
        Ok(())
    })
}

pub fn emit(
    conn: &mut PgConnection,
    org: &Org,
    repo: &Repo,
    kind: &str,
    key: &str,
    actor: Option<Uuid>,
) -> Result<(), Error> {
    outbox::emit(
        conn,
        outbox::Emit {
            lane: outbox::lane_for_repo(&org.name, &repo.name),
            kind,
            repo_id: Some(repo.id),
            org_id: Some(org.id),
            actor_id: actor,
            actor: None,
            repo: Some(vcs::repo_ref(org, repo)),
            org: Some(org.name.clone()),
            subject: Some(key.into()),
            payload: vcsstar_types::EventPayload::Variant5(vcsstar_types::SettingsPayload {
                changed: vec![key.into()],
            }),
        },
    )?;
    Ok(())
}
