DROP TRIGGER update_pictures_updated_at ON pictures;
CREATE TRIGGER update_pictures_updated_at BEFORE UPDATE ON pictures FOR EACH ROW
    WHEN (OLD.ml_status IS NOT DISTINCT FROM NEW.ml_status
          AND OLD.ml_status_key IS NOT DISTINCT FROM NEW.ml_status_key)
    EXECUTE FUNCTION update_updated_at_column();
DROP TABLE ml_face_hints;
DROP INDEX idx_pictures_ml_pull;
ALTER TABLE pictures DROP COLUMN ml_pull_since, DROP COLUMN ml_retry_at;
