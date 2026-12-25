-- Registration is now closed by default: a server that has users keeps its open default, explicitly
-- (feature 43 §5.8).
INSERT INTO app_settings (key, value)
SELECT 'registration_mode', '"open"'
WHERE EXISTS (SELECT 1 FROM users)
ON CONFLICT (key) DO NOTHING;
