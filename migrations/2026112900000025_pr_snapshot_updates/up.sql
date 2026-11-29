CREATE TABLE pr_snapshot_updates (
    repo_id uuid NOT NULL REFERENCES repos(id) ON DELETE CASCADE,
    ref_name text NOT NULL,
    target bytea,
    actor uuid REFERENCES identities(id) ON DELETE SET NULL,
    retry_at timestamptz NOT NULL DEFAULT now() + interval '1 minute',
    PRIMARY KEY (repo_id, ref_name)
);
CREATE INDEX pr_snapshot_updates_retry ON pr_snapshot_updates(retry_at);

-- Recover open local PR heads left behind by earlier receive hooks.
INSERT INTO pr_snapshot_updates(repo_id, ref_name, target, actor, retry_at)
SELECT DISTINCT r.repo_id, r.name, r.target, r.updated_by, now()
FROM pull_requests p
JOIN repo_refs r ON r.repo_id = COALESCE(p.head_repo_id, p.repo_id) AND r.name = p.head_ref
WHERE p.state = 'open' AND p.head_remote IS NULL AND r.target <> convert_to(p.head_sha, 'UTF8');
