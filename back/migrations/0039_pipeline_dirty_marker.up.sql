-- Every invalidation (`last_pipeline_run_at` set to NULL, by any path) stamps `pipeline_dirty_at`, so a
-- pipeline run marks a picture done only if no invalidation landed after it loaded the picture.
-- Not `updated_at`: ML status flips invalidate without bumping it (announcement staleness).
ALTER TABLE pictures ADD COLUMN pipeline_dirty_at timestamp;

CREATE FUNCTION stamp_pipeline_dirty() RETURNS trigger
    LANGUAGE plpgsql AS
$$
BEGIN
    NEW.pipeline_dirty_at = clock_timestamp() AT TIME ZONE 'utc';
    RETURN NEW;
END;
$$;

-- `UPDATE OF` fires whenever the column is in the SET list, even NULL → NULL (a re-invalidation).
CREATE TRIGGER stamp_pictures_pipeline_dirty
    BEFORE UPDATE OF last_pipeline_run_at ON pictures
    FOR EACH ROW
    WHEN (NEW.last_pipeline_run_at IS NULL)
EXECUTE FUNCTION stamp_pipeline_dirty();
