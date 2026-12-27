
CREATE SCHEMA public;

CREATE TYPE public.grouping_kind AS ENUM (
    'people',
    'concepts',
    'timeline'
);

CREATE TYPE public.hemisphere AS ENUM (
    'north',
    'south'
);

CREATE TYPE public.job_status AS ENUM (
    'pending',
    'processing',
    'completed',
    'failed'
);

CREATE TYPE public.job_type AS ENUM (
    'gen_thumbnail',
    'edit_picture',
    'ml_analyze'
);

CREATE TYPE public.ml_status AS ENUM (
    'pending',
    'analyzed',
    'unsupported',
    'failed'
);

CREATE TYPE public.picture_deleted_reason AS ENUM (
    'manual',
    'boomerang',
    'content_dedupe'
);

CREATE TYPE public.picture_exif_sync_status AS ENUM (
    'synced',
    'pending',
    'unsupported_mime',
    'pending_job_creation',
    'write_failed',
    'unsupported_file',
    'extracting',
    'extract_failed'
);

CREATE TYPE public.public_share_status AS ENUM (
    'active',
    'revoked'
);

CREATE TYPE public.safe_delete_mode AS ENUM (
    'singleBranch',
    'fullDelete'
);

CREATE TYPE public.sensitive_display_mode AS ENUM (
    'visible',
    'blurred',
    'redacted',
    'hidden'
);

CREATE TYPE public.service_type AS ENUM (
    'shared_tag_mapping',
    'rule',
    'segmentation',
    'grouping'
);

CREATE TYPE public.share_status AS ENUM (
    'pending',
    'pending_first_announcement',
    'active',
    'errored',
    'revoked',
    'tombstoned'
);

CREATE TYPE public.tag_order AS ENUM (
    'manual',
    'date_from',
    'date_to',
    'path',
    'display_name',
    'count'
);

CREATE TYPE public.tag_source AS ENUM (
    'manual',
    'rule',
    'segment',
    'share_mapping',
    'incoming_share',
    'grouping'
);

CREATE TYPE public.tag_subtag_placement AS ENUM (
    'top',
    'in_sections'
);

CREATE TYPE public.tag_tile_shape AS ENUM (
    'landscape',
    'portrait',
    'round'
);

CREATE TYPE public.tag_view_mode AS ENUM (
    'direct',
    'subtag',
    'all'
);

CREATE TYPE public.versioning_mode AS ENUM (
    'none',
    'original_copy',
    'full_versioning'
);

CREATE FUNCTION public.bbox_iou(a real[], b real[]) RETURNS real
    LANGUAGE sql IMMUTABLE
    AS $$
    SELECT CASE WHEN u > 0 THEN (i / u)::real ELSE 0 END
      FROM (SELECT i, a[3] * a[4] + b[3] * b[4] - i AS u
              FROM (SELECT greatest(0, least(a[1] + a[3], b[1] + b[3]) - greatest(a[1], b[1]))
                         * greatest(0, least(a[2] + a[4], b[2] + b[4]) - greatest(a[2], b[2])) AS i) x) y
$$;

CREATE FUNCTION public.create_user_settings() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
BEGIN
    INSERT INTO user_settings (user_id, faces_enabled) VALUES (NEW.id, faces_default())
    ON CONFLICT DO NOTHING;
    RETURN NEW;
END $$;

CREATE FUNCTION public.drop_user_faces_on_new_content() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
BEGIN
    DELETE FROM user_faces WHERE picture_id = NEW.id;
    RETURN NULL;
END;
$$;

