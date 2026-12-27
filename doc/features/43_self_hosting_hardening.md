# Feature 43: Self-hosting hardening — operator token, client IP, first admin

## 0. Status

**Built.** Three gaps found while writing the v1.0 self-hosting docs (website repo,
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
- **First admin: a one-time setup link** printed by the backend, and registration closed by default
  (§5). It replaces the earlier `create-admin` CLI.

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

`POST /api/resolver-admin/operator-token/rotate` (`AuthAdmin`) `{ current_token }` → `{ token }`, shown
once by the dashboard. `403` when the current token is wrong, counted with the failed logins; `409` when
`RESOLVER_ADMIN_TOKEN` is set (the env would override it at the next start). Sessions are signed with a key
that depends on the stored credential, and a refresh token is stored only for the credential it was asked
with: a rotation or a reset ends all of them, those being opened included.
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
| Operator login failures (resolver) | client IP                          | resolver `RATE_LIMIT_LOGIN_MAX` (10), `RATE_LIMIT_LOGIN_WINDOW_SECS` (300) |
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

## 5. First setup: one-time link, closed registration

Status: **built**. Goal: `docker compose up`, open the link shown in the logs, choose a username and
password, done. No command to run, and nobody can get there first.

### 5.1 Principle

**Admin rights come from holding the token, never from being first.** At boot, while this
backend has **no user at all**, it prints:

```
This server has no account yet. Open this link to create its administrator:

    https://photos.example.com/setup#server=https://api.example.com&token=<43 characters>

It works once. Restarting the server replaces it.
```

- **Token:** 256 random bits. Its SHA-256 is kept **in memory only**, in `AppState`: a new one is drawn at
  each boot, so there is no table, nothing to clean up, and nothing useful in a database dump.
- **In the fragment:** browsers never send it, so it stays out of proxy logs and `Referer`. The page
  removes it from the address bar as soon as it has read it.
- **Printed with `println!`**, once the server listens, not through `tracing`, which may be exported.
- **No expiry.** Whoever reads the server's logs can use it until it is used, and a restart replaces it.
- **Dead** as soon as any user exists on this backend, by any route (the link itself, registration, a
  signup forwarded by the resolver, the admin API), even if already printed. Later boots print nothing.

`ADMIN_SETUP` (env-only): `auto` (default, as above), `force` (also when users exist, §5.6), `off`.

*Why not a printed invite plus "the first account is the admin":* an invite code has 9 characters, can be
previewed publicly, and carries no rights, so "first" would have to grant them, and any other way in
(open registration, an invite, a fleet signup) could win. The link is the same experience with the right
attached to the code.

### 5.2 Claiming (backend)

`POST /api/public/setup` `{ token, username, email, display_name, password }` →
`{ username, global_domain }`. It only creates an account; it never promotes one.

1. The token hash. Wrong → `403`; no token pending → `410`. Nothing else runs before this check: no password
   hashing, no lookup. So there is no rate limit either: the token has 256 bits, and behind an undeclared proxy
   (§4) a shared limit would let any visitor keep the owner out.
2. Unless `force`: a user exists → forget the token, `410`.
3. With a resolver, reserve the username (§5.5).
4. Create the user with `is_admin = true` and the default quota, then the starter pack, as in `register`.
   The registration mode does not apply.
5. Forget the token.

**The "no user" check is atomic with the creation.** Step 2 is only an early exit. `create_user` gains a
`first_user_only` option for this call: its transaction starts with `LOCK TABLE users IN SHARE ROW EXCLUSIVE
MODE`, re-checks that `users` is empty, then inserts. The lock waits for inserts in progress and holds back
new ones until commit, so registration, forwarded signups and the admin API need no change: either they
commit first and the claim gets `410`, or they follow the administrator as ordinary users. The password is
hashed and the resolver called before the lock is taken.

A `tokio::sync::Mutex` around the token, held through steps 1–5, keeps it single-use under `force` too. A
failure other than `410` (name taken, weak password) keeps the token, so the person can retry.

Unless `force`, the token is forgotten as soon as the server sees a user, whichever way the account is created
(`users::welcome`): deleting the accounts later does not revive an old link; a restart prints a new one.

`GET /api/public/registration-info` gains `setup_pending: bool`: a token is pending and there is no user (false
under `force`). It says only that the server is not set up
yet, which gives nothing without the token.

### 5.3 The page (frontend)

`/setup`, public. It reads `server` and `token` from the fragment, shows the server's name, and has:

- **Create the administrator:** the register page's fields, extracted into one shared `AccountFields`
  (same password-manager attributes). Above the button it says where the password goes;
- **a link for a foreign server**, that is not of this web app's default instance (its API, its domain or a subdomain;
  its API is unknown while that instance loads or is down): anyone can craft such a link, so the page shows no form and
  sends that server nothing until the person has typed its address, which the page does not show. Scheme, case and
  trailing slash aside, it must match the link's;
