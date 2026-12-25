# Archypix — Resolver

The Resolver is the lightweight service that sits in front of several Archypix backends sharing the same public identity domain. It maps
`@username:domain` handles to the backend that owns the account, places new registrations on a backend, and serves the fleet admin dashboard.

For a full overview of the project, see the [root README](https://github.com/ClementGre/Archypix). The architecture and every
endpoint are in [doc/07_RESOLVER_ARCHITECTURE.md](../doc/07_RESOLVER_ARCHITECTURE.md).

## Role in the architecture

```mermaid
graph LR
    client(["Client"])
    resolver["Resolver"]
    backA["Backend A"]
    backB["Backend B"]
    client -->|" GET /archypix-resolver/resolve "| resolver
    client -->|" POST /archypix-resolver/api/public/register "| resolver
    backA -->|" self-register, heartbeat "| resolver
    backB -->|" self-register, heartbeat "| resolver
    resolver -->|" create user, admin proxy "| backA
```

The Resolver is only needed when multiple backends share the same `GLOBAL_DOMAIN`. A single standalone backend can answer its own
`/archypix-resolver/resolve` endpoint directly (set `USE_RESOLVER=false`).

Everything is served under one prefix, `/archypix-resolver/`, so a reverse proxy needs a single rule on the identity domain and the rest of the
domain stays free. Only `/health` also answers at the root.

- **Resolution** is answered from an in-process TTL cache before hitting the database.
- **Registration** follows the fleet's mode (open, invite, admin invite) and places each user by strategy: least users, pictures or storage,
  round-robin, or a fixed backend.
- **Fleet dashboard**, in the web app at `/admin/resolver`: backend health, users, invites, settings and routines, across all backends. It is opened
  with the operator token: `RESOLVER_ADMIN_TOKEN`, or the one printed in the logs at the first start. It can be replaced from the dashboard; if it
  is lost, run `archypix-resolver reset-operator-token` in the container for a new one. Both need `RESOLVER_ADMIN_TOKEN` unset.
- **A backend that joins a fleet** gets no new accounts until *Accepting registrations* is turned on for it in the dashboard; the first one gets them at
  once.

## Tech stack

Rust, [Axum](https://github.com/tokio-rs/axum), [SQLx](https://github.com/launchbadge/sqlx) + PostgreSQL, [Moka](https://github.com/moka-rs/moka)
cache, [jsonwebtoken](https://github.com/Keats/jsonwebtoken).

## Configuration

```bash
cp .env.example .env
```

`.env.example` lists the env-only variables. `DB_HOST`, `GLOBAL_DOMAIN` and `RESOLVER_JWT_SECRET` are mandatory, and `CORS_ORIGINS` must list the web
app's origin for browsers to register or open the dashboard. Everything else (registration, placement, routine intervals, CORS) can be edited in the
dashboard; setting its env var locks the field. Registration is by admin invite by default. Behind a reverse proxy, set `TRUSTED_PROXIES` to its
address, or all visitors share the same registration limit.

Secrets need at least 24 characters (`openssl rand -hex 32`), or the resolver refuses to start.

`RESOLVER_JWT_SECRET` must be set to the same value on every backend that registers with this resolver. It lets a backend join; each one then signs its
requests with a key derived from its own `JWT_SECRET`, which the resolver remembers. After changing a backend's `JWT_SECRET`, use *Forget key* on the
fleet dashboard and restart that backend. When upgrading, upgrade the resolver first.

Log level:

```bash
RUST_LOG=info,archypix_resolver=debug    # default
RUST_LOG=info,archypix_resolver=trace    # verbose: cache and DB hits
```

## Building

Prerequisites: Rust (stable, edition 2024) via [rustup](https://rustup.rs/) and PostgreSQL.

```bash
# Development, from resolver/ (reads resolver/.env)
cargo run

# Release, from the repo root
cargo build --release -p archypix-resolver
./target/release/archypix-resolver

# Docker, from the repo root (the build context is the whole workspace)
docker build -f resolver/Dockerfile --target prod -t archypix-resolver .
docker run -p 8080:80 --env-file resolver/.env archypix-resolver
```

## License

[AGPL-3.0](https://github.com/ClementGre/Archypix/blob/main/LICENSE)
