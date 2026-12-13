# Feature 42: Demo mode

## 0. Status

**Implemented** (migration `0038_demo_seed`); the fixture is complete. Still pending: the website
repo's screenshot setup (§9). The decisions taken with the user are in §2.

One v1.0 item: a public, read-only demo at `demo.archypix.com`, linked from the public website
(`archypix.com`), whose screenshots are taken from a local instance seeded with the same fixture.

## 1. Goals

- A visitor clicks *Try the demo* on the website and lands on the demo's login page, prefilled, one
  click away from a populated library: people named, trips and places detected, a calendar, kinds, shares in
  both directions, a working public link, a few sensitive pictures.
- The demo cannot be vandalized: the whole instance is **read-only** over HTTP, for every account.
- The demo data is **rebuilt by the backend itself** from a fixture folder whenever the backend
  version or the fixture changes, through the real upload path, so what visitors see is what the
  automations actually produce.
- The website's Playwright run seeds a local instance from the same fixture and waits for it to be
  `ready`, so its screenshots always match the demo.
- Visiting the demo never touches the user's real session: the demo is another origin.

Non-goals: a writable sandbox per visitor; demo mode behind a multi-backend resolver.

## 2. Decisions

1. **The whole instance is read-only** when demo mode is on, admins included, enforced at the HTTP
   layer (§4). Normal login still works, so the operator can watch the instance from the admin
   dashboard; to change anything, they turn demo mode off and restart. Background work (workers,
   ML, routines) keeps running.
2. **Registration is closed**: refused by the gate, like every other write.
3. **Seeding is a backend routine** on the feature 17 framework, calling services (§5). It runs when
   the stored `(backend version + commit, fixture hash)` differs from the current one and does a
   full reset:
   delete the demo accounts, recreate them.
4. **Fixture delivery by volume:** `back` reads the folder named by `DEMO_FIXTURE_DIR`. Nothing goes
   into the normal image.
5. **A manifest keyed by filename** in the fixture folder (§6), checked against the folder before the
   database is touched. Manual tags stay minimal: dates and GPS drive the calendar, trips and places
   through the starter automations (feature 41).
6. **Credits through the creator field** (feature 26): each picture's creator is its author and
   licence as plain text; the demo notice links to the full credits (§6.2).
7. **Sharing examples:** a real share from the second demo user, a working public link, and fake
   remote shares seeded directly — one outgoing, one pending incoming — that only show what remote
   shares look like (§5.1). Demo mode makes no federation call and accepts none.
8. **`/archypix-resolver/info`** exposes the demo credentials and a demo status
   `seeding | processing | ready | failed`, plus versions (§7). A demo instance is a standalone
   backend.
9. **Front:** when `/info` says demo, the login page prefills the demo account — still a click on
   *Sign in*, never an automatic login. Tokens are stored per instance (§8). Write controls stay
   visible; a refused write shows a toast.
10. **A separate app instance** (§8.1): the demo has its own front at `demo.archypix.com`, whose global
    domain is that host, and its backend at `demo-back.archypix.com`. (A `?domain=` override on the
    real front was dropped: the front remembers the last instance, so a demo visit turned a later
    login into a demo login.)

## 3. Configuration

| Variable                   | Where  | Meaning                                                                          |
|:---------------------------|:-------|:---------------------------------------------------------------------------------|
| `DEMO_FIXTURE_DIR`         | `back` | Core (env-only) setting. Set ⇒ demo mode: read-only gate, `demo_seed` routine.   |
| `DEMO_NAMING_TIMEOUT_SECS` | `back` | How long naming waits for the people anchors (default 1800, §5 step 6).          |

The back, resolver and front images get a build-time commit SHA (Docker build arg `GIT_SHA`, set by
CI), so a `:main` redeploy with the same crate version still counts as a new version (§5, §7).

## 4. Read-only gate

One middleware on the `/api` and WebDAV routers, mounted only in demo mode. **Default deny**: a
write route added later is blocked without anyone remembering to mark it.

No bypass: an admin JWT is gated like any other, so the public instance has no write-capable
account to brute-force.

