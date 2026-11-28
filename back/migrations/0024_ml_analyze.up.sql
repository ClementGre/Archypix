-- Feature 40 phase 1: the `ml_analyze` job replaces the three empty ML stubs, jobs get a claim
-- priority, and pictures get their content-keyed ML key and analysis status (§5.1–§5.2).
DELETE FROM jobs WHERE job_type::text IN ('ml_style', 'ml_people', 'ml_group_location');

DROP INDEX uq_edit_picture_inflight;
DROP INDEX idx_jobs_pending_claim;
ALTER TYPE job_type RENAME TO job_type_old;
CREATE TYPE job_type AS ENUM ('gen_thumbnail', 'edit_picture', 'ml_analyze');
ALTER TABLE jobs ALTER COLUMN job_type TYPE job_type USING job_type::text::job_type;
DROP TYPE job_type_old;
CREATE UNIQUE INDEX uq_edit_picture_inflight ON jobs (picture_id)
    WHERE job_type = 'edit_picture' AND status IN ('pending', 'processing');

ALTER TABLE jobs ADD COLUMN priority smallint NOT NULL DEFAULT 0;
CREATE INDEX idx_jobs_pending_claim ON jobs (priority, created_at) WHERE status = 'pending';

CREATE TYPE ml_status AS ENUM ('pending', 'analyzed', 'unsupported', 'failed');
ALTER TABLE pictures
    ADD COLUMN ml_key text GENERATED ALWAYS AS
        (coalesce(content_hash, file_hash, 'pic:' || id::text) || ':' || coalesce(orientation, 1)::text) STORED,
    ADD COLUMN ml_status ml_status NOT NULL DEFAULT 'pending';
CREATE INDEX idx_pictures_ml_key ON pictures (ml_key);
