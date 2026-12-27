# Infrastructure Design

- Resolver (Rust service) — also the **fleet admin control plane** (feature 23). Full read-doc:
  [`07_RESOLVER_ARCHITECTURE.md`](07_RESOLVER_ARCHITECTURE.md).
    - Purpose: map username → owning backend domain. Enables multiple backends to share one global identity domain. The resolver's **entire router is
      nested under one prefix, `/archypix-resolver/`** (feature 25), so a self-hoster has a single forwarding rule and no `.well-known` collision.
  - Roles:
      - Resolution endpoint: answer `GET /archypix-resolver/resolve?user=&domain=` with `{ backend_url }` (one HTTP call). Plus
        `GET /archypix-resolver/info` bootstrap discovery (`{ is_resolver, api_url }`) — the two fixed,
        directly-callable
        paths. Every backend answers `/archypix-resolver/info` at its own domain (`is_resolver:false`, its own public URL, its `version`,
        and `demo` in demo mode); a standalone backend also answers `/archypix-resolver/resolve`
        (confirms the user exists, returns its own public URL), so a single-domain deployment can forward the prefix from the global domain to the
        backend and resolve without a resolver.
      - User registration routing: `POST /api/public/register` (under the resolver's `/archypix-resolver` prefix; the frontend reaches it via the
        `api_url` from `/info`, so one code path serves both topologies) — enforces the **registration mode + invites**, picks a backend by the
        configured **selection strategy** (least users/pictures/
      storage, round-robin, static; honouring an invite's `instance_pin` and hard capacity/reachability gates), forwards registration, stores
      `username → back_domain` mapping.
      - Backend self-registration: `POST /api/backends` — backends call this at startup; the resolver stores `back_domain`, `use_https`, and
        `internal_url`.
      - Mapping update: `POST /api/update` — a backend reserves a free username for itself.
      - Heartbeat consumer: `POST /api/backends/heartbeat` — each backend periodically pushes a fresh **backend-signed delegation token** + fleet
        metrics (users/pictures/storage); the resolver stores them and marks the backend reachable. Metric selection strategies read these metrics.
      - Fleet admin dashboard (`/api/resolver-admin/*`, operator-token auth): aggregate/self-monitoring views, resolver-own runtime config, invite +
        selection + capacity policy, a config-matrix across backends, and a **per-instance proxy** to each backend's `/api/admin/*` — every proxied
        call
        **replays** that backend's stored delegation token (the backend is the sole token authority; the resolver never mints a token a backend
        trusts).
    - Key env vars: `GLOBAL_DOMAIN`, `RESOLVER_JWT_SECRET`, `RESOLVER_ADMIN_TOKEN`, `TRUSTED_PROXIES`, `DB_HOST/DB_USER/DB_PASSWORD/DB_NAME`. `RESOLVER_JWT_SECRET` now
      authenticates the backend→resolver *push* direction only (self-register / update / heartbeat); each push is also signed with a key of the backend's own (07 §E). It no longer authenticates resolver→backend
      calls.
      Most operational config is runtime-editable from the dashboard, not env (feature 23 §4).

- Backend (Rust backend instance, per domain)
    - Purpose: authoritative per-instance application server and metadata store.
    - Roles:
        - HTTP API & WebDAV: serve user requests, uploads, sync client endpoints.
      - Resolver client: cross-instance discovery via `/archypix-resolver/resolve`; caches backend base URLs in Redis (`FEDERATION_USE_HTTPS` controls
        the scheme).
        - Postgres: authoritative metadata (users, pictures, tags, shares, jobs). Key picture columns: `file_hash` (SHA-256, WebDAV ETag),
          `file_size`. On a presigned upload the backend reads the authoritative `file_size` from S3 (`HEAD`) rather than trusting the client; the
          client's SHA-256 (computed the same way as the worker) is stored as a provisional `file_hash` and re-confirmed by `gen_thumbnail`.
      - Federation endpoints: handle inbound/outbound federation messages (share announce/revoke, presign requests).
        - Job queue owner: writes `pending` jobs; exposes `/api/worker/*` for workers to claim/complete. Issues a one-time `claim_token` per claim.
        - Routine framework (`routines.rs`, feature 17): one generic runtime for all background work — recurrent (interval), startup, and
          manual triggers with per-key debounce/coalesce/rerun. Routines: pipeline evaluation, deferred-EXIF-job drain, job watchdog (resets stale
          `processing` jobs, default 600 s timeout), job cleanup (prunes terminal jobs), trash purge sweep (physically deletes owned pictures past
          their `trash_retention_days`), and the trigger-only tag-rename cascade + revocation-cascade unannounce.
        - Redis: sessions, presigned URLs, federation tokens, backend domain mappings.

