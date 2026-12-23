-- LinkKeys application keys are ML-DSA-65. The Ed25519 keys stay for SSH
-- commit signatures, which OpenSSH cannot make with ML-DSA.
ALTER TABLE instance_keys ADD COLUMN algorithm text NOT NULL DEFAULT 'ed25519'
    CHECK (algorithm IN ('ed25519','ml_dsa_65'));
-- When the home domain accepted the revocation of the application key. The
-- key can still sign commits; `revoked_at` ends every use.
ALTER TABLE instance_keys ADD COLUMN application_revoked_at timestamptz;
