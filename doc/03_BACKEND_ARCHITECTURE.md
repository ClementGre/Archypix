# Backend Architecture

## A) Technology stack

- **Axum** (HTTP framework) + **Tokio** (async runtime)
- **SQLx** — compile-time checked SQL, Postgres features (LTREE, JSONB, custom types), migrations
- **Redis** — session cache, presigned URL cache, federation token cache, backend domain cache

## B) Layered architecture

| Layer        | Responsibility                                                                | Can depend on                               | Must NOT depend on                |
|--------------|-------------------------------------------------------------------------------|---------------------------------------------|-----------------------------------|
| `api`        | HTTP handlers, auth extraction, request/response models.                      | `services`, `repository`, `domain`, `infra` | External connectivity details.    |
| `routines`   | The concrete background routines the generic runtime schedules.               | `services`, `repository`, `clients`, `domain`, `infra` | `api`.                 |
| `services`   | Multi-step workflows and transaction boundaries.                              | `repository`, `clients`, `domain`, `infra`  | `routines`, Axum types, HTTP-specific models. |
| `clients`    | Outbound HTTP adapters (federation backends, resolver, S3).                   | `infra`, `domain`                           | `services`, `repository`, `api`.  |
| `repository` | SQL operations only — no business logic.                                      | `domain`                                    | `services`, `clients`.            |
| `domain`     | Business types, invariants, pure transformations, tagging pipeline evaluator. | std + lightweight crates only               | `repository`, `infra`, clients.   |
| `infra`      | Raw connectivity primitives: config, error, Redis, S3, crypto (JWT, hashing). | External SDKs                               | `api`, `routines`, `services`, `clients`. |
| `state`      | `AppState` — bootstrap, holds all composed handles.                           | `infra`, `clients`                          | `services`, `repository`, `api`.  |

**Key rules:**

- Repository functions accept `Executor<'e, Database = Postgres>` — callable on pool or transaction.
- Multi-step workflows run in an explicit SQL transaction. For cross-instance share creation, the outbound federation call runs inside the transaction
  so failure auto-rolls back the `OutgoingShare` insert.
- API handlers call repositories directly only for single-step CRUD with no orchestration.
- `services` schedules background work without depending on `routines`: trigger payloads live in
  `domain/routine.rs` and `RoutineHandle` comes from `archypix_common::routine`. Keeping those two
  out of `routines` is what makes the layer graph acyclic.

## C) Module layout (`back/src/`)

