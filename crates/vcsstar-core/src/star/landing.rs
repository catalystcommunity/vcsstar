//! A pull request that merged at a connected system also moves its target
//! branch here. A branch whose merge authority is `local` accepts that move
//! only when this instance would have permitted the same merge: the merge
//! gates run against the head that was checked here, and the merged content
//! must be the content of that head. The branch and the pull request change
//! in one transaction, so `pr_merged` never precedes the branch.
use super::{engine, local, remote, store, text, Item};
use crate::{
    mirror,
    protection::{self, Source},
    push,
    services::{
        prs::{self, PrRow},
        repos::protections_for,
    },
    vcs, App, Code, Error,
};
use diesel::prelude::*;
use vcsstar_db::{
    models::{Org, Repo},
    schema::pull_requests,
};
use vcsstar_store::refs::{self, RefUpdate};
use vcsstar_vcs::{Env, MergeKind, RevId, RevisionInfo};

/// More commits than this in one merge are not compared.
const MAX_COMMITS: usize = 10_000;

fn refused(message: impl Into<String>) -> Error {
    // Not `Conflict`: a refusal waits for the checks, not for a resolver.
    Error::new(Code::PreconditionFailed, message)
}

/// The remote request is merged and its local record is not. A request from
/// before the connection is history: its merge emits no event and does not
/// move a branch.
pub(super) fn lands(c: &store::Connection, local: Option<&Item>, remote: &Item) -> bool {
    remote.kind == "pr"
        && text(&remote.data, "state") == "merged"
        && match local {
            Some(l) => l.kind == "pr" && text(&l.data, "state") != "merged",
            None => remote.created_at / 1000 >= c.created_at.unix_timestamp(),
        }
}

pub(super) fn base_key(pr: &Item) -> String {
    format!("ref:{}", text(&pr.data, "base_ref"))
}

/// The merge commit. GitLab names none for a fast-forward merge: the head
/// itself is then on the branch.
fn merge_commit(pr: &Item) -> RevId {
    let sha = match text(&pr.data, "merge_sha") {
        "" => text(&pr.data, "head_sha"),
        sha => sha,
    };
    RevId(sha.into())
}

/// Get the merge commit from the target branch of the destination. The
/// caller holds the key lock of that branch.
pub(super) fn fetch(
    app: &App,
    conn: &mut PgConnection,
    c: &store::Connection,
    dir: &std::path::Path,
    pr: &Item,
) -> Result<(), Error> {
    let merged = merge_commit(pr);
    let backend = app.store.backend();
    let base = text(&pr.data, "base_ref");
    vcsstar_vcs::check_ref_name(base)?;
    if !backend.object_exists(dir, &merged, &Env::new()) {
        let client = remote::client_for(app, conn, c, None, "import_fetch")?;
        let destination = format!(
            "refs/vcsstar/sync/{}/{}",
            c.id,
            super::digest(&serde_json::json!(base_key(pr)))
        );
        match mirror::fetch_ref_for(
            dir,
            &c.git_url(app),
            (!client.token.is_empty()).then_some(client.token.as_str()),
            base,
            &destination,
            c.provider == "github",
        ) {
            Ok(()) => {}
            // The target branch can be gone after a stacked merge.
            Err(e) if e.message().contains("couldn't find remote ref") => return Ok(()),
            Err(e) => return Err(e.into()),
        }
    }
    if backend.object_exists(dir, &merged, &Env::new()) {
        vcs::capture(app, conn, c.repo_id, dir, &[], &[merged])?;
    }
    Ok(())
}

/// A matching branch rule names another authority than this connection.
fn gated(
    conn: &mut PgConnection,
    repo: &Repo,
    name: &str,
    c: &store::Connection,
) -> Result<bool, Error> {
    let source = c.id.to_string();
    Ok(protections_for(conn, repo.id)?.iter().any(|rule| {
        protection::matches(rule, name, &repo.default_branch) && rule.merge_authority != source
    }))
}

