-- The report that last set a status row from GitHub: its own time, GitHub's
-- id of the report, and the source of that id ('status' or 'check_run').
-- A report older than the one applied is dropped. A local set clears all three.
ALTER TABLE statuses
    ADD COLUMN reported_at timestamptz,
    ADD COLUMN report_id bigint,
    ADD COLUMN report_source text;
