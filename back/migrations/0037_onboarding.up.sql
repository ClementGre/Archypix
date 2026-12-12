-- Feature 41: first-run Welcome dialog and simple/advanced UI. Existing accounts count as onboarded
-- and keep every screen; a new account (row from the `create_user_settings` trigger) starts fresh.
ALTER TABLE user_settings
    ADD COLUMN onboarded_at timestamp without time zone,
    ADD COLUMN advanced_ui  boolean NOT NULL DEFAULT false;

UPDATE user_settings SET onboarded_at = now() AT TIME ZONE 'utc', advanced_ui = true;