- Workers (`archypix-worker`, one or more Rust processes)
    - Purpose: perform CPU/GPU-intensive work; never access the database or S3 directly.
  - Job transport: **Postgres-backed queue** (`SELECT FOR UPDATE SKIP LOCKED`). Workers poll `GET /api/worker/jobs/next`; the backend returns a job
    with presigned S3 URLs and a one-time `claim_token`. Workers echo the token in every `complete`/`fail`; mismatches are rejected (409).
  - S3 access: exclusively via presigned URLs.
  - Auth: short-lived JWT (`WORKER_JWT_SECRET`), cached in-process.
    - Implemented job types:
        - `gen_thumbnail` — download original, compute `file_size` + SHA-256 `file_hash` + metadata-stripped `content_hash` (feature 11), extract
          metadata, generate small/medium/large WebP thumbnails (skipped, not failed, for non-thumbnailable formats so size/hash are still reported),
          upload, report `exif`/`blurhash`/`file_size`/`file_hash`/`content_hash`/`thumbnails_generated` to backend. Images use ExifTool metadata +
          ImageMagick; **videos** use ffprobe metadata (capture date, GPS, codecs, duration) + an ffmpeg frame-grab feeding the same WebP pipeline.
          `content_hash` is forwarded downstream in share announcements (`AnnouncedPicture`) so recipients can group byte-identical copies across
          owners.
        - `edit_picture` — download original, apply EXIF overrides, compute `file_size`/`file_hash`, upload, optionally regenerate thumbnails.
        - `ml_analyze` (feature 40) — download the `large` thumbnail, analyse it upright with the canonical model set
          (`archypix-ml`: SigLIP 2 image embedding, YuNet faces, AuraFace face embeddings), report the analysis. Claimed after
          interactive work (`jobs.priority`), at most `MAX_CONCURRENT_ML_JOBS` at a time.
  - **ML capability:** a worker loads its models from `ML_MODELS_DIR` (the shared `ml_models` volume, downloaded and
    checksum-verified on first start, or pre-placed for air-gapped installs) in the background. Until they load, and forever if
    they fail to, it never claims `ml_analyze`; `/health` reports `ml: true|false`. The ONNX Runtime is linked into the binary.
  - Completion: backend applies picture updates + marks job done in one transaction. Auto-retries up to `max_retries` (default 3) on failure.

- MinIO (S3-compatible object storage)
    - Purpose: durable blob store for original images, derivatives, version snapshots, and exports.
  - Five kinds of files: originals (the current file — mutable: overwritten in place on edit), versions (previous versions plus
    the preserved original), small/medium/large thumbnails. Uploads in progress are apart, in `S3_BUCKET_STAGING`, which expires after a day
    (bucket-wide lifecycle rule) and is therefore never shared with anything.
      - One layout or the other, for the life of an instance: **`S3_BUCKET`** holds the five kinds under `originals/`, `versions/`, `small/`,
        `medium/`, `large/`; without it, each kind has its own bucket (`S3_BUCKET_PICTURES`, `_VERSIONS`, `_SMALL`, `_MEDIUM`, `_LARGE`), as on
        installs from before `S3_BUCKET`, which have nothing to change.
      - Keys are derived, never stored: `{user_id}/{picture_id}`, and `{user_id}/{picture_id}/{version_id}` for versions. Bucket and key come
        only from `infra/s3.rs` (`Kind`, `picture`, `version`, `staging`).
      - Startup refuses a permanent bucket that still has the staging expiry rule (`expire-staging`), left from a time when it was
        the staging one. It removes no rule: that is for the operator to do.
      - Startup refuses buckets that would mix kinds, and settings that lead to none of the pictures looked for
        (`S3_ALLOW_MISSING_PICTURES=true` for a database restored without its files). A storage that does not answer is no reason to refuse.
      - Three S3 endpoint slots: `S3_ENDPOINT` (server-side), `S3_PUBLIC_ENDPOINT` (browser presigns), `S3_WORKERS_ENDPOINT` (worker presigns,
        defaults to `S3_ENDPOINT`). Needed when internal/external Docker addresses differ.

