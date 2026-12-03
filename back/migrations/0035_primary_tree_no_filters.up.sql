-- Feature 40 §8: a primary grouping tree shows every group. Existing primaries lose their tree
-- gates and filtering options, and re-run.
UPDATE tagging_services
SET config              = config - 'select' - 'faces_per_picture' - 'min_group_size' - 'unnamed',
    requires            = '{}',
    excludes            = '{}',
    last_invalidated_at = now() AT TIME ZONE 'utc'
WHERE service_type = 'grouping'
  AND config ->> 'primary' = 'true'
  AND (coalesce(config -> 'select', '{}') <> '{}'
    OR config ? 'faces_per_picture'
    OR coalesce((config ->> 'min_group_size')::int, 1) <> 1
    OR config ->> 'unnamed' = 'false'
    OR cardinality(requires) > 0
    OR cardinality(excludes) > 0);
