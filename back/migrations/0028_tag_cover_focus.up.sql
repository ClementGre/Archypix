-- Feature 40 phase 4 (§12): a tag cover's focus box, `[x, y, w, h]` normalised in the raw-pixel frame.
ALTER TABLE tag_metadata
    ADD COLUMN cover_focus real[] CHECK (cover_focus IS NULL OR cardinality(cover_focus) = 4);

-- A group's derived cover is its best-scored member.
DROP INDEX idx_derived_members_group;
CREATE INDEX idx_derived_members_group_score ON derived_members (group_id, score DESC NULLS LAST);
