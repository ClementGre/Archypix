# Feature 43: Self-hosting hardening — operator token, client IP, first admin

## 0. Status

**Rate limits and client IP (§4) built**; operator token (§3) and first admin (§5) not started. Three gaps found while writing the v1.0 self-hosting docs (website repo,
`content/docs/self-hosting/`). Each was checked in the code (§1).

## 1. Problems (verified)

### 1.1 The resolver operator token changes on every start

`resolver/src/services/operator.rs::ensure_seeded`, with `RESOLVER_ADMIN_TOKEN` unset, generates a
random token, hashes it with a fresh argon2 salt and compares the hash with the stored one. Two
salted hashes never match, so **every start** prints a new "shown once" token and overwrites the
stored hash: the previous token stops working at each restart.

Related:

- There is **no rotation endpoint**. The setting's help text ("rotatable from the dashboard unless
  env-set") and feature 23 §5.1 describe one that was never built.
- With a plaintext env token, the same salted-hash comparison rewrites the row (and `rotated_at`) on
  every start. Harmless, but it hides real rotations.
- A lost token has no recovery path short of SQL.

### 1.2 Per-IP rate limits see the reverse proxy, not the client

Every per-IP limiter keys on `ConnectInfo<SocketAddr>` (the TCP peer). Nothing in `back`,
`resolver` or `common` reads `X-Forwarded-For` or `Forwarded`. Behind any proxy (the normal
deployment) all clients share one bucket:

| Limiter                    | Where                                              | Key today              | Effect behind a proxy                          |
|----------------------------|----------------------------------------------------|------------------------|------------------------------------------------|
| Registration (standalone)  | `api/user/users.rs::register`                      | peer IP                | `RATE_LIMIT_REGISTER_MAX` (5/h) is **global**  |
| Public-share upload        | `services/shares/public.rs::public_upload_batch`   | peer IP + share        | one bucket per share for all contributors      |
| Federation presign         | `api/federation/handlers.rs::presign_pictures`     | peer IP                | all peers share one bucket (generous default)  |
| Federation message         | `…::message`                                       | JWT peer domain        | unaffected                                     |
| Login + password change    | `services/auth.rs::throttle_password_guess`        | username               | unaffected, but see below                      |

Also:

- The login bucket counts **every** attempt, successful ones included, before verifying the
  password. A shared account (the public demo) trips it on normal use, which is why the demo sets
  `RATE_LIMIT_LOGIN_MAX` to 1000 (`docker-compose.dev.yml`, feature 42 §10.1). And anyone can lock a
  known username out for the window.
- The **resolver's `POST /api/public/register` has no limit at all**. It has no Redis (moka only),
  and its `axum::serve` does not expose `ConnectInfo`.
- IPv6 is keyed per address. One subscriber usually holds a whole /64, so a per-address limit is
  free to evade.

### 1.3 The first admin needs SQL

Every creation path passes `is_admin = false` (standalone `register`, resolver-forwarded
`api/resolver/handlers.rs::create_user`, demo seed). Only `POST /api/admin/users`, itself
admin-only, can set it. The quick start tells the self-hoster to run
`UPDATE users SET is_admin = true …` in `psql`.

With a resolver this already works without SQL: a `ResolverDelegation` token passes `AuthAdmin`
(`middleware/auth_admin.rs`), and the resolver dashboard's per-instance Users tab (the backend
`UsersTab`, proxied) can create or promote admins. The gap is the **standalone** backend.

## 2. Decisions (settled)

- **Operator token: stored hash is the state, env wins, CLI reset.** With `RESOLVER_ADMIN_TOKEN`
  unset, a token is generated only when none is stored, and it survives restarts. When set, it
  replaces the stored hash at start (only if it no longer verifies) and disables rotation, as feature
  23's env-lock rule says. Rotation from the dashboard and a `reset-operator-token` subcommand.
- **Client IP: `TRUSTED_PROXIES` + `X-Forwarded-For` only.** Right-most untrusted hop. Empty by
  default, which means "use the TCP peer", safe when no proxy is configured. RFC 7239 `Forwarded`
  is not read (Traefik, Caddy and nginx all set `X-Forwarded-For`).
- **Login: failures only, two buckets.** Per (username, client IP) at `RATE_LIMIT_LOGIN_MAX`, plus a
  looser per-username backstop against guessing from many addresses. Successful logins cost nothing,
  so the demo override goes away.
- **First admin: a CLI subcommand of the backend binary**, `archypix-back create-admin`. No env
  bootstrap and no "first user is admin".
    - *First registered user* was rejected: on a public instance with open registration, a stranger
      can register before the owner and get admin.
    - *`INITIAL_ADMIN_USERNAME`/`_PASSWORD`* was rejected: it leaves a password in the compose file
      and environment, and "applied once" needs its own state.
    - A self-hoster has a shell on the host, and `docker compose exec back archypix-back …` is one
      line in the quick start. It is the same in every topology, and also serves recovery (every
      admin locked out).

## 3. Operator token (resolver)

