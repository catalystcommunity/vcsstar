//! JSON projection of outbox events for HTTPS webhooks and the UI feed.
//! Field names follow the contract; the payload carries a `type` tag.

use serde_json::{json, Value as Json};
use vcsstar_types::{
    Comment, Event, EventPayload, Identity, Issue, Label, PullRequest, RepoRef, Review,
};

pub fn event_to_json(e: &Event) -> Json {
    let payload = match &e.payload {
        EventPayload::Variant0(p) => json!({
            "type": "push", "ref": p.r#ref, "before": p.before, "after": p.after,
            "forced": p.forced,
            "commits": p.commits.iter().map(|c| json!({
                "id": c.id, "author_name": c.author_name, "author_email": c.author_email,
                "message_head": c.message_head, "signature": c.signature,
            })).collect::<Vec<_>>(),
        }),
        EventPayload::Variant1(p) => json!({
            "type": "ref", "ref": p.r#ref, "before": p.before, "after": p.after,
        }),
        EventPayload::Variant2(p) => json!({
            "base_sha": p.base_sha, "merge_sha": p.merge_sha,
            "type": "pull_request", "number": p.number, "head_sha": p.head_sha,
            "base_ref": p.base_ref, "state": p.state, "merge_kind": p.merge_kind,
            "comment_id": p.comment_id, "review_id": p.review_id,
            "pull_request": p.pull_request.as_ref().map(pull_request),
            "review": p.review.as_ref().map(review),
            "comment": p.comment.as_ref().map(comment),
            "label": p.label.as_ref().map(label),
            "assignee": p.assignee.as_ref().map(identity),
            "requested_reviewer": p.requested_reviewer.as_ref().map(identity),
        }),
        EventPayload::Variant3(p) => json!({
            "type": "release", "tag": p.tag, "name": p.name, "body": p.body,
            "draft": p.draft, "prerelease": p.prerelease,
        }),
        EventPayload::Variant4(p) => json!({
            "type": "mirror", "object_key": p.object_key, "error": p.error,
            "action_kind": p.action_kind,
        }),
        EventPayload::Variant5(p) => json!({ "type": "settings", "changed": p.changed }),
        EventPayload::Variant6(p) => json!({
            "type": "status", "sha": p.sha, "context": p.context, "state": p.state,
            "target_url": p.target_url, "description": p.description,
        }),
        EventPayload::Variant7(p) => json!({
            "type": "membership", "identity": p.identity, "role": p.role, "team": p.team,
        }),
        EventPayload::Variant8(p) => json!({
            "type": "issue", "number": p.number, "issue": p.issue.as_ref().map(issue),
            "comment_id": p.comment_id, "comment": p.comment.as_ref().map(comment),
            "label": p.label.as_ref().map(label),
            "assignee": p.assignee.as_ref().map(identity),
        }),
        EventPayload::Variant9(p) => json!({
            "type": "label", "label": label(&p.label), "old_name": p.old_name,
        }),
    };
    json!({
        "lane": e.lane,
        "seq": e.seq,
        "kind": e.kind,
        "at": e.at,
        "actor": e.actor.as_ref().map(identity),
        "repo": e.repo.as_ref().map(repo_ref),
        "org": e.org,
        "subject": e.subject,
        "payload": payload,
    })
}

fn identity(a: &Identity) -> Json {
    json!({
        "user_id": a.user_id, "domain": a.domain, "handle": a.handle,
        "display_name": a.display_name,
    })
}

fn repo_ref(r: &RepoRef) -> Json {
    json!({"org": r.org, "name": r.name, "instance": r.instance})
}

fn pull_request(p: &PullRequest) -> Json {
    json!({
        "repo": repo_ref(&p.repo), "number": p.number, "title": p.title, "body": p.body,
        "author": identity(&p.author), "state": p.state, "base_ref": p.base_ref,
        "head": {"repo": repo_ref(&p.head.repo), "ref": p.head.r#ref},
        "base_sha": p.base_sha, "head_sha": p.head_sha, "merge_base_sha": p.merge_base_sha,
        "mergeable": p.mergeable, "merge_kind": p.merge_kind,
        "merged_commit": p.merged_commit, "merged_by": p.merged_by.as_ref().map(identity),
        "created_at": p.created_at, "updated_at": p.updated_at, "closed_at": p.closed_at,
        "github_number": p.github_number, "github_url": p.github_url,
        "draft": p.draft.unwrap_or(false),
        "labels": p.labels.iter().flatten().map(label).collect::<Vec<_>>(),
        "assignees": p.assignees.iter().flatten().map(identity).collect::<Vec<_>>(),
        "requested_reviewers": p.requested_reviewers.iter().flatten().map(identity).collect::<Vec<_>>(),
    })
}

fn label(l: &Label) -> Json {
    json!({"id": l.id, "name": l.name, "color": l.color, "description": l.description})
}

fn issue(i: &Issue) -> Json {
    json!({
        "repo": repo_ref(&i.repo), "number": i.number, "title": i.title, "body": i.body,
        "author": identity(&i.author), "state": i.state,
        "labels": i.labels.iter().map(label).collect::<Vec<_>>(),
        "assignees": i.assignees.iter().map(identity).collect::<Vec<_>>(),
        "comments": i.comments, "created_at": i.created_at, "updated_at": i.updated_at,
        "closed_at": i.closed_at, "closed_by": i.closed_by.as_ref().map(identity),
        "github_number": i.github_number, "github_url": i.github_url,
    })
}

fn review(r: &Review) -> Json {
    json!({
        "id": r.id, "number": r.number, "reviewer": identity(&r.reviewer), "state": r.state,
        "body": r.body, "head_sha": r.head_sha, "base_sha": r.base_sha,
        "approval_scope": r.approval_scope, "invalidated": r.invalidated,
        "created_at": r.created_at,
    })
}

fn comment(c: &Comment) -> Json {
    json!({
        "id": c.id, "number": c.number, "author": identity(&c.author), "body": c.body,
        "path": c.path, "line": c.line, "commit_sha": c.commit_sha,
        "created_at": c.created_at, "edited_at": c.edited_at,
    })
}
