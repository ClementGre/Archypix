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

> Pin a tagged release, and keep your own backups of Postgres and the object store: Archypix does not make them for you.

## Features

A new account starts with a ready-made setup (calendar, trips and places, people, kinds of pictures, a folder tree to sync) that you can change
or remove piece by piece.

- **Tags**: hierarchical paths with names, colours and covers. Renaming one updates every picture, share and automation that uses it. Sensitive
  tags stay blurred or hidden until revealed.
- **Automations**: rules on date, place, camera, people or content, calendar tags, and filing of received pictures under your own tags.
- **Smart groups**: people (face recognition), trips, places, and concepts you describe in words. They learn from your corrections.
- **Search**: by description ("dog on a beach", in many languages), by similarity, or with filters.
- **Browsing and editing**: timeline view, batch edits, metadata written back into the image file, tools to fill in missing dates and locations,
  undo and trash.
- **Folders over WebDAV**: build folder trees from your tags, mount them anywhere, and back up your phone with any WebDAV sync app.
- **Sharing**: share a tag with any `@user:domain`, with new pictures sent automatically, or through a public link with an optional password,
  expiry date and contributions.
- **Web app**: installable, with a mobile layout, and an Android share target.
- **Administration**: any S3-compatible storage, quotas, invitations, an admin dashboard and OpenTelemetry tracing.

Current limits: camera raw files have no preview, metadata edits to videos stay in Archypix, and videos play only in the formats your browser
supports.

### Roadmap

Planned: bulk import (Google Takeout, local folders, shared albums), an iOS background uploader, backup and recovery, managed hosting,
picture editing and video transcoding. The full list is in [doc/99_ROADMAP.md](doc/99_ROADMAP.md).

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

The full guide is at [archypix.com/docs](https://archypix.com/docs). Upgrading an existing install? Read
[doc/UPGRADING.md](doc/UPGRADING.md) first.

### Single backend (recommended)

[`docker-compose.yml`](docker-compose.yml) bundles Postgres (18+, with pgvector), Redis, MinIO, one backend, one worker and the web app. It
expects a Traefik reverse proxy on an external `traefik` Docker network, and four DNS records pointing at your host:

| Variable        | Serves                                                                                              |
|-----------------|-----------------------------------------------------------------------------------------------------|
| `GLOBAL_DOMAIN` | Your identity domain (`@username:GLOBAL_DOMAIN`). Only its `/archypix-resolver` path is used.       |
| `FRONT_DOMAIN`  | The web app.                                                                                        |
| `BACK_DOMAIN`   | The backend API and WebDAV.                                                                         |
| `S3_DOMAIN`     | The object store, which browsers reach directly.                                                    |

```bash
git clone https://github.com/ClementGre/Archypix.git
cd Archypix
cp .env.example .env   # fill in domains, passwords and secrets
docker compose up -d
docker compose logs backend   # prints the link to create your administrator
```

[`.env.example`](.env.example) explains every variable. Set `TRUSTED_PROXIES` to your proxy's address: without it, all visitors share the
same rate limits. Registration starts closed; invite people or open it from the admin dashboard.

Image recognition runs on CPU and downloads about 1.8 GB of models. You can
[turn it off](https://archypix.com/docs/self-hosting/workers-and-ml).

### Multiple backends behind one domain

When one backend is no longer enough, a Resolver can spread users over several of them.
[`docker/docker-compose.prod.yml`](docker/docker-compose.prod.yml) is the setup of `archypix.com`, and the
[multi-backend guide](https://archypix.com/docs/self-hosting/multi-backend) explains how to adapt it.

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