### 3.1 Start-up (`ensure_seeded`)

| `RESOLVER_ADMIN_TOKEN` | Stored credential                 | Action                                                  |
|------------------------|-----------------------------------|---------------------------------------------------------|
| unset                  | none                              | generate, store the hash, print it once                 |
| unset                  | present                           | nothing (log "operator token already set")              |
| argon2 hash            | different from stored / none      | store it                                                |
| plaintext              | does not verify / none            | warn (plaintext), store its hash                        |
| set (either form)      | matches (equal hash / verifies)   | nothing                                                 |

Replacing the token (env change, rotation, reset) also clears the refresh token, so existing
dashboard sessions end at their 15-minute session expiry.

### 3.2 Rotation from the dashboard

`POST /api/resolver-admin/operator-token/rotate` (`AuthAdmin`) → `{ token }`, shown once by the
dashboard. `409` when `RESOLVER_ADMIN_TOKEN` is set (the env would override it at the next start).
The response also carries a fresh session, so the operator stays logged in. A small *Rotate operator
token* action on `/admin/resolver`, with the new token in a copy-once dialog.

### 3.3 Lost token

- `archypix-resolver reset-operator-token`: connects to the DB, stores a new hash, clears the
  refresh token, prints the token, exits. Run with
  `docker compose exec resolver archypix-resolver reset-operator-token`. It refuses when
  `RESOLVER_ADMIN_TOKEN` is set, telling the operator to change the env var instead.
- Or set `RESOLVER_ADMIN_TOKEN` and restart (env wins).

The setting's help text and doc/07 §E are corrected to match.

## 4. Client IP behind a proxy

### 4.1 Setting

`TRUSTED_PROXIES` (backend and resolver): a list of IPs or CIDRs, v4 or v6, default empty.
Env-only (core): it is topology, and a wrong value lets clients pick their own IP. An unparsable
entry refuses start-up, and so does a `/0`. A typical compose value is the proxy's container address or
its Docker network (`172.16.0.0/12`). Prefer the address: hops inside a trusted range are skipped, so a
client that reaches the proxy from that range (another container, or Docker's gateway when the proxy sees
it as the source) can forge its address if the proxy appends to `X-Forwarded-For` instead of replacing it.

### 4.2 Resolution (one function in `archypix-common`, used by both services)

`client_ip(peer, headers, trusted) -> IpAddr`:

1. Normalise IPv4-mapped IPv6 (`::ffff:a.b.c.d`) to IPv4, for the peer and every hop.
2. If the peer is not trusted, return it. Headers from an untrusted peer are never read.
3. Otherwise, read every `X-Forwarded-For` header line, in order, as one comma list. Walk it right
   to left, skipping trusted hops. The first untrusted hop is the client.
4. An unparsable hop stops the walk and returns the last trusted address seen (to its right). A
   forged or broken entry then falls back to the proxy's shared bucket, never to a value the client
   chose.
5. If every hop is trusted (or the header is absent), return the left-most hop, else the peer.

Accept bare addresses, plus `[v6]:port` and `v4:port` hop forms for tolerance.

### 4.3 Bucket key

`ip_bucket(ip)`: the IPv4 address, or the **/64 prefix** of an IPv6 address. Every per-IP limiter
keys on it.

### 4.4 Where it is used

- An axum `ClientIp` extractor in `common::client_ip` (reads `ConnectInfo` + headers + `TRUSTED_PROXIES`),
  shared by both services.
- Backend: `register`, `public_view::uploads`, `presign_pictures`, `login` and `change_password`.
- Resolver: `register`; served with `into_make_service_with_connect_info`.

### 4.5 Limiters after this feature

| Limiter                        | Key                                    | Settings                                                     |
|--------------------------------|----------------------------------------|--------------------------------------------------------------|
| Login failures                 | (username, client IP)                  | `RATE_LIMIT_LOGIN_MAX` (10), `RATE_LIMIT_LOGIN_WINDOW_SECS`  |
| Login failures, backstop       | username                               | **new** `RATE_LIMIT_LOGIN_USER_MAX` (100), same window       |
| Share-password failures        | share + client IP; backstop: share     | `RATE_LIMIT_UNLOCK_MAX` (10), `RATE_LIMIT_UNLOCK_SHARE_MAX` (100), same window |
| Registration (standalone back) | client IP                              | `RATE_LIMIT_REGISTER_*` (unchanged)                          |
| Registration (resolver)        | client IP                              | **new** resolver `RATE_LIMIT_REGISTER_*` (5 / 3600 s)        |
| Public-share upload            | share + client IP                      | `PUBLIC_UPLOAD_RATE_*` (unchanged)                           |
| Federation presign             | client IP                              | `FEDERATION_PRESIGN_RATE_*` (unchanged)                      |
| Federation message             | JWT peer domain                        | unchanged                                                    |

