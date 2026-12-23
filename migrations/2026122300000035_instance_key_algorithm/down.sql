DELETE FROM instance_keys WHERE algorithm <> 'ed25519';
ALTER TABLE instance_keys DROP COLUMN application_revoked_at;
ALTER TABLE instance_keys DROP COLUMN algorithm;
