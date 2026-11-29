-- Feature 40 phase 8: owner pull of analyses (§14). `ml_pull_since` is the first unanswered ask
-- for the current key, `ml_retry_at` the next one; asked and no retry due = analyse locally.
ALTER TABLE pictures ADD COLUMN ml_pull_since timestamp, ADD COLUMN ml_retry_at timestamp;
CREATE INDEX idx_pictures_ml_pull ON pictures (ml_retry_at NULLS FIRST)
    WHERE remote_picture_id IS NOT NULL AND deleted_at IS NULL
      AND ml_status IN ('pending', 'failed');

-- Owner identity hints on a received row's faces (§14), the audience of the picture token.
CREATE TABLE ml_face_hints (
    picture_id uuid NOT NULL REFERENCES pictures (id) ON DELETE CASCADE,
    face_id uuid NOT NULL REFERENCES ml_faces (id) ON DELETE CASCADE,
    identity text,
    name text,
    CHECK (num_nonnulls(identity, name) = 1),
    PRIMARY KEY (picture_id, face_id)
);
CREATE INDEX idx_ml_face_hints_face ON ml_face_hints (face_id);

-- ML-only updates (statuses and pull state) leave updated_at, so they never re-announce.
DROP TRIGGER update_pictures_updated_at ON pictures;
CREATE TRIGGER update_pictures_updated_at BEFORE UPDATE ON pictures FOR EACH ROW
    WHEN (OLD.ml_status IS NOT DISTINCT FROM NEW.ml_status
          AND OLD.ml_status_key IS NOT DISTINCT FROM NEW.ml_status_key
          AND OLD.ml_pull_since IS NOT DISTINCT FROM NEW.ml_pull_since
          AND OLD.ml_retry_at IS NOT DISTINCT FROM NEW.ml_retry_at)
    EXECUTE FUNCTION update_updated_at_column();