/// The merge methods that can make `made` from `head` on the branch tip.
/// `made` and `head` are the commits that each adds to the tip, newest
/// first. A squash and a rebase of one commit are the same thing.
fn merge_kinds(tip: &RevId, made: &[RevisionInfo], head: &[RevisionInfo]) -> Vec<MergeKind> {
    let (Some(top), Some(checked)) = (made.first(), head.first()) else {
        return vec![];
    };
    if top.tree != checked.tree {
        return vec![];
    }
    if top.parents == [tip.clone(), checked.id.clone()] {
        return vec![MergeKind::Merge];
    }
    let mut kinds = Vec::new();
    if made
        .iter()
        .chain(head)
        .all(|revision| revision.parents.len() == 1)
        && made.len() == head.len()
        && made.iter().zip(head).all(|(a, b)| a.tree == b.tree)
    {
        kinds.push(MergeKind::Rebase);
    }
    if made.len() == 1 && top.parents == [tip.clone()] {
        kinds.push(MergeKind::Squash);
    }
    kinds
}

/// Run the merge gates of the branch for a merge that another system made.
/// `pr` carries the head that merged. No account overrides a gate here.
fn check_merge(
    app: &App,
    conn: &mut PgConnection,
    repo: &Repo,
    pr: &PrRow,
    tip: &RevId,
    merged: &RevId,
) -> Result<(), Error> {
    let dir = app.store.repo_dir(repo.id);
    let backend = app.store.backend();
    let head = RevId(pr.head_sha.clone());
    for id in [&head, merged] {
        if !backend.object_exists(&dir, id, &Env::new()) {
            return Err(refused(format!("merge of #{}: {id} is missing", pr.number)));
        }
    }
    if !backend.is_ancestor(&dir, tip, merged, &Env::new())? {
        return Err(refused(format!(
            "merge of #{}: {merged} is not a fast-forward of {} at {tip}",
            pr.number, pr.base_ref
        )));
    }
    let made = backend.rev_list(&dir, Some(tip), merged, MAX_COMMITS, &Env::new())?;
    let checked = backend.rev_list(&dir, Some(tip), &head, MAX_COMMITS, &Env::new())?;
    let kinds = merge_kinds(tip, &made, &checked);
    // One commit fits two methods: take the one that the rules permit.
    let usable = prs::usable_merge_kinds(app, conn, repo, &pr.base_ref, None)?;
    let kind = kinds
        .iter()
        .find(|k| usable.contains(&k.as_str()))
        .or(kinds.first());
    let Some(kind) = kind else {
        return Err(refused(format!(
            "merge of #{}: the content of {merged} is not the content of head {head}",
            pr.number
        )));
    };
    // The checks must name the tip that the merge extends.
    let mut pr = pr.clone();
    pr.base_sha = tip.0.clone();
    prs::check_gates(app, conn, repo, &dir, &pr, *kind, None)
}

/// Move the target branch for a request that merged at the connection.
/// Call it in the transaction that records the merge, with the repository
/// row and the key lock of the branch held. An error keeps the request open.
pub(super) fn move_base(
    app: &App,
    conn: &mut PgConnection,
    org: &Org,
    repo: &Repo,
    key: &str,
    pr: &Item,
    c: &store::Connection,
) -> Result<(), Error> {
    let name = text(&pr.data, "base_ref");
    let Some(tip) = refs::get(conn, repo.id, name)? else {
        return Ok(());
    };
    let merged = merge_commit(pr);
    let dir = app.store.repo_dir(repo.id);
    let backend = app.store.backend();
    let contains = |a: &RevId, b: &RevId| {
        backend.object_exists(&dir, a, &Env::new())
            && backend
                .is_ancestor(&dir, a, b, &Env::new())
                .unwrap_or(false)
    };
    if contains(&merged, &tip) {
        return Ok(());
    }
    let source = c.id.to_string();
    let accepted = if gated(conn, repo, name, c)? {
        let mut row: PrRow = pull_requests::table
            .find(engine::pr_id(key)?)
            .select(PrRow::as_select())
            .first(conn)?;
        row.base_ref = name.into();
        row.head_sha = text(&pr.data, "head_sha").into();
        row.draft = pr.data["draft"].as_bool().unwrap_or(row.draft);
        check_merge(app, conn, repo, &row, &tip, &merged)?;
        Source::CheckedMerge(&source)
    } else if contains(&tip, &merged) {
        Source::Connection(&source)
    } else {
        // The branch follows the connection; its own import decides.
        return Ok(());
    };
    let update = RefUpdate {
        name: name.into(),
        old: Some(tip),
        new: Some(merged),
    };
    let base = base_key(pr);
    crate::outbox::with_origin(&source, || {
        let forced = push::check_sync_ref(app, conn, repo, &update)?;
        push::apply_ref_change(conn, org, repo, None, &update, forced, vec![], accepted)?;
        let sender = local::push_sender(conn, c, &update)?;
        prs::on_push(
            app,
            conn,
            org,
            repo,
            sender.as_ref(),
            std::slice::from_ref(&update),
        )
    })?;
    // The destination had this commit on the branch. Later commits there
    // are a remote change, not a conflict with this move.
    let now = local::current(conn, repo, &base)?;
    store::save_replica(
        conn,
        c.id,
        &base,
        Some(&base),
        now.as_ref(),
        now.as_ref(),
        "synced",
        None,
    )?;
    store::save_object(conn, repo.id, &base, now.as_ref(), &source)
}

