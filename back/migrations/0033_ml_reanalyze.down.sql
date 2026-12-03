DROP INDEX IF EXISTS idx_ml_analyses_reanalyze;
ALTER TABLE ml_analyses DROP COLUMN IF EXISTS reanalyze;
