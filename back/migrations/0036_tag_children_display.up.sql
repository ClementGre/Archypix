-- Features 34/35/40 follow-ups: sort by picture count, how a tag shows its children (tile shape,
-- sidebar thumbnails, collapsed by default), and the people trees' view defaults.

-- Rebuilt rather than `ADD VALUE`, so the backfill below may use `count` in this transaction.
ALTER TYPE tag_order RENAME TO tag_order_old;
CREATE TYPE tag_order AS ENUM ('manual', 'date_from', 'date_to', 'path', 'display_name', 'count');
ALTER TABLE tag_metadata
    ALTER COLUMN children_order DROP DEFAULT,
    ALTER COLUMN children_order TYPE tag_order USING children_order::text::tag_order,
    ALTER COLUMN children_order SET DEFAULT 'manual';
DROP TYPE tag_order_old;

CREATE TYPE tag_tile_shape AS ENUM ('landscape', 'portrait', 'round');

ALTER TABLE tag_metadata
    ADD COLUMN children_collapsed  boolean        NOT NULL DEFAULT false,
    ADD COLUMN children_shape      tag_tile_shape NOT NULL DEFAULT 'landscape',
    ADD COLUMN children_thumbnails boolean        NOT NULL DEFAULT false;

-- Feature 40 §19: existing people trees' roots and category levels take the people view defaults,
-- each field only while at its default; `children_collapsed` only on a row created here.
WITH paths AS (
    SELECT DISTINCT t.owner_id AS user_id, p.path
    FROM tagging_services t
    JOIN grouping_models m ON m.id = (t.config ->> 'model_id')::uuid AND m.kind = 'people'
    CROSS JOIN LATERAL (
        SELECT (t.config ->> 'root')::ltree AS path
        UNION ALL
        SELECT (t.config ->> 'root')::ltree || c::ltree
        FROM jsonb_array_elements_text(
                 coalesce(m.settings -> 'categories', '[]'::jsonb)
                 || jsonb_build_array(coalesce(m.settings ->> 'default_category', 'Others'))) AS c
        WHERE t.config ->> 'by_category' = 'true'
    ) p
    WHERE t.service_type = 'grouping'
)
INSERT INTO tag_metadata (user_id, tag_path, grouping, children_order, children_order_desc,
                          children_shape, children_collapsed)
SELECT user_id, path,
       '{"captured_at": {"kind": "none"}, "ingested_at": {"kind": "none"}, "updated_at": {"kind": "none"}}',
       'count', true, 'portrait', true
FROM paths
ON CONFLICT (user_id, tag_path) DO UPDATE SET
    grouping            = CASE WHEN tag_metadata.grouping = '{}' THEN EXCLUDED.grouping
                               ELSE tag_metadata.grouping END,
    children_order      = CASE WHEN tag_metadata.children_order = 'manual' AND NOT tag_metadata.children_order_desc
                               THEN 'count' ELSE tag_metadata.children_order END,
    children_order_desc = tag_metadata.children_order_desc
                              OR tag_metadata.children_order = 'manual',
    children_shape      = CASE WHEN tag_metadata.children_shape = 'landscape' THEN 'portrait'
                               ELSE tag_metadata.children_shape END;
