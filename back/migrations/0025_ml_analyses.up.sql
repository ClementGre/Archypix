-- Feature 40 phase 2: content-keyed analyses and faces (pgvector), the prompt-embedding cache, and
-- the indexes the ML drain reads (§5.3, §6).
CREATE EXTENSION IF NOT EXISTS vector;

CREATE TABLE ml_analyses (
    id          uuid PRIMARY KEY DEFAULT uuid_generate_v4(),
    ml_key      text NOT NULL,
    model_set   text NOT NULL,
    origin      text NOT NULL DEFAULT 'local' CHECK (origin IN ('local', 'remote')),
    embedding   halfvec(768) NOT NULL,
    analyzed_at timestamp NOT NULL DEFAULT (now() AT TIME ZONE 'utc'),
    UNIQUE (ml_key, model_set)
);

CREATE TABLE ml_faces (
    id          uuid PRIMARY KEY DEFAULT uuid_generate_v4(),
    analysis_id uuid NOT NULL REFERENCES ml_analyses ON DELETE CASCADE,
    face_index  smallint NOT NULL,
    bbox        real[] NOT NULL CHECK (cardinality(bbox) = 4),
    landmarks   real[] NOT NULL CHECK (cardinality(landmarks) = 10),
    score       real NOT NULL,
    eligible    boolean NOT NULL,
    embedding   halfvec(512) NOT NULL,
    UNIQUE (analysis_id, face_index)
);
CREATE INDEX idx_ml_faces_embedding ON ml_faces USING hnsw (embedding halfvec_cosine_ops);

CREATE TABLE ml_text_embeddings (
    model_set text NOT NULL,
    text      text NOT NULL,
    embedding halfvec(768) NOT NULL,
    PRIMARY KEY (model_set, text)
);

CREATE INDEX idx_pictures_ml_status ON pictures (ml_status, local_user_id) WHERE deleted_at IS NULL;
-- The drain skips keys with a live job whoever owns it; the unique live index is per owner.
CREATE INDEX idx_jobs_live_idempotency ON jobs (idempotency_key)
    WHERE idempotency_key IS NOT NULL AND status IN ('pending', 'processing');
