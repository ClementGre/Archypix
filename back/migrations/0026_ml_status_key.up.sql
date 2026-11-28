-- Feature 40 phase 2 follow-up: the key an ML status was decided for (stale detection by index),
-- per-insert job timestamps (round-robin survives a burst), and ML-only flips leave updated_at.
ALTER TABLE pictures ADD COLUMN ml_status_key text;
UPDATE pictures p SET ml_status_key = p.ml_key
 WHERE p.ml_status <> 'pending'
   AND (p.ml_status <> 'analyzed'
        OR EXISTS (SELECT 1 FROM ml_analyses a WHERE a.ml_key = p.ml_key));
CREATE INDEX idx_pictures_ml_stale ON pictures (id)
    WHERE deleted_at IS NULL AND ml_status <> 'pending'
      AND (ml_status_key IS DISTINCT FROM ml_key
           OR (ml_status = 'unsupported' AND thumbnails_generated_at IS NOT NULL));

ALTER TABLE jobs ALTER COLUMN created_at SET DEFAULT (clock_timestamp() AT TIME ZONE 'utc');

DROP TRIGGER update_pictures_updated_at ON pictures;
CREATE TRIGGER update_pictures_updated_at BEFORE UPDATE ON pictures FOR EACH ROW
    WHEN (OLD.ml_status IS NOT DISTINCT FROM NEW.ml_status
          AND OLD.ml_status_key IS NOT DISTINCT FROM NEW.ml_status_key)
    EXECUTE FUNCTION update_updated_at_column();
