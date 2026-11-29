-- Feature 40 phase 3: grouping models, their groups and decisions, the derived-member cache, and the
-- `grouping` service type / tag source (§6).
CREATE TYPE grouping_kind AS ENUM ('people', 'concepts', 'timeline');

CREATE TABLE grouping_models (
    id         uuid PRIMARY KEY DEFAULT uuid_generate_v4(),
    user_id    uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    kind       grouping_kind NOT NULL,
    name       varchar(255) NOT NULL DEFAULT '',
    requires   ltree[] NOT NULL DEFAULT '{}',
    excludes   ltree[] NOT NULL DEFAULT '{}',
    settings   jsonb NOT NULL DEFAULT '{}',
    created_at timestamp NOT NULL DEFAULT (now() AT TIME ZONE 'utc'),
    updated_at timestamp NOT NULL DEFAULT (now() AT TIME ZONE 'utc')
);
CREATE INDEX idx_grouping_models_user ON grouping_models (user_id);
CREATE UNIQUE INDEX idx_grouping_models_one_people ON grouping_models (user_id) WHERE kind = 'people';
CREATE TRIGGER update_grouping_models_updated_at BEFORE UPDATE ON grouping_models FOR EACH ROW
    EXECUTE FUNCTION update_updated_at_column();

CREATE TABLE model_groups (
    id               uuid PRIMARY KEY DEFAULT uuid_generate_v4(),
    model_id         uuid NOT NULL REFERENCES grouping_models ON DELETE CASCADE,
    slug             text NOT NULL,
    parent_id        uuid REFERENCES model_groups ON DELETE CASCADE,
    hidden           boolean NOT NULL DEFAULT false,
    merged_into      uuid REFERENCES model_groups ON DELETE CASCADE,
    member_count     integer NOT NULL DEFAULT 0,
    cover_picture_id uuid REFERENCES pictures ON DELETE SET NULL,
    cover_focus      real[] CHECK (cover_focus IS NULL OR cardinality(cover_focus) = 4),
    data             jsonb NOT NULL DEFAULT '{}',
    created_at       timestamp NOT NULL DEFAULT (now() AT TIME ZONE 'utc'),
    updated_at       timestamp NOT NULL DEFAULT (now() AT TIME ZONE 'utc'),
    UNIQUE NULLS NOT DISTINCT (model_id, parent_id, slug)
);
CREATE TRIGGER update_model_groups_updated_at BEFORE UPDATE ON model_groups FOR EACH ROW
    EXECUTE FUNCTION update_updated_at_column();

CREATE TABLE rejections (
    model_id   uuid NOT NULL REFERENCES grouping_models ON DELETE CASCADE,
    picture_id uuid NOT NULL REFERENCES pictures ON DELETE CASCADE,
    group_id   uuid NOT NULL REFERENCES model_groups ON DELETE CASCADE,
    created_at timestamp NOT NULL DEFAULT (now() AT TIME ZONE 'utc'),
    PRIMARY KEY (model_id, picture_id, group_id)
);
CREATE INDEX idx_rejections_picture ON rejections (picture_id);

CREATE TABLE derived_members (
    model_id   uuid NOT NULL REFERENCES grouping_models ON DELETE CASCADE,
    picture_id uuid NOT NULL REFERENCES pictures ON DELETE CASCADE,
    group_id   uuid NOT NULL REFERENCES model_groups ON DELETE CASCADE,
    face_id    uuid REFERENCES ml_faces ON DELETE SET NULL,
    how        text NOT NULL CHECK (how IN ('pin', 'manual', 'auto')),
    score      real,
    PRIMARY KEY (model_id, picture_id, group_id)
);
CREATE INDEX idx_derived_members_group ON derived_members (group_id);
CREATE INDEX idx_derived_members_picture ON derived_members (picture_id);

ALTER TYPE service_type ADD VALUE 'grouping';
ALTER TYPE tag_source ADD VALUE 'grouping';

-- Whether the pipeline reads a user's analyses: ML status flips invalidate only then (§3 inv. 7).
-- `::text` because the new enum value is unusable inside this transaction.
CREATE FUNCTION reads_analyses(uid uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT EXISTS (SELECT 1 FROM tagging_services
                    WHERE owner_id = uid AND enabled AND service_type::text = 'grouping')
$$;
