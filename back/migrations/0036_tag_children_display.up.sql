-- Features 34/35 follow-ups: sort by picture count, and how a tag shows its children (tile shape,
-- sidebar thumbnails, collapsed by default).
ALTER TYPE tag_order ADD VALUE 'count';

CREATE TYPE tag_tile_shape AS ENUM ('landscape', 'portrait', 'round');

ALTER TABLE tag_metadata
    ADD COLUMN children_collapsed  boolean        NOT NULL DEFAULT false,
    ADD COLUMN children_shape      tag_tile_shape NOT NULL DEFAULT 'landscape',
    ADD COLUMN children_thumbnails boolean        NOT NULL DEFAULT false;