CREATE FUNCTION public.faces_default() RETURNS boolean
    LANGUAGE sql STABLE
    AS $$
    -- `true` mirrors the setting's code default.
    SELECT coalesce((SELECT (value #>> '{}')::boolean FROM app_settings
                      WHERE key = 'ml_faces_default_for_new_users'), true)
$$;

CREATE FUNCTION public.get_pictures_under_tag(tag_prefix public.ltree) RETURNS TABLE(picture_id uuid)
    LANGUAGE plpgsql STABLE
    AS $$
BEGIN
    RETURN QUERY
        SELECT DISTINCT t.picture_id
        FROM tags t
        WHERE t.tag_path <@ tag_prefix -- tag_path is descendant of or equal to tag_prefix
          AND NOT EXISTS (SELECT 1
                          FROM pictures p
                          WHERE p.id = t.picture_id
                            AND p.deleted_at IS NOT NULL);
END;
$$;

CREATE FUNCTION public.picture_has_tag(picture_uuid uuid, target_tag public.ltree) RETURNS boolean
    LANGUAGE plpgsql STABLE
    AS $$
BEGIN
    RETURN EXISTS (SELECT 1
                   FROM tags
                   WHERE picture_id = picture_uuid
                     AND (
                       tag_path = target_tag -- exact match
                           OR tag_path <@ target_tag -- stored tag is a descendant; target is a virtual ancestor
                       ));
END;
$$;

CREATE FUNCTION public.reads_analyses(uid uuid) RETURNS boolean
    LANGUAGE sql STABLE
    AS $_$
    SELECT EXISTS (SELECT 1 FROM tagging_services
                    WHERE owner_id = uid AND enabled
                      AND (service_type = 'grouping'
                           OR (service_type = 'rule' AND jsonb_path_exists(config, 'lax $.** ? (
                                   exists(@.concept_score) || exists(@.similar_to) || exists(@.person)
                                   || exists(@.people_count) || @.field == "face_count"
                                   || @.field == "unknown_face_count")'))))
$_$;

CREATE FUNCTION public.sensitive_pictures(holder uuid) RETURNS TABLE(picture_id uuid)
    LANGUAGE sql STABLE PARALLEL SAFE
    AS $$
SELECT DISTINCT t.picture_id
  FROM tag_metadata m
  JOIN tags t ON t.tag_path <@ m.tag_path
  JOIN pictures p ON p.id = t.picture_id AND p.local_user_id = holder
 WHERE m.user_id = holder AND m.sensitive AND nlevel(m.tag_path) > 0
$$;

CREATE FUNCTION public.stamp_pipeline_dirty() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
BEGIN
    NEW.pipeline_dirty_at = clock_timestamp() AT TIME ZONE 'utc';
    RETURN NEW;
END;
$$;

CREATE FUNCTION public.update_file_modified_at_column() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
BEGIN
    NEW.file_modified_at = (now() at time zone 'utc');
    RETURN NEW;
END;
$$;

CREATE FUNCTION public.update_updated_at_column() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
BEGIN
    NEW.updated_at = (now() at time zone 'utc');
    RETURN NEW;
END;
$$;

CREATE FUNCTION public.user_storage_pictures() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
DECLARE
    d_orig_live  bigint := 0;
    d_orig_trash bigint := 0;
    d_ver_live   bigint := 0;
    d_ver_trash  bigint := 0;
    vsum         bigint;
    uid          uuid;
BEGIN
    -- OLD contribution (UPDATE, DELETE).
    IF (TG_OP = 'UPDATE' OR TG_OP = 'DELETE') AND OLD.remote_picture_id IS NULL THEN
        IF OLD.deleted_at IS NULL THEN
            d_orig_live := d_orig_live - COALESCE(OLD.file_size, 0);
        ELSE
            d_orig_trash := d_orig_trash - COALESCE(OLD.file_size, 0);
        END IF;
    END IF;

    -- NEW contribution (INSERT, UPDATE).
    IF (TG_OP = 'INSERT' OR TG_OP = 'UPDATE') AND NEW.remote_picture_id IS NULL THEN
        IF NEW.deleted_at IS NULL THEN
            d_orig_live := d_orig_live + COALESCE(NEW.file_size, 0);
        ELSE
            d_orig_trash := d_orig_trash + COALESCE(NEW.file_size, 0);
        END IF;
    END IF;

    -- Trash-state flip: move this picture's version bytes between the version buckets.
    IF TG_OP = 'UPDATE' AND NEW.remote_picture_id IS NULL
        AND (OLD.deleted_at IS NULL) <> (NEW.deleted_at IS NULL) THEN
        SELECT COALESCE(SUM(file_size), 0) INTO vsum FROM picture_versions WHERE picture_id = NEW.id;
        IF NEW.deleted_at IS NULL THEN
            d_ver_live := d_ver_live + vsum;
            d_ver_trash := d_ver_trash - vsum;
        ELSE
            d_ver_live := d_ver_live - vsum;
            d_ver_trash := d_ver_trash + vsum;
        END IF;
    END IF;

    -- Delete: also drop this picture's version bytes before the cascade removes them.
    IF TG_OP = 'DELETE' AND OLD.remote_picture_id IS NULL THEN
        SELECT COALESCE(SUM(file_size), 0) INTO vsum FROM picture_versions WHERE picture_id = OLD.id;
        IF OLD.deleted_at IS NULL THEN
            d_ver_live := d_ver_live - vsum;
        ELSE
            d_ver_trash := d_ver_trash - vsum;
        END IF;
    END IF;

    IF TG_OP = 'DELETE' THEN uid := OLD.local_user_id; ELSE uid := NEW.local_user_id; END IF;

    IF d_orig_live <> 0 OR d_orig_trash <> 0 OR d_ver_live <> 0 OR d_ver_trash <> 0 THEN
        INSERT INTO user_storage (user_id, originals_bytes, originals_trashed_bytes,
                                  versions_bytes, versions_trashed_bytes)
        VALUES (uid, d_orig_live, d_orig_trash, d_ver_live, d_ver_trash)
        ON CONFLICT (user_id) DO UPDATE SET
            originals_bytes         = user_storage.originals_bytes + EXCLUDED.originals_bytes,
            originals_trashed_bytes = user_storage.originals_trashed_bytes + EXCLUDED.originals_trashed_bytes,
            versions_bytes          = user_storage.versions_bytes + EXCLUDED.versions_bytes,
            versions_trashed_bytes  = user_storage.versions_trashed_bytes + EXCLUDED.versions_trashed_bytes,
            updated_at              = (now() AT TIME ZONE 'utc');
    END IF;

    IF TG_OP = 'DELETE' THEN RETURN OLD; ELSE RETURN NEW; END IF;
END;
$$;

CREATE FUNCTION public.user_storage_versions() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
DECLARE
    d_live    bigint := 0;
    d_trash   bigint := 0;
    uid       uuid;
    p_deleted boolean;
    p_owned   boolean;
BEGIN
    IF (TG_OP = 'UPDATE' OR TG_OP = 'DELETE') THEN
        SELECT (deleted_at IS NOT NULL), (remote_picture_id IS NULL), local_user_id
        INTO p_deleted, p_owned, uid
        FROM pictures WHERE id = OLD.picture_id;
        IF p_owned IS TRUE THEN
            IF p_deleted THEN
                d_trash := d_trash - COALESCE(OLD.file_size, 0);
            ELSE
                d_live := d_live - COALESCE(OLD.file_size, 0);
            END IF;
        END IF;
    END IF;

    IF (TG_OP = 'INSERT' OR TG_OP = 'UPDATE') THEN
        SELECT (deleted_at IS NOT NULL), (remote_picture_id IS NULL), local_user_id
        INTO p_deleted, p_owned, uid
        FROM pictures WHERE id = NEW.picture_id;
        IF p_owned IS TRUE THEN
            IF p_deleted THEN
                d_trash := d_trash + COALESCE(NEW.file_size, 0);
            ELSE
                d_live := d_live + COALESCE(NEW.file_size, 0);
            END IF;
        END IF;
    END IF;

    IF (d_live <> 0 OR d_trash <> 0) AND uid IS NOT NULL THEN
        INSERT INTO user_storage (user_id, versions_bytes, versions_trashed_bytes)
        VALUES (uid, d_live, d_trash)
        ON CONFLICT (user_id) DO UPDATE SET
            versions_bytes         = user_storage.versions_bytes + EXCLUDED.versions_bytes,
            versions_trashed_bytes = user_storage.versions_trashed_bytes + EXCLUDED.versions_trashed_bytes,
            updated_at             = (now() AT TIME ZONE 'utc');
    END IF;

    IF TG_OP = 'DELETE' THEN RETURN OLD; ELSE RETURN NEW; END IF;
END;
$$;

CREATE TABLE public.app_settings (
    key text NOT NULL,
    value jsonb NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE TABLE public.demo_seed (
    id boolean DEFAULT true NOT NULL,
    seed_key text NOT NULL,
    phase text NOT NULL,
    user_ids uuid[] DEFAULT '{}'::uuid[] NOT NULL,
    error text,
    warnings text[] DEFAULT '{}'::text[] NOT NULL,
    updated_at timestamp without time zone DEFAULT (now() AT TIME ZONE 'utc'::text) NOT NULL,
    CONSTRAINT demo_seed_id_check CHECK (id),
    CONSTRAINT demo_seed_phase_check CHECK ((phase = ANY (ARRAY['seeding'::text, 'naming'::text, 'done'::text, 'failed'::text])))
);

CREATE TABLE public.derived_members (
    model_id uuid NOT NULL,
    picture_id uuid NOT NULL,
    group_id uuid NOT NULL,
    face_id uuid,
    how text NOT NULL,
    score real,
    anchored boolean DEFAULT false NOT NULL,
    CONSTRAINT derived_members_how_check CHECK ((how = ANY (ARRAY['pin'::text, 'manual'::text, 'auto'::text])))
);

CREATE TABLE public.face_flags (
    user_id uuid NOT NULL,
    face_id uuid NOT NULL,
    not_a_person boolean DEFAULT true NOT NULL,
    created_at timestamp without time zone DEFAULT (now() AT TIME ZONE 'utc'::text) NOT NULL
);

CREATE TABLE public.face_pins (
    model_id uuid NOT NULL,
    face_id uuid NOT NULL,
    person_id uuid,
    state text NOT NULL,
    created_at timestamp without time zone DEFAULT (now() AT TIME ZONE 'utc'::text) NOT NULL,
    CONSTRAINT face_pins_check CHECK (((state = 'pinned'::text) = (person_id IS NOT NULL))),
    CONSTRAINT face_pins_state_check CHECK ((state = ANY (ARRAY['pinned'::text, 'hold'::text])))
);

CREATE TABLE public.grouping_models (
    id uuid DEFAULT public.uuid_generate_v4() NOT NULL,
    user_id uuid NOT NULL,
    kind public.grouping_kind NOT NULL,
    name character varying(255) DEFAULT ''::character varying NOT NULL,
    requires public.ltree[] DEFAULT '{}'::public.ltree[] NOT NULL,
    excludes public.ltree[] DEFAULT '{}'::public.ltree[] NOT NULL,
    settings jsonb DEFAULT '{}'::jsonb NOT NULL,
    created_at timestamp without time zone DEFAULT (now() AT TIME ZONE 'utc'::text) NOT NULL,
    updated_at timestamp without time zone DEFAULT (now() AT TIME ZONE 'utc'::text) NOT NULL,
    state jsonb DEFAULT '{}'::jsonb NOT NULL
);

CREATE TABLE public.hierarchies (
    id uuid DEFAULT public.uuid_generate_v4() NOT NULL,
    owner_id uuid NOT NULL,
    name character varying(255) NOT NULL,
    config jsonb DEFAULT '{"nodes": [], "naming": "original", "version": 1, "writeBack": true, "safeDeleteMode": "singleBranch"}'::jsonb NOT NULL,
    enabled boolean DEFAULT true NOT NULL,
    webdav_token_enc bytea,
    webdav_use_redirect boolean DEFAULT true NOT NULL,
    created_at timestamp without time zone DEFAULT (now() AT TIME ZONE 'utc'::text) NOT NULL,
    updated_at timestamp without time zone DEFAULT (now() AT TIME ZONE 'utc'::text) NOT NULL
);

CREATE TABLE public.incoming_shares (
    id uuid DEFAULT public.uuid_generate_v4() NOT NULL,
    recipient_id uuid NOT NULL,
    sender_username character varying(255) NOT NULL,
    sender_instance character varying(255) NOT NULL,
    name character varying(64) NOT NULL,
    message text,
    outgoing_share_id uuid NOT NULL,
    local_mapping_service_id uuid,
    status public.share_status DEFAULT 'pending'::public.share_status NOT NULL,
    allow_share_back boolean DEFAULT false NOT NULL,
    future boolean DEFAULT false NOT NULL,
    allow_exif_edit boolean DEFAULT false NOT NULL,
    shared_tag_path public.ltree,
    last_announcement_received_at timestamp without time zone,
    shareback_of uuid,
    created_at timestamp without time zone DEFAULT (now() AT TIME ZONE 'utc'::text) NOT NULL,
    revoked_at timestamp without time zone,
    sender_tag_meta jsonb
);

CREATE TABLE public.incomplete_scan (
    id boolean DEFAULT true NOT NULL,
    status text NOT NULL,
    cursor uuid,
    checked bigint DEFAULT 0 NOT NULL,
    incomplete bigint DEFAULT 0 NOT NULL,
    undecided bigint DEFAULT 0 NOT NULL,
    failed bigint DEFAULT 0 NOT NULL,
    started_at timestamp without time zone DEFAULT (now() AT TIME ZONE 'utc'::text) NOT NULL,
    finished_at timestamp without time zone,
    CONSTRAINT incomplete_scan_id_check CHECK (id),
    CONSTRAINT incomplete_scan_status_check CHECK ((status = ANY (ARRAY['running'::text, 'stopped'::text, 'finished'::text])))
);

CREATE TABLE public.invites (
    code character varying(255) NOT NULL,
    max_uses bigint,
    uses bigint DEFAULT 0 NOT NULL,
    expires_at timestamp with time zone,
    created_by character varying(255) NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE TABLE public.jobs (
    id uuid DEFAULT public.uuid_generate_v4() NOT NULL,
    owner_id uuid NOT NULL,
    job_type public.job_type NOT NULL,
    status public.job_status DEFAULT 'pending'::public.job_status NOT NULL,
    config jsonb DEFAULT '{}'::jsonb NOT NULL,
    result jsonb DEFAULT '{}'::jsonb,
    error_message text,
    retry_count integer DEFAULT 0 NOT NULL,
    max_retries integer DEFAULT 3 NOT NULL,
    idempotency_key character varying(255),
    picture_id uuid,
    claimed_by text,
    claim_token uuid,
    created_at timestamp without time zone DEFAULT (clock_timestamp() AT TIME ZONE 'utc'::text) NOT NULL,
    started_at timestamp without time zone,
    completed_at timestamp without time zone,
    trace_context jsonb,
    priority smallint DEFAULT 0 NOT NULL
);

CREATE TABLE public.ml_analyses (
    id uuid DEFAULT public.uuid_generate_v4() NOT NULL,
    ml_key text NOT NULL,
    model_set text NOT NULL,
    origin text DEFAULT 'local'::text NOT NULL,
    embedding public.halfvec(768) NOT NULL,
    analyzed_at timestamp without time zone DEFAULT (now() AT TIME ZONE 'utc'::text) NOT NULL,
    reanalyze boolean DEFAULT false NOT NULL,
    CONSTRAINT ml_analyses_origin_check CHECK ((origin = ANY (ARRAY['local'::text, 'remote'::text])))
);

CREATE TABLE public.ml_face_hints (
    picture_id uuid NOT NULL,
    face_id uuid NOT NULL,
    identity text,
    name text,
    CONSTRAINT ml_face_hints_check CHECK ((num_nonnulls(identity, name) = 1))
);

CREATE TABLE public.ml_faces (
    id uuid DEFAULT public.uuid_generate_v4() NOT NULL,
    analysis_id uuid NOT NULL,
    face_index smallint NOT NULL,
    bbox real[] NOT NULL,
    landmarks real[] NOT NULL,
    score real NOT NULL,
    eligible boolean NOT NULL,
    embedding public.halfvec(512) NOT NULL,
    CONSTRAINT ml_faces_bbox_check CHECK ((cardinality(bbox) = 4)),
    CONSTRAINT ml_faces_landmarks_check CHECK ((cardinality(landmarks) = 10))
);

CREATE TABLE public.ml_text_embeddings (
    model_set text NOT NULL,
    text text NOT NULL,
    embedding public.halfvec(768) NOT NULL,
    last_used_at timestamp without time zone DEFAULT (now() AT TIME ZONE 'utc'::text) NOT NULL
);

CREATE TABLE public.model_groups (
    id uuid DEFAULT public.uuid_generate_v4() NOT NULL,
    model_id uuid NOT NULL,
    slug text NOT NULL,
    parent_id uuid,
    hidden boolean DEFAULT false NOT NULL,
    merged_into uuid,
    member_count integer DEFAULT 0 NOT NULL,
    cover_picture_id uuid,
    cover_focus real[],
    data jsonb DEFAULT '{}'::jsonb NOT NULL,
    created_at timestamp without time zone DEFAULT (now() AT TIME ZONE 'utc'::text) NOT NULL,
    updated_at timestamp without time zone DEFAULT (now() AT TIME ZONE 'utc'::text) NOT NULL,
    CONSTRAINT model_groups_cover_focus_check CHECK (((cover_focus IS NULL) OR (cardinality(cover_focus) = 4)))
);

CREATE TABLE public.outgoing_shares (
    id uuid DEFAULT public.uuid_generate_v4() NOT NULL,
    owner_id uuid NOT NULL,
    tag_path public.ltree NOT NULL,
    name character varying(64) NOT NULL,
    message text,
    recipient_username character varying(255) NOT NULL,
    recipient_instance character varying(255) NOT NULL,
    allow_share_back boolean DEFAULT true NOT NULL,
    future boolean DEFAULT true NOT NULL,
    allow_exif_edit boolean DEFAULT false NOT NULL,
    shareback_of uuid,
    status public.share_status DEFAULT 'pending'::public.share_status NOT NULL,
    last_error_at timestamp without time zone,
    next_retry_at timestamp without time zone,
    created_at timestamp without time zone DEFAULT (now() AT TIME ZONE 'utc'::text) NOT NULL,
    revoked_at timestamp without time zone,
    derived_from_public_share_id uuid
);

CREATE TABLE public.picture_versions (
    id uuid NOT NULL,
    picture_id uuid NOT NULL,
    version_number integer NOT NULL,
    file_size bigint,
    mime_type character varying(100),
    created_at timestamp without time zone DEFAULT (now() AT TIME ZONE 'utc'::text) NOT NULL
);

CREATE TABLE public.pictures (
    id uuid DEFAULT public.uuid_generate_v4() NOT NULL,
    local_user_id uuid NOT NULL,
    remote_picture_id character varying(255),
    owner_username character varying(255),
    owner_instance_domain character varying(255),
    filename character varying(1024),
    mime_type character varying(100),
    file_size bigint,
    width integer,
    height integer,
    exif_data jsonb DEFAULT '{}'::jsonb NOT NULL,
    metadata jsonb DEFAULT '{}'::jsonb NOT NULL,
    deleted_at timestamp without time zone,
    captured_at timestamp without time zone,
    ingested_at timestamp without time zone DEFAULT (now() AT TIME ZONE 'utc'::text) NOT NULL,
    updated_at timestamp without time zone DEFAULT (now() AT TIME ZONE 'utc'::text) NOT NULL,
    blurhash text,
    gps_lat double precision,
    gps_lng double precision,
    gps_alt integer,
    orientation smallint,
    thumbnails_generated_at timestamp without time zone,
    file_hash text,
    last_pipeline_run_at timestamp without time zone,
    exif_sync_status public.picture_exif_sync_status NOT NULL,
    owner_deleted_at timestamp without time zone,
    owner_purge_at timestamp without time zone,
    remote_exif_data jsonb,
    local_exif_overrides jsonb,
    deleted_reason public.picture_deleted_reason,
    content_hash text,
    copy_source_owner_username character varying(255),
    copy_source_owner_instance character varying(255),
    copy_source_picture_id character varying(255),
    creator text,
    creator_override text,
    remote_updated_at timestamp without time zone,
    original_file_created_at timestamp without time zone,
    file_exif jsonb,
    file_modified_at timestamp without time zone DEFAULT (now() AT TIME ZONE 'utc'::text) NOT NULL,
    gps_accuracy_m double precision,
    ml_key text GENERATED ALWAYS AS (((COALESCE(content_hash, file_hash, ('pic:'::text || (id)::text)) || ':'::text) || (COALESCE((orientation)::integer, 1))::text)) STORED,
    ml_status public.ml_status DEFAULT 'pending'::public.ml_status NOT NULL,
    ml_status_key text,
    ml_pull_since timestamp without time zone,
    ml_retry_at timestamp without time zone,
    pipeline_dirty_at timestamp without time zone,
    file_incomplete boolean
);

CREATE TABLE public.public_shares (
    id uuid DEFAULT public.uuid_generate_v4() NOT NULL,
    owner_id uuid NOT NULL,
    tag_path public.ltree NOT NULL,
    name character varying(64) NOT NULL,
    message text,
    token text NOT NULL,
    password_hash text,
    expires_at timestamp without time zone,
    allow_originals boolean DEFAULT false NOT NULL,
    allow_upload boolean DEFAULT false NOT NULL,
    allow_share_back boolean DEFAULT false NOT NULL,
    conv_allow_exif_edit boolean DEFAULT false NOT NULL,
    conv_future boolean DEFAULT true NOT NULL,
    status public.public_share_status DEFAULT 'active'::public.public_share_status NOT NULL,
    created_at timestamp without time zone DEFAULT (now() AT TIME ZONE 'utc'::text) NOT NULL,
    revoked_at timestamp without time zone
);

CREATE TABLE public.refresh_tokens (
    id uuid DEFAULT public.uuid_generate_v4() NOT NULL,
    user_id uuid NOT NULL,
    token_hash text NOT NULL,
    expires_at timestamp without time zone NOT NULL,
    revoked_at timestamp without time zone,
    created_at timestamp without time zone DEFAULT (now() AT TIME ZONE 'utc'::text) NOT NULL,
    updated_at timestamp without time zone DEFAULT (now() AT TIME ZONE 'utc'::text) NOT NULL
);

CREATE TABLE public.rejections (
    model_id uuid NOT NULL,
    picture_id uuid NOT NULL,
    group_id uuid NOT NULL,
    created_at timestamp without time zone DEFAULT (now() AT TIME ZONE 'utc'::text) NOT NULL
);

CREATE TABLE public.share_announcements (
    outgoing_share_id uuid NOT NULL,
    picture_id uuid NOT NULL,
    picture_token uuid DEFAULT gen_random_uuid() NOT NULL,
    announced_updated_at timestamp without time zone
);

CREATE VIEW public.share_grants AS
 SELECT sa.outgoing_share_id,
    sa.picture_id,
    sa.picture_token,
    sa.announced_updated_at
   FROM (public.share_announcements sa
     JOIN public.outgoing_shares os ON ((os.id = sa.outgoing_share_id)))
  WHERE (os.status <> ALL (ARRAY['revoked'::public.share_status, 'tombstoned'::public.share_status]));

CREATE TABLE public.tag_metadata (
    user_id uuid NOT NULL,
    tag_path public.ltree NOT NULL,
    display_name character varying(128),
    description character varying(2000),
    cover_picture_id uuid,
    color character varying(16),
    date_from timestamp without time zone,
    date_to timestamp without time zone,
    show_when_empty boolean DEFAULT false NOT NULL,
    sort_index integer,
    children_order public.tag_order DEFAULT 'manual'::public.tag_order NOT NULL,
    view_mode public.tag_view_mode DEFAULT 'subtag'::public.tag_view_mode NOT NULL,
    subtag_placement public.tag_subtag_placement,
    "grouping" jsonb DEFAULT '{}'::jsonb NOT NULL,
    webdav_dir_name character varying(255),
    created_at timestamp without time zone DEFAULT (now() AT TIME ZONE 'utc'::text) NOT NULL,
    updated_at timestamp without time zone DEFAULT (now() AT TIME ZONE 'utc'::text) NOT NULL,
    children_order_desc boolean DEFAULT false NOT NULL,
    sensitive boolean DEFAULT false NOT NULL,
    cover_focus real[],
    children_collapsed boolean DEFAULT false NOT NULL,
    children_shape public.tag_tile_shape DEFAULT 'landscape'::public.tag_tile_shape NOT NULL,
    children_thumbnails boolean DEFAULT false NOT NULL,
    generated_name character varying(128),
    generated_at timestamp without time zone,
    CONSTRAINT tag_metadata_cover_focus_check CHECK (((cover_focus IS NULL) OR (cardinality(cover_focus) = 4))),
    CONSTRAINT tag_metadata_generated_check CHECK (((generated_name IS NULL) = (generated_at IS NULL)))
);

CREATE TABLE public.tagging_services (
    id uuid DEFAULT public.uuid_generate_v4() NOT NULL,
    owner_id uuid NOT NULL,
    service_type public.service_type NOT NULL,
    requires public.ltree[] DEFAULT '{}'::public.ltree[] NOT NULL,
    excludes public.ltree[] DEFAULT '{}'::public.ltree[] NOT NULL,
    enabled boolean DEFAULT true NOT NULL,
    "position" integer DEFAULT 0 NOT NULL,
    last_invalidated_at timestamp without time zone DEFAULT (now() AT TIME ZONE 'utc'::text) NOT NULL,
    last_error_at timestamp without time zone,
    last_error_msg text,
    created_at timestamp without time zone DEFAULT (now() AT TIME ZONE 'utc'::text) NOT NULL,
    updated_at timestamp without time zone DEFAULT (now() AT TIME ZONE 'utc'::text) NOT NULL,
    name character varying(255) DEFAULT ''::character varying NOT NULL,
    config jsonb DEFAULT '{}'::jsonb NOT NULL,
    prune_shadowed_manual_tags boolean DEFAULT false NOT NULL,
    keep_manual_tags public.ltree[] DEFAULT '{}'::public.ltree[] NOT NULL
);

CREATE TABLE public.tags (
    id uuid DEFAULT public.uuid_generate_v4() NOT NULL,
    picture_id uuid NOT NULL,
    tag_path public.ltree NOT NULL,
    source public.tag_source DEFAULT 'manual'::public.tag_source NOT NULL,
    source_id uuid,
    picture_token uuid,
    assigned_at timestamp without time zone DEFAULT (now() AT TIME ZONE 'utc'::text) NOT NULL
);

CREATE TABLE public.user_credentials (
    user_id uuid NOT NULL,
    password_hash text NOT NULL,
    created_at timestamp without time zone DEFAULT (now() AT TIME ZONE 'utc'::text) NOT NULL,
    updated_at timestamp without time zone DEFAULT (now() AT TIME ZONE 'utc'::text) NOT NULL
);

CREATE TABLE public.user_faces (
    id uuid DEFAULT public.uuid_generate_v4() NOT NULL,
    picture_id uuid NOT NULL,
    person_id uuid NOT NULL,
    bbox real[] NOT NULL,
    created_at timestamp without time zone DEFAULT (now() AT TIME ZONE 'utc'::text) NOT NULL,
    CONSTRAINT user_faces_bbox_check CHECK ((cardinality(bbox) = 4))
);

CREATE TABLE public.user_settings (
    user_id uuid NOT NULL,
    versioning_mode public.versioning_mode DEFAULT 'none'::public.versioning_mode NOT NULL,
    trash_retention_days integer DEFAULT 30 NOT NULL,
    created_at timestamp without time zone DEFAULT (now() AT TIME ZONE 'utc'::text) NOT NULL,
    updated_at timestamp without time zone DEFAULT (now() AT TIME ZONE 'utc'::text) NOT NULL,
    hemisphere public.hemisphere DEFAULT 'north'::public.hemisphere NOT NULL,
    sensitive_display_mode public.sensitive_display_mode DEFAULT 'blurred'::public.sensitive_display_mode NOT NULL,
    faces_enabled boolean DEFAULT true NOT NULL,
    onboarded_at timestamp without time zone,
    advanced_ui boolean DEFAULT false NOT NULL
);

CREATE TABLE public.user_storage (
    user_id uuid NOT NULL,
    originals_bytes bigint DEFAULT 0 NOT NULL,
    originals_trashed_bytes bigint DEFAULT 0 NOT NULL,
    versions_bytes bigint DEFAULT 0 NOT NULL,
    versions_trashed_bytes bigint DEFAULT 0 NOT NULL,
    updated_at timestamp without time zone DEFAULT (now() AT TIME ZONE 'utc'::text) NOT NULL
);

CREATE TABLE public.users (
    id uuid DEFAULT public.uuid_generate_v4() NOT NULL,
    username character varying(255) NOT NULL,
    email character varying(255) NOT NULL,
    display_name character varying(255) NOT NULL,
    is_admin boolean DEFAULT false NOT NULL,
    created_at timestamp without time zone DEFAULT (now() AT TIME ZONE 'utc'::text) NOT NULL,
    updated_at timestamp without time zone DEFAULT (now() AT TIME ZONE 'utc'::text) NOT NULL,
    storage_quota_bytes bigint,
    invited_by character varying(255)
);

ALTER TABLE ONLY public.app_settings
    ADD CONSTRAINT app_settings_pkey PRIMARY KEY (key);

ALTER TABLE ONLY public.demo_seed
    ADD CONSTRAINT demo_seed_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.derived_members
    ADD CONSTRAINT derived_members_pkey PRIMARY KEY (model_id, picture_id, group_id);

ALTER TABLE ONLY public.face_flags
    ADD CONSTRAINT face_flags_pkey PRIMARY KEY (user_id, face_id);

ALTER TABLE ONLY public.face_pins
    ADD CONSTRAINT face_pins_pkey PRIMARY KEY (model_id, face_id);

ALTER TABLE ONLY public.grouping_models
    ADD CONSTRAINT grouping_models_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.hierarchies
    ADD CONSTRAINT hierarchies_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.incoming_shares
    ADD CONSTRAINT incoming_shares_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.incomplete_scan
    ADD CONSTRAINT incomplete_scan_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.invites
    ADD CONSTRAINT invites_pkey PRIMARY KEY (code);

ALTER TABLE ONLY public.jobs
    ADD CONSTRAINT jobs_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.ml_analyses
    ADD CONSTRAINT ml_analyses_ml_key_model_set_key UNIQUE (ml_key, model_set);

ALTER TABLE ONLY public.ml_analyses
    ADD CONSTRAINT ml_analyses_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.ml_face_hints
    ADD CONSTRAINT ml_face_hints_pkey PRIMARY KEY (picture_id, face_id);

ALTER TABLE ONLY public.ml_faces
    ADD CONSTRAINT ml_faces_analysis_id_face_index_key UNIQUE (analysis_id, face_index) DEFERRABLE INITIALLY DEFERRED;

ALTER TABLE ONLY public.ml_faces
    ADD CONSTRAINT ml_faces_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.ml_text_embeddings
    ADD CONSTRAINT ml_text_embeddings_pkey PRIMARY KEY (model_set, text);

ALTER TABLE ONLY public.model_groups
    ADD CONSTRAINT model_groups_model_id_parent_id_slug_key UNIQUE NULLS NOT DISTINCT (model_id, parent_id, slug);

ALTER TABLE ONLY public.model_groups
    ADD CONSTRAINT model_groups_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.outgoing_shares
    ADD CONSTRAINT outgoing_shares_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.picture_versions
    ADD CONSTRAINT picture_versions_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.pictures
    ADD CONSTRAINT pictures_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.public_shares
    ADD CONSTRAINT public_shares_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.public_shares
    ADD CONSTRAINT public_shares_token_key UNIQUE (token);

ALTER TABLE ONLY public.refresh_tokens
    ADD CONSTRAINT refresh_tokens_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.rejections
    ADD CONSTRAINT rejections_pkey PRIMARY KEY (model_id, picture_id, group_id);

ALTER TABLE ONLY public.share_announcements
    ADD CONSTRAINT share_announcements_pkey PRIMARY KEY (outgoing_share_id, picture_id);

ALTER TABLE ONLY public.tag_metadata
    ADD CONSTRAINT tag_metadata_pkey PRIMARY KEY (user_id, tag_path);

ALTER TABLE ONLY public.tagging_services
    ADD CONSTRAINT tagging_services_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.tags
    ADD CONSTRAINT tags_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.hierarchies
    ADD CONSTRAINT uq_hierarchy_name UNIQUE (owner_id, name);

ALTER TABLE ONLY public.incoming_shares
    ADD CONSTRAINT uq_incoming_share UNIQUE (recipient_id, sender_username, sender_instance, outgoing_share_id);

ALTER TABLE ONLY public.picture_versions
    ADD CONSTRAINT uq_picture_version UNIQUE (picture_id, version_number);

ALTER TABLE ONLY public.refresh_tokens
    ADD CONSTRAINT uq_refresh_token_hash UNIQUE (token_hash);

ALTER TABLE ONLY public.users
    ADD CONSTRAINT uq_user_email UNIQUE (email);

ALTER TABLE ONLY public.users
    ADD CONSTRAINT uq_user_username UNIQUE (username);

ALTER TABLE ONLY public.user_credentials
    ADD CONSTRAINT user_credentials_pkey PRIMARY KEY (user_id);

ALTER TABLE ONLY public.user_faces
    ADD CONSTRAINT user_faces_pkey PRIMARY KEY (id);

ALTER TABLE ONLY public.user_settings
    ADD CONSTRAINT user_settings_pkey PRIMARY KEY (user_id);

ALTER TABLE ONLY public.user_storage
    ADD CONSTRAINT user_storage_pkey PRIMARY KEY (user_id);

ALTER TABLE ONLY public.users
    ADD CONSTRAINT users_pkey PRIMARY KEY (id);

CREATE INDEX idx_derived_members_face ON public.derived_members USING btree (face_id) WHERE (face_id IS NOT NULL);

CREATE INDEX idx_derived_members_group_score ON public.derived_members USING btree (group_id, score DESC NULLS LAST);

CREATE INDEX idx_derived_members_picture ON public.derived_members USING btree (picture_id);

CREATE INDEX idx_face_flags_face ON public.face_flags USING btree (face_id);

CREATE INDEX idx_face_pins_face ON public.face_pins USING btree (face_id);

CREATE INDEX idx_face_pins_person ON public.face_pins USING btree (person_id) WHERE (person_id IS NOT NULL);

CREATE UNIQUE INDEX idx_grouping_models_one_people ON public.grouping_models USING btree (user_id) WHERE (kind = 'people'::public.grouping_kind);

CREATE INDEX idx_grouping_models_user ON public.grouping_models USING btree (user_id);

CREATE INDEX idx_hierarchies_owner ON public.hierarchies USING btree (owner_id);

CREATE INDEX idx_incoming_shares_recipient ON public.incoming_shares USING btree (recipient_id);

CREATE INDEX idx_incoming_shares_sender ON public.incoming_shares USING btree (sender_username, sender_instance);

CREATE INDEX idx_incoming_shares_status ON public.incoming_shares USING btree (status);

CREATE INDEX idx_jobs_created ON public.jobs USING btree (created_at);

CREATE INDEX idx_jobs_live_idempotency ON public.jobs USING btree (idempotency_key) WHERE ((idempotency_key IS NOT NULL) AND (status = ANY (ARRAY['pending'::public.job_status, 'processing'::public.job_status])));

CREATE INDEX idx_jobs_owner ON public.jobs USING btree (owner_id);

CREATE INDEX idx_jobs_pending_claim ON public.jobs USING btree (priority, created_at) WHERE (status = 'pending'::public.job_status);

CREATE INDEX idx_jobs_picture ON public.jobs USING btree (picture_id) WHERE (picture_id IS NOT NULL);

CREATE INDEX idx_jobs_status ON public.jobs USING btree (status);

CREATE INDEX idx_jobs_type ON public.jobs USING btree (job_type);

CREATE INDEX idx_ml_analyses_reanalyze ON public.ml_analyses USING btree (ml_key) WHERE reanalyze;

CREATE INDEX idx_ml_face_hints_face ON public.ml_face_hints USING btree (face_id);

CREATE INDEX idx_ml_faces_embedding ON public.ml_faces USING hnsw (embedding public.halfvec_cosine_ops);

CREATE INDEX idx_outgoing_shares_owner ON public.outgoing_shares USING btree (owner_id);

CREATE INDEX idx_outgoing_shares_recipient ON public.outgoing_shares USING btree (recipient_username, recipient_instance);

CREATE INDEX idx_outgoing_shares_status ON public.outgoing_shares USING btree (status);

CREATE INDEX idx_outgoing_shares_tag ON public.outgoing_shares USING gist (tag_path);

CREATE INDEX idx_picture_versions_picture ON public.picture_versions USING btree (picture_id);

CREATE INDEX idx_pictures_captured ON public.pictures USING btree (captured_at);

CREATE INDEX idx_pictures_content_hash ON public.pictures USING btree (local_user_id, content_hash) WHERE (content_hash IS NOT NULL);

CREATE INDEX idx_pictures_deleted ON public.pictures USING btree (deleted_at) WHERE (deleted_at IS NOT NULL);

CREATE INDEX idx_pictures_exif ON public.pictures USING gin (exif_data);

CREATE INDEX idx_pictures_exif_pending ON public.pictures USING btree (id) WHERE (exif_sync_status = 'pending'::public.picture_exif_sync_status);

CREATE INDEX idx_pictures_exif_waiting ON public.pictures USING btree (local_user_id) WHERE (exif_sync_status = ANY (ARRAY['pending'::public.picture_exif_sync_status, 'pending_job_creation'::public.picture_exif_sync_status]));

CREATE INDEX idx_pictures_gps ON public.pictures USING btree (gps_lat, gps_lng) WHERE (gps_lat IS NOT NULL);

CREATE INDEX idx_pictures_local_user ON public.pictures USING btree (local_user_id);

CREATE INDEX idx_pictures_metadata ON public.pictures USING gin (metadata);

CREATE INDEX idx_pictures_ml_key ON public.pictures USING btree (ml_key);

CREATE INDEX idx_pictures_ml_previous_key ON public.pictures USING btree (ml_status_key) WHERE ((ml_status = 'pending'::public.ml_status) AND (ml_status_key IS NOT NULL));

CREATE INDEX idx_pictures_ml_pull ON public.pictures USING btree (ml_retry_at NULLS FIRST) WHERE ((remote_picture_id IS NOT NULL) AND (deleted_at IS NULL) AND (ml_status = ANY (ARRAY['pending'::public.ml_status, 'failed'::public.ml_status])));

CREATE INDEX idx_pictures_ml_stale ON public.pictures USING btree (id) WHERE ((deleted_at IS NULL) AND (ml_status <> 'pending'::public.ml_status) AND ((ml_status_key IS DISTINCT FROM ml_key) OR ((ml_status = 'unsupported'::public.ml_status) AND (thumbnails_generated_at IS NOT NULL))));

CREATE INDEX idx_pictures_ml_status ON public.pictures USING btree (ml_status, local_user_id) WHERE (deleted_at IS NULL);

CREATE INDEX idx_pictures_owned_trashed ON public.pictures USING btree (deleted_at) WHERE ((deleted_at IS NOT NULL) AND (remote_picture_id IS NULL));

CREATE INDEX idx_pictures_pipeline ON public.pictures USING btree (local_user_id, last_pipeline_run_at);

CREATE INDEX idx_pictures_remote_owner ON public.pictures USING btree (owner_username, owner_instance_domain) WHERE (owner_username IS NOT NULL);

CREATE INDEX idx_pictures_user_file_size ON public.pictures USING btree (local_user_id, file_size);

CREATE INDEX idx_pictures_user_filename ON public.pictures USING btree (local_user_id, filename);

CREATE INDEX idx_public_shares_owner ON public.public_shares USING btree (owner_id);

CREATE INDEX idx_public_shares_tag ON public.public_shares USING gist (tag_path);

CREATE INDEX idx_refresh_tokens_expires ON public.refresh_tokens USING btree (expires_at);

CREATE INDEX idx_refresh_tokens_user ON public.refresh_tokens USING btree (user_id);

CREATE INDEX idx_rejections_picture ON public.rejections USING btree (picture_id);

CREATE INDEX idx_share_announcements_picture ON public.share_announcements USING btree (picture_id);

CREATE INDEX idx_share_announcements_token ON public.share_announcements USING btree (picture_token);

CREATE INDEX idx_tag_metadata_cover ON public.tag_metadata USING btree (cover_picture_id) WHERE (cover_picture_id IS NOT NULL);

CREATE INDEX idx_tag_metadata_path ON public.tag_metadata USING gist (tag_path);

CREATE INDEX idx_tagging_services_enabled ON public.tagging_services USING btree (enabled);

CREATE INDEX idx_tagging_services_mapping_share ON public.tagging_services USING btree (((config ->> 'incoming_share_id'::text))) WHERE (service_type = 'shared_tag_mapping'::public.service_type);

CREATE INDEX idx_tagging_services_owner ON public.tagging_services USING btree (owner_id);

CREATE INDEX idx_tagging_services_type ON public.tagging_services USING btree (service_type);

CREATE INDEX idx_tags_path ON public.tags USING gist (tag_path);

CREATE INDEX idx_tags_picture ON public.tags USING btree (picture_id);

CREATE INDEX idx_tags_picture_token ON public.tags USING btree (picture_token) WHERE (picture_token IS NOT NULL);

CREATE INDEX idx_tags_source ON public.tags USING btree (source, source_id);

CREATE INDEX idx_user_credentials_user ON public.user_credentials USING btree (user_id);

CREATE INDEX idx_user_faces_person ON public.user_faces USING btree (person_id);

CREATE INDEX idx_user_faces_picture ON public.user_faces USING btree (picture_id);

CREATE INDEX idx_users_email ON public.users USING btree (email);

CREATE INDEX idx_users_username ON public.users USING btree (username);

CREATE UNIQUE INDEX uq_edit_picture_inflight ON public.jobs USING btree (picture_id) WHERE ((job_type = 'edit_picture'::public.job_type) AND (status = ANY (ARRAY['pending'::public.job_status, 'processing'::public.job_status])));

CREATE UNIQUE INDEX uq_jobs_idempotency_live ON public.jobs USING btree (owner_id, idempotency_key) WHERE ((idempotency_key IS NOT NULL) AND (status = ANY (ARRAY['pending'::public.job_status, 'processing'::public.job_status])));

CREATE UNIQUE INDEX uq_outgoing_share ON public.outgoing_shares USING btree (owner_id, tag_path, recipient_username, recipient_instance) WHERE (status <> ALL (ARRAY['revoked'::public.share_status, 'tombstoned'::public.share_status]));

CREATE UNIQUE INDEX uq_picture_tag_manual ON public.tags USING btree (picture_id, tag_path) WHERE (source = 'manual'::public.tag_source);

CREATE UNIQUE INDEX uq_picture_tag_source ON public.tags USING btree (picture_id, tag_path, source, source_id) WHERE (source <> 'manual'::public.tag_source);

CREATE UNIQUE INDEX uq_received_picture ON public.pictures USING btree (local_user_id, remote_picture_id) WHERE (remote_picture_id IS NOT NULL);

CREATE TRIGGER create_user_settings AFTER INSERT ON public.users FOR EACH ROW EXECUTE FUNCTION public.create_user_settings();

CREATE TRIGGER stamp_pictures_pipeline_dirty BEFORE UPDATE OF last_pipeline_run_at ON public.pictures FOR EACH ROW WHEN ((new.last_pipeline_run_at IS NULL)) EXECUTE FUNCTION public.stamp_pipeline_dirty();

CREATE TRIGGER trg_pictures_user_faces_content AFTER UPDATE OF content_hash ON public.pictures FOR EACH ROW WHEN (((old.content_hash IS NOT NULL) AND (new.content_hash IS DISTINCT FROM old.content_hash))) EXECUTE FUNCTION public.drop_user_faces_on_new_content();

CREATE TRIGGER trg_user_storage_pictures_del BEFORE DELETE ON public.pictures FOR EACH ROW EXECUTE FUNCTION public.user_storage_pictures();

CREATE TRIGGER trg_user_storage_pictures_iu AFTER INSERT OR UPDATE OF file_size, deleted_at, remote_picture_id ON public.pictures FOR EACH ROW EXECUTE FUNCTION public.user_storage_pictures();

CREATE TRIGGER trg_user_storage_versions AFTER INSERT OR DELETE OR UPDATE OF file_size ON public.picture_versions FOR EACH ROW EXECUTE FUNCTION public.user_storage_versions();

CREATE TRIGGER update_grouping_models_updated_at BEFORE UPDATE ON public.grouping_models FOR EACH ROW EXECUTE FUNCTION public.update_updated_at_column();

CREATE TRIGGER update_hierarchies_updated_at BEFORE UPDATE ON public.hierarchies FOR EACH ROW EXECUTE FUNCTION public.update_updated_at_column();

CREATE TRIGGER update_model_groups_updated_at BEFORE UPDATE ON public.model_groups FOR EACH ROW EXECUTE FUNCTION public.update_updated_at_column();

CREATE TRIGGER update_pictures_file_modified_at BEFORE UPDATE ON public.pictures FOR EACH ROW WHEN ((new.file_hash IS DISTINCT FROM old.file_hash)) EXECUTE FUNCTION public.update_file_modified_at_column();

CREATE TRIGGER update_pictures_updated_at BEFORE UPDATE ON public.pictures FOR EACH ROW WHEN (((NOT (old.ml_status IS DISTINCT FROM new.ml_status)) AND (NOT (old.ml_status_key IS DISTINCT FROM new.ml_status_key)) AND (NOT (old.ml_pull_since IS DISTINCT FROM new.ml_pull_since)) AND (NOT (old.ml_retry_at IS DISTINCT FROM new.ml_retry_at)) AND (NOT ((old.file_incomplete IS DISTINCT FROM new.file_incomplete) AND (NOT (old.file_hash IS DISTINCT FROM new.file_hash)))))) EXECUTE FUNCTION public.update_updated_at_column();

CREATE TRIGGER update_refresh_tokens_updated_at BEFORE UPDATE ON public.refresh_tokens FOR EACH ROW EXECUTE FUNCTION public.update_updated_at_column();

CREATE TRIGGER update_tagging_services_updated_at BEFORE UPDATE ON public.tagging_services FOR EACH ROW EXECUTE FUNCTION public.update_updated_at_column();

CREATE TRIGGER update_user_credentials_updated_at BEFORE UPDATE ON public.user_credentials FOR EACH ROW EXECUTE FUNCTION public.update_updated_at_column();

CREATE TRIGGER update_user_settings_updated_at BEFORE UPDATE ON public.user_settings FOR EACH ROW EXECUTE FUNCTION public.update_updated_at_column();

CREATE TRIGGER update_users_updated_at BEFORE UPDATE ON public.users FOR EACH ROW EXECUTE FUNCTION public.update_updated_at_column();

ALTER TABLE ONLY public.derived_members
    ADD CONSTRAINT derived_members_face_id_fkey FOREIGN KEY (face_id) REFERENCES public.ml_faces(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.derived_members
    ADD CONSTRAINT derived_members_group_id_fkey FOREIGN KEY (group_id) REFERENCES public.model_groups(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.derived_members
    ADD CONSTRAINT derived_members_model_id_fkey FOREIGN KEY (model_id) REFERENCES public.grouping_models(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.derived_members
    ADD CONSTRAINT derived_members_picture_id_fkey FOREIGN KEY (picture_id) REFERENCES public.pictures(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.face_flags
    ADD CONSTRAINT face_flags_face_id_fkey FOREIGN KEY (face_id) REFERENCES public.ml_faces(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.face_flags
    ADD CONSTRAINT face_flags_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.face_pins
    ADD CONSTRAINT face_pins_face_id_fkey FOREIGN KEY (face_id) REFERENCES public.ml_faces(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.face_pins
    ADD CONSTRAINT face_pins_model_id_fkey FOREIGN KEY (model_id) REFERENCES public.grouping_models(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.face_pins
    ADD CONSTRAINT face_pins_person_id_fkey FOREIGN KEY (person_id) REFERENCES public.model_groups(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.incoming_shares
    ADD CONSTRAINT fk_incoming_shares_mapping FOREIGN KEY (local_mapping_service_id) REFERENCES public.tagging_services(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.grouping_models
    ADD CONSTRAINT grouping_models_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.hierarchies
    ADD CONSTRAINT hierarchies_owner_id_fkey FOREIGN KEY (owner_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.incoming_shares
    ADD CONSTRAINT incoming_shares_recipient_id_fkey FOREIGN KEY (recipient_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.jobs
    ADD CONSTRAINT jobs_owner_id_fkey FOREIGN KEY (owner_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.jobs
    ADD CONSTRAINT jobs_picture_id_fkey FOREIGN KEY (picture_id) REFERENCES public.pictures(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.ml_face_hints
    ADD CONSTRAINT ml_face_hints_face_id_fkey FOREIGN KEY (face_id) REFERENCES public.ml_faces(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.ml_face_hints
    ADD CONSTRAINT ml_face_hints_picture_id_fkey FOREIGN KEY (picture_id) REFERENCES public.pictures(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.ml_faces
    ADD CONSTRAINT ml_faces_analysis_id_fkey FOREIGN KEY (analysis_id) REFERENCES public.ml_analyses(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.model_groups
    ADD CONSTRAINT model_groups_cover_picture_id_fkey FOREIGN KEY (cover_picture_id) REFERENCES public.pictures(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.model_groups
    ADD CONSTRAINT model_groups_merged_into_fkey FOREIGN KEY (merged_into) REFERENCES public.model_groups(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.model_groups
    ADD CONSTRAINT model_groups_model_id_fkey FOREIGN KEY (model_id) REFERENCES public.grouping_models(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.model_groups
    ADD CONSTRAINT model_groups_parent_id_fkey FOREIGN KEY (parent_id) REFERENCES public.model_groups(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.outgoing_shares
    ADD CONSTRAINT outgoing_shares_derived_from_public_share_id_fkey FOREIGN KEY (derived_from_public_share_id) REFERENCES public.public_shares(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.outgoing_shares
    ADD CONSTRAINT outgoing_shares_owner_id_fkey FOREIGN KEY (owner_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.picture_versions
    ADD CONSTRAINT picture_versions_picture_id_fkey FOREIGN KEY (picture_id) REFERENCES public.pictures(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.pictures
    ADD CONSTRAINT pictures_local_user_id_fkey FOREIGN KEY (local_user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.public_shares
    ADD CONSTRAINT public_shares_owner_id_fkey FOREIGN KEY (owner_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.refresh_tokens
    ADD CONSTRAINT refresh_tokens_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.rejections
    ADD CONSTRAINT rejections_group_id_fkey FOREIGN KEY (group_id) REFERENCES public.model_groups(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.rejections
    ADD CONSTRAINT rejections_model_id_fkey FOREIGN KEY (model_id) REFERENCES public.grouping_models(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.rejections
    ADD CONSTRAINT rejections_picture_id_fkey FOREIGN KEY (picture_id) REFERENCES public.pictures(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.share_announcements
    ADD CONSTRAINT share_announcements_outgoing_share_id_fkey FOREIGN KEY (outgoing_share_id) REFERENCES public.outgoing_shares(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.tag_metadata
    ADD CONSTRAINT tag_metadata_cover_picture_id_fkey FOREIGN KEY (cover_picture_id) REFERENCES public.pictures(id) ON DELETE SET NULL;

ALTER TABLE ONLY public.tag_metadata
    ADD CONSTRAINT tag_metadata_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.tagging_services
    ADD CONSTRAINT tagging_services_owner_id_fkey FOREIGN KEY (owner_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.tags
    ADD CONSTRAINT tags_picture_id_fkey FOREIGN KEY (picture_id) REFERENCES public.pictures(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.user_credentials
    ADD CONSTRAINT user_credentials_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.user_faces
    ADD CONSTRAINT user_faces_person_id_fkey FOREIGN KEY (person_id) REFERENCES public.model_groups(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.user_faces
    ADD CONSTRAINT user_faces_picture_id_fkey FOREIGN KEY (picture_id) REFERENCES public.pictures(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.user_settings
    ADD CONSTRAINT user_settings_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

ALTER TABLE ONLY public.user_storage
    ADD CONSTRAINT user_storage_user_id_fkey FOREIGN KEY (user_id) REFERENCES public.users(id) ON DELETE CASCADE;

