# Roadmap

One line per item. Details live in the matching `doc/features/NN_*.md`.

## Next

-    **ML workers & grouping models** — analyses, concepts, people, federation, semantic search, timeline. Spec ready in `features/40_ml_workers.md`, 12 phases (§19).
    -    *Phase 1 done:* `archypix-ml` crate (pinned SigLIP 2 / YuNet / AuraFace set, preprocessing, ONNX + stub engines) and the worker `ml_analyze` job (claim priority, `ml_key` / `ml_status` columns, large-thumbnail claim, `/health` ML capability).
    -    *Phase 2 done:* pgvector `ml_analyses` / `ml_faces` / `ml_text_embeddings`, `record_analysis` on the worker response, the `ml_drain` (reuse / unsupported / stale / round-robin enqueue) and `ml_gc` routines, the faces switch carried to the worker, ML instance settings, `GET /ml/status` and `GET /admin/ml`, the `ModelRoutines` wake hook. Open: re-analysis when faces are turned back on, retrying `failed` rows, ML columns re-announcing tracked pictures.
    -    *Phase 3 done (backend):* grouping models + `grouping` trees (primary / read-only, root overlap, scope gates), pipeline projection with the routine handshake, the per-model routine, concepts (zero-shot SigLIP 2 scoring, seeding, exclusive parents), the lazy backend text encoder + prompt cache, corrections (rejections, locked `unmatched` / read-only rows, removable counts and flags, group rename / merge through the tag-rename cascade, board delete), `/grouping-models` endpoints. Open: real-photo threshold calibration, whole-library `with_sources` removable flags, model-routine multi-replica exclusivity.
    -    *Phase 4 done (backend):* concept probes (≥ 3 positives, sibling positives + parent-scoped background as negatives, digest-gated retraining, retroactive full re-solve), the `concept_score` rule leaf (prompts embedded on rule save, a missing one fails that service closed), decisions out of the trees' gates waking the model (`BatchModels::settle`), derived group covers, `tag_metadata.cover_focus` (patch, face-focus fill, share propagation) and the `GET /tags` `cover` resolution. Open: probe calibration on real photos.
    -    *Phase 5 done (frontend):* `/models` + the model page (settings, scope gates, trees, the group board with covers / counts / rename / merge / hide / delete, the concept editor with `learned` and a threshold reset, members and unmatched grids), the `grouping` service editor and create dialog, removable flags in the selection panels, focused and default covers on subtag blocks, the `concept_score` *Looks like…* leaf, the ML progress chip and the admin ML card; services expose `last_error_*`. Open: select-all on a members grid (no `PictureFilter` for model membership).
    -    *Phase 6 done:* the people model — `face_pins` / `face_flags`, the §9.2 solver (`kuhn_munkres`), prototypes from anchored faces, incremental re-solve near changed prototypes, bootstrap, HDBSCAN discovery (`Person_N`), auto-merge, categories / identity / `share_name`, `after_removal`, people tree options, the face API, pin remap on re-analysis, derived person covers, the people rule leaves, the user `faces_enabled` switch. Open: discovery capped at 2000 pool faces.
    -    *Phase 7 done (frontend):* `/people` (the model page on the people model: board by category, face-unknown / pool / no-one lists, person editor with category / linked account / share name, people settings), the Lightbox faces mode (F, boxes, face menu: person, new person, not a person, unpin, use as cover), the details-panel Faces section, people options in the grouping editor and *People* in the model picker, the *Person* / *People count* / face-count rule leaves, the Profile *Faces* switch. Open: not checked in a browser.
    -    *Phase 8 done (backend):* the `pictures_ml_analyses` federation verb (owner serves the analysis of a matching key plus identity / name hints, token-gated), the recipient's owner pull in `ml_drain` (`ml_pull_since` / `ml_retry_at` back-off, 24 h local fallback, unit-norm validation, `failed` received rows re-asked), per-row `ml_face_hints`, identity-hinted faces joining their linked person at `SIM_PLAUSIBLE`, unnamed people named (and linked) from one consistent hint. Open: hints are not refreshed once a row is analysed.
    -    *Follow-up after phase 8:* board suggestions (`GET /grouping-models/{id}/suggestions`, dismiss): named people within `SIM_MERGE` and conflicting owner hints, shown on `/people` with the merge / rename dialogs; `SIM_*` calibrated on LFW (0.40 / 0.25 / 0.35 / 0.50); `SIM_*` and the concept / probe defaults overridable as instance settings (`ml_sim_*`, `ml_concept_threshold`, `ml_probe_threshold`). Thresholds reach other replicas through a ≤ 5 s DB re-read per pipeline / model run. Open: the rule builder's `concept_score` placeholder still shows the built-in default; general settings propagation across replicas (other settings refresh only on those runs); calibration on a family-photo set (relatives).
    -    *Phase 9 done (backend):* semantic search on `GET /pictures` — `semantic=<text>` / `similar_to=<picture>` with `sort=semantic_near` (a feature-29 proximity sort: exact per-user dot-product scan, unanalysed rows excluded, composes with every filter), per-item `score`, the `similar_to` rule leaf (reference checked on save, fails closed without its analysis). Next: phase 10. Follow-up: text-embedding cache GC (`ml_text_cache_ttl_days`), trashed references refused, rules re-run when a reference is re-analysed and (fix) when a rule-only user's picture gets analysed. Open: a `similar_to` threshold calibration.
    -    *Phase 10 done (frontend):* `/search` — the gallery workspace with a query box, ranked by `semantic_near` with per-card scores and every gallery filter; **More like this** in the selection panel and the Lightbox (reference shown as a chip, dropped from the grid); select-all on a search selects the loaded ids; the *Similar to…* rule leaf (reference from the gallery selection, default `min` 0.8). Open: `similar_to` calibration (the default is a guess); no live search-as-you-type. Next: phase 11.

