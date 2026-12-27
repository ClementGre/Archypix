<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="logo/logo-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="logo/logo-light.svg">
    <img alt="Archypix" src="logo/logo-light.svg" width="360">
  </picture>
</p>

<p align="center">
  <strong>Federated, self-hostable photo library</strong> — tag-based organization that largely runs itself, cross-instance sharing, and
  your library as WebDAV folders.
</p>

<p align="center">
  <a href="https://github.com/ClementGre/Archypix/blob/main/LICENSE"><img alt="License: AGPL-3.0" src="https://img.shields.io/badge/License-AGPL%20v3-blue.svg"></a>
  <a href="https://github.com/ClementGre/Archypix/actions/workflows/ci.yml"><img alt="Docker images" src="https://github.com/ClementGre/Archypix/actions/workflows/ci.yml/badge.svg"></a>
  <img alt="Rust" src="https://img.shields.io/badge/Rust-000000?logo=rust&logoColor=white">
  <a href="https://github.com/ClementGre/Archypix/stargazers"><img alt="Stars" src="https://img.shields.io/github/stars/ClementGre/Archypix?style=flat"></a>
</p>

<p align="center">
  <a href="#overview">Overview</a> •
  <a href="#features">Features</a> •
  <a href="#architecture">Architecture</a> •
  <a href="#self-hosting">Self-Hosting</a> •
  <a href="#development">Development</a> •
  <a href="#the-story-of-archypix">Story</a> •
  <a href="#license">License</a>
</p>

---

## Overview

Archypix is a self-hosted, federated photo library. It gives you full ownership of your media while letting you share with users on other
instances, without any central authority.

Instead of albums, Archypix organizes everything around **tags**: hierarchical labels such as `/Photos/Travel/Alps`, assigned by hand, by
rules you write, or by smart groups that recognize people, trips and kinds of pictures. What sets it apart:

- **Everything is a tag.** People, trips, dates and shared albums all end up in the same tag tree, so they can all be browsed, filtered,
  shared and used in rules the same way.
- **Your tags are also folders.** Tags can be turned into virtual folder trees that you mount with any WebDAV client or OS file manager;
  moving a file between folders re-tags the picture.
- **Federated sharing.** Users are identified as `@username:domain`, like an email address, and any instance can share with any other. Shared
  pictures stay on their owner's server.
- **Private by design.** Image recognition runs on your own server, on CPU. No picture is sent to an outside service.

