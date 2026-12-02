-- Incremental connection passes. A partial pass reads only the requests
-- that changed after `pulls_watermark`. A full pass reads everything and
-- runs when `full_pass_after` is due or the watermark is unset.
ALTER TABLE sync_connections
    ADD COLUMN pulls_watermark timestamptz,
    ADD COLUMN full_pass_after timestamptz;
