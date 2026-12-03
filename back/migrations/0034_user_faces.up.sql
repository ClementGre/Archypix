-- Feature 40 §10.5: a face the user drew where the detector found none. Per picture row (so per
-- user), always on a person, with no embedding: it only places its person on the picture.
CREATE TABLE user_faces (
    id         uuid PRIMARY KEY DEFAULT uuid_generate_v4(),
    picture_id uuid NOT NULL REFERENCES pictures (id) ON DELETE CASCADE,
    person_id  uuid NOT NULL REFERENCES model_groups (id) ON DELETE CASCADE,
    bbox       real[] NOT NULL CHECK (cardinality(bbox) = 4),
    created_at timestamp NOT NULL DEFAULT (now() AT TIME ZONE 'utc')
);
CREATE INDEX idx_user_faces_picture ON user_faces (picture_id);
CREATE INDEX idx_user_faces_person ON user_faces (person_id);
