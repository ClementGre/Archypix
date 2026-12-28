// Shared domain types — wire shapes match API ref §10 and §6.3/6.6/6.8 exactly.

// Feature 33 §4: every value is an observation — a read-direction one (`extracting`,
// `extract_failed`, `unsupported_file`) or a write-direction one.
export type ExifSyncStatus =
    | 'synced'
    | 'pending'
    | 'pending_job_creation'
    | 'extracting'
    | 'extract_failed'
    | 'unsupported_mime'
    | 'unsupported_file'
    | 'write_failed'

export type PictureVariant = 'original' | 'small' | 'medium' | 'large'

export type SortField =
    | 'captured_at'
    | 'ingested_at'
    | 'updated_at'
    | 'file_size'
    | 'filename'
    /** Proximity sorts (feature 29 §6): nearest-first, need a `near_*` reference, `order` ignored. */
    | 'time_near'
    | 'geo_near'
    /** With a `semantic` text or a `similar_to` picture (feature 40 §13). */
    | 'semantic_near'

export type SortOrder = 'asc' | 'desc'

/** Per-field metadata-presence filter (feature 29 §4). */
export type PresenceFilter = 'any' | 'present' | 'missing'

export type ShareStatus =
    | 'pending'
    | 'pending_first_announcement'
    | 'active'
    | 'errored'
    | 'revoked'
    | 'tombstoned'

export type TagSource = 'manual' | 'rule' | 'segment' | 'share_mapping' | 'incoming_share' | 'grouping'

// ---------- Pictures ----------

export interface PictureListItem {
    id: string
    filename: string | null
    /** MIME type — distinguishes playable media (video/audio) from images in the grid. */
    mime_type: string | null
    width: number | null
    height: number | null
    captured_at: string | null
    ingested_at: string
    /** Both are `SortField`s, so the timeline buckets them client-side (feature 35 §6). */
    updated_at: string
    file_size: number | null
    /** Source file modification time captured at ingest (feature 30 §10); suggestion-only. */
    original_file_created_at: string | null
    /** Derived GPS presence (feature 29 §3) — owned + received. Drives highlight/scan without a fetch. */
    has_gps: boolean
    /** At or under one of the holder's sensitive tags (feature 38) — the viewer veils it. */
    sensitive: boolean
    /** Great-circle metres from `near_lat`/`near_lng`; present ONLY under `sort=geo_near` (§6). */
    distance_m?: number
    /** Under `sort=semantic_near` only: the text's `concept_score`, or the cosine to `similar_to`. */
    score?: number
    blurhash: string | null
    orientation: number | null
    thumbnail_url: string | null
    owned: boolean
    owner_username: string | null
    owner_instance: string | null
    /** Resolved creator credit (override → stored → owner default); parse by leading sigil (feature 26). */
    creator: string
    exif_sync_status: ExifSyncStatus
    /** Owned only: the end of the original may be missing (feature 45); absent when unknown. */
    file_incomplete?: boolean
    /** The holder's own local soft-delete (trash); null when not trashed. */
    deleted_at: string | null
    /** Received only: the owner's soft-delete — drives the grace-window badge. */
    owner_deleted_at: string | null
    /** Received only: the owner's announced purge deadline. */
    owner_purge_at: string | null
    /**
     * `false` when this cross-instance picture's owner backend was unreachable while presigning its
     * thumbnail (feature 28 §3.2) — the client renders a distinct "owner offline" tile. Always `true`
     * for owned / same-backend / reachable owners (and for a not-yet-presigned cross-instance picture).
     */
    owner_reachable: boolean
}

/** What a small reference thumbnail needs (fix panels, bulk preview) — veiled when sensitive. */
export type ThumbRef = Pick<PictureListItem, 'id' | 'thumbnail_url' | 'orientation' | 'blurhash' | 'sensitive'>

/** One original of a batch download (feature 46). */
export interface DownloadFile {
    id: string
    filename: string | null
    mime_type: string | null
    file_size: number | null
    captured_at: string | null
}

export interface PictureListResponse {
    total: number
    page: number
    page_size: number
    items: PictureListItem[]
}

export interface PictureVersion {
    id: string
    picture_id: string
    version_number: number
    file_size: number | null
    mime_type: string | null
    created_at: string
}

export interface PictureDetail {
    id: string
    filename: string | null
    mime_type: string | null
    file_size: number | null
    width: number | null
    height: number | null
    captured_at: string | null
    ingested_at: string
    updated_at: string
    /** Source file modification time captured at ingest (feature 30 §10); suggestion-only. */
    original_file_created_at: string | null
    gps_lat: number | null
    gps_lng: number | null
    gps_alt: number | null
    /** Horizontal position error radius in metres (feature 36); null = unstated, 0 = exact. */
    gps_accuracy_m: number | null
    orientation: number | null
    exif_data: Record<string, unknown>
    exif_sync_status: ExifSyncStatus
    /** Last EXIF snapshot extracted from the physical file (owned rows only). */
    file_exif: Record<string, unknown> | null
    /** Fields on which `file_exif` disagrees, beyond the rounding of the tags; `exposure_time` is one field. */
    exif_fields_differing_from_file: string[]
    /** Owned only: the end of the original may be missing (feature 45); null = unknown. */
    file_incomplete: boolean | null
    owner_username: string | null
    owner_instance_domain: string | null
    /** Creator attribution (feature 26). Resolved display: override → stored → owner default. */
    creator: string
    /** Propagated creator with no override applied — what "reset to original" restores (received). */
    creator_origin: string
    /** Raw owner-authoritative column (null = owner default); drives owned "reset to owner". */
    creator_value: string | null
    /** Raw recipient-local override (received only, null = none). */
    creator_override: string | null
    /** The holder's own local soft-delete (trash); null when not trashed. */
    deleted_at: string | null
    /** Received only: the owner's soft-delete — drives the grace-window badge. */
    owner_deleted_at: string | null
    /** Received only: the owner's announced purge deadline. */
    owner_purge_at: string | null
    /** Received only: the recipient's sticky per-field EXIF overrides (sparse FullExif). */
    local_exif_overrides: Record<string, unknown> | null
    /** Received only: owner-authoritative EXIF the overrides sit on — what dropping one restores. */
    exif_origin: Record<string, unknown> | null
    /** Metadata-stripped content-dedup key (feature 11); null until hashed / for unstrippable formats. */
    content_hash: string | null
    /** Physical-copy provenance — the genuine original's owner identity (feature 11). Null when not a copy. */
    copy_source_owner_username: string | null
    copy_source_owner_instance: string | null
    copy_source_picture_id: string | null
    /** BlurHash placeholder; `null` until the thumbnail worker runs. */
    blurhash: string | null
    /** At or under one of the holder's sensitive tags (feature 38). */
    sensitive: boolean
    versions: PictureVersion[]
}

