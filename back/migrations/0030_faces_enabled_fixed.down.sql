DROP TRIGGER create_user_settings ON users;
DROP FUNCTION create_user_settings();
ALTER TABLE user_settings ALTER COLUMN faces_enabled DROP NOT NULL,
                          ALTER COLUMN faces_enabled DROP DEFAULT;
DROP FUNCTION faces_default();
