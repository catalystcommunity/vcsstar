-- Draft pull requests. A draft cannot merge.
ALTER TABLE pull_requests ADD COLUMN draft boolean NOT NULL DEFAULT false;

-- Labels: per repository, names unique with case ignored. github_id is the
-- GitHub label ID of the connection that imported or exported the label.
CREATE TABLE labels (
    id uuid PRIMARY KEY,
    repo_id uuid NOT NULL REFERENCES repos(id) ON DELETE CASCADE,
    name text NOT NULL,
    color text NOT NULL DEFAULT 'ededed',
    description text,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX labels_repo_name ON labels (repo_id, lower(name));

-- Issues share the number sequence of pull requests (pr_counters).
CREATE TABLE issues (
    id uuid PRIMARY KEY,
    repo_id uuid NOT NULL REFERENCES repos(id) ON DELETE CASCADE,
    number integer NOT NULL,
    title text NOT NULL,
    body text,
    author_identity_id uuid NOT NULL REFERENCES identities(id),
    state text NOT NULL DEFAULT 'open' CHECK (state IN ('open', 'closed')),
    closed_by uuid REFERENCES identities(id),
    github_number integer,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    closed_at timestamptz,
    UNIQUE (repo_id, number)
);
CREATE INDEX issues_repo_state ON issues (repo_id, state, number DESC);

CREATE TABLE issue_comments (
    id uuid PRIMARY KEY,
    issue_id uuid NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
    author uuid NOT NULL REFERENCES identities(id),
    body text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    edited_at timestamptz
);
CREATE INDEX issue_comments_issue ON issue_comments (issue_id, created_at);

CREATE TABLE pr_labels (
    pr_id uuid NOT NULL REFERENCES pull_requests(id) ON DELETE CASCADE,
    label_id uuid NOT NULL REFERENCES labels(id) ON DELETE CASCADE,
    PRIMARY KEY (pr_id, label_id)
);
CREATE TABLE issue_labels (
    issue_id uuid NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
    label_id uuid NOT NULL REFERENCES labels(id) ON DELETE CASCADE,
    PRIMARY KEY (issue_id, label_id)
);
CREATE TABLE pr_assignees (
    pr_id uuid NOT NULL REFERENCES pull_requests(id) ON DELETE CASCADE,
    identity_id uuid NOT NULL REFERENCES identities(id),
    PRIMARY KEY (pr_id, identity_id)
);
CREATE TABLE issue_assignees (
    issue_id uuid NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
    identity_id uuid NOT NULL REFERENCES identities(id),
    PRIMARY KEY (issue_id, identity_id)
);
CREATE TABLE pr_review_requests (
    pr_id uuid NOT NULL REFERENCES pull_requests(id) ON DELETE CASCADE,
    identity_id uuid NOT NULL REFERENCES identities(id),
    requested_by uuid REFERENCES identities(id),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (pr_id, identity_id)
);