// ---------- Tags ----------

export interface PictureTagsWithSources {
    tags: Array<{
        path: string
        sources: Array<{
            source: TagSource
            source_id: string | null
            /** Manual, or a primary grouping tree's row other than its `unmatched` bucket (feature 40 §10.3). */
            removable: boolean
        }>
    }>
}

// Tag metadata (feature 34). Purely decorative — nothing in the engine reads it.

export type TagOrder = 'manual' | 'date_from' | 'date_to' | 'path' | 'display_name' | 'count'
/** How a tag's children render as tiles and sidebar thumbnails. */
export type TagTileShape = 'landscape' | 'portrait' | 'round'
export type TagViewMode = 'direct' | 'subtag' | 'all'
export type TagSubtagPlacement = 'top' | 'in_sections'

/** Grouping buckets the **sort field**, so sections stay contiguous runs in the sorted order (§3.1). */
export type GroupingField =
    | 'captured_at' | 'ingested_at' | 'updated_at'
    | 'filename' | 'file_size' | 'geo_near' | 'time_near'

export type GroupingKind =
    | { kind: 'none' | 'year' | 'quarter' | 'season' | 'month' | 'magnitude' }
    | { kind: 'prefix'; chars: number }

export type Grouping = Partial<Record<GroupingField, GroupingKind>>

/** A stored `tag_metadata` row. Every field is optional — absence means "not overridden" (§3). */
export interface TagMeta {
    tag_path: string
    display_name: string | null
    description: string | null
    cover_picture_id: string | null
    /** `[x, y, w, h]` normalised, raw-pixel frame (feature 40 §12). */
    cover_focus: number[] | null
    /** `#RRGGBB`. */
    color: string | null
    /** Explicit override; `null` means the derived MIN/MAX(captured_at) applies (§4). */
    date_from: string | null
    date_to: string | null
    show_when_empty: boolean
    sort_index: number | null
    children_order: TagOrder
    /** Direction for `children_order` — the field says what to sort by, this which way round (§7). */
    children_order_desc: boolean
    view_mode: TagViewMode
    /** `null` ⇒ derived (§3.4). */
    subtag_placement: TagSubtagPlacement | null
    grouping: Grouping
    webdav_dir_name: string | null
    /** Veils every picture at or under this tag in the web viewer (feature 38). Never on the root. */
    sensitive: boolean
    /** Children blocks start collapsed in the recursive view (feature 35 §5). */
    children_collapsed: boolean
    children_shape: TagTileShape
    /** Children rows show a cover thumbnail in the tag sidebar. */
    children_thumbnails: boolean
}

/** Live-or-trashed counts and derived date range for one tag path (§4). */
export interface TagCounts {
    /** Ancestor-inclusive. */
    count: number
    /** Only pictures whose **deepest** tag here is this path (feature 35 §2). */
    exact_count: number
    date_from: string | null
    date_to: string | null
}

/** One entry of `GET /tags` (§11). The root is `path: ""` and carries only its `meta`. */
export interface TagListItem extends TagCounts {
    path: string
    /** Omitted when the tag has no trashed pictures. */
    trashed?: TagCounts
    /** Only with `with_sources=true`. */
    sources?: Array<{ source: TagSource; count: number }>
    meta: TagMeta | null
    /** Resolved cover (feature 40 §12): explicit → group → most recent direct picture. */
    cover?: TagCover
    /** An auto-named people group (feature 40): always sorted last. */
    unnamed?: true
    /** A view tree's group path: the name at the group's primary path (feature 40 §10.4). */
    group_name?: string
}

export interface TagCover {
    picture_id: string
    /** `[x, y, w, h]` normalised, raw-pixel frame. */
    focus: number[] | null
    source: 'explicit' | 'group' | 'recent'
    /** The picture's display fields (34 §3.5); absent on a cover just set by the client. */
    width?: number | null
    height?: number | null
    orientation?: number | null
    blurhash?: string | null
    sensitive?: boolean
}

/** A partial upsert item — absent fields are left unchanged, explicit `null` clears them (§4.1). */
export type TagMetaPatch = { tag_path: string } & Partial<Omit<TagMeta, 'tag_path'>>

// ---------- Shares ----------

export interface ShareResponse {
    id: string
    tag_path: string
    name: string
    message: string | null
    recipient_username: string
    recipient_instance: string
    status: ShareStatus
    allow_share_back: boolean
    /** Whether recipients may propose EXIF edits the owner auto-applies. */
    allow_exif_edit: boolean
    future: boolean
    /** ShareBack provenance: the incoming share (by its `outgoing_share_id`) this share answers. */
    shareback_of: string | null
    /** Announcement retry/backoff (set while errored/recovering). */
    last_error_at: string | null
    next_retry_at: string | null
    created_at: string
    /** When the share was closed (revoked or rejected); null while live. */
    revoked_at: string | null
}