```
main.rs / state.rs

domain/
  auth.rs           # TokenType, JwtClaims
  user.rs / user_settings.rs
  picture.rs        # Picture (exif_data is CameraExif; Picture::full_exif() → FullExif; file_exif is
                    #   the file's own snapshot, feature 31), PictureVersion, UploadSession
  tag.rs            # TagPath (newtype), TagSource, Tag
  hierarchy.rs      # HierarchyConfig + Node tree (mirror/query/static/drop), validation,
                    #   per-node writeBackEnabled (feature 18, resolved by the resolver) /
                    #   trashedDuplicate (feature 39), TagPredicate
  share.rs          # OutgoingShare, IncomingShare
  public_share.rs   # feature 27: PublicShare + PublicShareStatus, token gen, coverage/permission helpers
  # (feature 28: the dead domain::federation module — FederationMessage*/BackendMapping — was deleted)
  job.rs            # Job (includes claim_token), re-exports from archypix-common
  tagging.rs        # service model + ServiceConfig (parse/validate/normalize/evaluate dispatch) + gate
  pipeline.rs       # PipelineInput (the picture projection the evaluator reads)
    prune.rs        # feature 39: GateHistory + the shadowed-manual-tag prune plan
  predicate.rs      # feature 13: rule predicate engine (Predicate/Field/Condition + parsing)
  segmentation.rs   # feature 20: SegmentationConfig (band-list parse/validate/resolve)
  routine.rs        # routine trigger payloads (Unannounce/TagRename/ExifRecheck inputs, RecheckScope)
  demo.rs           # feature 42: demo fixture Manifest + its pure checks against the folder
  ml.rs             # feature 40: MlStatus, analysis validation, the ml_analyze idempotency key
  grouping.rs       # feature 40: models, the group tree, decisions, GroupingConfig + projection
    concepts.rs     # feature 40: zero-shot scoring and concept membership (solve)
                    # — here, not in routines/, so services can schedule work (see §B key rules)

repository/
  user.rs / picture.rs / picture_version.rs / user_settings.rs
  user_storage.rs # feature 22: read the trigger-maintained billed breakdown; reconcile recompute
  tag.rs          # per-source tag CRUD, service-tag promotion/removal helpers
  picture.rs      # filter/sort/selection/aggregate types + `PictureRepository`; the impl is split
                  # across picture/ (one `impl PictureRepository` block per file)
  picture/
    crud.rs       # create/copy + find/list-by-id + the set_* and delete mutations
    received.rs   # federation-received rows: materialization, remote-id lookup, orphan pruning
    query.rs      # list/count + push_filters (renders TagPredicate + legacy `tag`) and push_order_by
    exif.rs       # EXIF read/write, sync-status transitions, thumbnail/extraction worklists
    selection.rs  # ResolvedSelection membership: push_selection_where + the count/resolve queries
    aggregate.rs  # feature 14: the aggregate_* summary/numeric/date/gps/distinct/creator queries
    batch.rs      # batch trash + batch EXIF apply over a selection
  hierarchy.rs    # hierarchy CRUD SQL (load/store config JSONB)
  share.rs / auth.rs / job.rs / tagging.rs
  public_share.rs # feature 27: public-share CRUD, find_by_token, live coverage queries (find_covered_picture/
                  # filter_covered_ids), contribution_ids, tag-rename rewrite
  pipeline.rs     # dirty-picture queries, atomic per-source pipeline tag reconcile
  ml.rs           # feature 40: ml_analyses / ml_faces (pgvector halfvec) + the ml_status transitions
  grouping.rs     # feature 40: models, groups, rejections, derived_members, the scope-gate SQL
  dedup.rs        # feature 11: content-dedup group queries (candidate keys, group rows, survivor/
                  # promote/boomerang mutations)
  demo.rs         # feature 42: the single demo_seed row

clients/
  federation.rs     # FederationClient struct (over OutboundClient, feature 28 §4.1) + trace headers
  federation/
    handshake.rs    # token: store-with-expiry, proactive refresh, single-flight handshake (§4.2–4.4)
    resolve.rs      # resolver `/resolve` lookup + cache; serves a stale URL on resolver outage (§4.5)
    message.rs      # feature 28: the one generic `send<M>` — token, resolve, post envelope, classify
                    #   errors (transient/permanent/426), bust-on-failure re-resolve
    shares.rs       # presign_remote_pictures (unauthenticated, token-gated; carries expiry §10)
    models.rs       # FederationEnvelope + FederationMessage/FederationResponse + per-type VERSION
  outbound.rs       # OutboundClient: the only client for URLs/domains a peer or user names (07 §2.13)
  resolver.rs       # self_register, update_mapping, verify_token

services/
  auth.rs / users.rs / user_settings.rs / jobs.rs
  storage.rs        # feature 22: storage-quota enforcement math (committed+reserved), reservations,
                    #   warn levels, GET /me/storage payload
  selection.rs      # feature 14: PictureSelection/PictureFilter → ResolvedSelection (membership term)
  aggregate.rs      # feature 14: type-aware summary/tags/exif aggregation + dry-run shape
  dedup.rs          # feature 11: classify_arrival (boomerang guard) — the inline, non-routine half
  demo.rs           # feature 42: fixture loading, the demo seed steps (reset, accounts, upload, shares,
                    #   people and trip naming, face pins, tag display options), idle check and demo status
  ml.rs             # feature 40: record_analysis, the drain pass, GC, status reads
    text.rs         # feature 40: TextEncoder (lazy SigLIP 2 text tower + prompt cache)
  grouping.rs       # feature 40: load a model, tree validation, the pipeline's RunModels/BatchModels
    refresh.rs      # the model routine's work (seed, re-solve, diff, invalidate flipped)
    corrections.rs  # removability, reject_under, validate_rename / rename / merge
    board.rs        # model + group CRUD behind /grouping-models, the people model get-or-create
    people.rs       # people learning in the routine: prototypes, bootstrap, discovery, auto-merge, suggestions
    faces.rs        # the face API (GET / PUT /pictures/{id}/faces)
  pictures.rs       # the shared types (PictureVariant/ThumbnailSize, list params/items); the
                    #   functions live in pictures/
  pictures/
    upload.rs       # begin_upload_batch / begin_upload / complete_upload
    copy.rs         # copy_picture / copy_covered_picture + copy_source_into_library
    lifecycle.rs    # version snapshot, trash/restore (single + batch), dedup copies + survivor
    exif.rs         # recipient EXIF override/propose + creator set (single + batch)
    listing.rs      # get_picture_details, list_pictures, list_with_filter (+ its unit tests)
    presign.rs      # presign_picture_variant / presign_variant_for_picture
  hierarchy.rs      # facade re-exporting hierarchy/
  hierarchy/
    resolver.rs     # resolve: HierarchyConfig + distinct tag paths → ResolvedDir tree; node chains +
                    #   the write-back transition (feature 39 §3); filtered-mirror path sets
    tree.rs         # the `tree` endpoint (TreeEntry/TreeResult)
    browse.rs       # the `browse` endpoint
    crud.rs         # list/get/create/update/delete + load_resolved
    webdav.rs       # WebDAV token management (06_webdav.md §3, §17)
  vfs.rs            # protocol-agnostic VirtualFs over the hierarchy resolver; `Vfs`'s impl is split
                    #   across vfs/ (read.rs list/stat/read, write.rs PUT + finalize, dirops.rs
                    #   DELETE/MOVE/COPY/MKCOL + tag-dir ops, drop.rs drop-inbox verification
                    #   listing, sidecar.rs, staging.rs)
  webdav.rs         # WebDAV Basic-auth resolution (token → hierarchy)
  shares/
    lifecycle.rs    # create/accept/revoke/reject + cleanup_incoming_share
    registration.rs # recipient-side received-picture register / unregister
    shareback.rs    # ShareBack auto-accept (mapping wiring)
    delivery.rs     # best-effort task delivery of the revocation-cascade unannounce
    public.rs       # feature 27: public-share view/contribute/convert + owner management (create/list/
                    #   update/revoke+cascade); the only *pull* share path (live coverage, no IncomingShare)
  federation.rs     # inbound federation protocol handlers

api/
  middleware/auth_user.rs / auth_admin.rs / auth_resolver.rs / auth_federation.rs / auth_worker.rs
  middleware/demo_gate.rs # feature 42: demo-mode read-only gate (default deny, mounted only in demo mode)
  user/auth.rs / users.rs / pictures.rs / settings.rs / shares.rs / tags.rs / jobs.rs / tagging_services.rs / hierarchies.rs
  user/public_shares.rs # feature 27: owner management + logged-in visitor Convert (save-copy/subscribe)
  user/public_view.rs   # feature 27: unauthenticated token-gated view + anonymous contribution (mounted in public_routes)
  admin/handlers.rs + models.rs  # incl. GET /rate-limits recent-rejection buckets (feature 28 §9.3)
  federation/handlers.rs # auth_request/grant + one `message` dispatch (version check + rate limit) + presign
  resolver/handlers.rs + models.rs
  worker/handlers.rs + models.rs
  webdav.rs         # WebDAV handler (OPTIONS/PROPFIND/GET/HEAD/PUT/DELETE/MOVE/COPY/MKCOL/PROPPATCH/LOCK); mounted at /webdav/{slug}

infra/
  config.rs / error.rs / redis.rs / crypto.rs / db.rs / s3.rs

routines.rs          # re-exports the generic runtime from archypix_common::routine (feature 23 §8)
routines/            # the concrete routines — application work, above services
  pipeline.rs        # Pipeline routine: per-user tag/announce reconcile; sweep = recovery/poll fallback
  exif_drain.rs      # feature 14: ExifDrain routine (deferred-EXIF-job drain)
  ml_drain.rs        # feature 40: MlDrain routine (stale / reuse / unsupported / owner pull / enqueue)
  ml_gc.rs           # feature 40: MlGc routine (sweep-only): orphan analyses, unused text embeddings
  models.rs          # feature 40: grouping-model routine (per model; user / all fan-out)
  tag_rename.rs      # TagRename routine (trigger-only; run is todo!)
  unannounce.rs      # Unannounce routine (trigger-only; revocation-cascade tail)
  job_watchdog.rs    # JobWatchdogTask + JobCleanupTask routines (sweep-only)
  purge_sweep.rs     # PurgeSweepTask routine (sweep-only): physically purge owned, retention-expired
                     # trashed pictures — unannounce + delete tracking, S3 cleanup, hard-delete
  storage_reconcile.rs # feature 22: StorageReconcileTask (sweep-only) — recompute user_storage
                     # counters from scratch + refresh the Redis committed mirror
  demo.rs            # feature 42: demo_seed routine (demo mode only; spawned after AppState)
  pipeline/
    evaluation.rs    # per-user tag service evaluation + reconciliation, then announcement
    dedup.rs         # feature 11: content-dedup reconciler (serial per user) — survivor selection,
                     # rescue-promotion
    announcement.rs  # inline reconcile_share: PFA/errored full pass + active dirty-delta (deliver-then-record)
```

## D) AppState

```rust
pub struct AppState {
    pub settings: Arc<Settings>,  // feature 23: layered runtime config (Config = Arc<Settings>)
    pub db: PgPool,
    pub redis: RedisClient,
    pub jwt: JwtService,
   pub worker_jwt: JwtService,
    pub storage: StorageClient,
    pub federation: FederationClient,
    pub resolver: ResolverClient,
   pub routines: Routines,   // feature 17: pipeline / exif_drain / tag_rename / unannounce / ml_drain / models handles
   pub text: Arc<TextEncoder>,  // feature 40 §13.1: lazy text tower (stub in tests)
}
```

