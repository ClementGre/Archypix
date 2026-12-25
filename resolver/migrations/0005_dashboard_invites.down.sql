UPDATE invites SET created_by = 'operator' WHERE created_by IS NULL;
ALTER TABLE invites ALTER COLUMN created_by SET NOT NULL;