export interface IncomingShareResponse {
    id: string
    sender_username: string
    sender_instance: string
    name: string
    message: string | null
    outgoing_share_id: string
    status: ShareStatus
    allow_share_back: boolean
    /** Propagated — whether the sender lets you propose EXIF edits the owner auto-applies. */
    allow_exif_edit: boolean
    /** Whether the sender auto-announces new pictures under the shared tag. */
    future: boolean
    /** Local `/SharedToMe/<sender>/…` tag (wire form) the received pictures land under. */
    shared_tag_path: string | null
    /** ISO timestamp of the sender's last picture announcement, or null if none yet. */
    last_announcement_received_at: string | null
    /** ShareBack provenance: the recipient's own outgoing share this is a share-back of. */
    shareback_of: string | null
    local_mapping_service_id: string | null
    /** When the incoming share was received. */
    created_at: string
    /** When the share was closed (revoked by sender or rejected here); null while live. */
    revoked_at: string | null
}

// ---------- Gallery filter object (camelCase; hooks map to query params) ----------

/** Trash-membership state: normal view (`exclude`), everything (`include`), or trash only (`only`). */
export type TrashFilter = 'exclude' | 'include' | 'only'

export interface PictureFilters {
    tag?: string | null
    /** Additional include tags (wire form) layered on top of `tag` via the sidebar menu. */
    include?: string[]
    /** Exclude tags (wire form). */
    exclude?: string[]
    /** The section's own tag (wire form), matched exactly — internal, never URL state (feature 35 §7). */
    exact?: string | null
    /** Root `direct` mode: pictures carrying no tag at all (feature 35 §3). */
    untagged?: boolean
    scope?: 'all' | 'owned' | 'shared'
    /** Trash-membership state; `exclude` (default) hides trashed pictures. */
    trash?: TrashFilter
    sort?: SortField
    order?: SortOrder
    capturedAfter?: string | null
    capturedBefore?: string | null
    /** Presence filters (feature 29 §4). */
    gps?: PresenceFilter
    captureDate?: PresenceFilter
    missingAny?: boolean
    /** Possibly incomplete originals (feature 45); `missing` = all the others, unchecked ones included. */
    incomplete?: PresenceFilter
    /** Sensitive presence (feature 38 §5.1) — derived from the effective display mode, never URL state. */
    sensitive?: PresenceFilter
    /** Proximity-sort references (feature 29 §6): required by `sort=time_near` / `geo_near`. */
    nearTime?: string | null
    nearLat?: number | null
    nearLng?: number | null
    /** Date-fix mode (feature 30 §4): float undated pictures to the top of the current sort. */
    undatedFirst?: boolean
    /** `sort=semantic_near` references (feature 40 §13), exclusive. */
    semantic?: string | null
    similarTo?: string | null
}

/** Photos-fix mode (feature 30 §3): repair GPS location or capture date from the gallery. */
export type FixMode = 'gps' | 'date'

// ---------- Hierarchies ----------

export type NamingStrategy = 'original' | 'date' | 'id'
export type SafeDeleteMode = 'singleBranch' | 'fullDelete'
/** Mirror behaviour for pictures below the `maxDepth` cut (feature 18 §7.2). */
export type DeeperMode = 'collapse' | 'exclude'
/** Per-node write-back tri-state (feature 18 §5). `null`/undefined = inherit. */
export type WriteBackEnabled = boolean | null
/** What a PUT does when its bytes match a trashed picture (feature 39 §6). */
export type TrashedDuplicate = 'restore' | 'ignore'

export interface WriteBackOp {
    op: 'assign' | 'remove'
    path: string // ltree wire form
}

export interface WriteBack {
    onAdd: WriteBackOp[]
    onRemove: WriteBackOp[]
}

/** Fields shared by every hierarchy node, regardless of kind. */
export interface NodeCommon {
    id: string
    name?: string
    naming?: NamingStrategy | null
    safeDeleteMode?: SafeDeleteMode | null
    /** Tri-state write-back override; `null`/undefined = inherit nearest explicit ancestor. */
    writeBackEnabled?: WriteBackEnabled
    /** Tri-state like `writeBackEnabled`; root seed `restore` (feature 39 §6). */
    trashedDuplicate?: TrashedDuplicate | null
}

export interface MirrorNode extends NodeCommon {
    kind: 'mirror'
    tagRoot: string // ltree wire form
    keepDir?: boolean
    collapsed?: string[] // must be under tagRoot
    exclude?: string[] // under tagRoot prunes the subtree; foreign = pure picture-membership cut
    include?: string[] // foreign include arms every directory requires (feature 39 §5.1)
    minDepth?: number // shallowest generated level below tagRoot; ≤1 = unrestricted (feature 39 §5.2)
    maxDepth?: number // 0/absent = unrestricted; caps levels below tagRoot
    deeperMode?: DeeperMode // pictures below the cut (default 'collapse')
}

export interface QueryNode extends NodeCommon {
    kind: 'query'
    name: string
    match?: 'all' | 'any'
    include?: string[]
    exclude?: string[]
    matchUntagged?: boolean
    writeBack?: WriteBack | null
    children?: HierarchyNode[]
}

export interface StaticNode extends NodeCommon {
    kind: 'static'
    name: string
    children?: HierarchyNode[]
}

/** Write-only inbox: always shown, lists nothing, applies `onAdd` to every upload (feature 18 §4). */
export interface DropNode extends NodeCommon {
    kind: 'drop'
    name: string
    onAdd: WriteBackOp[]
}

export type HierarchyNode = MirrorNode | QueryNode | StaticNode | DropNode

export type NodeKind = HierarchyNode['kind']

export interface HierarchyConfig {
    version: number
    safeDeleteMode: SafeDeleteMode
    naming: NamingStrategy
    writeBack: boolean
    /** Root seed of the per-node `trashedDuplicate` tri-state (feature 39 §6). */
    trashedDuplicate?: TrashedDuplicate
    nodes: HierarchyNode[]
}

/** List item shape from `GET /hierarchies`. */
export interface HierarchySummary {
    id: string
    name: string
    enabled: boolean
}

