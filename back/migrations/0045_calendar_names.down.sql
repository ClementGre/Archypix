UPDATE tagging_services s
SET config = jsonb_set(s.config - 'bind_dir_name', '{bands}', (
    SELECT COALESCE(jsonb_agg(
        band || jsonb_build_object('template', translate(band ->> 'template', './', '-.'))
        ORDER BY ord), '[]'::jsonb)
    FROM jsonb_array_elements(s.config -> 'bands') WITH ORDINALITY AS b(band, ord)))
WHERE s.service_type = 'segmentation' AND jsonb_typeof(s.config -> 'bands') = 'array';

ALTER TABLE tag_metadata DROP COLUMN generated_name, DROP COLUMN generated_at;
