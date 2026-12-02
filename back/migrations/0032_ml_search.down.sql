CREATE OR REPLACE FUNCTION reads_analyses(uid uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT EXISTS (SELECT 1 FROM tagging_services
                    WHERE owner_id = uid AND enabled AND service_type::text = 'grouping')
$$;
ALTER TABLE ml_text_embeddings DROP COLUMN last_used_at;
