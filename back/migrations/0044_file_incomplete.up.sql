-- JPEG originals cut short before they were uploaded. See doc/features/45_incomplete_photos.md.

ALTER TABLE pictures ADD COLUMN file_incomplete BOOLEAN;

-- A verdict on unchanged bytes is not a change of the picture.
DROP TRIGGER update_pictures_updated_at ON pictures;
CREATE TRIGGER update_pictures_updated_at BEFORE UPDATE ON pictures FOR EACH ROW
WHEN (NOT (OLD.ml_status IS DISTINCT FROM NEW.ml_status)
  AND NOT (OLD.ml_status_key IS DISTINCT FROM NEW.ml_status_key)
  AND NOT (OLD.ml_pull_since IS DISTINCT FROM NEW.ml_pull_since)
  AND NOT (OLD.ml_retry_at IS DISTINCT FROM NEW.ml_retry_at)
  AND NOT (OLD.file_incomplete IS DISTINCT FROM NEW.file_incomplete
           AND NOT (OLD.file_hash IS DISTINCT FROM NEW.file_hash)))
EXECUTE FUNCTION update_updated_at_column();

-- The admin's scan of older originals: one row, kept so that it survives a restart.
CREATE TABLE incomplete_scan (
    id          BOOLEAN PRIMARY KEY DEFAULT TRUE CHECK (id),
    status      TEXT      NOT NULL CHECK (status IN ('running', 'stopped', 'finished')),
    cursor      UUID,
    checked     BIGINT    NOT NULL DEFAULT 0,
    incomplete  BIGINT    NOT NULL DEFAULT 0,
    undecided   BIGINT    NOT NULL DEFAULT 0,
    failed      BIGINT    NOT NULL DEFAULT 0,
    started_at  TIMESTAMP NOT NULL DEFAULT (now() AT TIME ZONE 'utc'),
    finished_at TIMESTAMP
);
