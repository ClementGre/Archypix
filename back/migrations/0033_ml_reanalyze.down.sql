ALTER TABLE ml_faces
    DROP CONSTRAINT ml_faces_analysis_id_face_index_key,
    ADD CONSTRAINT ml_faces_analysis_id_face_index_key UNIQUE (analysis_id, face_index);
DROP INDEX IF EXISTS idx_ml_analyses_reanalyze;
ALTER TABLE ml_analyses DROP COLUMN IF EXISTS reanalyze;