## Toward a real product (adoption, mobile, hosting)

-    **Onboarding & opinionated defaults** — fresh instance auto-organizes out of the box, with progressive disclosure and a user-facing terminology pass.
-    **Bulk library import** — Google Takeout + local-folder import.
-    **External shared-album import** — one-time import of Google Photos and public iCloud Shared Albums as synthetic received shares; perpetual auto-bridge is demand-driven (ToS-fragile).
-    **PWA viewer** — mobile view / receive / organize without a native app.
-    **iOS background uploader** — reliable camera-roll backup (Android is covered by WebDAV).
-    **Backup & recovery discipline** — S3 versioning + replication the backend cannot delete from, Postgres PITR, purge-sweep guardrails. Prerequisite before hosting paying users.
-    **Managed hosting (archypix.com)** — managed instances; base + per-GB pricing with a ceiling. Needs a legal entity.

## Later

-    **Versioning better support** — presign and CRUD on versions; frontend viewing and editing.
-    **EXIF edit history** — per-picture metadata revision history for review/undo.
-    **Advanced WebDAV** — directory-level MOVE/COPY across parents, conditional/range requests, real LOCK/UNLOCK. Collection `MOVE` is `405` except for an in-place rename of a still-empty `show_when_empty` directory, which rewrites `webdav_dir_name` (Finder's create→rename flow, feature 34 §8).
    -    **Directory CTag** — derived per-collection change token; must key off `updated_at`, not `file_modified_at` (feature 32).
-    **Flat `query` nodes** — `keepDir: false` on a query: a filter layer with no directory of its own (39 §5.5).
-    **WebDAV sensitive filtering** — keep sensitive pictures (feature 38) out of WebDAV mounts; postponed from 38.
-    **Visual picture editing** — crop, brightness/contrast, resize in the `edit_picture` worker.
-    **Rate limiting & validators** — structured framework, limiters listed in the admin dashboard with window size + limit.
-    **Trace sampling + OpenTelemetry Collector** — deployment hardening. See `features/16_trace_sampling_and_collector.md`.
-    **Split `back` into crates** — extract `domain` (pure) and `repository` (95% of the query macros) so an `api`/`services` edit re-expands none of them, and the §B layer table is enforced by the compiler rather than by prose. The `routines` extraction was the prerequisite.
-   [~] **Video & audio playback** — Tier 1 done (inline `@vidstack/react`); Tier 2 ffmpeg transcode worker todo; Tier 3 HLS later. See `05_FRONTEND_ARCHITECTURE.md §9`.
-    **Capture time zone** — know each photo's time zone, to order photos taken across time zones and align videos with photos.
-    **GPX track import** — geotag photos without GPS from a recorded track, given the time zone and clock error of the camera that took them.

## Known issues

-    A reconcile already claimed when an external (WebDAV) overwrite lands still writes its older target onto the new file (31 §5, narrowed by 33 §6.4).
-    A batch EXIF dry run previews a video under `edited` and counts it under `synced` — both read the stored status, but a video only earns its verdict once a write is attempted (33 §10).
-    A physical copy inherits a `pending` source status without an accompanying reconcile job, so it can sit in `pending` until the user resyncs (33 §4.1).

## Done

-    **Core infrastructure** — layered Rust architecture, Axum router, SQLx migrations, AppState.
-    **Auth, users, pictures, tags, shares, settings, admin** — plus the federation auth handshake and resolver user-management endpoints.
-    **Upload pipeline** — presigned staging → server-side copy → optional versioning.
-    **Resolver self-registration**.
-    **Worker foundation** — Postgres-backed job queue, HTTP-only worker crate.
-    **Better workers** — multi-backend support, global semaphore, burst-friendly polling.
-    **Tests** — domain unit, repository/service integration, worker HTTP contract, federation end-to-end and security.
-    **Tagging pipeline** — CRUD, event-driven execution, per-source tag lifecycle.
-    **Better sharing** — per-picture token presign, announce/unannounce, ShareBack, transitive sharing. See `features/01`.
-    **Shares name and message** · **incoming-share detail enrichment** — propagated to the recipient; richer frontend share popovers.
-    **EXIF editing** — write-through single + batch with convergence guarantees. See `features/04`.
-    **Robust EXIF sync** — `file_exif` snapshot, claim-time target, `write_failed` + manual Retry/Revert-to-file. See `features/31`.
-    **EXIF read path & engine fallback** — ExifTool dispatch + fallback, observed read states, one `JobOutcome`/`JobProduct` response endpoint. See `features/33`.
-    **Hierarchies** — node-tree config, read resolver, CRUD + `tree`/`browse`. See `features/05`.
-    **Hierarchy improvements** — `drop` nodes, per-node write-back tri-state, mirror depth/excludes. See `features/18`.
-    **WebDAV** — per-hierarchy endpoint, proxy reads, tag write-back, hash-dedupe, atomic-save staging. See `features/06`, `features/08`.
-    **WebDAV last-modified** — `getlastmodified` follows the bytes, not a re-tag. See `features/32`.
-    **Trash & restore** — soft delete, owner-deletion propagation, retention setting. See `features/09`.
-    **Better trash** — trash as a filter over the main view (`?trash=exclude|include|only`), no separate page.
-    **Recipient EXIF editing** — per-share `allow_exif_edit`, `local`/`propose` modes. See `features/10`.
-    **Admin endpoints** — user management, job status, instance metrics.
-    **Security audit** — security, privacy, reliability fixes. See `features/07`.
-    **Logging robustness** — span tracing, OTel compatibility, bounded operation-name cardinality. See `features/12`.
-    **Hash & size reliability** — authoritative S3-read `file_size`, worker-confirmed `file_hash`, debounced pipeline wakes.
-    **Better rules** — structured JSONB predicate tree, full field coverage, frontend `PredicateBuilder`. See `features/13`.
-    **Multi-picture edits** — `PictureSelection`/`PictureFilter`, batch aggregate/tags/EXIF/trash with dry-run. See `features/14`.
-    **Dedup at upload time** — batch presign hashes up front, dedupes within-batch and against existing/trashed pictures.
-    **Calendar segmentation & unified service config** — Calendar partition operator, unified `tagging_services.config`. See `features/20`.
-    **Tag rename cascade** — `POST /tags/rename` across manual tags, shares, pipeline and hierarchy configs.
-    **Federation robustness** — degrading read paths, one typed versioned message envelope, outbound HTTP hardening, rate limiting. See `features/28`.
-    **Physical copy & content dedup** — rescue-copy with provenance, dedup reconciler, boomerang guard. See `features/11`.
-    **Storage quotas** — trigger-maintained counters, Redis fast path, daily reconcile, admin UI. See `features/22`.
-    **Resolver admin dashboard** — delegation-token auth, `/api/resolver-admin/*`, placement strategies. See `features/23`, `features/24`.
-    **Registration rules** — open/invite/admin-invite modes, invite codes, invite graph.
-    **Admin config instead of envs** — unified `common::settings` engine + metadata-driven `SettingsPanel` across backend/worker/resolver.
-    **Resolver chore** — router under one `/archypix-resolver/` prefix; `/info` bootstrap discovery. See `features/25`.
-    **Picture creator** — owner-vs-creator attribution, propagated and locally overrideable; later a rule field and part of batch view/editing. See `features/26`.
-    **Public shares** — link-gated pull shares with anonymous contribution and authenticated convert, reusing the app gallery. See `features/27`. *Follow-up:* cross-instance save-a-copy, Convert + share-back UI, full upload dialog on the public page, sort/filter on the public listing.
-    **Query presence filters & proximity sorts** — `present|missing` filters, `has_gps`, directed bracketing, haversine time/geo proximity sorts. See `features/29`.
-    **Photos fix tools** — guided GPS/capture-date fix modes with suggestions, interpolation and bulk preview. See `features/30`. Null-island `(0,0)` is dropped at the read path (both engines + the received merge) and rejected on write, rather than the planned client heuristic — such pictures now read as plainly missing GPS. *Deferred:* date run-interpolation, batched-propose endpoint.
-    **GPS accuracy** — `gps_accuracy_m` write-through as EXIF `GPSHPositioningError`; the fix tools suggest it from the anchors' spread (Suggested / Exact / Same as photo), editable everywhere GPS is. Existing pictures are populated by a new `synced` scope of the admin EXIF recheck, which re-reads metadata without regenerating thumbnails and walks a keyset cursor. See `features/36_gps_accuracy.md`. *Deferred:* a rule field on the accuracy.
-    **Tag metadata** — decorative `tag_metadata` side table (display names, colour, cover, date range, order, per-tag view prefs, `webdav_dir_name`); engine-invisible except WebDAV naming and empty-directory existence. One enriched `GET /tags` payload behind a 60 s cache, a debounced client write queue, the shared edit/create dialogs (a new tag is configured where it is created, from the tree or from the picker's *Customize*), share badges, reorder mode and drag-to-tag, and the sender's name/description/cover carried across a share. See `features/34_tag_metadata.md`. *Deviations:* `features/34 §16`. The cover picker and the per-tag view controls landed with feature 35.
-    **Timeline view** — structured browse over any tag subtree: one recursive rule (direct photos in grouping sections + a block per subtag), a **View** dropdown, Sort and Group by merged into one two-column menu, a `GroupedGridContext` giving one flat visible order across nested sections, and the gallery filter-param rewrite (`tag` + `inc`/`exc`; `exa` gone, `exact` single-valued on the wire). See `features/35_timeline_view.md`. *Deviations + deferred:* `features/35 §13`.
-    **Tag browse follow-ups** — `exact` (the *Direct only* view and `exact_count`) is now a **deepest-tag** match, so a picture carrying both a segmentation tag and a manual tag under it renders once (35 §2); subtag ordering gained a direction (`children_order_desc`, 34 §7); the metadata write queue commits a flushed batch into the served payload instead of dropping the overlay onto stale rows, which made the tree silently revert a minute after every edit (34 §4.1).
-    **Frontend fixes** — `dark:` variant keyed off the in-app `.light` class, not `prefers-color-scheme`; mobile sticky grid headers pin under the app bar; batch reference-picking keeps its targets across tag navigation; Delete/⌘·Ctrl+Backspace on a multi-selection opens the batch trash confirm; a new public link is copied to the clipboard; the grid pages in at the end of the last section holding loaded photos (not under block-only sections merged past it); *Set as thumbnail* targets the tag whose stream shows the picture, not the view root; the tag edit dialog wraps its rename row; popups stay inside the viewport on mobile; revoking a user share from the tag tree's share popover works again.
-    **Backend build & layering chore** — `SQLX_OFFLINE` in `.cargo/config.toml` and `debug = "line-tables-only"` on `profile.dev` (incremental `cargo check` 13.8 s → 2.6 s, full rebuild 30 s → 25 s); `infra/routine/` extracted to a top-level `routines/` above `services`, with trigger payloads in `domain/routine.rs` and `RoutineHandle` taken from `archypix_common::routine`, making the layer graph acyclic.
-    **Backend file & test layout** — the 8 `#[sqlx::test]` modules left in `src/` moved to `back/tests/` (new `repository` suite) and now seed through `common`, dropping 8 duplicate `MIGRATOR`s, 6 `seed_user` and 3 `seed_picture`; genuine unit tests stay in-file (see 03 §I *Where tests go*). `repository/picture.rs`, `services/pictures.rs`, `services/vfs.rs` and `services/hierarchy.rs` split into submodules — largest backend file 2503 → 914 lines. Compile times unchanged (same crate); this is navigability only.
-    **ExifTool-only metadata & HEIF orientation** — rexiv2/gexiv2 removed; ExifTool runs as a pool of stay-open processes (a dead child is replaced and stays retriable). Rotating a HEIC now reaches the file: its orientation is read from and written to the container's `irot`/`imir` (byte-for-byte ImageIO's encoding, thumbnails included), which viewers honour instead of EXIF. Mirrored orientations (2/4/5/7) now display mirrored. Text values are stripped of control characters before reaching ExifTool's argument stream. A date write deletes the IPTC and differently named XMP copies of the date (a stale IPTC date was shown by macOS over EXIF), and edits are rounded to what the file holds (integer 35 mm focal, 2-decimal f-number and accuracy) so a re-read returns them unchanged. See `features/37_exiftool_engine_and_heif_orientation.md`. *Deferred:* a flip action.
-    **Sensitive pictures** — a tag can be marked sensitive; every picture at or under it is veiled in the web viewer per the user's mode (visible / blurred / redacted / hidden), with a tab-only per-picture reveal and a timed show-all (countdown in the top bar). Hidden filters server-side (`sensitive=missing`) so totals, timeline sections and select-all agree with the screen; public share visitors always see them blurred; share dialogs warn. A curtain, not access control. See `features/38_sensitive_pictures.md`. *Deferred:* WebDAV filtering (see Later).
-    **Hierarchy write-back & projection** — write-back as a node-chain transition, opt-in pipeline pruning of manual shadows down to gate anchors, `mirror.include` + `minDepth`, `trashedDuplicate`, drop-inbox verification listing, master-detail hierarchy editor. See `features/39_hierarchy_writeback_and_projection.md`. *Deferred:* flat `query` nodes (see Later); confirming the drop-inbox verification hypothesis from an access log (39 §8).
