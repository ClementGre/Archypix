DROP FUNCTION bbox_iou(real[], real[]);
DROP INDEX idx_pictures_ml_previous_key;
ALTER TABLE user_settings DROP COLUMN faces_enabled;
ALTER TABLE grouping_models DROP COLUMN state;
DROP INDEX idx_derived_members_face;
ALTER TABLE derived_members DROP COLUMN anchored;
DROP TABLE face_flags;
DROP TABLE face_pins;
