-- Repository-wide pull request merge methods, and organization defaults
-- that a new repository copies when it is created.
ALTER TABLE repos ADD COLUMN allowed_merge_kinds text[] NOT NULL DEFAULT '{}'
    CHECK (allowed_merge_kinds <@ ARRAY['merge','squash','rebase']::text[]);
ALTER TABLE orgs ADD COLUMN default_merge_kinds text[] NOT NULL DEFAULT '{}'
    CHECK (default_merge_kinds <@ ARRAY['merge','squash','rebase']::text[]);
-- NULL keeps the built-in default (one required approval).
ALTER TABLE orgs ADD COLUMN default_required_approvals integer
    CHECK (default_required_approvals IS NULL OR default_required_approvals BETWEEN 0 AND 100);

CREATE FUNCTION repos_default_merge_kinds() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF cardinality(NEW.allowed_merge_kinds) = 0 THEN
        NEW.allowed_merge_kinds := COALESCE(
            (SELECT default_merge_kinds FROM orgs WHERE id = NEW.org_id), '{}');
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER repos_default_merge_kinds BEFORE INSERT ON repos
    FOR EACH ROW EXECUTE FUNCTION repos_default_merge_kinds();

CREATE OR REPLACE FUNCTION seed_branch_protections() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO branch_protections(id,repo_id,ref_pattern,required_approvals,dismiss_stale,required_signature_level,required_checks,allowed_merge_kinds,allow_force_push,allow_delete,require_pull_request)
    SELECT gen_random_uuid(),NEW.id,pattern,
           COALESCE((SELECT default_required_approvals FROM orgs WHERE id = NEW.org_id), 1),
           true,'none','{}',ARRAY['merge','squash','rebase'],false,false,true
    FROM unnest(ARRAY['refs/heads/main','refs/heads/master','refs/heads/dev','refs/heads/stage','refs/heads/default','@default']) AS pattern
    ON CONFLICT DO NOTHING;
    RETURN NEW;
END $$;