**Runtime configuration (feature 23 §4).** `Config` is now `Arc<Settings>` — the layered
[`common::settings`](../common/src/settings.rs) engine (`default → env(locks) → DB override`,
`ArcSwap`-hot-swapped). **Core** secrets/topology stay env-only; **operational** fields (retention,
rate-limit + share caps, routine intervals/batches, `default_storage_quota_bytes`, trace peers, CORS
origins, `registration_mode`) are DB-editable from `/admin` and read live (`settings.get(keys::X)`).
Overrides live in `app_settings`; a `PATCH` rebuilds the snapshot. CORS is a dynamic middleware reading
the live origin list per request. Three primitives are shared with the resolver in `common`:
[`common::auth`](../common/src/auth.rs) (`JwtService`/claims/`TokenType`, incl. `ResolverDelegation` +
`ResolverAdminSession`), `common::routine`, and `common::settings`. **`AuthAdmin` is dual-issuer**: it
accepts a direct user-admin token **or** a backend-signed `ResolverDelegation` replayed by the resolver
proxy (`sub="resolver"`).

## E) Tagging pipeline

The pipeline is the `Pipeline` [`Routine`](#h-routine-framework-feature-17) (`routines/pipeline.rs`): `run(user_id)` evaluates enabled
tagging services against dirty pictures and reconciles tag assignments; `sweep` is its recovery/poll fallback.

**Dirty picture detection** — `pictures.last_pipeline_run_at IS NULL` on new/invalidated pictures; `tagging_services.last_invalidated_at` bumps on
config changes. Dirty = `last_pipeline_run_at IS NULL OR last_pipeline_run_at < last_invalidated_at` for any enabled service.
A run takes `run_at` from the database clock and loads its dirty pictures before the grouping models.
Every invalidation, by any path, stamps `pictures.pipeline_dirty_at` (a trigger on `last_pipeline_run_at`
set to NULL); `mark_run` marks a picture done only if that stamp is still the one loaded, so an
invalidation landing mid-run (a rename cascade, an analysis) is not lost. The run's own prune swap
counts as loaded.

**Invalidation is intrinsic to the write, not the caller.** Every repository write that changes a
tagging-relevant input re-NULLs `last_pipeline_run_at` in the same statement: manual-tag mutations
(`TagRepository::batch_assign`/`batch_remove`/`promote_service_tags_to_manual`) and the EXIF/metadata
writes (`update_from_worker` extraction, `write_exif_snapshot` / batch EXIF write-through,
`set_filename`, revert-to-file). Service callers only need to *trigger* the wake (the sweep is the backstop if a
trigger is dropped). This closes the gaps where a path mutated tags/EXIF but forgot to invalidate —
notably WebDAV write-back (`vfs` add/remove ops route through `batch_assign`/`batch_remove`) and worker
EXIF extraction landing after the first pipeline pass.

**Wake model** — `Input = Key = Uuid` (the user). Triggered via `routines.pipeline` (a `RoutineHandle<Uuid>`) with bounded concurrency
(`PIPELINE_CONCURRENCY`, default 4), serial per user, plus the `sweep` poll fallback (`PIPELINE_POLL_INTERVAL_SECS`, default 1 hour, + startup).
Triggered after: ingest, manual tag edit, service config change, inbound share announcement, `cleanup_incoming_share`. Interactive triggers (
`trigger`)
start a run promptly; worker-driven ones that arrive one-per-picture (EXIF/visual reconcile completion, thumbnail completion) use `trigger_debounced`,
coalescing a burst into a single run over a `PIPELINE_DEBOUNCE_MS` (default 5000) window. The window starts on the first debounced trigger and is
**not** reset (latency bounded to the window); an interactive trigger arriving mid-window promotes the run to start immediately.
`PIPELINE_DEBOUNCE_MS=0`
disables debouncing (used by tests). The per-key debounce/coalesce/rerun mechanics live in the generic runtime, not here.

**Re-announce on worker completion** — a `gen_thumbnail` completion usually first computes `file_hash`/`blurhash`/`thumbnails_generated_at`, which may
post-date a picture's first announce. If the picture is in the `share_announcements` tracking table, completion re-marks it dirty (debounced wake) so
the announcement delta re-delivers the refreshed metadata. The race-free backstop: the recovery sweep also re-dirties any tracking row whose
`announced_updated_at` trails the picture's `updated_at`.

**Evaluation order** — `SharedTagMapping` always first. Rule, Segmentation and Grouping services in user-defined `position` order. Gating accumulates tags from
`manual` + `incoming_share` + earlier services; pipeline tags re-derived from scratch each run.

**Rule predicates** — a structured JSONB predicate tree (feature 13): logical `and`/`or`/`not`
composition over spatial nodes (`gps_bbox`, `gps_radius`) and typed field-condition leaves covering
all EXIF/file/ownership attributes. Parsed into `domain::predicate::Predicate` (validated on
create/update, evaluated against the `PipelineInput` projection). See
`doc/features/13_better_rules.md`.

**Service config (feature 20)** — every service type's payload lives in one `tagging_services.config`
JSONB column (the per-type child tables are dropped). `domain::tagging::ServiceConfig` is the single
hub: `parse` validates + normalizes raw JSON (rule predicates, assigned tags, segmentation bands),
`to_value` is storage-ready, and one `evaluate(input, incoming_share_ids)` dispatch covers all three
types (gating is `TaggingService::gate`). The API edits config **uniformly** — create takes a
`config`, `PUT /tagging-services/{id}/config` replaces it; there are no per-rule/segment/mapping
sub-resources. `shared_tag_mapping` is **one service per incoming share** (scalar `incoming_share_id`

+ `assign_tags`), brokenness derived from the share's status. **Segmentation** is the calendar
  partition operator (resolves to 0 or 1 tag, first-covering-band-wins); the text of its levels names
  the tags (`services::tag_metadata::name_levels`, once per batch). See
  `doc/features/20_calendar_segmentation.md`.

**Tag storage (per-source)** — two partial unique indexes: `(picture_id, tag_path) WHERE source='manual'` and
`(picture_id, tag_path, source, source_id) WHERE source<>'manual'`. `source_id` is the `tagging_services.id` for pipeline sources,
`incoming_shares.id` for `incoming_share`, or `NULL` for `manual`.

**Reconciliation** — `PipelineRepository::reconcile_pipeline_tags` (atomic CTE per picture) inserts produced tags and deletes stale `rule`/`segment`/
`share_mapping`/`grouping` rows. `incoming_share` tags are never touched; `manual` rows only by the shadow prune below.

**Shadowed manual tag pruning (39)** — the per-picture loop gates every service through a
`domain::pipeline::prune::GateHistory`, which records each gate decision (per-arm satisfiers, which
`excludes` matched) and each service's output, with where every gating path came from (manual,
incoming share, an upstream service). After the last service, `GateHistory::plan` turns it into a
prune plan: a `manual` row whose exact path an opted-in service (`prune_shadowed_manual_tags`)
produced is deleted, re-anchored at the deepest `requires` arm of a fired service it alone
satisfied (or a `keep_manual_tags` floor), or kept unreduced when it is the sole blocker of an
otherwise-firing service. `TagRepository::replace_manual_tags` applies the plan in the same
transaction as `reconcile_pipeline_tags`, so the anchor and the delete land together; the run's own
`mark_run` follows, so no extra run is queued. Toggling the option invalidates the service, which
backfills every pre-existing shadow on the next run. See
`doc/features/39_hierarchy_writeback_and_projection.md` §4.