- **no token in the URL:** a field to paste the link or the token, and where to find it;
- **`410`:** *This link no longer works, this server already has an account*, with a link to the login page.

Then it logs in with the returned `global_domain` and opens the gallery. The login and register pages show
*This server is not set up yet. Open the setup link from its logs.* when `setup_pending` is true. Behind a
resolver they do not, since the resolver answers `registration-info` there.

### 5.4 The web app's address

The backend does not know it, since any front can talk to it. In order:

1. `FRONT_URL`, a new optional setting, path prefix included. The compose file sets it from
   `FRONT_DOMAIN`.
2. Else the first `CORS_ORIGINS` entry that is not `*`.
3. Else the message prints the path and token alone: *open `/setup` on your web app and paste this*.

Browser access needs the front's origin in `CORS_ORIGINS` anyway. The page shows the browser error and
that hint when the call is blocked (`InstanceHealthWarning` already tells the two apart).

### 5.5 With a resolver

**Each backend prints its own link; the resolver prints none.** Same endpoint, same page: `server` in the
link names the backend directly, so no placement strategy or registration gate is involved.

- **Username:** the backend reserves the name at the resolver before creating the user (`409` when another
  backend has it), so login resolves at once. If the creation then fails, `MappingReconcile` removes the
  unused mapping. If the resolver is unreachable, the claim fails and the token stays valid.
- **Operator token:** unchanged and separate (§3). It opens the fleet dashboard; a setup link makes an
  admin of one backend.
- **Several backends:** each checks its own users only. One admin on one backend is enough: another
  backend stops offering its link when its first ordinary user arrives, and is then managed from the fleet
  dashboard, where the operator can also make one of its users an admin. `ADMIN_SETUP=off` silences a
  backend that stays empty.

*Rejected:* one link printed by the resolver. It would have to choose a backend, wait for its heartbeat,
relay a password, and learn whether each backend has users, to save the operator a few links.

### 5.6 Recovery

An install with users but no usable admin (never had one, deleted, demoted, or locked out) sets
`ADMIN_SETUP=force`, restarts, opens the link and creates a **new** admin account under a free username.
From the admin page that account can then reset the password of an existing one or make it an admin, and be
deleted afterwards. Unset the variable once done: while it stays `force`, each boot prints a new link and a
warning.

This needs access to the server's environment, which already gives the database.

### 5.7 Demo

With demo mode on, no token is drawn and `setup_pending` is false. The read-only gate refuses the `POST`
anyway.

### 5.8 Registration closed by default

`REGISTRATION_MODE` defaults to **`admin_invite`** on the backend and the resolver: nobody registers until
an admin creates an invite.

**Existing installs keep their behaviour and are told.** Changing the default alone would silently close a
server that relied on it, so:

- a migration writes an explicit `registration_mode = open` override when the server already has users
  (backend: `users`; resolver: `user_mappings`) and no override;
- at boot, if the environment sets the variable, that override row is deleted: it had no effect, and must
  not reopen registration the day the variable is removed;
- while the mode is `open`, every boot logs *Registration is open to anyone*, and the admin settings and
  fleet dashboard show the same notice, with a link to the setting;
- the release notes say it.

A fresh install has no users when the migration runs, so it gets the closed default.

### 5.9 Size and risk

| Part | Size | Risk |
|:-----|:-----|:-----|
| Standalone, backend | ~200 lines + tests | low: one endpoint behind a 256-bit token, existing user creation plus a table lock |
| Standalone, frontend | ~150 lines, one page and `AccountFields` | low |
| With a resolver | ~40 lines + tests | low to medium: the name reservation is the only new cross-service step |
| Closed by default | ~60 lines, two migrations | medium: tests and dev compose rely on `open`, they must set it |

## 6. API & schema

- Resolver: `POST /api/resolver-admin/operator-token/rotate` (§3.2). No schema change
  (`resolver_admin` already has `rotated_at`).
- Backend: `POST /api/public/setup`, `setup_pending` on `GET /api/public/registration-info` (§5). No table;
  one data migration on each service for the registration default (§5.8). `login`, `password` and `register` keep their `429`, now keyed as in
  §4.5.
