DROP INDEX idx_pictures_ml_key;
ALTER TABLE pictures DROP COLUMN ml_status, DROP COLUMN ml_key;
DROP TYPE ml_status;

DROP INDEX idx_jobs_pending_claim;
ALTER TABLE jobs DROP COLUMN priority;
CREATE INDEX idx_jobs_pending_claim ON jobs (job_type, created_at) WHERE status = 'pending';

DELETE FROM jobs WHERE job_type = 'ml_analyze';
DROP INDEX uq_edit_picture_inflight;
ALTER TYPE job_type RENAME TO job_type_new;
CREATE TYPE job_type AS ENUM ('gen_thumbnail', 'ml_style', 'ml_people', 'ml_group_location', 'edit_picture');
ALTER TABLE jobs ALTER COLUMN job_type TYPE job_type USING job_type::text::job_type;
DROP TYPE job_type_new;
CREATE UNIQUE INDEX uq_edit_picture_inflight ON jobs (picture_id)
    WHERE job_type = 'edit_picture' AND status IN ('pending', 'processing');