**Announcement** — the pipeline is the single picture-announcement path, delivering inline (deliver-then-record). Handles
`pending_first_announcement` (full-coverage initial pass), `active` dirty-delta reconciliation, and failure recovery (`errored` → full reconcile after
`PIPELINE_RETRY_BACKOFF_SECS` backoff). Same-backend vs cross-instance decided by `find_local_user_id`. See
`doc/features/02_pipeline_announcement_robustness.md`.

**Owner-authoritative lifecycle + EXIF (09)** — share coverage **includes** owner-trashed-pending owned
pictures (the coverage query never excluded `deleted_at`) and is decoupled from a relayer's local
`deleted_at`. `AnnouncedPicture` carries `owner_deleted_at`/`owner_purge_at` (owned: `deleted_at` and
the derived `deleted_at + trash_retention_days`; received: the stored values) and the **owner** EXIF
snapshot (owned: the row's columns; received: `remote_exif_data`, never the relayer's merged
`exif_data`). On the recipient side, `create_received` writes `remote_exif_data` + lifecycle and
preserves `local_exif_overrides`; `exif_data` (+ the promoted `captured_at`/`gps_*`/`orientation`
columns) is re-materialised as `merge(remote_exif_data, local_exif_overrides)` (override wins
per-field). A local override is DB-only (a `metadata` event, no `edit_picture` job). Feature 31 adds
`file_exif`, the last EXIF snapshot read back from the S3 original: it makes the sync state explicit
(`write_failed`) and gives the user a revert-to-file escape. The purge sweep physically deletes owned pictures past their (derived) retention, unannouncing them. See
`doc/features/09_trash_and_exif_overrides.md`.

**Recipient EXIF editing (10)** — a per-share `allow_exif_edit` grant (on `OutgoingShare`, propagated
to the `IncomingShare`) lets a recipient propose EXIF edits. `POST /pictures/{id}/exif` on a received
picture takes `mode: "local" | "propose"`: `local` is the 09 DB-only override; `propose` requires the
grant (else 403) and sends the delta to the owner via the `pictures/edit_request` federation verb
(same-backend owners short-circuit to a direct service call). The owner re-verifies the grant
(active `OutgoingShare` to the requester with `allow_exif_edit` covering the picture — never trusts
the wire), then applies it through its existing `edit_picture` write-through, which re-announces to
all recipients. Escalating a field to a proposal clears its local override. See
`doc/features/10_recipient_exif_editing.md`.

**Picture creator (26)** — `pictures.creator` (owner-authoritative credit, `NULL` ⇒ owner default
`@username:global_domain`) + `pictures.creator_override` (recipient-local relabel, received rows
only). Displayed creator = `coalesce(creator_override, creator, owner_identity)` (helpers on
`domain::picture`; the sigil guard rejects a manual `@…`/`#…`). `AnnouncedPicture.creator` carries
the origin's already-resolved value — the sender resolves `NULL → @owner:domain` before announcing
and a relay forwards the *origin's* `creator`, never its local override. `create_received` stores it
and preserves `creator_override` across re-announces (exactly like `local_exif_overrides`); a physical
copy carries the **source's** creator (attribution travels). `POST /pictures/{id}/creator`
(`{ value, mode? }`) sets the owned `creator` (re-announced via the pipeline — the owned edit bumps
`updated_at`, which the announcement delta re-dirties) or the received `creator_override` (`mode:
"local"`; `"propose"` is phase-2 → 403). The resolved creator is added to the picture detail + list
projections. See `doc/features/26_picture_creator.md`.

**Public shares (27)** — the first **pull** share: a `public_shares` row (owner backend only) grants
link + token (+ optional password/expiry) access, and coverage is resolved **live** on every request
(`picture tag <@ share.tag_path`, owned by the owner, `deleted_at IS NULL`) — no `IncomingShare`, no
per-picture tokens, no pipeline involvement, so revocation is instant. One `allow_originals` tier gates
download/save-a-copy/convert; `OFF` ⇒ a view-only gallery (thumbnails only, EXIF/GPS stripped from
bytes **and** JSON). The unauthenticated surface is `/api/public/shares/{token}[/unlock|/pictures|
/pictures/{id}|/pictures/{id}/url|/aggregate|/uploads|/uploads/{id}/complete]`; a password unlock mints
a `TokenType::PublicShare` JWT (claim: `sub = share_id`) re-checked per request. The presign reuses the
extracted `services::pictures::presign_variant_for_picture` owned/received branch (received pictures in
coverage proxy to the real owner via their stored token). **Contribution** is an anonymous upload that
lands as a picture *owned by the share owner* (`begin_upload_batch`/`complete_upload`, quota charged to
the owner, size/count/MIME caps + per-IP+share rate limit), tagged into the album with `creator =
#name`; a dedup hit against the owner's live/trashed pictures is **rejected, not stored, not tagged**.
**Convert** is the only path back into the pipeline: the recipient-initiated
`POST /api/federation/shares/public/claim` mints a derived `OutgoingShare`
(`derived_from_public_share_id`) that the visitor's `public_subscribe` pairs with an active
`IncomingShare` (same-backend short-circuit or federation); save-a-copy reuses feature-11's shared
`copy_source_into_library` (same-backend today, cross-instance is a follow-up). Revocation cascades to
derived shares and optionally trashes `#`-contributions. The tag-rename cascade rewrites
`public_shares.tag_path`. See `doc/features/27_public_shares.md`.

**Service lifecycle** — **disabling** and **deleting** either promote a service's tags to `manual` (`promote_service_tags_to_manual`) or
remove them, controlled by the `promote_tags` flag (a `PATCH` with `enabled: false` carries it too — feature 39 §4.7).

**Batch editing & deferred EXIF jobs (14)** — every batch endpoint (`aggregate`, tags, EXIF,
trash/restore) resolves a `PictureSelection` (`services::selection`) into a `ResolvedSelection` whose
membership term (`PictureRepository::push_selection_where`) is reused as a SQL subquery — aggregation
(`services::aggregate`) and the batch writes are set-based, never materialising a 10k selection.
A batch EXIF edit cannot create one `edit_picture` job per picture synchronously: owned pictures take
a single set-based `UPDATE` that stamps `exif_sync_status = 'pending_job_creation'`, and the
deferred-job drain (`routines::exif_drain`, the `ExifDrain` `Routine` — `()`-keyed, triggered + interval
sweep) creates the reconcile jobs and flips them to `pending`. Received pictures take the
set-based local-override merge (or a propose-to-owner edit in `suggest` mode). Convergence is tracked
through the `exif_sync` histogram, not per-picture job ids. The reconcile target is **bound at
claim-time** from the live row and persisted on the job (feature 31), so a job never carries a stale
delta and a mid-flight edit re-enters the drain instead of being lost. See
`doc/features/14_better_batch_editing.md` and `doc/features/31_robust_exif_sync.md`.