- Settings: `ADMIN_SETUP` and `FRONT_URL` (back), `REGISTRATION_MODE` now `admin_invite` by default (back +
  resolver), `TRUSTED_PROXIES` (back + resolver), `RATE_LIMIT_LOGIN_USER_MAX` (back),
  `RATE_LIMIT_REGISTER_MAX` / `_WINDOW_SECS` (resolver). `RATE_LIMIT_LOGIN_MAX`'s help text now says
  "failed logins per username and client IP".

## 7. Testing

- Resolver: restart with no env keeps the token; env plaintext/hash replace it only when different;
  rotate (and `409` when env-set); reset subcommand; register limit per client IP.
- `client_ip`: untrusted peer ignores headers; right-most untrusted hop; multiple header lines;
  all-trusted chain; unparsable hop; IPv4-mapped; `/64` bucketing.
- Login: successes never throttle; failures throttle per (user, IP) without locking the same user from
  another IP; the per-user backstop trips.
- Setup: creates an admin; wrong token hashes no password; two concurrent claims give one admin; a claim
  racing a registration and a resolver-forwarded signup never makes an admin after another user; a failed
  claim keeps the token; `410` once a user exists by each route; nothing printed at the next boot; `force`
  with existing users, single-use; `off`; demo prints nothing; the link for each `FRONT_URL` /
  `CORS_ORIGINS` case; with a resolver, a name another backend has is a `409` and creates no user.
- Registration default: fresh database → `admin_invite`; with users → `open`, explicit; with users and the
  variable set → the variable, and no row left.

## 8. Work-breakdown

1. [x] `ensure_seeded` per §3.1 (verify instead of comparing salted hashes; clear refresh on replace).
2. [x] Rotate endpoint + dashboard action (§3.2).
3. [x] `archypix-resolver reset-operator-token` (§3.3); fix the setting's help text.
4. [x] `common`: `client_ip` + `ip_bucket` + `TRUSTED_PROXIES` parsing, unit-tested (§4.2–4.3).
5. [x] Backend `ClientIp` extractor; switch the per-IP limiters to it (§4.4).
6. [x] Login failures-only, two buckets, `Cache` read primitive, `RATE_LIMIT_LOGIN_USER_MAX` (§4.5);
   drop the demo's `RATE_LIMIT_LOGIN_MAX` override.
7. [x] Resolver: `ConnectInfo`, in-memory limiter, register limit + settings (§4.5).
8. [x] Backend, link: `ADMIN_SETUP`, `FRONT_URL` (and in the compose files), token in `AppState`, printed
   only with no user or under `force` (§5.1, 5.4, 5.6, 5.7).
9. [x] Backend, claim: `POST /api/public/setup`, `first_user_only` in `create_user` with the table lock,
   `setup_pending` (§5.2).
10. [x] Backend + resolver: username reservation (§5.5).
11. [x] Backend + resolver: `admin_invite` by default, the two migrations, the boot log; set `open`
    explicitly in test settings and the dev compose (§5.8).
12. [x] Frontend, setup: `AccountFields` shared with the register page, `/setup`, the hint on login and
    register (§5.3).
13. [x] Frontend, notice: *Registration is open to anyone* in the admin settings and the fleet dashboard
    (§5.8).

## 9. Documentation updates

- **This repo:** doc/06 (§4 login/password `429` wording, §5 register; §9 or the resolver pointer for
  the rotate endpoint), doc/07 §C/§E/§G (token lifecycle, rotate endpoint, register limit,
  `TRUSTED_PROXIES`), doc/02 (resolver env vars line), doc/05 §3–4 (`/setup`), README (first administrator, registration default), feature 23 §5.1 (rotation as built), feature 07 §2.2 (client-IP note), feature 42 §10.1
  (no login override needed), doc/99_ROADMAP.
- **Website repo** (`archypix-website/content/docs/self-hosting/`):
    - `quick-start.md`: §4 "make yourself an administrator" → the setup link instead of SQL.
    - `configuration.md`: `ADMIN_SETUP`, `FRONT_URL`, the `REGISTRATION_MODE` default, `TRUSTED_PROXIES`, `RATE_LIMIT_LOGIN_USER_MAX`, login semantics,
      `RESOLVER_ADMIN_TOKEN` lifecycle.
    - `reverse-proxy.md`: set `TRUSTED_PROXIES` to the proxy's address/network; the proxy must set
      `X-Forwarded-For`.
    - `multi-backend.md`: opening a backend that joined a fleet to registrations; getting the operator token (first-start log), rotating, reset subcommand;
      one admin via any backend's setup link, others via the resolver dashboard's Users tab.
    - `operations.md`: locked-out administrator (`ADMIN_SETUP=force`); lost operator token recovery.
