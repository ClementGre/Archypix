-- Calendar templates: '/' separates the levels, and the text of a level names its tag.
-- See doc/features/20_calendar_segmentation.md §4 and §4.2.

-- The name a calendar gave the tag, and the config generation it comes from.
ALTER TABLE tag_metadata
    ADD COLUMN generated_name VARCHAR(128),
    ADD COLUMN generated_at   TIMESTAMP,
    ADD CONSTRAINT tag_metadata_generated_check
        CHECK ((generated_name IS NULL) = (generated_at IS NULL));

-- Same tags as before: a literal '/' becomes '-', which has the same slug, and so does a space for a
-- control character (both are now refused in a template).
UPDATE tagging_services s
SET config = jsonb_set(s.config, '{bands}', (
    SELECT COALESCE(jsonb_agg(
        band || jsonb_build_object('template', to_jsonb(translate(
            regexp_replace(band ->> 'template', '[\u0001-\u001f\u007f-\u009f]', ' ', 'g'), '/.', '-/')))
        ORDER BY ord), '[]'::jsonb)
    FROM jsonb_array_elements(s.config -> 'bands') WITH ORDINALITY AS b(band, ord)))
WHERE s.service_type = 'segmentation' AND jsonb_typeof(s.config -> 'bands') = 'array';

UPDATE tagging_services s
SET config = jsonb_set(s.config, '{bands}', (
    SELECT jsonb_agg(
        CASE WHEN jsonb_typeof(band -> 'parts') = 'object' THEN jsonb_set(band, '{parts}', (
            SELECT COALESCE(jsonb_object_agg(key,
                CASE WHEN jsonb_typeof(part #> '{format,range_sep}') = 'string'
                     THEN jsonb_set(part, '{format,range_sep}', to_jsonb(translate(regexp_replace(
                         part #>> '{format,range_sep}', '[\u0001-\u001f\u007f-\u009f]', ' ', 'g'), '/', '-')))
                     ELSE part END), '{}'::jsonb)
            FROM jsonb_each(band -> 'parts') AS p(key, part)))
        ELSE band END
        ORDER BY ord)
    FROM jsonb_array_elements(s.config -> 'bands') WITH ORDINALITY AS b(band, ord)))
WHERE s.service_type = 'segmentation'
  AND jsonb_path_exists(s.config, '$.bands[*].parts.*.format.range_sep');

-- Calendars whose text differs from their labels: the next run names their tags.
UPDATE tagging_services
SET last_invalidated_at = now() AT TIME ZONE 'utc'
WHERE service_type = 'segmentation'
  AND (jsonb_path_exists(config, '$.bands[*].template ? (@ like_regex "[^A-Za-z0-9_{}/]")')
    OR jsonb_path_exists(config, '$.bands[*].parts.*.format.range_sep ? (@ like_regex "[^A-Za-z0-9_]")'));