**ML analyses (40)** — analyses are content-keyed (`ml_analyses` / `ml_faces`, pgvector `halfvec`,
keyed by the generated `pictures.ml_key`) and shared by every row carrying the key. The pipeline never
computes one. `respond_job` records an `ml_analyze` product through `services::ml::record_analysis`
for the key bound at claim: every row with that key turns `analyzed`, then the pipeline (debounced) is
woken for each affected user (its handshake wakes the models); a dead job (also from the watchdog) fails
the key's rows that were analysable (received, or owned with thumbnails). Every status flip records
the key it was decided for in `pictures.ml_status_key`; ML-only updates do not bump `updated_at` (the
trigger skips them, so analyses never re-announce shared pictures); a flip that gains or loses an
analysis re-NULLs `last_pipeline_run_at` when the user has an enabled grouping tree or a rule with
an ML leaf (SQL `reads_analyses(user)`); recording also invalidates the rules whose `similar_to`
references a picture of that key. The `ml_drain` routine (`()`-keyed, triggered after
thumbnail / edit / ML responses, dead ML jobs and inbound announcements, `ml_drain_interval_secs`
backstop) runs, in `ml_drain_batch` steps: **stale** (a status decided for another key, through the
partial index `idx_pictures_ml_stale`, or an `unsupported` row that gained a thumbnail → `pending`),
**reuse** (a `pending` or `failed` row whose key has an analysis), **unsupported** (owned, no thumbnail,
no thumbnail job in flight), an enqueue top-up (below), the **owner pull** (`services::ml::federation`: received rows due — never
asked, a retry due on `ml_retry_at`, or `failed` — are asked of their origin owner over the
`pictures_ml_analyses` verb, 100 keys a request; an answer is validated and recorded `origin = remote`
with its per-row `ml_face_hints`, `not_yet` / an unreachable owner backs off, `unavailable` / invalid /
a same-instance owner / 24 h unanswered leaves the row to a local job), then **enqueue** again: once fewer
than half of `ml_queue_cap` `ml_analyze`
jobs are live, top them up to it, one per distinct key (idempotency key `ml:{ml_key}:{MODEL_SET}`,
checked across owners), round-robin across users (`jobs.created_at` is `clock_timestamp()`, so a burst
keeps its order); owned rows need `thumbnails_generated_at`, received ones the pull's local decision. Trashed rows are skipped and keep their
analysis; `ml_enabled = false` stops the drain. A `pending` row keeps its previous `ml_status_key`:
before a row turns `analyzed` (recording, reuse) `MlRepository::remap_face_refs` copies the pins and
face flags of its previous analysis's faces onto the new faces by box IoU ≥ 0.5. The daily `ml_gc`
sweep deletes analyses no row carries and no pending row still remaps from, and text embeddings
unused for `ml_text_cache_ttl_days` (30) unless an enabled rule or a concept uses the prompt. See
`doc/features/40_ml_workers.md` §5.

