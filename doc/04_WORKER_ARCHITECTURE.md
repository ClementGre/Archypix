# Worker Architecture

Workers are standalone Rust processes (`archypix-worker`) that poll the backend for jobs over HTTP and never touch the database or S3 directly. See
`03_BACKEND_ARCHITECTURE.md §5 worker endpoints` for the HTTP API.

## Module layout (`worker/src/`)

```
main.rs              — entry-point: the `render` subcommand (the image child process), or the worker proper:
                       parse + erase the secrets, then on tokio start the health server (`ml` capability flag), the background ML
                       engine load, and one job-loop task per backend
config.rs            — Config::from_env(); BackendConfig (per-backend URL/domain); shared settings
                       (incl. ML_ENABLED / ML_MODELS_DIR / MAX_CONCURRENT_ML_JOBS)
auth.rs              — generate_token(): HS256 JWT generation (per-backend aud); cached via BackendClient
error.rs             — WorkerError; is_retriable() classifies transient vs permanent failures
backend.rs           — BackendClient (one per backend): two separate HTTP clients (api_http 10 s timeout,
                       presign_http connect-only timeout for large-file transfers);
                       per-instance JWT token cache (refreshed 30 s before expiry);
                       claim_next_job / complete_job / fail_job /
                       download_presigned (streaming) / upload_presigned
peer.rs              — the guarded read of a URL another instance named
tool.rs              — command() / run(): the child processes that open untrusted media

jobs.rs              — run_job_loop(): shared semaphore → poll → spawn; dispatch(); `Ml` (loaded engines +
                       the ML slot semaphore) and claim_types()
jobs/thumbnail.rs    — gen_thumbnail: download → metadata → file_size + hash + incomplete check → content_hash →
                       thumbnails → complete. Metadata runs first so a retriable read failure costs
                       one download and nothing else (feature 33 §6.1). Branches on MIME: image (ExifTool metadata + ImageMagick
                       thumbnail), video (ffprobe metadata + ffmpeg frame-grab thumbnail), or neither.
                       A non-thumbnailable format is not an error: it still reports size/hash and
                       completes with thumbnails skipped, so every ingested picture gets an ETag/size
                       even without a thumbnail. A failed video frame-grab degrades the same way.
jobs/edit_picture.rs — edit_picture: download → EXIF target write → read back → thumbnail regen
                       (visual) → hash → upload original (last fallible step) → complete. The DB is
                       updated synchronously at edit time (write-through); this job reconciles the S3
                       original's embedded EXIF to match and returns the read-back as the backend's
                       `file_exif`. Uploading the original last keeps the file untouched on failure.
jobs/ml.rs           — ml_analyze: download the `large` thumbnail → decode → archypix_ml::analyse
                       (spawn_blocking) → `JobProduct::Ml { analysis }`

imaging/metadata.rs  — read() / write_target() (feature 37), blocking. ExifTool is the only engine;
                       a HEIF's orientation then comes from / goes to its container.
  metadata/stay_open.rs — the pool of stay-open ExifTool processes (a call takes an idle one or
                       spawns one; a dead or stuck child is dropped). A call succeeds only on the
                       status ExifTool reports for it on stdout.
  metadata/exiftool.rs — the engine. Read maps onto FullExif with the 33 §3.3
                       normalization (a corpus pins rexiv2's former reads); an IO or tool fault is
                       retriable, a readable file ExifTool rejects is the verdict; values are rounded
                       by FullExif::normalize, as edits are. Write rewrites the editable EXIF to a
                       FullExif target in one pass — every Some set, every None deleted, the IPTC and
                       differently named XMP date copies dropped — with control characters stripped
                       from text values, then checks that the file read back holds each set
                       value and no removed one.
  metadata/bmff.rs     — HEIF `irot`/`imir` (viewers ignore EXIF Orientation there): reads the primary
                       item's composition, rewrites `ipco`/`ipma` in ImageIO's encoding for the
                       primary and its thumbnails, shifts `iloc`. Sniffed from the bytes, not the MIME.
imaging/video.rs     — extract_video_metadata() / extract_frame() (ffprobe/ffmpeg children).
                       Maps container tags onto the image ExtractedExif/FullExif shape: capture date,
                       GPS (ISO 6709), make/model, and the read-only tech fields (duration,
                       video/audio codec, frame rate) stashed in the exif_data JSONB. Capture date is
                       stored as local wall clock (like image EXIF): Apple `creationdate` embeds the
                       offset; a bare-UTC `creation_time` is shifted by a vendor `*.utc_offset` tag
                       (e.g. Samsung's) when present. Make/model are often absent on Android — the
                       brand then falls back to "Android <com.android.version> Device".
                       Orientation is left None — the grabbed frame is auto-rotated upright. Video
                       EXIF edits are DB-only (no container write-back).
imaging/hash.rs      — hash_file(): SHA-256 hex digest in 64 KiB chunks (blocking)
imaging/content_hash.rs — content_hash(): SHA-256 over the image's metadata-stripped bytes (feature
                       11 §4) — strips JPEG APPn/COM and PNG text/time chunks, hashes the framing +
                       scan. Stable across EXIF edits, changes on a visual re-encode, deterministic
                       across instances. `None` for a format it can't strip (backend falls back to
                       file_hash). edit_picture recomputes it from the result so a visual edit regroups.
imaging/resize.rs    — render(): one decode in a child process → the WebP variants (ImageMagick), the
                       BlurHash and the raw pixel w/h (authoritative source of
                       pictures.width/height, EXIF only a fallback);
                       THUMBNAIL_VARIANTS const: single source of truth for sizes
imaging/sniff.rs     — read_spec(): the coder to force, from the file's magic bytes
imaging/policy.xml   — the ImageMagick policy (see "Untrusted media")
imaging/thumbnailer.rs — run(): render, then upload each variant
```

