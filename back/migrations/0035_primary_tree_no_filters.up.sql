-- Feature 40 §8: a primary grouping tree shows every group. Existing primaries lose their
-- filtering options (`select.subtree` is layout and stays) and re-run. Their tree gates move into
-- the model's scope gates, so no picture the tree left out gets tagged.
UPDATE grouping_models m
SET requires   = ARRAY(SELECT DISTINCT unnest(m.requires || t.requires)),
    excludes   = ARRAY(SELECT DISTINCT unnest(m.excludes || t.excludes)),
    updated_at = now() AT TIME ZONE 'utc'
FROM tagging_services t
WHERE t.service_type = 'grouping'
  AND t.config ->> 'primary' = 'true'
  AND t.config ->> 'model_id' = m.id::text
  AND (cardinality(t.requires) > 0 OR cardinality(t.excludes) > 0);

UPDATE tagging_services
SET config              = (config - 'select' - 'faces_per_picture' - 'min_group_size' - 'unnamed')
                              || CASE WHEN config -> 'select' ? 'subtree'
                                      THEN jsonb_build_object('select', jsonb_build_object('subtree', config -> 'select' -> 'subtree'))
                                      ELSE '{}' END,
    requires            = '{}',
    excludes            = '{}',
    last_invalidated_at = now() AT TIME ZONE 'utc'
WHERE service_type = 'grouping'
  AND config ->> 'primary' = 'true'
  AND (coalesce(config -> 'select', '{}') - 'subtree' <> '{}'
    OR config ? 'faces_per_picture'
    OR coalesce((config ->> 'min_group_size')::int, 1) <> 1
    OR config ->> 'unnamed' = 'false'
    OR cardinality(requires) > 0
    OR cardinality(excludes) > 0);