- Frontend (static CDN + clients)
    - Single static site served from CDN; no per-instance build.
  - Discovery: resolve `@username:domain` → backend URL via `/archypix-resolver/resolve` before making API calls.
    - All API and WebDAV calls go to the resolved backend for that user.
  - **Public share links** (feature 27): `https://<frontend>/s/<global_domain>/<username>/<token>`. The URL
    carries everything a resolver pass needs, so any correctly-CORS'd frontend can open it — it resolves
    `(username, global_domain)` → backend via the resolver (or a standalone backend directly), then calls
    that backend's `/api/public/shares/{token}` endpoints. The `token` is a 256-bit unguessable secret;
    pages are `noindex`.
  - **Path prefix and PWA** (feature 41 §5): the build is relative; the container's entrypoint writes
    `APP_BASE_PATH` (default `/`; letters, digits and `/_.-` only, else it refuses to start) into `<base href>` and its nginx config, which serves both the prefix
    and the root (so a proxy may strip it or not). The manifest and service worker use only relative
    URLs, so a prefix or domain change needs no rebuild; the service worker caches the app shell only,
    never API, resolver or presigned-picture responses.
  - **Security headers**: the entrypoint's nginx config sends a CSP, `nosniff` and
    `Referrer-Policy: strict-origin-when-cross-origin` on every response (an `add_header` inside a
    location would drop them all there). Scripts, workers, frames and `<base>` are same-origin only (a
    frame carries streamed downloads, feature 46 §4), objects and embedding the app are forbidden; `connect`/`img`/`media` allow any http(s) host, since
    backends, S3 endpoints and map tiles are only known at runtime. So nothing may load a script from
    a CDN: bundle it. HSTS is left to the TLS proxy, which must set it (Traefik `stsSeconds`, Caddy /
    nginx `Strict-Transport-Security`), and must not strip or duplicate the CSP.
  - **Sessions** (feature 42 §8.2): tokens are stored per instance, so the same-origin public website
    and a session on another instance never overwrite each other.
  - **Menu links**: `VITE_MENU_LINKS` (JSON `[{label, url, icon?}]`, written to `env.js` like the other
    vars) adds links out of the app to the user menu and the login page; in production it points back to the
    public website at `/?noredirect`, which otherwise redirects a logged-in visitor to the app.

- Demo instance (feature 42 §2.10): a separate app instance — its own front at `demo.archypix.com`
  (global domain = that host), and a standalone backend at `demo-back.archypix.com` with
  `GLOBAL_DOMAIN=demo.archypix.com`, `DEMO_FIXTURE_DIR` pointing at a mounted copy of `demo/fixture`,
  and `demo.archypix.com/archypix-resolver/*` routed to it (above the front's router) for discovery.
  Read-only over HTTP, its `demo_seed` routine rebuilds the demo accounts. It shares a worker (which
  needs its ML models) and may share Postgres/Redis like any backend; its `CORS_ORIGINS` must include
  the demo front's origin. The images carry a build commit (`GIT_SHA`). In the dev stack:
  `backend-demo` (`demo-back.archypix.test`) + `worker-demo` + `front-demo` (`demo.archypix.test`),
  started alone with `--no-deps`.

**Invariants**

- Each backend is authoritative for its users (Postgres is the single source of truth per instance).
- Backend databases need the `ltree` and **pgvector** extensions; the composes use `pgvector/pgvector:*-pg18-trixie` (feature 40 §6.1).
- Behind a resolver, a username belongs to the backend it is mapped to until that backend no longer has the user (07 §H).
- Workers publish results; backends persist — workers never write to backend databases or S3 directly.
- All persistent storage uses the **global domain**. Backend domains are resolved on demand via `/archypix-resolver/resolve` and cached in Redis.
- Job queue transport is Postgres (`SELECT FOR UPDATE SKIP LOCKED`). Workers are stateless HTTP clients.
- The `claim_token` protocol prevents stale workers from overwriting the results of a re-claimed job.