## Untrusted media

Uploaded files are hostile input, and the declared MIME only picks a path. What a decoder may do:

- **Isolation:** images are decoded in a child process, the worker's own `render` subcommand, and
  videos by `ffprobe` / `ffmpeg` children. `tool::run` gives them an empty environment (`PATH` and
  `LD_LIBRARY_PATH` aside), a time limit (180 s per image, 30 s per probe, 60 s per frame grab), 8 GiB of
  address space (Linux) and capped output. A crash, timeout or refusal is a permanent failure of that
  picture (original kept, size / hash / EXIF still reported); only a missing binary is retried.
- **ExifTool:** its pooled processes have the same environment and address space, and 120 s per call. A
  stuck or dead one is killed and replaced; since that says nothing about the file, the job is retried.
- **Images:** the coder is forced from the magic bytes: JPEG, PNG, GIF, WebP, TIFF, BMP, ICO, PNM, HEIC / HEIF, AVIF.
  Anything else is refused, whatever its MIME. Only the first frame is read (every size of an icon).
  `policy.xml` is the second line: no coder but those, no delegate, filter or indirect read, and the
  resource limits. It is applied in-process, so it also holds outside Docker, and it is the system policy
  of the worker images. A process can only lower the system limits: outside the image, the host's own
  policy may cap sizes further (Debian: 32 000 px a side).
- **Size limits:** 400 megapixels (checked on the header, before decoding) and just under 66 000 px a side. Pixels beyond
  512 MiB per image spill to files in the job's temporary directory, so budget disk for `MAX_CONCURRENT_JOBS` large images.
- **Videos:** only the `file` protocol and the demuxers behind `MIME_TYPES_VIDEO` (no playlist or
  concat script), 134 megapixels per frame.
- **Another instance's URL:** a claim whose read URL comes from another instance (an `ml_analyze` on a
  cross-instance picture) carries `peer_read: { allowed_networks, https_only }`, the backend's own
  `FEDERATION_ALLOWED_PRIVATE_NETWORKS` and `FEDERATION_USE_HTTPS`, so the worker has nothing to configure and each
  backend of a shared worker keeps its rules. The worker then only connects to public addresses and those
  networks, checked on the resolved address and on every redirect (at most 3), within 5 minutes; a refusal is
  permanent. Without `peer_read` the URL is the backend's own storage and may be private: that is also how the
  worker reads the claims of a backend too old to send it.
