DROP TRIGGER update_pictures_updated_at ON pictures;
CREATE TRIGGER update_pictures_updated_at BEFORE UPDATE ON pictures FOR EACH ROW
    EXECUTE FUNCTION update_updated_at_column();
ALTER TABLE jobs ALTER COLUMN created_at SET DEFAULT (now() AT TIME ZONE 'utc');
DROP INDEX idx_pictures_ml_stale;
ALTER TABLE pictures DROP COLUMN ml_status_key;
