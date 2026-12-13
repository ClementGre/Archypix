DROP TRIGGER stamp_pictures_pipeline_dirty ON pictures;
DROP FUNCTION stamp_pipeline_dirty();
ALTER TABLE pictures DROP COLUMN pipeline_dirty_at;