- **Parsers in the worker:** the HEIF box parser bounds the `meta` box (16 MiB) and the box counts; no
  `content_hash` above 512 MiB; an ML thumbnail download stops at 32 MiB.
- **Secrets:** erased from the environment (`/proc/<pid>/environ` included) once parsed, and the
  process is non-dumpable on Linux.

## Claim-token protocol

When a job is claimed, the backend generates a fresh `claim_token` UUID and stores it on the job row. The token is returned in `ClaimJobResponse`.
Every subsequent `complete` and `fail` call must include the same `claim_token`.

The backend's SQL guards `AND claim_token = $x AND status = 'processing'` on both UPDATE operations. If the watchdog resets a stale job (clearing
`claim_token`) and a second worker re-claims it, the first worker's late `complete` or `fail` call will find no matching row and receive a 409. This
prevents stale workers from corrupting re-claimed jobs.

## Job loop

One loop task runs per backend; all loops share a single `Arc<Semaphore>` bounded by
`MAX_CONCURRENT_JOBS`. When multiple backends are configured the loops compete fairly for slots:
a backend with many pending jobs saturates its share; a quiet backend yields without any explicit
scheduler.

```
// per-backend loop
loop {
  sem.acquire_owned().await           ← blocks until a global slot is free
  claim_next_job():
    None  → drop permit, sleep poll_interval_ms
    Some  → tokio::spawn dispatch(job) (permit dropped when task exits)
            // no sleep — immediately compete for the next slot (burst-friendly)
    Err   → drop permit, sleep 5 × poll_interval_ms
}
```

When a job is claimed the loop immediately re-enters (no sleep), so a burst of pending jobs
saturates all `MAX_CONCURRENT_JOBS` slots as fast as the backend can issue claims. When idle the
loop backs off to `poll_interval_ms` to avoid hammering the backend.

Each claim sends an explicit `types` list (`claim_types()`): the configured `JOB_TYPES` (empty = all),
minus `ml_analyze` unless the loop took one of the `MAX_CONCURRENT_ML_JOBS` slots (`try_acquire`, engines
loaded) **before** claiming. The slot moves into the spawned job if it is an `ml_analyze` and is released
otherwise (before any idle sleep, so per-backend loops never starve each other), so the cap can never
be overrun. The backend hands out pending jobs by
`priority` (0 for `gen_thumbnail` / `edit_picture`, 10 for `ml_analyze`), then age.

## ML analysis (`ml_analyze`, feature 40)

The models live in the `archypix-ml` workspace crate (`ml/`): the pinned model set (`MODEL_SET`,
`registry` with URL / sha256 / size per file), preprocessing (EXIF orientation, resize, 5-point
alignment), thresholds, the engine traits, the ONNX engines (`onnx` cargo feature, on by default in
the worker; ONNX Runtime linked statically) and deterministic `stub` engines for tests.

- **Loading:** at startup, when `ML_ENABLED` and `JOB_TYPES` admits `ml_analyze`, a background task
  runs `registry::ensure_files(ML_MODELS_DIR, VISION_FILES)` (download + verify, atomic rename) then
  `onnx::load_vision`. Until it succeeds the worker never claims `ml_analyze`; a failure leaves it so
  until restart. `/health` reports `ml`.
- **Claim:** the backend binds `ml_key` / `orientation` to the picture's live state and `faces` to the
  instance `ml_faces_enabled`, persists them on the job, and presigns the **`large` thumbnail**
  (raw-pixel; owned and same-backend received through the worker endpoint, cross-instance received
  through the owner's presign). No thumbnail, or a presign refused for good → no read URL (the worker
  fails the job); a transient presign error re-queues the job while its retry budget lasts.
