-- Feature 40 phase 6: the people model (§6, §7.1) — face pins and flags, anchored members, the
-- routine-owned model state, the user faces switch, and pin remapping on re-analysis.
CREATE TABLE face_pins (
    model_id   uuid NOT NULL REFERENCES grouping_models ON DELETE CASCADE,
    face_id    uuid NOT NULL REFERENCES ml_faces ON DELETE CASCADE,
    person_id  uuid REFERENCES model_groups ON DELETE CASCADE,
    state      text NOT NULL CHECK (state IN ('pinned', 'hold')),
    created_at timestamp NOT NULL DEFAULT (now() AT TIME ZONE 'utc'),
    PRIMARY KEY (model_id, face_id),
    CHECK ((state = 'pinned') = (person_id IS NOT NULL))
);
CREATE INDEX idx_face_pins_face ON face_pins (face_id);
CREATE INDEX idx_face_pins_person ON face_pins (person_id) WHERE person_id IS NOT NULL;

CREATE TABLE face_flags (
    user_id      uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    face_id      uuid NOT NULL REFERENCES ml_faces ON DELETE CASCADE,
    not_a_person boolean NOT NULL DEFAULT true,
    created_at   timestamp NOT NULL DEFAULT (now() AT TIME ZONE 'utc'),
    PRIMARY KEY (user_id, face_id)
);
CREATE INDEX idx_face_flags_face ON face_flags (face_id);

-- A placement that feeds prototypes (§7.1).
ALTER TABLE derived_members ADD COLUMN anchored boolean NOT NULL DEFAULT false;
CREATE INDEX idx_derived_members_face ON derived_members (face_id) WHERE face_id IS NOT NULL;

-- Written by the model routine only (people: the `Person_N` counter, discovery bookkeeping).
ALTER TABLE grouping_models ADD COLUMN state jsonb NOT NULL DEFAULT '{}';

-- NULL: the instance's `ml_faces_default_for_new_users`.
ALTER TABLE user_settings ADD COLUMN faces_enabled boolean;

-- A pending row keeps the key of its last decided status: re-analysis remaps pins from it, and the
-- GC spares its analysis until then.
CREATE INDEX idx_pictures_ml_previous_key ON pictures (ml_status_key)
    WHERE ml_status = 'pending' AND ml_status_key IS NOT NULL;

-- Intersection over union of two `[x, y, w, h]` boxes.
CREATE FUNCTION bbox_iou(a real[], b real[]) RETURNS real LANGUAGE sql IMMUTABLE AS $$
    SELECT CASE WHEN u > 0 THEN (i / u)::real ELSE 0 END
      FROM (SELECT i, a[3] * a[4] + b[3] * b[4] - i AS u
              FROM (SELECT greatest(0, least(a[1] + a[3], b[1] + b[3]) - greatest(a[1], b[1]))
                         * greatest(0, least(a[2] + a[4], b[2] + b[4]) - greatest(a[2], b[2])) AS i) x) y
$$;
