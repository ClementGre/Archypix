-- Feature 40 §5.3: an analysis an admin asked to re-run. It stays live until its replacement lands.
ALTER TABLE ml_analyses ADD COLUMN reanalyze boolean NOT NULL DEFAULT false;
CREATE INDEX idx_ml_analyses_reanalyze ON ml_analyses (ml_key) WHERE reanalyze;
