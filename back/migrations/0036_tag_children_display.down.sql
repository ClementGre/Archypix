ALTER TABLE tag_metadata
    DROP COLUMN children_thumbnails,
    DROP COLUMN children_shape,
    DROP COLUMN children_collapsed;

DROP TYPE tag_tile_shape;

-- An enum value cannot be dropped: rebuild the type without `count`.
UPDATE tag_metadata SET children_order = 'manual', children_order_desc = false
WHERE children_order = 'count';
ALTER TYPE tag_order RENAME TO tag_order_old;
CREATE TYPE tag_order AS ENUM ('manual', 'date_from', 'date_to', 'path', 'display_name');
ALTER TABLE tag_metadata
    ALTER COLUMN children_order DROP DEFAULT,
    ALTER COLUMN children_order TYPE tag_order USING children_order::text::tag_order,
    ALTER COLUMN children_order SET DEFAULT 'manual';
DROP TYPE tag_order_old;