- **Login failures only.** Before verifying, read both counters and refuse (`429`) if either is at its
  max. On a failed verify, increment both. Guesses sent together all pass the first read, so the
  counters are checked again after the verify, whatever its outcome: a burst gets no more answers than the
  maximum, only `429`s. The username is hashed in the bucket name. `Cache::get_count` reads what `incr_ex`
  counts. Password change
  shares both buckets, and share passwords go through the same `ratelimit::GuessLimit`.
- **Resolver limiter.** A fixed-window counter in a moka cache with per-entry TTL, in-process (the
  resolver is one process), same fail-safe semantics as `infra::ratelimit::check`. Runtime-editable
  settings, like the backend's.
- The resolver-forwarded `POST /api/resolver/users` stays unthrottled: it is delegation-authenticated,
  and the resolver limits at its edge.

## 5. First admin (backend CLI)

`archypix-back` dispatches on its first argument before starting the server:

- `archypix-back create-admin <username> --email <email> [--display-name <name>]` creates an admin
  through `services::users::create_user(…, is_admin = true, …)` with the default quota, seeds the
  starter pack, and prints a random password (to change from Settings).
- `archypix-back create-admin <username> --promote` sets `is_admin` on an existing local user.
- With no argument, the server starts as today.

The server's state construction in `main.rs` is factored into one function, shared by the server and
the subcommand (starter seeding needs `AppState`). The subcommand starts no routines, server or
resolver registration. In resolver mode it still works on the local instance, and the user is
pushed to the resolver mapping as on any creation. Arguments are parsed by hand (two flags); no
`clap` unless the CLI grows.

Security: it needs shell access to the host or container, which already implies full control
(DB credentials are in the same environment). No network surface is added.

## 6. API & schema

- Resolver: `POST /api/resolver-admin/operator-token/rotate` (§3.2). No schema change
  (`resolver_admin` already has `rotated_at`).
- Backend: no endpoint change. `login`, `password` and `register` keep their `429`, now keyed as in
  §4.5.
- Settings: `TRUSTED_PROXIES` (back + resolver), `RATE_LIMIT_LOGIN_USER_MAX` (back),
  `RATE_LIMIT_REGISTER_MAX` / `_WINDOW_SECS` (resolver). `RATE_LIMIT_LOGIN_MAX`'s help text now says
  "failed logins per username and client IP".

## 7. Testing

- Resolver: restart with no env keeps the token; env plaintext/hash replace it only when different;
  rotate (and `409` when env-set); reset subcommand; register limit per client IP.
- `client_ip`: untrusted peer ignores headers; right-most untrusted hop; multiple header lines;
  all-trusted chain; unparsable hop; IPv4-mapped; `/64` bucketing.
- Login: successes never throttle; failures throttle per (user, IP) without locking the same user from
  another IP; the per-user backstop trips.
- `create-admin`: create, promote, unknown user, duplicate username.

## 8. Work-breakdown

1. [ ] `ensure_seeded` per §3.1 (verify instead of comparing salted hashes; clear refresh on replace).
2. [ ] Rotate endpoint + dashboard action (§3.2).
3. [ ] `archypix-resolver reset-operator-token` (§3.3); fix the setting's help text.
4. [x] `common`: `client_ip` + `ip_bucket` + `TRUSTED_PROXIES` parsing, unit-tested (§4.2–4.3).
5. [x] Backend `ClientIp` extractor; switch the per-IP limiters to it (§4.4).
6. [x] Login failures-only, two buckets, `Cache` read primitive, `RATE_LIMIT_LOGIN_USER_MAX` (§4.5);
   drop the demo's `RATE_LIMIT_LOGIN_MAX` override.
7. [x] Resolver: `ConnectInfo`, in-memory limiter, register limit + settings (§4.5).
8. [ ] Backend `create-admin` subcommand + shared state construction (§5).

## 9. Documentation updates

- **This repo:** doc/06 (§4 login/password `429` wording, §5 register; §9 or the resolver pointer for
  the rotate endpoint), doc/07 §C/§E/§G (token lifecycle, rotate endpoint, register limit,
  `TRUSTED_PROXIES`), doc/02 (resolver env vars line), doc/03 §C if the CLI entry point adds a
  module, feature 23 §5.1 (rotation as built), feature 07 §2.2 (client-IP note), feature 42 §10.1
  (no login override needed), doc/99_ROADMAP.
- **Website repo** (`archypix-website/content/docs/self-hosting/`):
    - `quick-start.md`: §4 "make yourself an administrator" → `create-admin` instead of SQL.
    - `configuration.md`: `TRUSTED_PROXIES`, `RATE_LIMIT_LOGIN_USER_MAX`, login semantics,
      `RESOLVER_ADMIN_TOKEN` lifecycle.
    - `reverse-proxy.md`: set `TRUSTED_PROXIES` to the proxy's address/network; the proxy must set
      `X-Forwarded-For`.
    - `multi-backend.md`: getting the operator token (first-start log), rotating, reset subcommand;
      first admins via the resolver dashboard's Users tab.
    - `operations.md`: the `is_admin` pointer follows the quick start; lost operator token recovery.
