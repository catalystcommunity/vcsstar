CREATE TABLE storage_audit_settings (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    schedule text NOT NULL DEFAULT '0 6 * * 0',
    parallelism_multiplier integer NOT NULL DEFAULT 3 CHECK (parallelism_multiplier > 0),
    last_slot bigint
);
INSERT INTO storage_audit_settings DEFAULT VALUES;
