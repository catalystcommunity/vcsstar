CREATE OR REPLACE FUNCTION seed_branch_protections() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO branch_protections(id,repo_id,ref_pattern,required_approvals,dismiss_stale,required_signature_level,required_checks,allowed_merge_kinds,allow_force_push,allow_delete,require_pull_request)
    SELECT gen_random_uuid(),NEW.id,pattern,1,true,'none','{}',ARRAY['merge','squash','rebase'],false,false,true
    FROM unnest(ARRAY['refs/heads/main','refs/heads/master','refs/heads/dev','refs/heads/stage','refs/heads/default','@default']) AS pattern
    ON CONFLICT DO NOTHING;
    RETURN NEW;
END $$;
DROP TRIGGER repos_default_merge_kinds ON repos;
DROP FUNCTION repos_default_merge_kinds();
ALTER TABLE orgs DROP COLUMN default_required_approvals;
ALTER TABLE orgs DROP COLUMN default_merge_kinds;
ALTER TABLE repos DROP COLUMN allowed_merge_kinds;