/** Full hierarchy from create/get/patch. */
export interface HierarchyDetail {
    id: string
    name: string
    enabled: boolean
    config: HierarchyConfig
    created_at: string
    updated_at: string
}

/** WebDAV mount info from `GET/POST/PATCH /hierarchies/{id}/webdav`. */
export interface WebdavResponse {
    url: string
    token: string
    use_redirect: boolean
    enabled: boolean
}

/** A directory in the resolved `tree` endpoint. */
export interface DirEntry {
    name: string
    writable: boolean
    child_count: number
    picture_count: number | null
    children?: DirEntry[]
}

export interface HierarchyTreeResponse {
    path: string
    directories: DirEntry[]
}

// ---------- Tagging services ----------

export type ServiceType = 'shared_tag_mapping' | 'rule' | 'segmentation' | 'grouping'

export interface ServiceBase {
    id: string
    /** User-facing label (may be empty; UI falls back to a type label). */
    name: string
    service_type: ServiceType
    requires: string[]
    excludes: string[]
    enabled: boolean
    position: number
    /** Prune manual tags this service also produces, down to the gate anchors (feature 39 §4). */
    prune_shadowed_manual_tags: boolean
    /** Floor below which a pruned manual tag is never reduced. */
    keep_manual_tags: string[]
    /** The last pipeline failure on this service, cleared once it runs again. */
    last_error_at: string | null
    last_error_msg: string | null
    created_at: string
    updated_at: string
}

export interface RuleTaggingRule {
    /** Server-assigned; absent on rules submitted to create/`PUT config`. */
    id: string
    /** Structured predicate tree (feature 13). See `lib/predicate.ts`. */
    predicate: RulePredicate
    assign_tag: string
}

/** GPS bounding box for a `gps_bbox` predicate node. */
export interface GpsBbox {
    lat_min: number
    lat_max: number
    lon_min: number
    lon_max: number
}

/** GPS centre + radius (km) for a `gps_radius` predicate node. */
export interface GpsRadius {
    lat: number
    lng: number
    km: number
}

/** A field-condition leaf: `{ field, <condition_key>: value, ... }`. */
export type FieldPredicate = { field: string } & Record<string, unknown>

/** A structured rule predicate tree (feature 13). */
export type RulePredicate =
    | { and: RulePredicate[] }
    | { or: RulePredicate[] }
    | { not: RulePredicate }
    | { gps_bbox: GpsBbox }
    | { gps_radius: GpsRadius }
    | { concept_score: ConceptScore }
    | { similar_to: SimilarTo }
    | { person: string; min_face_size?: number }
    | { people_count: PeopleCount }
    | FieldPredicate

/** How many of the picture's people (feature 40 §11): `ids` and `category` are exclusive; ≥ 1 bound. */
export interface PeopleCount {
    ids?: string[]
    category?: string
    min?: number
    max?: number
    min_face_size?: number
}

/** Zero-shot score of a text prompt (feature 40 §11); `min` defaults to `CONCEPT_DEFAULT_THRESHOLD`. */
export interface ConceptScore {
    prompt: string
    min?: number
}

/** Cosine of the picture's embedding to a reference picture's (feature 40 §11); `min` required. */
export interface SimilarTo {
    picture_id: string
    min: number
}

// ---------- Calendar segmentation config (feature 20 §3) ----------

export type Hemisphere = 'north' | 'south'

export type SensitiveDisplayMode = 'visible' | 'blurred' | 'redacted' | 'hidden'
export type PartBound = 'start' | 'end' | 'range'
export type PartCase = 'lower' | 'upper' | 'pascal'

/** Segmentation placeholders (feature 20 §4.1). */
export type SegmentationPlaceholder =
    | 'year'
    | 'iso_year'
    | 'quarter'
    | 'season'
    | 'month'
    | 'week'
    | 'day'
    | 'weekday'
    | 'daypart'

export interface PartFormat {
    numeric?: boolean
    pad?: number
    abbrev?: boolean
    case?: PartCase
    bound?: PartBound
    range_sep?: string
    inclusive_end?: boolean
}

export interface PartConfig {
    stride?: number
    format?: PartFormat
}

export interface SegmentationOffset {
    months?: number
    days?: number
    hours?: number
    minutes?: number
}

export interface SegmentationBand {
    /** 'YYYY-MM-DD' or null (−∞). Half-open `[from, to)`. */
    from: string | null
    /** 'YYYY-MM-DD' or null (+∞). */
    to: string | null
    enabled?: boolean
    template: string
    parts?: Record<string, PartConfig>
    offset?: SegmentationOffset
}

export interface CatchAll {
    /** Single ltree label ⇒ `root_tag.<name>`. */
    name: string
    include_undated: boolean
}

export interface SegmentationConfig {
    version: 1
    /** ltree wire-form root every band hangs under. */
    root_tag: string
    hemisphere?: Hemisphere
    catch_all: CatchAll | null
    /** Ordered; index 0 = highest precedence. */
    bands: SegmentationBand[]
    /** The rendered display names also name the WebDAV folders; absent = off. */
    bind_dir_name?: boolean
}

// ---------- Service detail responses (tagged union on service_type) ----------

export interface SharedTagMappingServiceDetail extends ServiceBase {
    service_type: 'shared_tag_mapping'
    incoming_share_id: string
    assign_tags: string[]
    /** Derived server-side: the referenced incoming share is absent/inactive. */
    is_broken: boolean
}

export interface RuleServiceDetail extends ServiceBase {
    service_type: 'rule'
    rules: RuleTaggingRule[]
}

export interface SegmentationServiceDetail extends ServiceBase {
    service_type: 'segmentation'
    config: SegmentationConfig
}

export interface GroupingServiceDetail extends ServiceBase {
    service_type: 'grouping'
    config: GroupingConfig
}

export type ServiceDetailResponse =
    | SharedTagMappingServiceDetail
    | RuleServiceDetail
    | SegmentationServiceDetail
    | GroupingServiceDetail