**Grouping trees (40)** — a `grouping` service projects one **model** (`grouping_models`, groups in
`model_groups`) into a tag tree under its `root` (`tag_source = grouping`). `RunModels` loads every
model an enabled tree references (groups + prompt embeddings through the text encoder's
`ml_text_embeddings` cache) and the rules' `concept_score` prompts (a rule service whose prompt
cannot be embedded fails closed: it keeps its stored rows and records `last_error_msg`;
`PipelineInput::concept_scores` carries each prompt's zero-shot score); per batch, `BatchModels` loads the analyses, rejections and cached
members, and at a tree's position solves the picture **lazily, once per model** (decisions = manual
tags under the model's primary root + rejections; pure `domain::grouping::concepts::solve`), checks
the model's scope gates on the accumulated gating tags (trashed rows are out), and emits
`root + path` per shown member, then the `unmatched` bucket; outputs feed `GateHistory` like any
service. Shadow pruning is refused for grouping trees. **Handshake:** a solution that differs from
`derived_members` (or a label awaiting a seeded group) wakes that model's routine for those pictures
after the batch (ids merged while it debounces); so does a picture the model did not solve in the
batch (out of its trees' gates or scope, trashed) that carries a primary manual tag, a rejection or a
cached member (`BatchModels::settle`), since probes learn from every in-scope decision. The routine
(`services::grouping::refresh`) seeds groups, retrains the concept probes whose examples changed (a
digest of the decided ids and prompts; training reads the decided pictures and a background sample),
re-solves those pictures — or every in-scope one after a model, prompt, tree or probe change (scope
on stored tags; it refuses to run while a prompt cannot be embedded), rewrites the cache, counts and
derived covers (`refresh_covers`: the best-scored live member, focused on its face), garbage-collects rejections a manual tag overrides, and
invalidates only the flipped pictures (plus a group's members when its count crosses a tree's
`min_group_size`), so the loop converges. **Corrections:** both user removal paths
(`batch_edit_tags`, WebDAV `apply_transition`) call `grouping::corrections::reject_under` before
`batch_remove` (rejections + immediate removal of the primary grouping rows); removability (manual ∪
primary grouping minus `unmatched`) drives the WebDAV 409 (`has_locked_tag_under`), the dry-run count,
`removable_count` and per-source `removable`. The tag-rename cascade calls `grouping::corrections::
rename` (slug rename, move or merge) and rewrites a tree's `root`. **People:** the batch also loads
the pictures' faces; `domain::grouping::people` solves pins → asserted people (`kuhn_munkres`) →
automatic people, and its face counts drive the `unmatched` bucket, `faces_per_picture` and the
people rule leaves (`PipelineInput::people`, solved on the base tags). A view's or a leaf's
`min_face_size` filters that solution afterwards (`Solution::without_small_faces`,
`PersonFact::counts`), so the solver, `derived_members` and the handshake never see it. Removals also drop the removed
people's pins (or hold the face, `after_removal: hold`). The people refresh loops (≤ 4 rounds): after
re-solving, it rebuilds the prototypes (k-medoids over `derived_members.anchored` faces) of the
people whose rows changed — kept unless they move materially — and re-solves the pictures near their
new prototypes (one batched exact pgvector range scan), their members and their manual tags (the
rest is invalidated at the round cap); once settled it bootstraps, discovers (HDBSCAN over the
SQL pool, at most hourly unless the backlog is drained; counter in `grouping_models.state`),
auto-merges, names from hints and stores the board suggestions in `state` (named pairs, hint
conflicts). Its thresholds come from `archypix_ml::thresholds::get()`, which the settings
(`ml_sim_*`, …) set at startup, on each admin write and, re-read from the DB every ≤ 5 s, at the start
of each pipeline and model run (`settings::sync_from_db`) — the only way an admin write reaches other
replicas; settings read outside those routines still refresh only there. See `doc/features/40_ml_workers.md` §7–§10.

**Physical copy & content dedup (11)** — `POST /pictures/{id}/copy` copies a received (or owned)
picture's bytes into the caller's library as a new owned identity with root-resolved `copy_source_*`
provenance (same-/cross-instance byte paths), then enqueues `gen_thumbnail`. The worker computes a
metadata-stripped `content_hash` (stable across EXIF edits, changes on visual re-encode), forwarded in
`AnnouncedPicture` so recipients group across owners. The **dedup reconciler** runs **serial per user
in the pipeline** (`routines::pipeline::dedup`). Each `content_hash` group (or `file_hash` fallback) is
**Live** (no rejection → one live survivor, rest `content_dedupe`) or **Rejected** (≥1
`manual`/`boomerang` → exactly one `manual` trash representative, rest `boomerang`). The reconciler is
**stable**: a correct single-live group is never reshuffled, so whichever copy is live — including one
the user chose via `POST /pictures/{id}/copies/keep` — stays live; survivor selection (§5.1) only runs
to *collapse* a transient multi-live group or *promote* when none is live (rescue-on-purge). For a
**Rejected** group the representative is the **best/priority** copy (`best()` over the whole group —
prefer not-owner-deleted, then **owned/local**, then original, then lowest id), so deleting content
the user also holds a local copy of trashes the **owned** copy as the representative (correct
owned-deletion trash messaging, not a misleading "owner's copy untouched" while a local copy hides as a
boomerang). Hidden rows (`content_dedupe`/`boomerang`) are excluded from **all** list/trash views
(`push_filters` shows live + `manual` only), so the trash shows one recoverable entry per rejected
group, not a pile of duplicates; the `GET /pictures/{id}/copies` endpoint is the one read that surfaces
the whole group. Lifecycle triggers maintain the invariant: **manual delete** (`reject_content_group`)
rejects the whole group — the priority copy → `manual`, the rest → `boomerang`, applied at delete time
with the same `best()` so the reconcile never replaces it; **restore** flips the `boomerang` siblings
back to `content_dedupe` (rejection lifted, rescue re-enabled); when a `manual` representative
disappears a `boomerang` is promoted to the new representative; and a copy **arriving** into a Rejected
group is itself `boomerang`'d (`classify_arrival`) — closing the gap the owner-match loop prevention
(§6.6) can't, since a copy launders the owner identity.
The recovery sweep re-wakes users whose groups need a promotion/collapse. An admin
`POST /admin/pictures/regenerate-thumbnails` bulk-(re)enqueues `gen_thumbnail` (which recomputes
`content_hash`) for missing-thumbnail or all owned pictures. See
`doc/features/11_physical_copy_and_dedup.md`.

**Storage quotas (22)** — authoritative per-user usage lives in `user_storage` (four billed cells:
originals/versions × live/trashed), maintained by row triggers on `pictures`/`picture_versions` so it
stays correct across every code path that touches `file_size`/`deleted_at`/`remote_picture_id` (the
picture-delete case is a `BEFORE DELETE` trigger, reading the picture's versions before the FK cascade
removes them). Received pictures (`remote_picture_id IS NOT NULL`) are never billed. Redis holds the
fast path: a cached `committed` mirror + per-upload `reserved` sub-keys; enforcement math is
`committed + reserved + incoming ≤ quota` (`services::storage`), applied at upload presign/complete,
WebDAV `PUT` (net delta), and `copy_picture`. The `storage_reconcile` routine recomputes the counters
daily (drift safety net). `Storage::prefix_usage` (paginated `ListObjectsV2`) backs the admin S3
storage-audit. `NULL`/`0` quota = unlimited. See `doc/features/22_storage_quotas.md`.

**Query presence filters & proximity sorts (29)** — `PictureListFilter` gains AND-composed
`PresenceFilter` (`any|present|missing`) arms over GPS and `captured_at` plus a `missing_any` OR
convenience (`PictureListFilter::validate` rejects the mutually-exclusive combo and a proximity sort
missing its reference — the wire-parse 400s), all emitted in `push_filters` so the flat list,
hierarchy `browse`, and feature-14 selections filter identically. `PictureSortField::{TimeNear,
GeoNear}` are reference-point proximity sorts (`push_order_by`): nearest-first, `SortOrder` ignored,
`id` tiebreaker, and rows missing the sort field are **excluded** by `push_filters` (not trailed);
`near_time` is a naive instant; geo orders by the haversine central-angle term (exact for a sort,
antimeridian-safe, no PostGIS/index). `PictureListItem` carries a derived `has_gps` and a Rust-computed
`distance_m` (same haversine as the order) populated **whenever a `near_lat`/`near_lng` reference is
given** — under a `geo_near` sort, or with any sort so the photos-fix date mode can badge distance
from the picture being fixed without reordering the grid. `SemanticNear` (feature 40 §13.2) is the
embedding-space variant: the service resolves `semantic` / `similar_to` to a vector, `list` joins
`ml_analyses` and orders by dot product, and a Rust-computed `score` rides the page.
See `doc/features/29_query_proximity_and_missing_filter.md`.

**Photos fix tools (30)** — a mostly-frontend feature with two backend touchpoints. A nullable
`pictures.original_file_created_at` (source file **creation** time, feature 30 §10) is captured at
ingest: WebDAV `PUT` honours an `X-OC-CTime` header (`vfs::finalize_write` →
`PictureRepository::create`); browser uploads can't provide a creation date, so the `complete` body
carries the (optional) field but the web client leaves it unset. It is surfaced on the list/detail
projections. It is **suggestion-only**, never applied to `captured_at`. The date-fix grid
ordering adds `PictureListFilter::undated_first` (`?undated_first=true`): `push_order_by` prefixes
`(captured_at IS NULL) DESC` and a `filename` tiebreak so undated pictures float to the top of the
current sort (§4). No new write path — apply reuses the feature-04 single/batch EXIF endpoints
(owned write-through) and the 09/10 received override/propose; bulk is the per-picture path looped
client-side. See `doc/features/30_photos_fix_tools.md`.

## F) API Conventions

See [`06_API_REFERENCE.md`](06_API_REFERENCE.md) for the complete endpoint catalog.

### Route groups

| Section                      | Base path                      | Auth                             |
|------------------------------|--------------------------------|----------------------------------|
| Resolver endpoints           | `/api/resolver/*`              | Resolver JWT                     |
| Admin endpoints              | `/api/admin/*`                 | User JWT with `is_admin`         |
| Public/auth endpoints        | `/api/auth/*`, `/api/public/*` | Mixed                            |
| Authenticated user endpoints | `/api/authenticated/*`         | User JWT                         |
| Federation endpoints         | `/api/federation/*`            | Federation JWT (pairwise)        |
| Worker endpoints             | `/api/worker/*`                | Worker JWT                       |
| WebDAV endpoints             | `/webdav/{slug}/*`             | Per-hierarchy token (HTTP Basic) |

### Domain terminology

| Term               | Env var         | Example                | Description                                                                                                     |
|--------------------|-----------------|------------------------|-----------------------------------------------------------------------------------------------------------------|
| **Global domain**  | `GLOBAL_DOMAIN` | `example.com`          | Public identity domain. Used in `@user:example.com`, JWTs, DB, federation. Never changes from user perspective. |
| **Backend domain** | `BACK_DOMAIN`   | `backend1.example.com` | Actual API server. Resolved via `/archypix-resolver/resolve`, cached in Redis. Never stored persistently.       |

All persistent storage uses the **global domain**. Backend domains are derived on demand and cached.

### JWT tokens

| Claim        | Description                                                                        |
|--------------|------------------------------------------------------------------------------------|
| `sub`        | Username (user tokens), global domain (federation), or worker_id (worker tokens).  |
| `uid`        | User UUID (user tokens only).                                                      |
| `is_admin`   | Boolean. Admin endpoints check this claim — there is no separate admin token type. |
| `instance`   | Global domain of the issuing instance.                                             |
| `token_type` | `user` \| `resolver` \| `federation` \| `worker`.                                  |
| `aud`        | Backend domain of the verifying instance (checked against `BACK_DOMAIN`).          |

Worker tokens: `sub = worker_id`, signed with `WORKER_JWT_SECRET` (HS256, 300 s TTL). Workers cache and refresh 30 s before expiry.

### Federation authentication (pairwise JWT)

The recipient instance issues a JWT to the requesting instance. All domains in federation messages are global domains.

1. A → B: `POST /api/federation/auth/request` `{ requester_instance, username, scope, nonce }`
2. B resolves A's backend via `/archypix-resolver/resolve`; sends grant to resolved address.
3. B → A: `POST /api/federation/auth/grant` `{ issuer_instance, token, expires_at, scope, nonce }`
4. A stores token in Redis under `federation:token:{B_global_domain}`.

## G) Key Flows

### Federation consistency rules

All federation code follows one rule and three options.

**Rule — federation calls run inside the requester's transaction.** Delivery failure rolls back local changes (e.g. `create_outgoing_share` announces
inside the transaction; failure rolls back the `OutgoingShare` insert).