- **Allowed:** `GET`, `HEAD`, `OPTIONS`, and WebDAV `PROPFIND`.
- **Allowed POSTs that only read**, matched on the full request path:
  - `/api/auth/login`, `/api/auth/refresh`, `/api/auth/logout` — they write refresh tokens to Postgres;
    login is rate-limited per username (raise `RATE_LIMIT_LOGIN_MAX` on a demo, §10.1), and a daily
    `refresh_token_cleanup` routine deletes expired and revoked tokens;
  - `/api/authenticated/pictures/aggregate` (`PictureSelection` aggregates, feature 14);
  - `/api/public/shares/{token}/unlock`, `/api/public/shares/{token}/aggregate`;
  - `/api/worker/*` entirely — workers must report results.
- **Dry runs:** on the few routes that take a `dry_run` body flag (batch trash / restore, batch
  creator, batch EXIF, tag edit) the middleware reads the JSON body and lets `"dry_run": true` through.
- **Everything else is refused** with `403 { "error": "demo_read_only" }`: every other
  `POST`/`PUT`/`PATCH`/`DELETE`, registration (`/api/public/register`, `/api/resolver/users`),
  **every `/api/federation/*` route** (the remote shares are fake, §5.1), public-link
  contributions, and WebDAV `PUT`, `DELETE`, `MOVE`, `COPY`, `MKCOL`, `PROPPATCH`, `LOCK`, `UNLOCK`.

The seed routine and same-backend share delivery run in-process and never cross the gate.

## 5. The `demo_seed` routine

`back/src/routines/demo.rs` (startup + every 10 s, `()` key), spawned only in demo mode, once
`AppState` exists (it calls services that take the whole state); the steps are in `services::demo`,
the manifest checks in `domain::demo`. Its state lives in a single-row table:

```sql
demo_seed(seed_key text, phase text, user_ids uuid[], error text, warnings text[], updated_at timestamp)
-- phase: seeding | naming | done | failed
```

Each tick also recomputes the status (§7) into an in-memory snapshot on `AppState.demo`, which
`/info` serves without touching the database.

`seed_key = sha256(CARGO_PKG_VERSION ‖ GIT_SHA ‖ manifest bytes ‖ each file's name and SHA-256,
sorted)`: a redeploy of a new commit reseeds even when the crate version did not change.

Each tick:

1. **Key check.** Compute the key once at startup. Same key and `done` ⇒ nothing. Same key and
   `naming` ⇒ step 6. Otherwise (new key, no row, or `failed` on a fresh start) ⇒ seed from step 2.
2. **Validate the fixture**, before any write: the manifest parses; every manifest file exists;
   every file in the folder (except `manifest.toml`, `ATTRIBUTION.md` and dotfiles such as
   `.DS_Store`) is listed; no two files share a SHA-256 (dedup, feature 11, would merge them);
   every tag path parses; every share, sensitive flag and person refers to a declared user, tag or
   file; every `[tag_display]` entry applies cleanly onto an empty metadata row. Any failure ⇒ `failed` with the list of
   problems, nothing deleted.
3. **Reset.** Delete the users in `demo_seed.user_ids`. A manifest username that already exists and
   is *not* in that list makes the run fail: demo mode set on a real instance by mistake never
   deletes a real account. Deletion goes through `services::users::delete_user`, which removes the
   user's S3 objects (every `{user_id}/` prefix), deletes their pictures before the user row (the
   storage-quota triggers write the user's counters), and drops the cached name → id mapping; the
   admin `DELETE /users/{id}` uses it too.
4. **Create the users** with `services::users::create_user`, then their settings (`faces_enabled`
   on, `hemisphere` from the manifest), then the starter pack with
   `services::starter::seed_new_user` — `create_user` does not seed it (41 §10). Stamp `onboarded`
   (the Welcome dialog's writes would hit the gate) and leave `advanced_ui` off. Store the ids in
   `demo_seed`.
5. **Upload** each file through `pictures::begin_upload` → `Storage::put_object_file` into staging →
   `pictures::complete_upload` with the manifest's tags as `initial_tags`: the same path as a front
   upload, so thumbnails, EXIF, ML and the pipeline all run. Set each picture's creator to its
   credit (§6.2). Flag the sensitive tags (`tag_metadata.sensitive`, feature 38), then create the
   shares (§5.1). Phase ⇒ `naming`.
6. **Naming**, once the demo users are idle (no live job, no picture waiting for ML, no dirty
   picture) and every anchor's picture sits in a group (people model for `[people]`, timeline
   model for `[trips]`, in every demo library holding the file, so a shared trip is named on both
   sides): rename each group through the board's rename (40 §10.4). After
   `DEMO_NAMING_TIMEOUT_SECS` (30 min) it stops waiting: an anchor with no group, or two names in
   the same group, leaves that name unused with a warning kept
   for `/info`, and the run carries on. Then the manifest's **face pins** (§6.1) go through the face
   API's edit (`services::grouping::faces::edit_face`, 40 §10.5), as a visitor's pin would; a file
   whose detected face count differs from its list, or a pin to a person left unnamed, is skipped
   with a warning. Last, the **tag display options** (`[tag_display]`) go through
   `services::tag_metadata::upsert`, as the view menus' writes do — after naming, since a trip's path
   only exists once named. Phase ⇒ `done`.

