-- `GET /activity` counts a user's metadata writes still waiting; holds just those rows.
CREATE INDEX idx_pictures_exif_waiting ON pictures (local_user_id)
    WHERE exif_sync_status IN ('pending', 'pending_job_creation');