When a federation **handler** must itself make a federation call:

1. **Inline, same transaction** — only when the inner call does not depend on the outer uncommitted state.
2. **Return a value instead of calling back** — when the inner call would depend on uncommitted state. *ShareBack: `shares/announce`
   returns `auto_accepted: true`; the initiator acts within its own still-open transaction.*
3. **Deferred task** — when neither fits; tolerate silent failure. Used for downstream `pictures/unannounce` cascade in revocation.

**Picture announcement is pipeline-driven.** No request handler announces pictures synchronously. Accepting a share moves `OutgoingShare` to
`pending_first_announcement`; the pipeline reconciles and delivers inline.

**Revocation is local-first** (intentional exception). Local state and presign tokens are deleted immediately; downstream delivery is best-effort.

### Federation share announce

1. Alice creates `OutgoingShare` (`status = pending`). The insert and federation delivery run in a single transaction.
   - **Same-backend**: `IncomingShare` created in the same transaction; no HTTP federation.
   - **Cross-instance**: federation handshake (or cached JWT), then a `share_announce` message to Bob's backend.
2. Bob accepts via `POST /api/authenticated/shares/incoming/{id}/accept`.
    - **Same-backend**: `IncomingShare = active` + Alice's `OutgoingShare` → `pending_first_announcement` in one tx; pipeline takes over.
    - **Cross-instance**: **deliver-then-commit** (feature 28 §6.1) — `IncomingShare = active` and the `share_accept`
      delivery run in one transaction, delivered inside it, committed last. A crash/failure before commit leaves the
      share `pending` (clean, re-acceptable), no manual revert. `reject` is identical. On receipt Alice moves her
      `OutgoingShare` to `pending_first_announcement`.
3. The **pipeline** sees `pending_first_announcement`, reconciles coverage, mints per-picture tokens, delivers a `pictures_announce` message inline,
   records tracking rows, flips to `active`. Failure → `errored` with retry backoff.
4. Bob's `pictures_announce` handler registers each picture and assigns `/SharedToMe/...` tags (`source = incoming_share`). Only accepts `active`
   shares. A **stale-announcement guard** (feature 28 §7) drops a strictly-older `owner_updated_at` (dropped retry) — see
   `pictures.remote_updated_at`.
5. When Bob accesses a picture: same-backend owner → derive the S3 key locally, once the `picture_token` proves that owner granted this picture; cross-instance owner → use the picture's `picture_token` to call
   `POST /api/federation/pictures/presign` on Alice's backend. An unreachable owner degrades the read path (list `owner_reachable=false`,
   single-picture `503`) instead of 500ing (feature 28 §3).

**All authenticated verbs travel as one typed, versioned envelope** — `POST /api/federation/message` carrying
`FederationMessage`/`FederationResponse` with a per-message `VERSION` (exact-match → `426` on skew). The client
side is the single generic `FederationClient::send<M>` (`clients/federation/message.rs`). See `doc/features/28_federation_robustness.md`.

**ShareBack** (`shares/outgoing` with `shareback_of` set, `allowShareBack = true`): the recipient auto-accepts in the `share_announce` handler (sets
`IncomingShare = active`, creates `SharedTagMappingService`) and returns `auto_accepted: true` instead of calling back (rule 2). The initiator moves
its `OutgoingShare` to `pending_first_announcement`.

### Federation share revocation

1. Alice calls `POST /api/authenticated/shares/outgoing/{id}/revoke`.
   - **Same-backend**: removes `/SharedToMe/…` tags, deletes unreachable received pictures, sets `IncomingShare` to `revoked`, invalidates Redis
     presign-token cache.
   - **Cross-instance**: `POST /api/federation/shares/revoke` → same cleanup on Bob's backend.
2. Bob's backend propagates revocation downstream to any transitive recipients.

## H) Routine framework (feature 17)

The generic core (the `Routine` trait, `RoutineHandle`, scheduler, `spawn`) was **lifted to
[`common::routine`](../common/src/routine.rs)** (feature 23 §8) behind a `routine` cargo feature so the
resolver reuses it; `back/src/routines.rs` re-exports it and keeps the concrete backend routines.
Routines read their `interval()` from the live settings snapshot each tick, so an interval change from
the dashboard takes effect after the current wait (no re-spawn). When `USE_RESOLVER=true`, `main` also
spawns the **`ResolverHeartbeat`** routine (startup + `resolver_heartbeat_interval_secs`), which mints a
fresh backend-signed `ResolverDelegation` token, gathers fleet metrics, and pushes them to the resolver
(feature 23 §3.2).
In demo mode (`DEMO_FIXTURE_DIR`), `main` spawns the **`demo_seed`** routine once `AppState` exists
(it calls services that take the whole state): it rebuilds the demo accounts when the build or the
fixture changes and keeps the demo status in `AppState.demo` for `/archypix-resolver/info`
(feature 42 §5).