/** A `grouping` service projects one model into one tag tree (feature 40 §8). */
export interface GroupingConfig {
    model_id: string
    primary?: boolean
    root: string
    unmatched?: string
    unnamed?: boolean
    min_group_size?: number
    select?: {
        include?: string[]
        exclude?: string[]
        subtree?: string
        categories?: string[]
        /** Timeline: series go with events. */
        kinds?: ('events' | 'zones')[]
        min_days?: number
        abroad_only?: boolean
    }
    /** People: `<root>.<category>.<person>`. */
    by_category?: boolean
    /** People: eligible unflagged faces on the picture. */
    faces_per_picture?: { min?: number; max?: number }
    /** People, never on a primary: smaller automatic faces are ignored (feature 44); absent: any size. */
    min_face_size?: number
    /** Timeline: levels above the group, in order. */
    layout?: TimelineLevel[]
    /** Timeline: `series` tags a whole series in place of its events. */
    leaf?: 'event' | 'series'
}

export type TimelineLevel = 'country' | 'region' | 'year' | 'series'

// ---------- Grouping models (feature 40 §7) ----------

export type ModelKind = 'people' | 'concepts' | 'timeline'

export interface GroupingModel {
    id: string
    user_id: string
    kind: ModelKind
    name: string
    /** Scope gates, over stored tags. */
    requires: string[]
    excludes: string[]
    settings: Record<string, unknown>
    created_at: string
    updated_at: string
}

export interface ConceptData {
    prompts: string[]
    threshold?: number
    exclusive: boolean
    /** A probe replaced zero-shot scoring (≥ 3 positives). */
    learned?: { positives: number; negatives: number }
}

export interface PersonData {
    /** `@user:domain`. */
    identity?: string
    share_name?: boolean
    /** Absent: the model's default category. */
    category?: string
    /** Auto-named `Person_N`; a slug change clears it. */
    unnamed?: true
    prototypes?: number
}

/** An origin owner's hint on a face (feature 40 §14). */
export type HintWho = { identity: string } | { name: string }

/** `GET /grouping-models/{id}/suggestions` (feature 40 §7.1, §14); `key` dismisses it. */
export type ModelSuggestion = { key: string } & (
    | { kind: 'merge'; a: string; b: string; similarity: number }
    | { kind: 'hint_conflict'; group: string; hints: (HintWho & { count: number })[] }
)

/** The concept / probe default thresholds in force (feature 40 §17). */
export interface ConceptDefaults {
    concept: number
    probe: number
}

/** People model settings (feature 40 §7.1). */
export interface PeopleSettings {
    after_removal?: 'reassign' | 'hold'
    categories?: string[]
    default_category?: string
}

/** Timeline model settings (feature 40 §7.3); absent keys take the server defaults. */
export interface TimelineSettings {
    zone_radius_m?: number
    zone_min_days?: number
    zone_min_months?: number
    max_gap_hours?: number
    min_pictures?: number
    events_in_zones?: boolean
    series_radius_m?: number
    names?: { event?: string; series?: string; zone?: string }
    series_removal?: 'picture' | 'event' | 'series'
    /** Place corrections, `[lat, lng]`; removing an entry undoes it. */
    zones?: [number, number][]
    not_zones?: [number, number][]
    no_series?: [number, number][]
}

export type TimelineKind = 'zone' | 'event' | 'series'

/** A timeline group's place: its medoid, the widened `{place}` label and GeoNames ASCII names. */
export interface TimelinePlace {
    lat: number
    lng: number
    label: string
    city: string
    admin2?: string
    region?: string
    country: string
    country_code: string
}

/** Routine-written timeline group data; a series is its events' parent. */
export interface TimelineData {
    kind: TimelineKind
    place?: TimelinePlace
    starts_at?: string
    ends_at?: string
    days: number
    /** From a new label: exactly its tagged pictures. */
    manual?: true
    /** Kept out of series. */
    detached?: true
    /** A new picture would have merged it with another group: both kept. */
    conflict?: true
}

export interface ModelGroup {
    id: string
    model_id: string
    slug: string
    parent_id: string | null
    hidden: boolean
    member_count: number
    cover_picture_id: string | null
    cover_focus: number[] | null
    /** The kind's fields: concepts, people or timeline. */
    data: Partial<ConceptData> & PersonData & Partial<TimelineData>
    /** Its path in the primary tree, when the model has one. */
    path: string | null
    display_name: string | null
    created_at: string
    updated_at: string
}

/** `GET /pictures/{id}/faces` (feature 40 §10.5); boxes are `[x, y, w, h]`, normalised, raw frame. */
export interface PictureFaces {
    model_id: string | null
    analysed: boolean
    in_scope: boolean
    faces: FaceView[]
    /** Asserted people placed on no face. */
    face_unknown: PersonRef[]
}

export interface PersonRef {
    person_id: string
    slug: string
    path: string | null
}

export interface FaceView {
    id: string
    index: number
    bbox: [number, number, number, number]
    score: number
    eligible: boolean
    not_a_person: boolean
    pin: { person_id: string | null; state: 'pinned' | 'hold' } | null
    person: (PersonRef & { how: 'pin' | 'manual' | 'auto'; score: number | null }) | null
    /** Drawn by the user (feature 40 §10.5): always on a person, no embedding. */
    drawn: boolean
    /** The closest people, best first; `likely` when one is close enough to offer in one click. */
    suggestions?: { person_id: string; score: number; likely: boolean }[]
}

/** A face edit: a person id, a new person's name (free text), *not a person*, or `null` (unpin
 *  and unflag; removes a drawn face). */
export type FaceChoice = string | { new: string } | 'not_a_person' | null

/** Background work of the user still waiting. */
export interface Activity {
    tagging: number
    metadata_writes: number
    thumbnails: number
    analysis: number
}

export interface MlStatusCounts {
    pending: number
    analyzed: number
    unsupported: number
    failed: number
}

