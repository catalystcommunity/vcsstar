-- A personal organization belongs to one identity, and an identity has at
-- most one. NULL is a shared organization.
ALTER TABLE orgs ADD COLUMN personal_identity_id uuid UNIQUE REFERENCES identities (id);

-- One person has no one to approve a change. The default rules of a
-- personal repository stop force pushes and deletion only, unless the owner
-- set a number of approvals.
CREATE OR REPLACE FUNCTION seed_branch_protections() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    shared boolean;
    approvals integer;
BEGIN
    SELECT personal_identity_id IS NULL, default_required_approvals
    INTO shared, approvals FROM orgs WHERE id = NEW.org_id;
    INSERT INTO branch_protections(id,repo_id,ref_pattern,required_approvals,dismiss_stale,required_signature_level,required_checks,allowed_merge_kinds,allow_force_push,allow_delete,require_pull_request)
    SELECT gen_random_uuid(),NEW.id,pattern,
           COALESCE(approvals, CASE WHEN shared THEN 1 ELSE 0 END),
           true,'none','{}',ARRAY['merge','squash','rebase'],false,false,
           shared OR COALESCE(approvals, 0) > 0
    FROM unnest(ARRAY['refs/heads/main','refs/heads/master','refs/heads/dev','refs/heads/stage','refs/heads/default','@default']) AS pattern
    ON CONFLICT DO NOTHING;
    RETURN NEW;
END $$;