All background work runs on one generic runtime, `routines.rs`. A **`Routine`** is a named unit
of work triggerable three ways: recurrently (every `interval()`), at startup (`run_on_startup()`),
and manually (`RoutineHandle::trigger`/`trigger_debounced`). Each trigger carries an `Input`; a dedup
`Key` is *derived* from it (`Routine::key`). Equal keys never run concurrently — while a key is
running a new trigger sets a **rerun** flag (storing the latest input) and the runtime re-runs once at
the end; a per-routine `debounce()` window coalesces a burst before the first run. `concurrency()`
bounds distinct keys in flight (per-key is always serial). The periodic/startup `sweep` enumerates
the inputs needing a run (default: `trigger(Default)`, right for `()`-keyed routines; the pipeline
overrides it to enumerate dirty/dedup-needing users).

`AppState.routines: Routines` holds the trigger handles (`pipeline`, `exif_drain`, `exif_recheck`, `incomplete_scan`,
`tag_rename`, `unannounce`, `ml_drain`) and `models` (feature 40: the `grouping_models` routine,
keyed per model, with a user / all fan-out that triggers itself); the sweep-only routines (job watchdog/cleanup, purge sweep, `ml_gc`) expose
no handle. `exif_recheck` (feature 33 §8) is trigger-only: the admin recheck endpoint hands it a scope
and it drains that stale-verdict worklist in bounded batches, so an allowlist bump cannot enqueue a
million jobs at once. `incomplete_scan` (feature 45 §3) keeps its state in a table: an admin starts it, and
its sweep resumes it.
`routine::spawn` spawns each runtime onto the Tokio runtime and returns its handle plus a
`JoinHandle`; `main` collects the handles into `Routines` and keeps the join handles. On SIGINT/SIGTERM
`main` drives `axum`'s `with_graceful_shutdown`, then flips the shared `shutdown` watch and awaits each
join handle — the runtime stops its loops and drains in-flight runs before exiting.

**Durability.** Triggers are in-memory (`mpsc`) — a crash drops queued triggers. A routine needing
crash-safety provides a `sweep` that re-derives its outstanding work from the DB (pipeline, exif
drain, job/purge sweeps do). `tag_rename`/`unannounce` are trigger-only and best-effort (exactly the
old `TaskQueue` behaviour); making tag-rename durable is a noted follow-up. See
`doc/features/17_unified_routine_framework.md`.

## I) Coding guidelines

Applies to `back/` and `worker/` (the whole Rust workspace, including `archypix-common`).

### Database migrations

Schema changes go into new migration files by default; only edit an already-applied migration if explicitly asked or if not yet applied in production.

```bash
cargo sqlx migrate add -r --sequential <name>   # creates xxx_<name>.up.sql / .down.sql
```

`back/migrations/schema.sql` is a generated, non-authoritative snapshot of the **full current schema**
— read this file (not the individual migration files) when you need to see the schema as it stands
today. Regenerate it after every migration:

```bash
docker exec -i archypix-postgres pg_dump -U archypix -d archypix_back --schema-only --no-owner \
  --no-privileges --no-comments --schema=public --exclude-table=_sqlx_migrations \
  | grep -vE '^--|^SET |^SELECT pg_catalog\.set_config|^\\restrict|^\\unrestrict' | cat -s \
  > back/migrations/schema.sql
```

After adding a migration:

1. **Apply it to the dev DB and regenerate the offline cache** (from `back/`, `DATABASE_URL=…/archypix_back`):
   `cargo sqlx migrate run && cargo sqlx prepare -- --tests`
   (`-- --tests` captures test query macros in `.sqlx`; verify with
   `env -u DATABASE_URL SQLX_OFFLINE=true cargo check --tests -p archypix-back`).
2. **Regenerate `schema.sql`** (command above) so it reflects the new schema.

### Rust guidelines

- Follow Rust best practices. Always favor refactoring over sticking to existing legacy functions.
- For modules with sub-files, use a `module_name.rs` file alongside the `module_name/` directory instead of placing a `mod.rs` inside the directory.
- Keep repository separated from services: don't create too specific repository functions, instead create general ones that can be reused. Don't
  reference services in a repository function: if a function is made for a specific task today, it may be used elsewhere tomorrow, so make them
  factorized and general rather than specific to a given service.

### Where tests go

- **Pure unit tests** (`#[test]`, no database) stay in the file they cover, in a `#[cfg(test)] mod tests`.
  They compile out of non-test builds and are the only way to reach private items.
- **DB tests** (`#[sqlx::test]`) go in `back/tests/`, never in `src/` — a test in `src/` cannot use
  `tests/common/mod.rs` and ends up re-declaring `MIGRATOR` and its own seed helpers. Seed through
  `common` (`seed_user`, `seed_user_bare`, `seed_picture`, `seed_picture_with_tag`); add to `common`
  rather than defining a local helper, unless the fixture is genuinely different (say so in a comment).
- One test *binary* per suite, not per file: a suite that wants several files gets a directory with a
  `mod.rs` root and a `[[test]]` entry in `Cargo.toml` (`federation`, `repository`), so `MIGRATOR` and
  `common` are declared once.

### Tracing

Use `#[tracing::instrument]` with `fields(...)` for identifying context instead of logging it at
the call site: don't repeat a field already on the span (own or ancestor's); log calls should
just carry genuinely new info (errors, counts, computed values). Use empty fields +
`Span::current().record(...)` for values only known partway through the function.

In `fields(...)`, a bare `name` declares an empty field — it does **not** capture the in-scope
variable (unlike `span!`/`event!`). Use `name = value` (or `%name`/`?name` shorthand) to actually
record it.

`AppError`-based error responses are already logged by `AppError::into_response()` — no need for
an extra `warn!` next to a function that just returns `AppError`.

Federation calls propagate trace context via headers (`trace_headers_for`/
`maybe_set_remote_parent` in `back/src/infra/observability.rs`, gated on the JWT-verified peer);
worker jobs propagate it through the DB job row instead.

### Common mistakes

- Global domain comparaison can't tell if the instances are the same. bob_global_domain == alice_global_domain does not tell if bob and alice are on
  the same instance. Multiple instances can have the same global domain. Use `services::users::find_local_user_id` instead to check if a user is on
  the same instance.

### Environment

For things involving the `archypix-worker` crate, run in `nix develop`.

### Agents — working on back/worker

- Keep code comments short and sparse — see the shared rule in AGENTS.md.
- When editing the API, update doc/06_API_REFERENCE.md.
- Keep tests up to date: new features and modified behaviour should be reflected in the test suite.
- Keep documentation up to date, matching the level of detail already present.
- When completing a task, update doc/99_ROADMAP.md, and add things not yet implemented to it.