- **Job:** decode, rotate upright, embed (SigLIP 2, 768-d), then, unless `faces` is off, detect (YuNet,
  640² letterbox, NMS) and align + embed each face (AuraFace, 512-d). Boxes and landmarks go back to the
  raw frame, normalised to [0, 1]; `eligible` per the thresholds. A missing URL, a 4xx download or an undecodable thumbnail is
  permanent; a network or model fault is retried.

## Error policy

Some errors are transient and can be retried, others are permanent and should be marked `failed` permanently. `is_retriable()` on `WorkerError`
classifies them. On back, the watchdog (`infra/job_watchdog.rs`) runs every `JOB_WATCHDOG_INTERVAL_SECS` (default 60 s) and resets jobs stuck in
`processing` for longer than `JOB_PROCESSING_TIMEOUT_SECS` (default 600 s) by incrementing `retry_count` and returning them to `pending` (or `failed`
if retries exhausted). It also clears `claim_token` on reset. An exhausted job never reaches `fail_job`, so the watchdog marks its picture itself:
a reconcile becomes `write_failed`, an extraction (`gen_thumbnail` with `is_initial`) becomes `extract_failed`.

A **permanent** failure does reach `fail_job`, and an extraction job that dies there must still settle
its picture — otherwise it stays `extracting` with no job left to move it and every edit on it is
refused. The worker therefore publishes its extraction outcome as soon as it has one and sends it on
the fail body too, so a file that extracted fine and then failed to thumbnail keeps its EXIF
(`synced`, without stamping `thumbnails_generated_at` — the thumbnails are what failed). See
feature 33 §6.5.

The classification is load-bearing for the read direction (feature 33 §7), so environment faults are
kept distinct from file verdicts: a missing/unspawnable `ffprobe` or `exiftool`, or an `exiftool` that
dies or times out, is `ToolUnavailable` (retriable), an unreadable or empty file is `Io` (retriable), and only a readable file no engine can
parse is `UnsupportedFormat`. Folding any of these together is what silently strips EXIF during a
transient outage.

## Job response

A claimed job ends with exactly one `POST /api/worker/jobs/{id}/respond` carrying a `JobResponse`:
`claim_token`, a `JobOutcome` (`done` / `retry{error}` / `failed{error}`) and a `JobProduct` — one
variant per job type, so an ML job has no picture fields and an extraction's EXIF cannot be read as
an edit's read-back.

The product is sent **whatever the outcome**. The handlers fill a `PictureWork` as they go and
`dispatch` sends it either way, so a job that extracted EXIF and then died on the thumbnailer still
reports the read (feature 33 §6.5) — under the old `/complete` + `/fail` split, only `exif` could be
smuggled back through the failure body and the rest was discarded. A `retry` that still has budget
re-queues the job and settles nothing on the picture.

## EXIF extraction outcome

`PictureWork.exif: ExifExtraction` (feature 33 §5) replaces an `Option` that was overloaded three
ways, and serves both directions:

| Variant           | Meaning                                         | Backend result     |
|-------------------|-------------------------------------------------|--------------------|
| `Extracted(…)`    | the read succeeded (also the edit read-back)    | `synced` + `file_exif` |
| `NotAttempted`    | non-initial `gen_thumbnail`                      | status untouched   |
| `UnsupportedMime` | the format carries no readable metadata          | `unsupported_mime` |
| `Failed`          | dispatch **and** fallback ran; neither opened it | `unsupported_file` |

Retriable failures have no variant: they fail the job instead of completing it, and the retry budget
plus the watchdog own the row from there. In practice ExifTool refuses very little — it reports "no
metadata" far more often than an error — so `Failed` is rare.

A **metadata-only** `gen_thumbnail` (`metadata_only`, the admin re-read of an already-thumbnailed
row, feature 36 §5) is claimed with no thumbnail write URLs: the worker skips thumbnails and
BlurHash as it does for a non-thumbnailable format, and reports no dimensions, so the stored decoded
ones stay.

## Incomplete originals