Each step logs its counts on the routine's span. Only validation, reset and upload errors make a
run `failed`; its error is kept for `/info` (§7).

### 5.1 Shares

- **Local share** (`friend` → `main`): created with the share services and accepted on the
  recipient's side, so *Shared with me* holds real, viewable pictures and the timeline counts them.
- **Public link** (`main`): created with the public-share service (feature 27), with the manifest's
  fixed token, so the website can link to it. It works for anyone: its read routes are allowed, its
  contributions are refused.
- **Fake remote shares**, inserted by the seed through the share repositories, never delivered:
  - an **outgoing** share from `main` to a remote identity, stored `active`;
  - an **incoming** share from a remote identity, stored `pending`, so it needs no pictures — the
    visitor sees the accept / reject offer.

  The remote identities use a reserved domain (`example.org`). In demo mode the share announcer
  skips remote recipients entirely, so the fake shares keep their seeded status and the demo never
  calls another instance.

## 6. The fixture

```
demo/
  files.tsv               # one row per picture: source, author, licence, capture date + UTC offset,
                          #   GPS + altitude, owner, tags, camera, exif (§6.3)
  manifest.base.toml      # users, shares, sensitive tags, people
  generate-people.sh      # the AI people pictures (Replicate or Gemini API) → own/
  people-prompts.md       # how they are made
  prepare.sh              # → fixture/: fetch, draw papers, resize, write date/GPS/credits, HEIC, video
  sources/  own/          # Commons downloads / AI originals (gitignored)
  fixture/                # generated, committed
    manifest.toml         # manifest.base.toml + one [files."…"] entry per row
    ATTRIBUTION.md
    lisbon-2026-05-01.jpg …
```

`files.tsv` is the single source for per-file facts; `prepare.sh` is reproducible from it (Commons
sources are fetched by title, the papers are drawn from the file name, so no two are identical).

| Set                | Count | Source                                                              |
|:-------------------|------:|:--------------------------------------------------------------------|
| People (5 × 8)     |    40 | AI-generated, fictional, at home in Lyon, 2019–2025                  |
| Trips              | 4 × 12 | Commons: Rome 2018, Kyoto 2019 (owned by `friend`), Iceland 2024, Lisbon 2026, one photographer each |
| Pets               |     8 | Commons: one dog, one cat, at home                                    |
| Home and day trip  |     7 | Commons: Lyon, Lake Annecy                                           |
| Papers             |     5 | drawn by `prepare.sh`, in English: 2 receipts, a document (sensitive), 2 screenshots |
| Video              |     1 | Commons, CC0, 5 s at 720p                                            |

Two pictures are HEIC (one Iceland, one Kyoto).

### 6.1 Manifest

**TOML** — comments, readable diffs, keyed tables; `toml` is one small dependency. Every file has an
entry, so "every file is listed" is checkable.