/// The source of an inbound branch update. An update to a branch with
/// another authority passes as a checked merge when it is the merge commit
/// of a request that is already recorded as merged here.
pub(super) fn ref_source<'a>(
    app: &App,
    conn: &mut PgConnection,
    repo: &Repo,
    update: &RefUpdate,
    c: &store::Connection,
    source: &'a str,
) -> Result<Source<'a>, Error> {
    let (Some(tip), Some(new)) = (&update.old, &update.new) else {
        return Ok(Source::Connection(source));
    };
    if !gated(conn, repo, &update.name, c)? {
        return Ok(Source::Connection(source));
    }
    let row: Option<PrRow> = pull_requests::table
        .filter(pull_requests::repo_id.eq(repo.id))
        .filter(pull_requests::state.eq("merged"))
        .filter(pull_requests::base_ref.eq(&update.name))
        .filter(pull_requests::merged_commit_sha.eq(&new.0))
        .order(pull_requests::number.desc())
        .select(PrRow::as_select())
        .first(conn)
        .optional()?;
    let Some(row) = row else {
        return Ok(Source::Connection(source));
    };
    check_merge(app, conn, repo, &row, tip, new)?;
    Ok(Source::CheckedMerge(source))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn revision(id: &str, parents: &[&str], tree: &str) -> RevisionInfo {
        RevisionInfo {
            id: RevId(id.into()),
            parents: parents.iter().map(|p| RevId((*p).into())).collect(),
            tree: tree.into(),
            author_name: String::new(),
            author_email: String::new(),
            authored_at_ms: 0,
            committer_name: String::new(),
            committer_email: String::new(),
            committed_at_ms: 0,
            message: String::new(),
            signature: None,
        }
    }

    #[test]
    fn the_shape_of_a_merge_names_its_method() {
        let tip = RevId("t".into());
        let head = [revision("b", &["a"], "2"), revision("a", &["t"], "1")];
        let kinds = |made: &[RevisionInfo]| merge_kinds(&tip, made, &head);
        let rebased = [revision("y", &["x"], "2"), revision("x", &["t"], "1")];
        assert_eq!(kinds(&rebased), [MergeKind::Rebase]);
        assert_eq!(kinds(&[revision("s", &["t"], "2")]), [MergeKind::Squash]);
        let merge = [
            revision("m", &["t", "b"], "2"),
            head[0].clone(),
            head[1].clone(),
        ];
        assert_eq!(kinds(&merge), [MergeKind::Merge]);
        // A commit that the checked head does not have.
        let hidden = [revision("y", &["x"], "2"), revision("x", &["t"], "9")];
        assert!(kinds(&hidden).is_empty());
        assert!(kinds(&[revision("s", &["t"], "9")]).is_empty());
        assert!(kinds(&[]).is_empty());
        // One commit: the two methods give the same result.
        assert_eq!(
            merge_kinds(&tip, &[revision("x", &["t"], "1")], &head[1..]),
            [MergeKind::Rebase, MergeKind::Squash]
        );
    }
}