An extraction (`is_initial`: first ingest or an overwrite) reports `PictureWork.file_incomplete`, from
`archypix_common::jpeg::is_incomplete`: whether a JPEG stops before the end marker of its main image. It is
structural (marker segments, no decoding) and reads up to that marker in constant memory. The job never fails
over it, and an edit does not report it: its output says nothing about what was uploaded. Rules and limits:
`features/06_webdav.md` §7.

## EXIF edit write-through

The backend applies EXIF changes to `pictures` synchronously; an `edit_picture` job reconciles the embedded EXIF in the S3 original.

- **Versioning predicate** (evaluated at job claim, `api/worker/handlers.rs`): `None` → never; `OriginalCopy` → snapshot on first edit only;
  `FullVersioning` → first edit or any visual edit (exif-only edits never add a version).
- **Convergence / write_failed** (feature 31): the backend binds the target to the live DB state when the job is claimed and persists it on the job
  row. On completion it records the worker's read-back in `file_exif` and compares the DB against *that target*: equal → `synced`; changed (an edit
  landed mid-flight) → `pending_job_creation`, and the drain enqueues the follow-up. The backend never compares the read-back field-by-field — EXIF stores
  rationals, so a GPS round-trip never returns the exact `f64` it was given. The worker does, with a tolerance: a set value the file does not
  hold fails the job.
- **Failure**: the fail body's `exif: ExifExtraction` carries the verdict, same vocabulary as the read direction (feature 33 §5) — `UnsupportedMime`
  → the terminal `unsupported_mime` (the format takes no EXIF writes; reached by a preflight, before the download), `Failed` → the terminal
  `unsupported_file` (the write engine could not open these bytes), anything else → `write_failed` (the file opened, the write did not land; the DB
  edit is kept and the user retries or reverts to the file). A watchdog-exhausted reconcile is marked `write_failed` by the watchdog, since no worker
  reports it.
- **Samsung panoramas** have no JPEG end marker, which ExifTool requires: `write_target` lends them one for the write (feature 45 §6).
- **Extraction race** (feature 33 §6.4): the completion skips both its status and its `file_exif`
  write when the row has moved to `extracting` — a re-extraction landed mid-flight and owns them.

## Shared types (`archypix-common`)

Library crate shared between `back/` and `worker/` so wire shapes never drift:

| Module           | Key types                                                                                                                                                                                                                                        |
|------------------|--------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------|
| `job.rs`         | `JobType` (+ `priority()`), `JobConfig`, `GenThumbnailConfig`, `EditPictureConfig`, `MlAnalyzeConfig`, `ExifEdit` (`target: FullExif`, bound at claim-time), `ExifField`, `CameraExif`, `FullExif` (promoted + `camera`), `ExtractedExif` (`width`/`height` + flattened `FullExif`) |
| `transfer.rs`    | `ClaimQuery`, `ClaimJobResponse` (+ `claim_token`), `PresignedWrites`, `JobResponse` (`claim_token` + flattened `JobOutcome` + `JobProduct`), `JobOutcome`, `JobProduct`, `PictureWork` (`exif`, `thumbnails_generated`, `blurhash`, `file_size`, `file_hash`, `file_incomplete`, `content_hash`, decoded `width`/`height`), `ExifExtraction`, `MlAnalysis` / `MlFace` |
| `jpeg.rs`        | `is_incomplete()`, `ends_prove_complete()` (the same from two ranges of the file, when they suffice), `add_end_marker()` / `remove_end_marker()` (Samsung panoramas) |
| `mime.rs`        | `MIME_TYPES_EXIF`, `MIME_TYPES_IMAGE_THUMBNAIL`, `MIME_TYPES_VIDEO`, `supports_exif()`, `supports_image_thumbnail()` (image engine), `supports_video()`, `supports_thumbnail()` (image **or** video — "gets a thumbnail at all")                 |
| `serde_utils.rs` | `csv` serde module for comma-separated `Vec<T>` query params                                                                                                                                                                                     |
