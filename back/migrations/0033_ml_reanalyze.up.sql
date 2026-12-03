-- Feature 40 §5.3: an analysis an admin asked to re-run. It stays live until its replacement lands.
ALTER TABLE ml_analyses ADD COLUMN reanalyze boolean NOT NULL DEFAULT false;
CREATE INDEX idx_ml_analyses_reanalyze ON ml_analyses (ml_key) WHERE reanalyze;

-- The replacement's faces are inserted at their indexes before the old ones are deleted.
ALTER TABLE ml_faces
    DROP CONSTRAINT ml_faces_analysis_id_face_index_key,
    ADD CONSTRAINT ml_faces_analysis_id_face_index_key UNIQUE (analysis_id, face_index)
        DEFERRABLE INITIALLY DEFERRED;
