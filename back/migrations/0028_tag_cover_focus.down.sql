DROP INDEX idx_derived_members_group_score;
CREATE INDEX idx_derived_members_group ON derived_members (group_id);
ALTER TABLE tag_metadata DROP COLUMN cover_focus;
