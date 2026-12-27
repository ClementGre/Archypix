DROP TABLE incomplete_scan;
DROP TRIGGER update_pictures_updated_at ON pictures;
CREATE TRIGGER update_pictures_updated_at BEFORE UPDATE ON pictures FOR EACH ROW
WHEN (NOT (OLD.ml_status IS DISTINCT FROM NEW.ml_status)
  AND NOT (OLD.ml_status_key IS DISTINCT FROM NEW.ml_status_key)
  AND NOT (OLD.ml_pull_since IS DISTINCT FROM NEW.ml_pull_since)
  AND NOT (OLD.ml_retry_at IS DISTINCT FROM NEW.ml_retry_at))
EXECUTE FUNCTION update_updated_at_column();
ALTER TABLE pictures DROP COLUMN file_incomplete;