export interface AdminMlStats {
    enabled: boolean
    faces_enabled: boolean
    model_set: string
    status: MlStatusCounts
    live_jobs: number
    analyses: number
    /** Analyses flagged for an admin re-analysis, not yet replaced. */
    reanalyzing: number
    faces: number
    storage_bytes: number
    oldest_pending_at: string | null
}

/** Type-specific config accepted by create / `PUT …/config` (feature 20 §10.2). */
export type RuleConfig = { rules: { id?: string; predicate: RulePredicate; assign_tag: string }[] }
export type SharedTagMappingConfig = { incoming_share_id: string; assign_tags: string[] }
export type ServiceConfig = RuleConfig | SegmentationConfig | SharedTagMappingConfig | GroupingConfig

export type ServiceResponse = ServiceBase

/** Service-level fields `PATCH /tagging-services/{id}` accepts. */
export interface ServicePatch {
    name?: string
    enabled?: boolean
    requires?: string[]
    excludes?: string[]
    prune_shadowed_manual_tags?: boolean
    keep_manual_tags?: string[]
    /** With `enabled: false`: promote the service's tags to manual instead of dropping them. */
    promote_tags?: boolean
}

// ---------- User settings & profile ----------

export type VersioningMode = 'none' | 'original_copy' | 'full_versioning'

export interface UserSettings {
    user_id: string
    versioning_mode: VersioningMode
    /** Days a trashed owned picture is kept before physical purge (default 30). */
    trash_retention_days: number
    /** Season-grouping convention (feature 34 §3) — the *viewer's*, applied to every photo. */
    hemisphere: Hemisphere
    /** How the web viewer renders sensitive pictures (feature 38 §3). */
    sensitive_display_mode: SensitiveDisplayMode
    /** Feature 40 §17: off deletes the people model and the face flags. */
    faces_enabled: boolean
    /** Feature 41 §3.1: when the Welcome dialog was closed; null on a fresh account. */
    onboarded_at: string | null
    /** Feature 41 §3.4: advanced mode unfolds the engine-level sections. */
    advanced_ui: boolean
    created_at: string
    updated_at: string
}

/** A starter-pack piece (feature 41 §2). */
export type StarterPiece = 'years' | 'timeline' | 'people' | 'kinds' | 'videos' | 'portraits' | 'library'

export interface StarterPieceState {
    id: StarterPiece
    present: boolean
    /** Addable now: faces on for people, and none of its roots holds pictures. */
    available: boolean
}

export interface UserProfile {
    id: string
    username: string
    email: string
    display_name: string
    is_admin: boolean
}

// ---------- Storage quota (feature 22) ----------

export type StorageWarnLevel = 'ok' | 'warn' | 'critical' | 'full'

export interface StorageBreakdown {
    originals_bytes: number
    originals_trashed_bytes: number
    versions_bytes: number
    versions_trashed_bytes: number
}

export interface StorageInfo {
    /** Quota in bytes; `null` = unlimited. */
    quota_bytes: number | null
    /** Billed total (originals + versions, live + trashed). */
    used_bytes: number
    /** Remaining bytes; `null` when unlimited. */
    available_bytes: number | null
    breakdown: StorageBreakdown
    /** Trashed originals + versions — the "empty trash to reclaim X" figure. */
    reclaimable_trash_bytes: number
    /** used / quota; `null` when unlimited. */
    usage_ratio: number | null
    warn_level: StorageWarnLevel
}

// ---------- Jobs ----------

export type JobStatus = 'pending' | 'processing' | 'completed' | 'failed'

export interface Job {
    id: string
    owner_id: string
    job_type: string
    status: JobStatus
    result: Record<string, unknown> | null
    error_message: string | null
    retry_count: number
    max_retries: number
    picture_id: string | null
    created_at: string
    started_at: string | null
    completed_at: string | null
}

// ---------- Admin ----------

export type JobType = 'gen_thumbnail' | 'edit_picture' | 'ml_analyze'

export interface InstanceHealth {
    global_domain: string
    back_domain: string
    db_connected: boolean
    redis_connected: boolean
    last_worker_activity_at: string | null
}

export interface InstanceStats {
    user_count: number
    owned_picture_count: number
    received_picture_count: number
    total_storage_bytes: number
    job_counts: {
        pending: number
        processing: number
        completed: number
        failed: number
    }
    errored_share_count: number
    pending_first_announcement_count: number
    dirty_picture_count: number
    last_worker_activity_at: string | null
}

export interface ConsistencyCheck {
    stuck_exif_pending_count: number
    pictures_without_thumbnail_count: number
    broken_mapping_count: number
}

export interface AdminUserResponse {
    id: string
    username: string
    email: string
    display_name: string
    is_admin: boolean
    /** Billed total (maintained counter, feature 22). */
    storage_bytes: number
    /** Quota in bytes; `null` = unlimited. */
    quota_bytes: number | null
    breakdown: StorageBreakdown
    /** storage_bytes / quota_bytes; `null` when unlimited. */
    usage_ratio: number | null
}

export interface UserStats {
    owned_picture_count: number
    received_picture_count: number
    storage_bytes: number
    quota_bytes: number | null
    originals_bytes: number
    originals_trashed_bytes: number
    versions_bytes: number
    versions_trashed_bytes: number
    usage_ratio: number | null
    job_counts: {
        pending: number
        processing: number
        completed: number
        failed: number
    }
    outgoing_share_counts: Record<ShareStatus, number>
    incoming_share_counts: Record<ShareStatus, number>
    dirty_picture_count: number
    errored_share_count: number
}

// ---------- Storage audit (feature 22 §8.3, admin) ----------

export interface PrefixUsage {
    object_count: number
    total_bytes: number
}