> **Status:** Everything listed under [Features](#features) works in 1.0.0, and what does not exist yet is in the
> [Roadmap](#roadmap). Pin a tagged release, and keep your own backups of Postgres and the object store: Archypix does not make them for
> you. The full specification is in [doc/01_GENERAL_SPECIFICATIONS.md](doc/01_GENERAL_SPECIFICATIONS.md).

## Features

### Ready from the first upload

- A new account comes with a starter setup: a calendar by year, trips and places, people, kinds of pictures (screenshots, documents, receipts…)
  and a folder tree to sync. Every piece can be changed, removed or added back.
- A welcome screen and an optional guided tour; an **Advanced mode** switch reveals the finer settings.
- **Installable web app** (PWA) with a mobile layout and swipe navigation. On Android, photos can be sent to it from the system share sheet.

### Tags

Hierarchical paths (`/Photos/Travel/Alps`), set by hand or automatically. A tag implies its parents.

- Display names, colours, covers and custom ordering.
- Drag pictures onto a tag to assign it.
- Renaming a tag updates every picture, share, automation and folder tree that uses it.
- **Sensitive** tags blur, redact or hide their pictures on screen until revealed (a curtain against prying eyes, not access control).

### Automations

Services that tag for you, re-run only on the affected pictures at every upload, edit or received share.

- **Rules**: AND/OR/NOT conditions on date, map zone, country or city, camera, file, people (optionally only those large enough in the picture), and what the picture shows.
- **Calendar**: one date tag per picture (year, season, month…), with custom periods on top.
- **Shared-album filing**: put received pictures under your own tags.

### Smart groups and search

Groups learned from the pictures themselves. They produce ordinary tags, and correcting a tag teaches the group.

- **People**: faces are grouped into people for you to name, merge, or link to an `@user:domain`. A view can leave out people who are
  tiny in the background. Can be turned off per user or for the whole
  instance.
- **Kinds**: describe a concept in words (screenshot, receipt, mountains…) and matching pictures are tagged; it learns from your corrections.
- **Trips and places**: trips and frequent places are detected from dates and GPS, and named with an offline gazetteer (GeoNames).
- **Search by description** ("dog on a beach", in many languages), and *More like this* from any picture.

### Browsing and editing

- **Timeline view**: any tag, grouped by date, with its subtags as expandable blocks.
- **Filters and sorts**: pictures missing GPS or a date, pictures nearest to another in time or place.
- **Metadata editing**, written back into the image file itself, including camera raw files and HEIC orientation. Edits to videos stay in Archypix.
- **Batch editing** of tags, metadata and trash, with a preview before applying.
- **Fix tools** for missing locations and dates, with suggestions interpolated from neighbouring pictures and an accuracy radius for approximate
  locations.
- Inline video and audio playback, for the formats your browser can play.
- Trash with configurable retention.

Camera raw files are stored with their metadata, but have no preview yet.

### Folder hierarchies and WebDAV

Virtual folder trees built from your tags, mountable in any WebDAV client or file manager.

- Mirror a tag and its subtags, add folders filtered by tags, collapse or exclude branches, use inbox folders that tag whatever is dropped in.
- Uploads, moves and deletes become tag changes; a safe-delete mode protects against overzealous sync clients.
- **Phone backup** with any WebDAV sync app. The starter *Library* tree lists each picture once, so a sync never downloads duplicates.
- Each tree has its own address and password, and can be read-only as a whole or folder by folder.

### Sharing

Federated: every instance is a peer, no central server required.

- Share a tag with any `@user:domain`; files stay on the owner's server.
- New pictures are sent automatically; shares can be re-shared, shared back, and revoked anytime.
- Recipients are warned before the owner deletes a picture and can keep their own copy; duplicates across shares show once.
- Recipients can override metadata for themselves or, if allowed, edit it for everyone.
- A **creator** credit, distinct from the owner, follows pictures across shares.
- **Public links**: view-only or full-quality, with an optional password, expiry date and anonymous contributions. Visitors with an account can
  turn a full-quality link into a regular share.

### Storage and administration

- Any S3-compatible store, with direct browser uploads/downloads; files you already have are detected before uploading.
- Storage quotas per user.
- Optional versioning: keep the original of an edited picture, or also every file overwritten over WebDAV.
- Registration by administrator invitation by default; it can be opened to invitations from any user, or to everyone.
- Limits on failed logins, registrations and public uploads.
- Admin dashboard: users, jobs, background routines, rate limits, and most settings editable without a restart.
- Fleet dashboard for multi-backend deployments.
- OpenTelemetry tracing.

### Roadmap

Not yet implemented, full detail in [doc/99_ROADMAP.md](doc/99_ROADMAP.md):

- **Bulk library import** — Google Takeout and local folders.
- **External shared-album import** — one-time import from Google Photos and iCloud shared albums.
- **iOS background uploader** — reliable camera-roll backup on iPhone.
- **Backup & recovery** — object replication, Postgres point-in-time recovery.
- **Managed hosting** — an instance run for you, if you don't want to host your own.
- **Versions UI** — browsing and restoring previous versions of a picture.
- **Metadata edit history** — a per-picture revision log for review and undo.
- **Advanced WebDAV** — directory-level move/copy, real locking, hiding sensitive pictures.
- **Visual picture editing** — crop, brightness/contrast, resize.
- **Video transcoding & HLS** — adaptive streaming beyond today's direct playback.
- **Time zones & GPX import** — know each photo's capture time zone, and geotag photos from a recorded GPS track.

## Architecture

Single backend:

```mermaid
graph TB
    client(["Web app / WebDAV client"])
    back["Backend<br>example.com"]
    worker["Worker(s)"]
    storage[("• Postgres<br>• Redis<br>• S3")]
    client -->|" REST / WebDAV "| back
    client -->|" Presigned up/downloads "| storage
    back --- storage
    worker -->|" • Polls jobs<br>• Submits results "| back
```

Several backends behind one domain:

```mermaid
graph TB
    client(["Web app / WebDAV client"])
    resolver["Resolver<br>example.com"]
    backA["Backend A<br>b1.example.com"]
    backB["Backend B<br>b2.example.com"]
    worker["Worker(s)"]
    storageA[("Storage A")]
    storageB[("Storage B")]
    client -->|Resolve| resolver
    client -->|" REST / WebDAV "| backA
    client -->|" REST / WebDAV "| backB
    backA --- storageA
    backB --- storageB
    backA <-->|Federation| backB
    backA -->|" • self-register<br>• resolve "| resolver
    backB -->|" • self-register<br>• resolve "| resolver
    worker -->|" • Polls jobs<br>• Submits results "| backA
    worker -->|" • Polls jobs<br>• Submits results "| backB
```

Instances on different domains federate the same way backends A and B do.

| Component                                                                 | Role                                                                                                                                                                                                |
|---------------------------------------------------------------------------|-----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------|
| [**Backend**](https://github.com/ClementGre/Archypix/tree/main/back)      | Rust (Axum) server. Authoritative for its users' pictures, tags, shares and settings. Serves the REST API and WebDAV, runs the tagging pipeline and background routines, and owns the job queue. |
| [**Worker**](https://github.com/ClementGre/Archypix/tree/main/worker)     | Stateless Rust process polling backends for jobs: thumbnails, metadata extraction, BlurHash, file hashing (images and videos), image recognition, and writing metadata edits into files. Never touches the database. |
| [**Resolver**](https://github.com/ClementGre/Archypix/tree/main/resolver) | Optional. Maps `@username:domain` to the backend that owns the user, places new registrations on a backend (least-loaded, round-robin…), and serves the fleet admin dashboard.                     |
| [**Frontend**](https://github.com/ClementGre/Archypix/tree/main/front)    | Static React single-page app. Finds the user's backend through the resolution endpoint, then talks to it directly, so one frontend can serve users of any instance that allows it in CORS. |

A lone backend answers the resolution endpoints itself, so the Resolver is only needed once you run more than one backend behind the same domain.

## Self-Hosting

Archypix is deployed with Docker Compose, using the images CI publishes to `ghcr.io/clementgre/archypix-{back,worker,resolver,front}`. Every
instance needs Postgres, Redis and an S3-compatible object store, plus a reverse proxy for TLS and routing (Traefik in the examples).

Postgres must be version 18 or later, with the [pgvector](https://github.com/pgvector/pgvector) extension (the Resolver's needs no
extension): the composes use `pgvector/pgvector:0.8.2-pg18-trixie`
(`postgres:18-trixie` + pgvector). An existing `postgres:18`/`18-trixie` server can swap to it and restart; one coming from `postgres:18-alpine`
must run `REINDEX DATABASE <db>;` once per database (the text collation changes from musl to glibc).

### Single backend (recommended)

The simplest setup, and the right starting point for almost everyone: [`docker-compose.yml`](docker-compose.yml) at the repo root bundles
Postgres, Redis, MinIO, one backend, one worker and the frontend into a single stack. No Resolver is needed.

Upgrading an existing install? Read [doc/UPGRADING.md](doc/UPGRADING.md) first.

It expects an existing Traefik reverse proxy on an external `traefik` Docker network, and four DNS records pointing at your host:

| Variable        | Serves                                                                                                                                                                                                  |
|-----------------|---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------|
| `GLOBAL_DOMAIN` | Your identity domain: users are `@username:GLOBAL_DOMAIN`. Only the `/archypix-resolver` path is forwarded to the backend, so the rest of the domain stays free for a website.                          |
| `FRONT_DOMAIN`  | The web app.                                                                                                                                                                                            |
| `BACK_DOMAIN`   | The backend API and WebDAV. Can equal `GLOBAL_DOMAIN`, but a separate subdomain keeps your identity domain clean.                                                                                       |
| `S3_DOMAIN`     | MinIO. Browsers upload and download files directly from object storage, so it must be publicly reachable.                                                                                              |

```bash
git clone https://github.com/ClementGre/Archypix.git
cd Archypix
cp .env.example .env   # fill in domains, passwords and secrets
docker compose up -d
```

In `.env`, also check:

- **Secrets**: generate each with `openssl rand -hex 32`. The backend refuses to start with one shorter than 24 characters.
- **`TRUSTED_PROXIES`**: the address or network of your reverse proxy (`docker network inspect traefik`). Without it, all visitors share the
  same limits, such as 5 registrations per hour.
- **`FEDERATION_ALLOWED_PRIVATE_NETWORKS`**: only if another instance, or your own domain, resolves to a private address (LAN, split DNS).
  Those are refused by default.
- **`S3_BUCKET` and `S3_BUCKET_STAGING`**: the bucket of all files, and the one of uploads in progress, both created at the first start.
  Choose the names before the first upload.

Set `TAG` to a release (e.g. `1.0.0`) rather than `main` for reproducible deployments. To use an external S3 provider instead of the
bundled MinIO, follow the comments on the `minio` service in `docker-compose.yml`.

**Bucket CORS.** Browsers upload to the storage and download originals from it directly, so the buckets themselves must allow the web app's
origin; `CORS_ORIGINS` only covers the API. MinIO allows any origin by default, many hosted providers none until you add a rule, in their
console or with `aws s3api put-bucket-cors` (which replaces the existing rules). `S3_BUCKET` (`S3_BUCKET_PICTURES` on an older server with
six buckets) needs `GET` and `HEAD`, `S3_BUCKET_STAGING` needs `PUT`, with all request headers allowed:

```json
{"CORSRules": [{"AllowedOrigins": ["*"], "AllowedMethods": ["GET", "PUT", "HEAD"], "AllowedHeaders": ["*"], "MaxAgeSeconds": 3600}]}
```

`"*"` is safe here, as every URL is signed and temporary, and people on other instances download what you share from their own web app's
origin. Without the rule, uploads fail and originals open in a new tab, under an internal name, instead of being saved.

**First administrator.** While it has no account, the backend prints a setup link in its logs at each start. Open it to create your administrator:

```bash
docker compose logs backend
```

Registration is then **closed**: invite people from the admin dashboard, or open registration there. If you lose your administrator, set
`ADMIN_SETUP: force` on the `backend` service and restart it for a new link, then remove the variable.

**Image recognition.** The worker (on first start) and the backend (on first use) download their models from Hugging Face into the `ml_models`
volume, about 1.8 GB in total. To run without it, set `ML_ENABLED: "false"` on the `worker` service and turn `ml_enabled` off in the admin
dashboard: people and kinds are then not recognized, and search by description finds nothing.

**Using another web app.** Your server does not depend on `archypix.com`, which is an instance like any other. The web app is only a client:
any copy of it can open your server, once its origin is in `CORS_ORIGINS`. To use the one at <https://archypix.com/app> instead of running yours:

1. Remove the `front` service, and set `CORS_ORIGINS=https://archypix.com` in `.env` (an origin has no path).
2. On the `backend` service, set `FRONT_URL: https://archypix.com/app`, so that the setup link opens there.
3. On its login page, click the instance next to your username and enter your `GLOBAL_DOMAIN`.

See [`.env.example`](.env.example) for every variable, and [doc/02_INFRASTRUCTURE_DESIGN.md](doc/02_INFRASTRUCTURE_DESIGN.md) for what each
component does.

### Multiple backends behind one domain

Once a single backend's resources become the limit, put a Resolver in front of several backends sharing one public domain
(`@user:example.com` resolves to whichever backend owns that user). [`docker/docker-compose.prod.yml`](docker/docker-compose.prod.yml) is a
worked example, used by the `archypix.com` instance: a resolver, two backends, a shared worker and a frontend behind Traefik, with external
Postgres/Redis/Traefik networks and MinIO. Adapt its environment variables and Traefik labels to your own domains and secrets.

- **Secrets**: `RESOLVER_JWT_SECRET` is the same on the resolver and all backends; give each backend its own `JWT_SECRET`.
- **Buckets**: each backend has its own `S3_BUCKET` and `S3_BUCKET_STAGING`. The example has six buckets per backend because it is older than
  `S3_BUCKET`; don't copy them.
- **Administrator**: open the setup link of any one backend. Its account administers that backend only.
- **Fleet dashboard**: `/admin/resolver` in the web app, opened with the operator token the resolver prints once, at its first start. You can
  replace it there. If you lose it, run `docker compose exec resolver archypix-resolver reset-operator-token`.
- **Adding a backend**: it gets no new accounts until you turn on *Accepting registrations* for it on the fleet dashboard.

## Development

[`docker/docker-compose.dev.yml`](docker/docker-compose.dev.yml) runs a local federation from source: a resolver with two backends on
`archypix.test`, a standalone third backend on `solo.archypix.test`, workers, Postgres, Redis, MinIO and Jaeger. Add the
[`docker/hosts`](docker/hosts) entries to `/etc/hosts`, then:

```bash
docker compose -f docker/docker-compose.dev.yml up --build
```

Run the frontend with `pnpm install && pnpm dev` in [`front/`](front) (Node 24+; its `.env.example` targets `archypix.test`). A Nix flake
provides the Rust toolchain and native libraries (`nix develop`), but not Node.

The stack also starts a read-only demo instance on `demo.archypix.test`, filled from [`demo/fixture`](demo/fixture).

The [`doc/`](doc) folder holds the specification (`01`), the infrastructure (`02`) and per-component architecture docs (`03`–`07`, including the
full API reference), the roadmap (`99`), and one design document per feature in [`doc/features/`](doc/features).

## The Story of Archypix

### December 2022 — PicturesManager

The project started as [**PicturesManager**](https://github.com/ClementGre/PicturesManager), a desktop photo manager built
with [Tauri](https://tauri.app/). The stack was unusual by choice: a Rust backend coupled with a Rust [WebAssembly](https://webassembly.org/) frontend
written in [Yew](https://yew.rs/), fast, safe, and entirely in one language. The core idea was already there: automatic grouping rules to organize
pictures without manual effort.

### March 2024 — PMCloud

[**PMCloud**](https://github.com/ClementGre/PMCloud) moved the project to the cloud. The desktop shell was dropped in favor of
a [Vue.js](https://vuejs.org/) web frontend backed by a [Rocket](https://rocket.rs/) API and [Diesel](https://diesel.rs/) ORM. The signature feature
of this iteration was shared groups: multiple users could collaborate on the same event's pictures while each keeping their own automatic grouping
rules applied on top.

### January 2025 — Archypix (first generation)

The project was rebranded as **Archypix** — *Archy* for the structured, architectural way it lets you organize your library, *pix* for pictures. The
technology stack was carried forward and the codebase underwent a major
refactoring ([back](https://github.com/ClementGre/old-archypix-app-back) / [front](https://github.com/ClementGre/old-archypix-app-front)), laying
groundwork for the ambitions of the next phase.

### January 2026 — Archypix (current, from scratch)

Development restarted from a blank slate with an entirely new specification and a new stack: Rust ([Axum](https://github.com/tokio-rs/axum),
[SQLx](https://github.com/launchbadge/sqlx)) on the server and [React](https://react.dev/) on the client. The central breakthrough: Archypix became
**decentralized**. Instances are peers — any instance can share with any other, world-wide, without a central registry. A single public domain can
host multiple backend instances for scaling or migration, and completely independent domains federate natively. The tagging model was redesigned
around hierarchical paths and automated pipelines, and hierarchies were introduced as the primary way to browse and sync the library.

This is the Archypix we are building today, and there is a lot left to implement. Contributions and ideas are very welcome.

## License

Archypix is released under the [GNU Affero General Public License v3.0](https://github.com/ClementGre/Archypix/blob/main/LICENSE).

In short: you are free to use, modify, and distribute Archypix, but any modified version you run as a network service must also be made available
under the same license.