```toml
hemisphere = "north"

[users.main]                       # the account behind the demo button
username = "demo"
password = "archypix-demo"
display_name = "Alex Martin"

[users.friend]                     # shares with main ("Shared with me")
username = "sam"
display_name = "Sam Rivera"        # password omitted ⇒ random, never logs in

[files."lisbon-2026-05-01.jpg"]
credit = "Jane Doe · CC BY-SA 4.0"
source = "https://commons.wikimedia.org/wiki/File:…"

[files."people-alice-01.jpg"]
credit = "Clément Grennerat · AI-generated"

[files."kyoto-2019-06-01.jpg"]
owner = "friend"
credit = "…"
source = "…"

[files."receipt-01.jpg"]
tags = ["Papers"]
credit = "…"

[[shares]]                         # local, real
from = "friend"
to = "main"
tag = "Trips.2019"                 # any tag the sender owns, automation-made included
name = "Kyoto 2019"

[[public_shares]]
owner = "main"
tag = "Trips.2026"
name = "Lisbon 2026"
token = "…"                        # fixed, so the website can link to it

[[remote_shares]]                  # fake, never delivered (§5.1)
direction = "outgoing"
user = "main"
peer = "@marie:example.org"
tag = "Trips.2024"
name = "Iceland 2024"

[[remote_shares]]
direction = "incoming"
user = "main"
peer = "@jules:example.org"
name = "Wedding photos"

[sensitive]
main = ["Papers"]

[people]                           # name = anchor file (one clear face); quote a non-ASCII key
Alice = "people-alice-01.jpg"
"Chloé" = "people-chloe-01.jpg"

[trips]                            # name = anchor file; the timeline event holding it
"Iceland 2024" = "iceland-2024-07-02.jpg"

[pins]                             # file → the person on each detected face, left to right
"people-chloe-06.jpg" = ["Chloé", "Alice", "Ben"]
"people-alice-03.jpg" = ["Alice", "", "Ben", ""]   # "" = a face left alone (background faces count)

[tag_display.main]                 # role → tag path → the view menus' options (feature 34/35)
"Timeline.2026.Lisbon_2026" = { grouping = { captured_at = { kind = "none" } } }
"Places.Lyon" = { grouping = { captured_at = { kind = "year" } } }
```

- **Manual tags** (`tags`, from `files.tsv`) stay few: `Papers` (sensitive) and three `Favorites`.
- **Tag display** takes `view_mode`, `grouping`, `subtag_placement`, `children_order`,
  `children_order_desc`, `children_collapsed`, `children_shape`, `children_thumbnails`, in their
  `PATCH /tags/metadata` form. The fixture turns month headers off on the timeline and the trips (a
  trip spans a few days) and groups Lyon and `Papers` by year.
