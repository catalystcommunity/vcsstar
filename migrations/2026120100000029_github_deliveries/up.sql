CREATE UNIQUE INDEX mirror_state_github_name ON mirror_state (lower(github_repo)) WHERE provider='github';
CREATE UNIQUE INDEX sync_connections_github_name ON sync_connections (lower(project)) WHERE provider='github';

CREATE TABLE github_deliveries (
    delivery_id text PRIMARY KEY,
    body_sha256 text NOT NULL UNIQUE,
    repo_id uuid,
    project text NOT NULL,
    event text NOT NULL,
    received_at timestamptz NOT NULL DEFAULT now(),
    state text NOT NULL DEFAULT 'pending' CHECK (state IN ('pending','succeeded','failed','redeliver')),
    generation integer NOT NULL DEFAULT 0,
    attempts integer NOT NULL DEFAULT 0,
    first_failure_at timestamptz,
    last_failure_at timestamptz,
    last_error text,
    resolved_at timestamptz
);
