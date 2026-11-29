-- Feature 40 phase 6 follow-up: `faces_enabled` is fixed per user — the instance's
-- `ml_faces_default_for_new_users` when the user is created (backfilled now), not a live default.
CREATE FUNCTION faces_default() RETURNS boolean LANGUAGE sql STABLE AS $$
    -- `true` mirrors the setting's code default.
    SELECT coalesce((SELECT (value #>> '{}')::boolean FROM app_settings
                      WHERE key = 'ml_faces_default_for_new_users'), true)
$$;
INSERT INTO user_settings (user_id) SELECT id FROM users ON CONFLICT DO NOTHING;
UPDATE user_settings SET faces_enabled = faces_default() WHERE faces_enabled IS NULL;
ALTER TABLE user_settings ALTER COLUMN faces_enabled SET DEFAULT true,
                          ALTER COLUMN faces_enabled SET NOT NULL;

CREATE FUNCTION create_user_settings() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO user_settings (user_id, faces_enabled) VALUES (NEW.id, faces_default())
    ON CONFLICT DO NOTHING;
    RETURN NEW;
END $$;
CREATE TRIGGER create_user_settings AFTER INSERT ON users FOR EACH ROW
    EXECUTE FUNCTION create_user_settings();