export interface StorageAuditResponse {
    buckets: {
        pictures: PrefixUsage
        versions: PrefixUsage
        thumbnails_small: PrefixUsage
        thumbnails_medium: PrefixUsage
        thumbnails_large: PrefixUsage
        staging: PrefixUsage
    }
    /** Free/untracked in the DB — the only place these bytes are visible. */
    thumbnails_bytes: number
    db_breakdown: StorageBreakdown
    db_billed_bytes: number
    /** Measured originals + versions. */
    s3_billed_bytes: number
    /** db_billed_bytes - s3_billed_bytes; nonzero -> drift to reconcile. */
    drift_bytes: number
}

export interface OutgoingShareRow {
    id: string
    owner_id: string
    tag_path: string
    recipient_username: string
    recipient_instance: string
    allow_share_back: boolean
    future: boolean
    status: ShareStatus
    created_at: string
    revoked_at: string | null
}

export interface IncomingShareRow {
    id: string
    recipient_id: string
    sender_username: string
    sender_instance: string
    outgoing_share_id: string
    local_mapping_service_id: string | null
    status: ShareStatus
    allow_share_back: boolean
    created_at: string
    revoked_at: string | null
}

export interface UserSharesResponse {
    outgoing: OutgoingShareRow[]
    incoming: IncomingShareRow[]
}

export interface AdminJobResponse {
    id: string
    owner_id: string
    owner_username: string
    job_type: JobType
    status: JobStatus
    retry_count: number
    max_retries: number
    error_message: string | null
    picture_id: string | null
    claimed_by: string | null
    created_at: string
    started_at: string | null
    completed_at: string | null
}

export interface ErroredShareResponse {
    id: string
    owner_id: string
    owner_username: string
    tag_path: string
    recipient_username: string
    recipient_instance: string
    next_retry_at: string | null
    last_error_at: string | null
    created_at: string
}

export interface FederationInstanceResponse {
    instance: string
    outgoing_share_count: number
    incoming_share_count: number
    errored_share_count: number
}

// ---------- EXIF editing ----------

export interface ExifOverrides {
    captured_at: string | null
    gps_lat: number | null
    gps_lng: number | null
    gps_alt: number | null
    gps_accuracy_m: number | null
    orientation: number | null
    camera_brand: string | null
    camera_model: string | null
    focal_length_mm: number | null
    f_number: number | null
    iso_speed: number | null
    exposure_time_num: number | null
    exposure_time_den: number | null
}

export type ExifField = keyof ExifOverrides

/** Mode for the received-picture EXIF endpoint: a private local override, or a proposal to the owner. */
export type ExifEditMode = 'local' | 'propose'

export interface EditPictureResponse {
    id: string
    exif_sync_status: ExifSyncStatus
    captured_at: string | null
    gps_lat: number | null
    gps_lng: number | null
    gps_alt: number | null
    gps_accuracy_m: number | null
    orientation: number | null
    exif_data: Record<string, unknown>
    updated_at: string
    job_id: string | null
}

/** Mode for the creator endpoint on a received picture: a private local override, or a proposal (phase 2). */
export type CreatorEditMode = 'local' | 'propose'

/** Response of the creator-edit endpoint (feature 26 §7). */
export interface SetCreatorResponse {
    id: string
    creator: string
    creator_origin: string
    creator_value: string | null
    creator_override: string | null
    updated_at: string
}

/** Response of the recipient-local EXIF override endpoint (received pictures). */
export interface OverrideExifResponse {
    id: string
    captured_at: string | null
    gps_lat: number | null
    gps_lng: number | null
    gps_alt: number | null
    gps_accuracy_m: number | null
    orientation: number | null
    exif_data: Record<string, unknown>
    local_exif_overrides: Record<string, unknown> | null
    updated_at: string
}

export interface TrashResponse {
    id: string
    deleted_at: string | null
}

// ---------- Batch editing (feature 14) ----------

/**
 * The scope/date/presence arm shared by the list, browse and both `PictureFilter` kinds — mirrors
 * the backend `ScopeParams`. Built from `PictureFilters` by `scopeParams`.
 */
export interface ScopeParams {
    owned_only?: boolean
    shared_with_me?: boolean
    /** Trash-membership state: `exclude` (default) | `include` | `only`. Omitted when `exclude`. */
    trash?: TrashFilter
    captured_after?: string
    captured_before?: string
    /** Presence filters (feature 29 §4): `any` (omit) | `present` | `missing`. */
    gps?: PresenceFilter
    capture_date?: PresenceFilter
    /** OR convenience; 400 if combined with a non-`any` `gps`/`capture_date`. */
    missing_any?: boolean
    /** Possibly incomplete originals (feature 45). */
    incomplete?: PresenceFilter
    /** Sensitive presence (feature 38 §5.1): a Hidden-mode client sends `missing`. */
    sensitive?: PresenceFilter
}

/**
 * The homogenized picture filter (§3): the flat gallery or a hierarchy directory. Mirrors the
 * backend `PictureFilter` enum (tagged on `kind`). Scope/date params are shared by both kinds.
 */
export type PictureFilter =
    | ({
    kind: 'flat'
    include_tags?: string[]
    exclude_tags?: string[]
    /** Exact (strict, no-descendant) include tags — feature 15 strict tag navigation. */
    exact?: string[]
    match?: 'all' | 'any'
    untagged?: boolean
} & ScopeParams)
    | ({
    kind: 'hierarchy'
    hierarchy_id: string
    path: string
} & ScopeParams)

/**
 * The selection descriptor (§2). Effective set = `(resolve(query) ∪ include_ids) \ exclude_ids`,
 * always scoped server-side to the caller. `query == null` ⇒ pure explicit set.
 */
export interface PictureSelection {
    query?: PictureFilter | null
    include_ids?: string[]
    exclude_ids?: string[]
}

export type AggregateSection = 'summary' | 'tags' | 'exif'

export interface AggregateRequest {
    selection: PictureSelection
    sections?: AggregateSection[]
    tag_provenance?: boolean
}

export interface AggregateOwner {
    username: string
    instance: string
    count: number
}

