# Archypix — Worker

The media-processing worker for Archypix. It polls one or more backends for pending jobs, processes pictures
and videos (thumbnails, metadata, file hashing, BlurHash, image recognition), and reports results back — without ever
touching the database, and reaching S3 only through presigned URLs.

For a full overview of the project, see the [root README](https://github.com/ClementGre/Archypix). The job loop,
claim protocol and module layout are in [doc/04_WORKER_ARCHITECTURE.md](../doc/04_WORKER_ARCHITECTURE.md).

## Tech stack

| Concern             | Crate / tool                                                                                          |
|---------------------|-------------------------------------------------------------------------------------------------------|
| Async runtime       | [Tokio](https://tokio.rs/)                                                                            |
| HTTP client         | [reqwest](https://github.com/seanmonstar/reqwest)                                                     |
| Image processing    | [magick_rust](https://github.com/nlfiedler/magick-rust) (ImageMagick bindings)                        |
| Metadata read/write | [exiftool](https://exiftool.org/) in stay-open mode                                                       |
| Video               | `ffprobe` / `ffmpeg` binaries (metadata, frame grab)                                                  |
| BlurHash generation | [blurhash](https://github.com/nicowillis/blurhash)                                                    |
| File hashing        | [sha2](https://github.com/RustCrypto/hashes) (SHA-256)                                                |
| Auth                | [jsonwebtoken](https://github.com/Keats/jsonwebtoken)                                                 |
| Structured logging  | [tracing](https://github.com/tokio-rs/tracing) + tracing-subscriber                                   |
| Health check server | [Axum](https://github.com/tokio-rs/axum)                                                              |
| ML inference        | `archypix-ml` (workspace crate: [ort](https://ort.pyke.io/) ONNX Runtime, CPU, linked statically)     |

## System prerequisites

The worker needs ImageMagick at build time, and ExifTool and ffmpeg on the `PATH` at run time. `nix develop` provides all three.

### ImageMagick (for thumbnail generation)

```bash
# macOS
brew install imagemagick

# Debian / Ubuntu
apt-get install libmagickwand-dev

# Fedora / RHEL
dnf install ImageMagick-devel
```

Verify the installed version:

```bash
pkg-config --modversion MagickWand
```

The `magick_rust` crate version in `Cargo.toml` must match your system ImageMagick version.

### ExifTool (for metadata reads and writes)

```bash
# macOS
brew install exiftool

# Debian / Ubuntu
apt-get install libimage-exiftool-perl

# Fedora / RHEL
dnf install perl-Image-ExifTool
```

### ffmpeg (for video metadata and thumbnails)

```bash
# macOS
brew install ffmpeg

# Debian / Ubuntu
apt-get install ffmpeg
```

## Configuration

Copy `.env.example` to `.env`. The file is fully commented and lists all available variables with their defaults.

```bash
cp .env.example .env
```

Key variables:

- **`BACK_URL`** — Base URL of the backend (e.g. `http://backend`). Comma-separated to serve several backends.
- **`BACK_DOMAIN`** — The backend's public domain; used as the JWT audience. Must match the backend's `BACK_DOMAIN`
  (comma-separated, same order as `BACK_URL`).
- **`GLOBAL_DOMAIN`** — Shared identity domain; used in the JWT `instance` field. Must match the backend's `GLOBAL_DOMAIN`.
- **`WORKER_JWT_SECRET`** — Shared HMAC secret for signing worker JWTs. Must be identical to the backend's `WORKER_JWT_SECRET`,
  which needs at least 24 characters.
- **`WORKER_ID`** — Unique name for this instance (defaults to a random short ID).
- **`POLL_INTERVAL_MS`** — How often to poll for new jobs when idle (default: `1000`).
- **`MAX_CONCURRENT_JOBS`** — Maximum jobs processed simultaneously (default: `6`).
- **`JOB_TYPES`** — Comma-separated list of accepted job types; empty means all (e.g. `gen_thumbnail,edit_picture`).
- **`ML_ENABLED`** — Load the ML models and claim `ml_analyze` (default: `true`).
- **`ML_MODELS_DIR`** — Model cache, downloaded and checksum-verified on first start or pre-placed (default: `/models`).
- **`MAX_CONCURRENT_ML_JOBS`** — `ml_analyze` jobs at a time, within `MAX_CONCURRENT_JOBS` (default: `1`).

Log level:

```bash
RUST_LOG=info,archypix_worker=debug    # default
RUST_LOG=info,archypix_worker=trace    # verbose
```

## Building

Prerequisites: Rust (stable, edition 2024) via [rustup](https://rustup.rs/), plus the system libraries listed above.

```bash
# Development, from worker/ (reads worker/.env)
cargo run

# Release, from the repo root
cargo build --release -p archypix-worker
./target/release/archypix-worker

# Docker, from the repo root (the build context is the whole workspace)
docker build -f worker/Dockerfile --target prod -t archypix-worker .
```

## Job types

### `gen_thumbnail`

Downloads the original (streaming, no full memory buffer), then:

1. Computes the SHA-256 `file_hash`, `file_size` and a metadata-independent `content_hash`.
2. Extracts metadata (when `is_initial: true` in the job config): ExifTool for images, `ffprobe` for videos.
3. Generates WebP thumbnails at three sizes and a BlurHash, from the image or a frame of the video.
4. Uploads the thumbnails via presigned PUT URLs and reports everything to the backend.

The image format is read from the file's content, never from its declared type; other content is refused, and decoding runs in
restricted child processes (see "Untrusted media" in `doc/04_WORKER_ARCHITECTURE.md`).

A format that cannot be thumbnailed (camera raw, audio…) is not an error: its hashes and size, and its metadata when readable, are still reported.

| Variant | Height  | Format |
|---------|---------|--------|
| small   | 150 px  | WebP   |
| medium  | 500 px  | WebP   |
| large   | 1000 px | WebP   |

Width is derived from the original aspect ratio. The `THUMBNAIL_VARIANTS` constant in
`imaging/resize.rs` is the single source of truth for these values. Encoded at quality 68
(`THUMBNAIL_QUALITY`, libwebp default is 75).

### `edit_picture`

Downloads the original picture, then:

1. Rewrites the file's embedded metadata to the target the backend sent, with ExifTool; a HEIF's orientation also goes to its
   `irot`/`imir` properties. Then reads it back.
2. Regenerates thumbnails and BlurHash, for visual transform jobs only.
3. Computes the new hash and size, uploads the modified file via its presigned PUT URL, and reports the result.

Visual transforms (crop, resize, colour adjustments) are not yet implemented; the original is
uploaded unchanged when a `visual` config is present.

### `ml_analyze`

Downloads the `large` thumbnail, rotates it upright (the job's bound EXIF orientation) and runs the
canonical model set of `archypix-ml` (feature 40 §4): a SigLIP 2 image embedding, YuNet face
detection, ArcFace-style alignment and AuraFace face embeddings. Faces are reported in the raw-pixel
frame, normalised to [0, 1]. Claimed only once the models have loaded (`/health` → `ml`). Build
without the default `onnx` feature to drop the ONNX Runtime; the worker then never claims it.

## Health check

A minimal HTTP server runs on `LISTEN_ADDR` (default `0.0.0.0:80`) and exposes:

```
GET /health  →  200  {"status": "healthy", "service": "archypix-worker", "ml": true}
```

Use this endpoint for Docker/Kubernetes liveness and readiness probes.
