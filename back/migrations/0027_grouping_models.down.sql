DELETE FROM tags WHERE source = 'grouping';
DELETE FROM tagging_services WHERE service_type = 'grouping';
DROP TABLE derived_members;
DROP TABLE rejections;
DROP TABLE model_groups;
DROP TABLE grouping_models;
DROP TYPE grouping_kind;
DROP FUNCTION IF EXISTS reads_analyses(uuid);

-- Postgres cannot drop an enum value: rebuild both types without it.
ALTER TYPE service_type RENAME TO service_type_old;
CREATE TYPE service_type AS ENUM ('shared_tag_mapping', 'rule', 'segmentation');
DROP INDEX idx_tagging_services_mapping_share;
ALTER TABLE tagging_services ALTER COLUMN service_type TYPE service_type
    USING service_type::text::service_type;
DROP TYPE service_type_old;
CREATE INDEX idx_tagging_services_mapping_share ON tagging_services ((config ->> 'incoming_share_id'))
    WHERE service_type = 'shared_tag_mapping';

ALTER TYPE tag_source RENAME TO tag_source_old;
CREATE TYPE tag_source AS ENUM ('manual', 'rule', 'segment', 'share_mapping', 'incoming_share');
DROP INDEX uq_picture_tag_manual;
DROP INDEX uq_picture_tag_source;
ALTER TABLE tags ALTER COLUMN source DROP DEFAULT;
ALTER TABLE tags ALTER COLUMN source TYPE tag_source USING source::text::tag_source;
ALTER TABLE tags ALTER COLUMN source SET DEFAULT 'manual';
DROP TYPE tag_source_old;
CREATE UNIQUE INDEX uq_picture_tag_manual ON tags (picture_id, tag_path) WHERE source = 'manual';
CREATE UNIQUE INDEX uq_picture_tag_source ON tags (picture_id, tag_path, source, source_id)
    WHERE source <> 'manual';
