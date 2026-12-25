-- Registration is now closed by default: a server that has users keeps its open default, explicitly
-- (feature 43 §5.8).
INSERT INTO resolver_settings (key, value)
SELECT 'registration_mode', '"open"'
WHERE EXISTS (SELECT 1 FROM user_mappings)
ON CONFLICT (key) DO NOTHING;
