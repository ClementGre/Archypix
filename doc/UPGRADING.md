# Upgrading from 0.3.0 to 1.0.0

For existing installs. Coming from an older release, first give Postgres the pgvector extension: swap a `postgres:18` or
`18-trixie` image for `pgvector/pgvector:0.8.2-pg18-trixie` and restart. From `postgres:18-alpine`, also run
`REINDEX DATABASE <db>;` once per database (the text collation changes from musl to glibc).

## 1. Before you start

- **Back up Postgres**: each backend's database and the resolver's. Migrations run by themselves at the next start, and
  an older image refuses a migrated database.
- **Check the Postgres version**: 18 or later, or the backend refuses to start.
- **Check your secrets.** The backend and the resolver refuse to start when one is empty, shorter than 24 characters or
  still an example value (`change-me`…). Generate a new one with `openssl rand -hex 32`.

| Secret                 | Where to change it                                           | What changing it does                                       |
|------------------------|--------------------------------------------------------------|-------------------------------------------------------------|
| `JWT_SECRET`           | One backend                                                  | See below                                                   |
| `WORKER_JWT_SECRET`    | The backends and their workers, together                     | Nothing else                                                |
| `RESOLVER_JWT_SECRET`  | The resolver and all its backends, together                  | Nothing else                                                |
| `RESOLVER_ADMIN_TOKEN` | The resolver. An argon2 hash is accepted whatever its length | Dashboard sessions end                                      |

Keep `JWT_SECRET` if it is long enough. Changing it has these effects:

- **WebDAV passwords stop working.** Opening the WebDAV settings of a hierarchy issues a new one, to enter again in each app.
- Other instances get a new access token at their next request; those still on 0.3.0 can be refused for up to a day.
- Visitors of a password-protected public link enter its password again. Users stay signed in.
- Behind a resolver, change it now, before the backend first starts on the new version. Later, the resolver refuses the
  backend until you use *Forget key* on the fleet dashboard and restart it.

## 2. New settings

Update `docker-compose.yml` (`git pull`), or add these to the `backend` service of your own file:

| Variable                              | When you need it                                                                                                                                                                                                                       |
|---------------------------------------|----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------|
| `TRUSTED_PROXIES`                     | Behind a reverse proxy, on the backends and the resolver: its address or network (`docker network inspect traefik`). The proxy must send `X-Forwarded-For`. Left empty, all visitors share the per-address limits, such as 5 registrations per hour. |
| `FEDERATION_ALLOWED_PRIVATE_NETWORKS` | Another instance, its storage or your own domain resolves to a private address (LAN, split DNS, Docker). These are now refused, with "not a public address" in the logs.                                                                 |
| `FRONT_URL`                           | Optional. Address of the web app, for the setup link of a new administrator.                                                                                                                                                             |

Requests to other instances also ignore `HTTP_PROXY` and `HTTPS_PROXY`.

MinIO no longer publishes `minio/minio`, so pulling it fails. In your own compose file, replace it with
`pgsty/minio:RELEASE.2026-08-04T00-00-00Z`, a maintained fork that keeps the same settings and data folder. Back up the MinIO volume first.

## 3. Upgrade

Set `TAG=1.0.0` in `.env` if you pin a release.

With the single-backend stack, everything goes at once:

```bash
docker compose pull
docker compose up -d
```

Otherwise, in this order:

1. The **resolver**. Backends still on 0.3.0 keep working with it.
2. The **backends and their workers**, together.
3. The **web app**. Until then, uploads to password-protected public links fail. Open tabs need a reload.

Do not go back to 0.3.0 on a single backend of a fleet: once upgraded, the resolver only accepts its signed requests.

Afterwards, open *Admin → Jobs → Edits that never reached the photo file*. Earlier versions could mark a metadata edit as written
when it was not: the panel lists these pictures, and *Write to the files* writes the library's values into them.

Then, on each backend, open *Admin → Jobs → Possibly incomplete photos* and start the scan. It looks through the photos you already
have for JPEGs whose end is missing, for instance after an interrupted copy; new ones are checked as they arrive. The scan runs in the
background, at about three photos per second, only reads the files, and resumes after a restart. The panel shows its progress and the
counts per user, and owners find their photos with *Metadata → Possibly incomplete* in the gallery. A script can start it with
`POST /api/admin/pictures/incomplete-scan/start` instead.

## 4. What changes

- **Login limits** count failures only: 10 per username and address (`RATE_LIMIT_LOGIN_MAX`) and 100 per username
  (`RATE_LIMIT_LOGIN_USER_MAX`) in 5 minutes. Passwords of public links have the same limits (`RATE_LIMIT_UNLOCK_*`).
- **New passwords of public links** need 8 characters.
- **Upload size** is required: a script calling the upload API must send `size`.
- **The operator token** of the resolver no longer changes at each start. Without `RESOLVER_ADMIN_TOKEN`, the last one printed
  stays valid. If you lost it: `docker compose exec resolver archypix-resolver reset-operator-token`.
- **A backend that joins a fleet** gets no new accounts until you turn on *Accepting registrations* for it on the fleet dashboard.

## 5. What does not change

- **Your storage buckets.** New servers use one bucket (`S3_BUCKET`) and a staging one; a server with six buckets keeps them,
  and there is no automatic move. Do not add `S3_BUCKET` to your `.env`: the backend would refuse to start, as your pictures are not in it.
- **Registration stays open** if it was and the server has users: only new servers start closed. The admin dashboard and the logs
  now say when it is open.
- Administrators keep their rights, and no setup link is printed. To recover from a lost administrator, set
  `ADMIN_SETUP: force` on the backend, restart it, open the link from its logs, then remove the variable.
- Backends already in a fleet keep receiving new accounts as before.
- Existing passwords, shares and public links.
