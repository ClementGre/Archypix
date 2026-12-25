# Archypix — Backend

The authoritative per-instance server for Archypix. It owns user accounts, pictures, tags, and shares for one deployment, serves the REST API and
WebDAV, runs the tagging pipeline and background routines, and communicates with other backends through the federation protocol.

For a full overview of the project, see the [root README](https://github.com/ClementGre/Archypix). The architecture and coding
guidelines are in [doc/03_BACKEND_ARCHITECTURE.md](../doc/03_BACKEND_ARCHITECTURE.md).

## Tech stack

| Concern            | Crate                                                                                                          |
|--------------------|----------------------------------------------------------------------------------------------------------------|
| HTTP server        | [Axum](https://github.com/tokio-rs/axum) + [Tokio](https://tokio.rs/)                                          |
| Database           | [SQLx](https://github.com/launchbadge/sqlx) + PostgreSQL with `ltree` and [pgvector](https://github.com/pgvector/pgvector) |
| Cache              | [bb8-redis](https://github.com/djc/bb8) + Redis                                                                |
| Object storage     | [aws-sdk-s3](https://github.com/awslabs/aws-sdk-rust) (any S3-compatible store)                                |
| Auth               | [jsonwebtoken](https://github.com/Keats/jsonwebtoken), [argon2](https://github.com/RustCrypto/password-hashes) |
| Federation HTTP    | [reqwest](https://github.com/seanmonstar/reqwest)                                                              |
| Search text encoder | `archypix-ml` (workspace crate, ONNX Runtime on CPU)                                                          |
| Logs and traces    | [tracing](https://github.com/tokio-rs/tracing), optional OpenTelemetry export                                  |

## Configuration

Copy `.env.example` to `.env`. The file contains minimal configuration. The rest of the configuration can be done through the admin dashboard, or
adding more env variables.

```bash
cp .env.example .env
```

A few key concepts to be aware of:

- **`BACK_DOMAIN`** is the public domain of this specific backend instance (e.g. `backend1.example.com`), used as the JWT audience.
- **`GLOBAL_DOMAIN`** is the shared identity domain that appears in user handles (`@user:example.com`). It can differ from `BACK_DOMAIN`, which is
  common when a reverse proxy forwards `/archypix-resolver/` requests from the public domain to this backend.
- **`USE_RESOLVER`**: set to `true` when multiple backends share the same `GLOBAL_DOMAIN` via a Resolver. Set to `false` for a standalone instance.
- **`JWT_SECRET`, `WORKER_JWT_SECRET`, `RESOLVER_JWT_SECRET`**: at least 24 characters each, or the backend refuses to start
  (`openssl rand -hex 32`).
- **`TRUSTED_PROXIES`**: the reverse proxies whose `X-Forwarded-For` gives the client address used by the rate limits.
- **`FEDERATION_ALLOWED_PRIVATE_NETWORKS`**: private networks where other instances may be contacted; public addresses only by default.
- **`ADMIN_SETUP`**: while the backend has no user, it prints a one-time link at each start that creates the administrator (`auto`). `force` prints
  it even with users, to recover from a lost administrator; `off` never does. `FRONT_URL` is the web app the link opens.

Log level:
```bash
RUST_LOG=info,archypix_back=debug    # default. SQLx query logs appear at the `sqlx=debug` level.
RUST_LOG=info,archypix_back=trace    # verbose: service calls, cache hits
```

## Building

Prerequisites: Rust (stable, edition 2024) via [rustup](https://rustup.rs/), a C++ compiler and the OpenSSL headers, plus a running PostgreSQL
18 or later with pgvector, Redis, and an S3-compatible store.

```bash
# Development, from back/ (reads back/.env)
cargo run

# Release, from the repo root
cargo build --release -p archypix-back
./target/release/archypix-back

# Docker, from the repo root (the build context is the whole workspace)
docker build -f back/Dockerfile --target prod -t archypix-back .
```

To run a full local stack instead, use [`docker/docker-compose.dev.yml`](../docker/docker-compose.dev.yml).

## Database migrations

Migrations in `migrations/` are applied automatically at startup. From `back/`, with `DATABASE_URL` set:

```bash
cargo sqlx migrate run
cargo sqlx migrate add -r --sequential <migration_name>
```

The build checks queries against the cached metadata in `.sqlx/`, so it needs no database. Regenerate it after any SQL change (and `schema.sql`, see
doc/03 §I):

```bash
cargo sqlx prepare -- --tests
```

## Testing

Database tests need a live PostgreSQL with pgvector (SQLx creates an isolated database per test). From the repo root:

```bash
export DATABASE_URL="postgres://archypix:archypix@localhost/archypix_back"
(cd back && cargo sqlx migrate run)

cargo test -p archypix-back --lib                        # unit tests only
cargo test -p archypix-back --test federation            # full federation suite
cargo test -p archypix-back --test federation contract   # end-to-end two-server flows only
```

| Location                   | Kind                | What it covers                                                                     |
|----------------------------|---------------------|------------------------------------------------------------------------------------|
| `src/` (inline)            | Unit                | Pure logic, no database                                                            |
| `tests/repository/`        | DB integration      | Repository functions against a real schema                                         |
| `tests/*.rs`               | Service integration | One file per area: pipeline, hierarchies, WebDAV, sharing, trash, quotas, ML…      |
| `tests/worker_contract.rs` | HTTP contract       | Worker claim → complete/fail cycle                                                 |
| `tests/federation/`        | Federation          | Two real servers end to end, rejected requests, presigning, pulling ML analyses    |

Shared helpers (app state, seeds, in-memory cache and storage, server spawn) live in `tests/common/`.

## Code structure

- `domain/` — pure business types and rules, no I/O
- `repository/` — SQL queries only, no business logic
- `services/` — multi-step workflows with explicit transaction boundaries
- `routines/` — background work: tagging pipeline, smart groups, purge, reconcile, job watchdog…
- `clients/` — outbound HTTP adapters (federation, resolver)
- `infra/` — connectivity primitives (settings, DB, Redis, S3, crypto, rate limits)
- `state.rs` — `AppState`: holds all infra handles, no business logic
- `api/` — HTTP handlers, auth extractors, request/response models, one module per route group below

Layering rules are in doc/03 §B.

## API surface

| Route group        | Base path                      | Auth            |
|--------------------|--------------------------------|-----------------|
| Discovery          | `/archypix-resolver/*`         | None            |
| Auth and public    | `/api/auth/*`, `/api/public/*` | None / user JWT |
| Authenticated      | `/api/authenticated/*`         | User JWT        |
| Admin              | `/api/admin/*`                 | Admin user JWT, or delegation JWT |
| Resolver callbacks | `/api/resolver/*`              | Delegation JWT signed by this backend |
| Federation         | `/api/federation/*`            | Federation JWT  |
| Workers            | `/api/worker/*`                | Worker JWT      |
| WebDAV             | `/webdav/{slug}/*`             | HTTP Basic, one password per hierarchy |

Every endpoint is documented in [doc/06_API_REFERENCE.md](../doc/06_API_REFERENCE.md). `WORKER_JWT_SECRET` must be identical on the backend and all
its workers, which sign their own short-lived tokens with it.

## License

[AGPL-3.0](https://github.com/ClementGre/Archypix/blob/main/LICENSE)