- **Pins** show visitors the manual face pins and fix the clustering where the model alone gets a
  group photo wrong. Faces are ordered by their box's centre, left to right; validation checks
  that each file and person exists and that the person's anchor has the same owner as the file. Two
  stacked faces (a child on someone's shoulders) cannot be told apart this way: such a picture is
  left unpinned (`people-ben-06.jpg`). To write a list, read the faces of the picture
  (`GET /pictures/{id}/faces`) on a seeded instance.

Dates, GPS and camera EXIF are written into the files by `prepare.sh`, not the manifest, so the
backend reads them the way it reads any upload.

### 6.2 Credits

CC BY / BY-SA 4.0 accept attribution through a link to a page that carries it (§3(a)(2)). So:

- **In the app:** the picture's creator (feature 26, plain-text form) is the manifest's `credit` —
  author and licence — shown in the info panel. The demo notice (§8.3) has a *Photo credits* link to
  `ATTRIBUTION.md` in the repository, which gives author, source page, licence and "resized, metadata
  rewritten" for each file.
- **In the repository:** `ATTRIBUTION.md` beside the files.
- **In the files:** `prepare.sh` writes `Artist` and `Copyright` (author, licence, source URL), so a
  file downloaded from the demo still carries its notice.

AI-generated pictures are credited to the person who made them.

### 6.3 Camera EXIF

Every picture carries realistic EXIF, kept in `files.tsv` so the build is reproducible offline:
`offset` (`OffsetTimeOriginal` of the place's time zone, DST included), `alt` (`GPSAltitude`),
`camera` and `exif` (`;`-separated `Tag=value` pairs for ExifTool, `#` for a numeric value).

- **Commons pictures** keep their original's camera EXIF (Make, Model, lens, exposure, ISO, focal
  lengths, flash, white balance, software, read once from the Commons API: the thumbnails drop it).
  The few gaps are filled per photographer: a lens the same body used on that trip, the 35 mm focal
  length from the body's crop factor, a plausible altitude.
- **The main user's phone** takes the people photos, receipts and the document: an iPhone XS until
  September 2021, then an iPhone 13, then an iPhone 15 Pro (Lyon's real Commons phone shots already
  match it), with Apple's lens strings, an iOS version of the date, exposure from the scene's light
  and `GPSHPositioningError` (feature 36).
- **Screenshots** get no camera EXIF: only the date, offset, iOS version (`Software`) and
  `UserComment = Screenshot`.

`camera` names a body in `prepare.sh`'s `CAMERAS` table (Make, Model), or `body:lens` for a phone,
whose lens entry adds the lens string, aperture and focal lengths. The video keeps its
`creation_time` and location only.

## 7. `/archypix-resolver/info` and versions

```ts
{
  is_resolver: boolean;
  api_url: string;
  version: string;                 // new: crate version + build commit, e.g. "1.0.0 (a1b2c3d)"
  demo?: {                         // new: only on a backend in demo mode
    username: string;
    password: string;
    status: "seeding" | "processing" | "ready" | "failed";
    error?: string;                // when failed
    warnings?: string[];           // e.g. a person left unnamed (§5 step 6)
  };
}
```

- `seeding`: phase `seeding` or `naming`. `processing`: phase `done` and the demo users still have
  pending or processing jobs, or a dirty pipeline. `ready`: done and idle. `failed`: phase `failed`.
- The resolver only adds `version`.
- **Versions in the front:** the resolver's (`/info` of the identity domain, when `is_resolver`),
  the backend's (`{backendUrl}/archypix-resolver/info`, which the backend always answers), and the
  front's own (build-time, from `front/package.json`). Shown in an **About** dialog in the user menu.

## 8. Front

### 8.1 Topology

The demo is its own app instance, deployed beside the real one:

| Host                          | Serves                                                                     |
|:------------------------------|:---------------------------------------------------------------------------|
| `demo.archypix.com`           | the front image with `VITE_GLOBAL_DOMAIN=demo.archypix.com`, a menu link back to the website |
| `demo.archypix.com/archypix-resolver/*` | the demo backend (router above the front's), so discovery on the global domain finds it |
| `demo-back.archypix.com`      | the demo backend: `BACK_DOMAIN=demo-back…`, `GLOBAL_DOMAIN=demo.archypix.com`, standalone |

A standalone backend whose `BACK_DOMAIN` differs from its `GLOBAL_DOMAIN` is the feature 25 case:
`/info` on the global domain answers `is_resolver: false` with `api_url` = the backend's own URL, and
the front logs in there. Identities are `@demo:demo.archypix.com`. Locally: `demo.archypix.test` and
`demo-back.archypix.test` (`front-demo`, `backend-demo` in the dev compose).

### 8.2 Sessions per instance

`archypix_auth` becomes a map keyed by identity domain: `{ sessions: { [instance]: Persisted } }`.
The active session is the one of the instance of the last login (persisted). Only logging in changes
it: editing the login / register instance field does not (that field is remembered per tab). Logging
into another instance adds an entry; it never replaces the first one. An old single-session value is
migrated on load and written back, so the website reads the new shape.

The public website shares the origin, so this shape is a **contract**: the website may read
`sessions[<global domain>].user` (display name only) to show *Open the app* instead of *Log in*. It
never writes the key.

### 8.3 Demo UI

- **Login page:** the normal form, with the username and password prefilled from `/info`'s `demo`
  (unless the visitor already typed something); the visitor clicks *Sign in*.
- **Status bar notice** while logged into a demo instance: *Demo · read-only* · *Photo credits* · the
  menu links (back to the website), in the footer's free middle on desktop and as a thin extra row
  above it on mobile; while `status` is not `ready`, *Demo · refreshing…*. `/info` is polled every
  30 s only until `ready`.
- **Writes:** the `demo_read_only` 403 gets one toast from `api/client.ts` (*This demo is
  read-only*). Write controls stay visible, so the demo and the website screenshots look like the
  real app.

## 9. Website screenshots

The website repo runs `archypix-back` (+ worker with ML models, Postgres, Redis, MinIO) with
`DEMO_FIXTURE_DIR` mounted from a checkout of this repo's `demo/fixture`, polls `/info` until
`ready` (stops on `failed`), signs in with the prefilled demo account, then takes its screenshots. The same
fixture at the same backend version yields the same **names** (the anchors fix them) and, for
the pinned pictures, the same faces; an unpinned picture may still land elsewhere, since ML runs
several jobs concurrently. The script reports `warnings`.

## 10. API & schema

- Migration `demo_seed` (§5).
- `GET /archypix-resolver/info`: `version`, `demo` (§7), on backend and resolver.
- `403 demo_read_only` on any gated route (06 §2).
- No new endpoint.

### 10.1 Deployment notes

- The demo backend's `CORS_ORIGINS` must include `https://demo.archypix.com`, the demo front's origin.
- The demo needs the ML worker with its models: without it nobody is named, the run never leaves
  `naming` before its timeout, and *Kinds* stays empty.
- Login is rate-limited per username (`RATE_LIMIT_LOGIN_MAX`, default 10 per 5 min) and every
  visitor signs in as the demo account: raise it on the demo backend.

## 11. Open questions

1. **The 40 people pictures — done:** generated with `demo/generate-people.sh` (Google's image
   model through Replicate) and checked on a test instance: the people model groups them, side
   views included.
2. **Repository size — decided:** plain git, no LFS. `prepare.sh` resizes to a 1600 px long edge,
   JPEG q80 / HEIC q55 (the largest worker thumbnail is 1000 px): ~0.4 MB per photo, 31 MB for the
   whole fixture.

## 12. Work-breakdown

1. [x] Fixture: `files.tsv`, `prepare.sh`, `manifest.toml`, generated `ATTRIBUTION.md`, people
   generator.
2. [x] `DEMO_FIXTURE_DIR` setting; read-only middleware (no admin bypass; federation and
   registration refused; dry runs read from the body); tests over write families, admins included.
3. [x] `services::users::delete_user` with S3 cleanup (prefix delete); admin delete rebuilt on it.
4. [x] Migration `demo_seed`; `demo_seed` routine (validate, reset, create + `seed_new_user`,
   upload, credits, shares, name with warnings); remote recipients skipped by the announcer in demo
   mode; tests with a tiny fixture, and a test that `/api/worker/*` answers a plain 404 for a job
   whose user was deleted by a reset (the worker logs it, no retry loop).
5. [x] `GIT_SHA` build arg in the back, resolver and front images (CI passes it); `/info`: `version`
   (semver + commit) on both, `demo` on the backend, which now always serves `/info`.
6. [x] Front: sessions per instance (+ migration), demo login prefill, status-bar demo notice,
   read-only toast, About dialog.
7. [~] Deployment: `backend-demo` in the Archypix stack of `infra-nuc-clement` (shared worker,
   Postgres and Redis); the website repo's screenshot setup is still to write.
   Dev stack: `backend-demo` + `worker-demo` + `front-demo` in `docker/docker-compose.dev.yml`.
8. [x] Camera EXIF on every fixture picture (§6.3): the Commons originals' own, else synthesized per set.
9. [x] Face pins in the manifest (§6.1), applied after naming through the face API; manual
   `Favorites` tags. `[trips]` names the four trips (Rome 2018, Kyoto 2019, Iceland 2024, Lisbon
   2026) instead of the geocoder's `{place}_{year}_{month}`.
10. [x] Found while seeding: nothing woke the people model once the ML backlog drained (discovery
    never ran), and a pipeline run lost an invalidation that landed mid-run (a renamed person kept
    its `Person_N` tags). Fixed in `services::ml::wake_readers` and the pipeline's `mark_run`
    (migration `0039_pipeline_dirty_marker`, 03 §E); and MinIO's Content-MD5 on prefix deletes.

11. [x] The demo as a separate instance (§8.1): own front, backend at `demo-back`, the `?domain=`
    override and *Leave demo* removed; prefilled login; the banner moved into the status bar; one
    `copyText` with an `execCommand` fallback for every copy button (plain-http origins).
12. [x] Fixture: English papers; `[tag_display]` per-tag view options, applied after naming.

## 13. Documentation updates

- `01_GENERAL_SPECIFICATIONS.md` — a short *Demo mode* paragraph.
- `02_INFRASTRUCTURE_DESIGN.md` — demo instance topology, `DEMO_FIXTURE_DIR`, the dev-stack services.
- `03_BACKEND_ARCHITECTURE.md` §H — the `DemoSeed` routine; the read-only middleware.
- `05_FRONTEND_ARCHITECTURE.md` §3 — sessions per instance, the demo login prefill and status-bar notice.
- `06_API_REFERENCE.md` — `/info` fields, `demo_read_only`.
- `07_RESOLVER_ARCHITECTURE.md` — `/info` `version`.
- `99_ROADMAP.md` — the demo mode line.
- `03_BACKEND_ARCHITECTURE.md` §E — a mid-run invalidation is not lost; `40` §7.1 — the drain wakes discovery.
