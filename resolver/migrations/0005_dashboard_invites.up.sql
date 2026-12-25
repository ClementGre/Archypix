-- An invite minted from the fleet dashboard has no creator: 'operator' could be a user's name.
ALTER TABLE invites ALTER COLUMN created_by DROP NOT NULL;
UPDATE invites SET created_by = NULL WHERE created_by = 'operator';