export interface TagAggregate {
    path: string
    /** `count == summary.count` ⇒ on every selected picture; `< count` ⇒ on some. */
    count: number
    manual_count: number
    /** Pictures holding a removable row (manual or primary grouping) — drives the remove affordance. */
    removable_count: number
    sources?: Array<{ source: TagSource; count: number }>
}

/** A type-aware per-field EXIF aggregate (§4.3). */
export type FieldAggregate =
    | {
    type: 'distinct'
    common: unknown | null
    distinct: Array<{ value: unknown; count: number }>
    distinct_overflow: number
    null_count: number
}
    | { type: 'numeric'; min: number | null; max: number | null; avg: number | null; null_count: number }
    | { type: 'date'; min: string | null; max: string | null; avg: string | null; null_count: number }
    | {
    type: 'gps'
    bbox: { lat_min: number; lat_max: number; lng_min: number; lng_max: number } | null
    centroid: { lat: number; lng: number } | null
    null_count: number
}

export interface AggregateResponse {
    count: number
    owned_count: number
    received_count: number
    total_file_size: number
    trashed_count: number
    owner_deleting_count: number
    thumbnail_pending_count: number
    duplicate_count: number
    owners: AggregateOwner[]
    exif_sync: Record<ExifSyncStatus, number>
    /** Resolved-creator histogram (feature 26) — a distinct aggregate returned with the summary. */
    creator?: FieldAggregate
    tags?: TagAggregate[]
    exif?: Record<string, FieldAggregate>
}

/** Batch EXIF apply mode (§6.1): edit locally, or propose to owners where the share grants it. */
export type BatchExifMode = 'local' | 'suggest'

/** Dry-run breakdown returned by every batch write when `dry_run: true` (§6.1). */
export interface BatchDryRun {
    affected: number
    // EXIF batch only:
    edited?: number
    suggested?: number
    local_override?: number
    unsupported?: number
    // tags batch only:
    added?: number
    removed?: number
}

export interface TrashBatchResult {
    affected: number
    /** The photos that changed state. */
    picture_ids: string[]
}

/** The tag rows an edit added and removed (feature 47 §5); undo sends them back swapped. */
export interface TagChanges {
    added: { tag: string; picture_ids: string[] }[]
    removed: { tag: string; picture_ids: string[] }[]
}

/** Applied result of a batch EXIF edit. */
export interface BatchExifResult {
    affected: number
    edited: number
    suggested: number
    local_override: number
    unsupported: number
}

// ---------- Runtime settings (feature 23/24) ----------

export type SettingSource = 'default' | 'env' | 'db'

/** A single runtime-config field's metadata + value (backend/resolver `GET …/settings`). */
export interface FieldMeta {
    key: string
    /** The env var that would set (and lock) this field. */
    env: string
    /** UI grouping label. */
    group: string
    /** Current effective value (omitted for unset secrets). */
    value?: unknown
    is_set: boolean
    default_value?: unknown
    source: SettingSource
    /** `source === 'env'` — read-only, "defined by environment". */
    locked: boolean
    /** `false` = core/env-only field (never rendered as editable). */
    runtime_editable: boolean
    restart_required: boolean
    secret: boolean
    /** May be empty/None (an `Option<T>` setting). */
    nullable: boolean
    /** Rust-ish type tag: `string` | `bool` | `u16` | `i64` | `usize` | `f64` | `enum` | … */
    kind: string
    /** Present for enum kinds. */
    variants?: string[]
    /** The routine this field tunes, if any. */
    routine?: string
    description: string
    example: string
}

/** A background routine's live status + its tuning settings (`GET …/routines`). */
/** One per-minute rate-limit-rejection bucket for a category (feature 28 §9.3). */
export interface RateLimitEventBucket {
    category: string
    minute_epoch: number
    count: number
}

export interface RateLimitsResponse {
    /** Recent per-minute rejection counts across the retention window, newest first. */
    buckets: RateLimitEventBucket[]
    /** A category exceeded the attack threshold in the last few minutes. */
    attack_suspected: boolean
}

export interface RoutineInfo {
    name: string
    last_started_at: number | null
    last_finished_at: number | null
    last_error: string | null
    in_flight: number
    total_runs: number
    settings: FieldMeta[]
}

// ---------- Invites (feature 23 §6) ----------

export type RegistrationMode = 'open' | 'invite' | 'admin_invite'

export interface RegistrationInfo {
    mode: RegistrationMode
    /** A standalone server without any account, waiting for its setup link (feature 43 §5). */
    setup_pending?: boolean
}

export interface Invite {
    code: string
    /** `null` = unlimited; `0` = tracking-only (open-mode referral). */
    max_uses: number | null
    uses: number
    expires_at: string | null
    created_by: string
    /** Resolver-only: the pinned backend the invitee joins. */
    instance_pin?: string | null
}

export interface InvitationGraph {
    invited_by: string | null
    invited: string[]
}

export interface InvitePreview {
    valid: boolean
    invited_by: string | null
}

// ---------- Resolver fleet admin (feature 24) ----------

export interface ResolverBackend {
    back_domain: string
    use_https: boolean
    delegation_expires_at: string | null
    user_count: number
    picture_count: number
    storage_bytes: number
    last_heartbeat_at: string | null
    healthy: boolean
    reachable: boolean
    /** The resolver knows the key this backend signs its pushes with. */
    key_bound: boolean
    accepting_registrations: boolean
    max_users: number | null
    version: string | null
    last_selected_at: string | null
    created_at: string
}

export interface ResolverOverview {
    total_users: number
    total_pictures: number
    total_storage_bytes: number
    backend_count: number
    reachable_count: number
    backends: ResolverBackend[]
}

export interface ResolverSession {
    session_token: string
    refresh_token: string
    expires_in_secs: number
}

/** One backend's outcome in a config-matrix fan-out PATCH. */
export interface ConfigMatrixPatchResult {
    ok: boolean
    status?: number
    error?: string
}
