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

ALTER TABLE orgs DROP COLUMN personal_identity_id;
