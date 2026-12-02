-- Text-embedding cache GC (feature 40 §13.1): touched at most daily on use, swept by ml_gc.
ALTER TABLE ml_text_embeddings
    ADD COLUMN last_used_at timestamp NOT NULL DEFAULT (now() AT TIME ZONE 'utc');

-- Rules with ML leaves read analyses too, so a new analysis re-runs them (§3 inv. 7, §11).
CREATE OR REPLACE FUNCTION reads_analyses(uid uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT EXISTS (SELECT 1 FROM tagging_services
                    WHERE owner_id = uid AND enabled
                      AND (service_type = 'grouping'
                           OR (service_type = 'rule' AND jsonb_path_exists(config, 'lax $.** ? (
                                   exists(@.concept_score) || exists(@.similar_to) || exists(@.person)
                                   || exists(@.people_count) || @.field == "face_count"
                                   || @.field == "unknown_face_count")'))))
$$;
