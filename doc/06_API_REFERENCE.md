# API Reference

Primary source of truth for frontend development. See `03_BACKEND_ARCHITECTURE.md §F` for JWT and federation auth conventions.

---

## 1. Route Groups

| Prefix                                | Auth type                   | Notes                                                                |
|---------------------------------------|-----------------------------|----------------------------------------------------------------------|
| `/api/auth/*`                         | None / User JWT             | Login, refresh, logout, me                                           |
| `/api/public/*`                       | None                        | Registration (standalone mode), public profiles                      |
| `/api/authenticated/*`                | User JWT                    | All regular user actions                                             |
| `/api/admin/*`                        | User JWT + `is_admin=true`  | Admin panel                                                          |
| `/api/worker/*`                       | Worker JWT                  | Worker-facing only, not called by frontend                           |
| `/api/federation/*`                   | Federation JWT              | Server-to-server only, not called by frontend                        |
| `/api/resolver/*`                     | Resolver JWT                | Resolver-facing only, not called by frontend                         |
| `/archypix-resolver/info` `…/resolve` | None                        | Bootstrap discovery + identity resolution (feature 25)               |
| `/webdav/{slug}/*`                    | Per-hierarchy token (Basic) | WebDAV mount of a hierarchy; external sync clients, not the frontend |

---

## 2. Authentication

Login returns `{ access_token, refresh_token }`. Attach to requests as `Authorization: Bearer <access_token>`. On 401, call `POST /api/auth/refresh`
once; if that also fails, redirect to `/login`. Both tokens are stored in `localStorage`.

**Demo mode** (feature 42 §4): on a demo instance every request that writes — any non-`GET`/`HEAD`/
`OPTIONS`/`PROPFIND` outside login/refresh/logout, `POST /authenticated/pictures/aggregate`, the
public-share `unlock`/`aggregate`, `/worker/*` and `"dry_run": true` bodies — is refused with
`403 { "error": "demo_read_only" }`, for admins too. That includes registration, every
`/federation/*` route and WebDAV writes.

```ts
interface JwtClaims {
    sub: string;        // username
    uid: string;        // user UUID
    is_admin: boolean;
    instance: string;   // global domain of the issuing instance
    token_type: "user" | "resolver" | "federation" | "worker";
    aud: string;        // backend domain of the verifying instance
    iss: string;        // backend domain of the signing instance
    exp: number;        // Unix seconds
    iat: number;
    jti: string;        // unique token ID
}
```

---

## 3. Wire Format Conventions

**Tag paths** — dot-separated ltree form on the wire (`Photos.Travel.Alps`; display form is `/Photos/Travel/Alps`). Label chars: `[A-Za-z0-9_]`. `@`→
`_AT_`, `.`→`_DOT_` within a label. The `TagPath` helper in `src/lib/utils.ts` converts between forms. All tag fields in requests/responses use wire
form.

**Protected prefix** — `SharedToMe` is reserved; the API rejects tags starting with it. Use `allow_protected = false` in `TagPath` for manual user
input.

**Datetimes** — ISO 8601 / RFC3339 in UTC. EXIF `captured_at` may arrive as `YYYY:MM:DD HH:MM:SS` — the backend normalizes it.

**IDs** — UUID v4 strings.

---

## 4. Auth Endpoints

### `POST /api/auth/login`

**Auth:** None

**Request:**

```ts
{
    username: string;
    password: string;
}
```

**Response `200`:**

```ts
{
    access_token: string;
    refresh_token: string;
}
```

**Errors:** `401` on invalid credentials (timing-equalized — the response does not reveal whether
the username exists). `429` when too many logins failed for this username from the same client address
(`RATE_LIMIT_LOGIN_MAX`), or from all addresses together (`RATE_LIMIT_LOGIN_USER_MAX`), within
`RATE_LIMIT_LOGIN_WINDOW_SECS` — the right password included, and whether or not the username exists.
Successful logins are not counted.

**Client address.** Every per-IP limit uses the TCP peer or, when the peer is in `TRUSTED_PROXIES`, the
right-most untrusted hop of `X-Forwarded-For`; IPv6 clients are grouped by /64 (feature 43 §4).

---

### `POST /api/auth/refresh`

**Auth:** None

**Request:**

```ts
{
    refresh_token: string;
}
```

**Response `200`:**

```ts
{
    access_token: string;
    refresh_token: string;
}
```

---

### `POST /api/auth/logout`

**Auth:** User JWT

**Request:**

```ts
{
    refresh_token ? : string;  // if provided, also invalidates that refresh token
}
```

**Response `200`:**

```ts
{
    logged_out: true
}
```

---

### `GET /api/auth/me`

**Auth:** User JWT

**Response `200`:**

```ts
{
    id: string;            // UUID
    username: string;
    email: string;
    display_name: string;
    is_admin: boolean;
}
```

---

## 5. Public Endpoints

### `POST /api/public/register`

Register a new user. This is the **single registration path the frontend uses** regardless of topology: a standalone backend (`USE_RESOLVER=false`)
serves it directly, and the resolver exposes the same path on its registration handler (picks a backend and forwards). On a backend running behind a
resolver (`USE_RESOLVER=true`) this route returns 400 — but the frontend targets the *global domain*, which is the resolver in that topology.
Passwords
must be at least 8 characters and the email must be syntactically valid (`400` otherwise). Rate-limited per client IP on
both (`RATE_LIMIT_REGISTER_*`, `429` past the window).

**Registration mode (feature 23 §6).** The current `registration_mode` runtime setting (default `admin_invite`) gates signup: `open` (no invite), `invite` / `admin_invite`
(a valid `invite_code` is required — `400` otherwise). Standalone backends enforce this here; behind a resolver the resolver enforces it and this
route
is not the one the frontend hits. A signup that fails leaves the invite unused; behind a
resolver, one whose backend gives no clear answer (timeout, `5xx`) keeps it used, since the account may exist. A redeemed invite's minter becomes the new user's `invited_by` (the invitation graph, §6 `/me/invitations`).

**Starter pack (feature 41 §2).** Every account creation (this route, the resolver-forwarded one, admin creation) seeds the pieces of the
`starter_pack` runtime setting, as `POST /me/starter` would; a seeding failure is logged and never fails the registration.

**Auth:** None

**Request:**

```ts
{
    username: string;
    email: string;
    display_name: string;
    password: string;
    invite_code?: string;   // required in invite / admin_invite mode (feature 23 §6)
}
```

**Response `200`:**

```ts
{
    id: string;
    username: string;
    email: string;
    display_name: string;
}
```

---

### `POST /api/public/setup`

Create this backend's first administrator with the one-time token of the setup link it printed in its logs (feature 43 §5). Served by the backend
itself, behind a resolver too, where the username is reserved at the resolver first. The registration mode does not apply. Not rate
limited.

**Auth:** None (the token)

**Request:** `{ token, username, email, display_name, password }` (strings) · **Response `200`:** `{ username: string, global_domain: string }`

**Errors:** `403` wrong token; `410` no link is pending, or this backend already has a user; `400` invalid field; `409` username or email taken.
After any error but `410` the link still works.

---

### `GET /api/public/users/{username}`

Get a user's public profile.

**Auth:** None

**Path params:** `username: string`

**Response `200`:**

```ts
{
    username: string;
    display_name: string;
}
```

**Errors:** 404 if not found.

### `GET /api/public/registration-info`

The effective registration mode where signups land (feature 23 §6) — lets the register/profile UIs adapt (invite required? tracking vs. gated
invites?)
without admin auth. A standalone backend reports its own `registration_mode`; behind a resolver the resolver serves this path with the resolver's
mode.

**Auth:** None · **Response `200`:** `{ mode: "open" | "invite" | "admin_invite", setup_pending: boolean }`. `setup_pending` (absent from a resolver's
answer): the server has no account yet, its logs hold the link that creates one.

### `GET /api/public/invites/{code}`

Unauthenticated preview of an invite code so the register page can show "@X invited you to join …" (feature 23 §6). Served at the same path by a
standalone backend and the resolver.

**Auth:** None · **Response `200`:** `{ valid: boolean, invited_by: string | null }` (`valid` folds expiry/exhaustion; unknown code ⇒ `false`/`null`).

### Public shares — view & contribution (feature 27)

Unauthenticated, token-gated. Authorization is the URL `token` (+ an optional unlock JWT for a
password-gated share + optional `expires_at`), re-validated per request; an unknown / revoked / expired
token is `404` (no oracle). The frontend reaches these after resolving the owner backend from the link
`/s/<global_domain>/<username>/<token>`. Management + Convert live in §6.9b.

- `GET /api/public/shares/{token}` → `{ name, message, owner_display, tag_path, permissions, picture_count,
  requires_password, expires_at, view_only, tag_meta }`. Returned even when locked (no pictures). `tag_path`
  (wire/ltree) lets a logged-in visitor detect an existing incoming share from this owner for this tag.
  `tag_meta` is the owner's decoration for that tag (`display_name`/`description`/`color`/
  `cover_remote_picture_id`, `cover_focus`, feature 34 §10.1) so the landing page shows a name instead of a slug —
  a purely local read, `null` when the owner set none.
- `POST /api/public/shares/{token}/unlock` `{ password }` → `{ token }` — a short-lived `PublicShare` JWT
  presented as `Authorization: Bearer` on every other call below, uploads included (`401` without it;
  password-gated shares only). Convert (§6.9b) takes it as `unlock_token`. `401` on a wrong password;
  `429` once too many failed for this share from the client address (`RATE_LIMIT_UNLOCK_MAX`) or from all
  addresses (`RATE_LIMIT_UNLOCK_SHARE_MAX`) within `RATE_LIMIT_LOGIN_WINDOW_SECS`, the right password included.
- `GET /api/public/shares/{token}/pictures?page=&page_size=&thumbnail=` → the standard picture-list page
  with presigned thumbnails. A **view-only** share omits `captured_at` and refuses `thumbnail=original` (`403`). `sensitive` is derived from
  the **owner's** tags (feature 38 §7.1). `file_incomplete` is never sent, nor is there a filter on it.
- `GET /api/public/shares/{token}/pictures/{id}` → coverage-checked detail (view-only strips
  captured/GPS/`exif_data`); includes the resolved `creator` and `sensitive`.
- `GET /api/public/shares/{token}/pictures/{id}/url?variant=` → coverage-checked presign (`{ url }`);
  a view-only share presigns thumbnail variants only (`403` for `original`). Received pictures in
  coverage proxy to the real owner.
- `POST /api/public/shares/{token}/aggregate` `{ include_ids, sections? }` → EXIF/summary aggregation over
  the coverage-intersected explicit selection (view-only drops the EXIF section).
- `POST /api/public/shares/{token}/download` `{ include_ids? }` → the files of the share, or the covered ones of
  `include_ids`, and `POST /api/public/shares/{token}/download/urls` `{ picture_ids }` → their presigned originals: same
  replies as the authenticated [batch download](#batch-download). `403` on a view-only share.
- `POST /api/public/shares/{token}/uploads` `{ files: [{ filename, file_hash?, size }] }`
  → per-file `{ picture_id|null, presigned_url|null, rejected }` (`rejected` = a dedup hit; not stored, and
  both others are `null`). `size` is required (`422`), and `complete` refuses a stored file of another
  size: `413` if larger, `400` if smaller.
  The contributor's name is carried by `complete`, not here.
  Gated by `allow_upload`; enforces the owner's quota, size/count caps, and a per-IP+share rate limit.
- `POST /api/public/shares/{token}/uploads/{id}/complete` `{ contributor_name, mime_type, file_size?,
  file_hash?, width?, height? }` → `{ id }`. MIME allowlist = the ingestable image/video set; the album
  tag is forced and `creator = #contributor_name`.

---

## 6. Authenticated User Endpoints

All endpoints in this section require `Authorization: Bearer <user_jwt>`.

---

### 6.1 Profile

#### `PATCH /api/authenticated/users/me`

Update the current user's profile.

**Request:**

```ts
{
    display_name ? : string;
    email ? : string;
}
```

**Response `200`:**

```ts
{
    id: string;
    username: string;
    email: string;
    display_name: string;
}
```

---

#### `POST /api/authenticated/me/password`

Change the caller's password. A wrong current password counts as a failed login (same limits, `429`); refused in demo mode.
Every refresh token of the user is revoked (the access JWT names no session), so the reply is a fresh
pair for the calling client.

**Request:** `{ current_password: string; new_password: string }`

**Response `200`:** `{ access_token: string; refresh_token: string }`

**Errors:** `403` wrong current password · `400` new password violates the policy (min 8 characters).

---

#### `GET /api/authenticated/settings`

Get the current user's settings.

**Response `200`:**

```ts
{
    user_id: string;
    versioning_mode: VersioningMode;
  trash_retention_days: number;   // days a trashed owned picture is kept before physical purge (default 30)
  hemisphere: "north" | "south";  // season-grouping convention (feature 34 §3); the viewer's, not the photo's
  sensitive_display_mode: "visible" | "blurred" | "redacted" | "hidden"; // feature 38 §3 (default "blurred")
  faces_enabled: boolean;  // feature 40 §17; ml_faces_default_for_new_users when the user is created
  onboarded_at: string | null;  // feature 41 §3.1: when the Welcome dialog was closed; null on a fresh account
  advanced_ui: boolean;  // feature 41 §3.4: advanced mode (existing accounts were migrated to true)
    created_at: string;
    updated_at: string;
}
```

---

#### `PATCH /api/authenticated/settings`

Update settings. Every field is optional; an omitted field keeps its current value.

**Request:**

```ts
{
  versioning_mode ? : VersioningMode;
  trash_retention_days ? : number;  // 1–3650; 400 if out of range
  hemisphere ? : "north" | "south";
  sensitive_display_mode ? : "visible" | "blurred" | "redacted" | "hidden";
  faces_enabled ? : boolean;  // false deletes the people model and the face flags (manual tags stay)
  onboarded ? : boolean;  // true stamps onboarded_at (once), false clears it
  advanced_ui ? : boolean;
}
```

**Response `200`:** Same shape as GET settings.

---

#### `GET /api/authenticated/me/starter`

The starter pack (feature 41 §2): every piece, whether the account has it, and whether it can be added.
A piece is found by its tag roots (the Library by its name); it is `available` when absent, none of its
roots holds a picture (trash included), and, for `people`, faces are on.

**Response `200`:**

```ts
Array<{
  id: "years" | "timeline" | "people" | "kinds" | "videos" | "portraits" | "library";
  present: boolean;
  available: boolean;
}>
```

---

#### `POST /api/authenticated/me/starter`

Remove pieces (their services, models and hierarchy, tags dropped not promoted, and their roots'
metadata), then add the missing available ones among `add`; an unavailable or present piece is skipped.
A new account gets the instance's `starter_pack` pieces the same way at registration.

**Request:** `{ add?: StarterPiece[]; remove?: StarterPiece[] }`

**Response `200`:** the pieces, as `GET`.

---

#### `GET /api/authenticated/me/storage`

The caller's storage quota, usage, and breakdown (feature 22). Drives the footer bar, the settings
breakdown, and the upload preflight.

**Response `200`:**

```ts
{
  quota_bytes: number | null;          // null = unlimited
  used_bytes: number;                  // billed total (originals + versions, live + trashed)
  available_bytes: number | null;      // null when unlimited
  breakdown: {
    originals_bytes: number;
    originals_trashed_bytes: number;
    versions_bytes: number;
    versions_trashed_bytes: number;
  };
  reclaimable_trash_bytes: number;     // originals_trashed + versions_trashed
  usage_ratio: number | null;          // used / quota, null when unlimited
  warn_level: "ok" | "warn" | "critical" | "full";  // 80% / 90% / 100% thresholds
}
```

---

#### `GET /api/authenticated/activity`

The caller's background work still waiting, for the status bar. Cheap enough to poll: it reads only the rows still waiting.

**Response `200`:**

```ts
{
    tagging: number;          // pictures the tagging pipeline has not (re-)evaluated yet
    metadata_writes: number;  // pictures whose EXIF edit is not in their file yet
    thumbnails: number;       // live thumbnail jobs
    analysis: number;         // untrashed pictures awaiting ML analysis (`pending` below)
}
```

---

#### `GET /api/authenticated/ml/status`

The caller's untrashed pictures per ML analysis status (feature 40 §5.1, §17) — the "N pictures
awaiting analysis" indicator.

**Response `200`:**

```ts
{ pending: number; analyzed: number; unsupported: number; failed: number }
```

---

#### Grouping models (feature 40 §7, §15)

A **model** (`people` | `concepts` | `timeline`) holds **groups**, its **scope gates** and settings.
`POST` creates `concepts` and `timeline` models; the one people model comes from
`GET /grouping-models/people`. A `grouping` tagging service (§6.8) projects one model into one tag
tree.

```ts
interface GroupingModel {
    id: string; user_id: string; kind: "people" | "concepts" | "timeline"; name: string;
    requires: string[]; excludes: string[];   // scope gates, over stored tags
    settings: object; created_at: string; updated_at: string;
}
interface Group {
    id: string; model_id: string; slug: string; parent_id: string | null; hidden: boolean;
    merged_into: null; member_count: number;
    cover_picture_id: string | null;  // derived by the routine (concepts: the best-scored member;
                                      //   people: the main prototype's face, else the best eligible one;
                                      //   timeline: an event's temporal middle, a zone's spatial
                                      //   centre, a series' latest event's cover; non-sensitive
                                      //   members first, feature 38)
    cover_focus: number[] | null;     // [x, y, w, h] of its face (people), raw frame
    created_at: string; updated_at: string;
    data: {                           // concepts
        prompts: string[]; threshold?: number; exclusive: boolean;
        learned?: { positives: number; negatives: number };  // a probe replaced zero-shot (≥ 3 positives)
    } | {                             // people
        identity?: string;            // "@user:domain"
        share_name: boolean; category?: string;  // absent: the default category
        unnamed?: true;               // auto-named Person_N (a slug change clears it)
        prototypes: number;           // how many (≤ 4)
    } | {                             // timeline (routine-written); a series is its events' parent
        kind: "zone" | "event" | "series";
        place?: { lat; lng; label: string;   // label: the widened {place}
                  city; admin2?; region?; country; country_code };  // GeoNames ASCII names
        starts_at?: string; ends_at?: string; days: number;
        manual?: true;                // from a new label: exactly its tagged pictures
        detached?: true;              // kept out of series
        conflict?: true;              // a new picture would have merged it with another group
    };
    path: string | null;          // its path in the primary tree, when the model has one
    display_name: string | null;  // tag_metadata at `path`
}
```

| Endpoint | Body / query | Response |
|:--|:--|:--|
| `GET /grouping-models/people` | — | `GroupingModel`, created on first use; `409` when the user's faces are off |
| `GET /grouping-models` | — | `{ models: GroupingModel[]; starter_concepts: string[]; thresholds: { concept; probe } }` (`ml_concepts_default_list`; the default thresholds in force) |
| `POST /grouping-models` | `{ kind, name?, requires?, excludes?, settings? }` | `GroupingModel` |
| `GET /grouping-models/{id}` | — | `GroupingModel` |
| `PATCH /grouping-models/{id}` | `{ name?, requires?, excludes?, settings? }` | `GroupingModel`; a scope or settings change re-derives its trees. `400` if a scope gate overlaps one of its roots |
| `DELETE /grouping-models/{id}?promote_tags=` | — | `{ deleted: true }`; its trees are deleted (tags promoted or removed), then its state |
| `GET /grouping-models/{id}/groups` | — | `Group[]` (live groups, parents first) |
| `POST /grouping-models/{id}/groups` | `{ slug, parent_id?, prompts?, threshold?, exclusive? }` | the group; `409` on a taken sibling slug |
| `PATCH /grouping-models/{id}/groups/{gid}` | `{ slug? \| name?, hidden?, prompts?, threshold? (null resets), exclusive? }`; people: `{ slug? \| name?, hidden?, category? (null: default), identity? (null unlinks), share_name? }`; timeline: `{ slug? \| name?, hidden?, correction? }` | `{ ok: true }`; `400` on another kind's fields |
| `POST /grouping-models/{id}/groups/{gid}/merge` | `{ into }` | `{ ok: true }` |
| `DELETE /grouping-models/{id}/groups/{gid}` | — | `{ deleted: true }` |
| `GET /grouping-models/{id}/pictures` | `group?`, `state?` (`members` default \| `unmatched` \| `face_unknown` \| `pool`), + every `GET /pictures` list param | `PictureListResult` |
| `GET /grouping-models/{id}/suggestions` | — | `Suggestion[]` (below; `[]` for other kinds) |
| `DELETE /grouping-models/{id}/suggestions/{key}` | — | `{ dismissed: true }`, for good; `404` unless an open suggestion |
| `GET /pictures/{id}/faces` | — | `PictureFaces` (below); `409` when faces are off |
| `PUT /pictures/{id}/faces/{face_id}` | `{ person: <group id> \| {"new": "<name>"} \| "not_a_person" \| null }` (a detected or a drawn face) | the re-solved `PictureFaces` |
| `POST /pictures/{id}/faces` | `{ bbox: [x, y, w, h], person: <group id> \| {"new": "<name>"} }` (raw frame, within the picture) | the re-solved `PictureFaces`; `400` on a bad box or a keyword person |
| `POST /pictures/{id}/faces/not-a-person` | — | the re-solved `PictureFaces`: every detected face nobody is on or pinned to is flagged |

- With a primary tree, a slug change or a merge **is a tag rename** of the group's path (the
  tag-rename cascade renames or merges the group with its manual tags; `409`s as for
  `POST /tags/rename`); without one, it applies directly. A slug taken by a sibling is a `409` on
  `PATCH` (merge instead).
- `name` (exclusive with `slug`) is free text: the label is derived from it (accents stripped, other
  characters `_`, `Someone` when nothing is left, `_2`, `_3`… past a sibling, level or bucket) and the
  name becomes the `display_name` at the group's primary path (cleared when it equals the label);
  without a primary tree only the label changes. A name that is no valid display name (empty, over
  128 characters) is a `400`, so is `name` or `slug` together with `category`. A people category
  change moves the person's path metadata with it.
- A board delete also removes the group's manual tags under the primary root (else they would re-seed
  it) and deletes its subtree.
- `state=unmatched` lists in-scope live pictures with no cached member; `face_unknown` those with a
  person tagged but on no face (of `group`, or anyone); `pool` those with an eligible face nobody is
  placed on (unflagged, unpinned).
- `POST /grouping-models/{id}/groups` creates concepts only (people come from tags and faces).
- People settings: `{ after_removal?: "reassign" | "hold", categories?: string[], default_category?:
  string (default "Others") }`, unknown keys a `400`.
- Timeline settings (unknown keys a `400`): `{ zone_radius_m? (1000), zone_min_days? (10),
  zone_min_months? (3), max_gap_hours? (36), min_pictures? (10), events_in_zones? (false),
  series_radius_m? (20000), names?: { event? ("{place}_{year}_{month}"), series? ("{place}"), zone?
  ("{place}") }, series_removal?: "picture" | "event" | "series", zones?, not_zones?, no_series?:
  [lat, lng][] }`. Name templates take feature 20's placeholders (month / week / day zero-padded) plus
  `{place}`, `{country}`, `{region}`, and render one label. The three lists are the place
  corrections; edit them here to undo one.
- Timeline `correction`: `"zone"` (an event or series place is a zone: appended to `zones`),
  `"not_zone"` (a zone: `not_zones`), `"split_series"` (a series: `no_series`), `"detach"` (an
  event leaves its series), `"reattach"` (a detached event may join one again; `400` otherwise); `400` on another kind or a group without a place. Timeline slugs are
  unique in the model; the routine owns series membership, so a rename never moves an event.
- Removing a series-level tag of a primary timeline tree follows `series_removal`: `picture` rejects
  the picture from the series and its event, `event` detaches the picture's event, `series` appends
  the series place to `no_series`.
- Suggestions (people, feature 40 §7.1 / §14) are computed by the model routine and only shown:
  `{ key; kind: "merge"; a; b; similarity }` (two named people whose prototypes come within
  `SIM_MERGE`; accept with the merge endpoint) or `{ key; kind: "hint_conflict"; group; hints:
  ({ identity } | { name } & { count })[] }` (an unnamed person whose owner hints disagree; accept by
  renaming). Suggestions on merged-away people, or on a person named since, are left out.

```ts
interface PictureFaces {
    model_id: string | null;  // null until the people model exists
    analysed: boolean; in_scope: boolean;
    faces: {
        id: string; index: number; bbox: [number, number, number, number];  // [x, y, w, h], raw frame
        score: number; eligible: boolean; not_a_person: boolean;
        pin: { person_id: string | null; state: "pinned" | "hold" } | null;
        person: { person_id: string; slug: string; path: string | null;
                  how: "pin" | "manual" | "auto"; score: number | null } | null;
        drawn: boolean;  // user-drawn (index -1, not eligible, always pinned, no embedding)
        // the nearest other people, best first, at most 5; [] on a drawn or not-a-person face
        suggestions: { person_id: string; score: number; likely: boolean }[];  // likely: score ≥ SIM_PLAUSIBLE
    }[];
    face_unknown: { person_id: string; slug: string; path: string | null }[];
}
```

`PUT` (one transaction): a person (or `{"new": name}`, a new top-level person named as `name`
above) pins the face to it, unflags it, unpins that person from the picture's other faces and adds the person's manual tag
under the primary root; on a one-face picture the previous person's manual tags go, as a rejection.
`"not_a_person"` flags the face (per user) and unpins it; `null` unpins and unflags. On a drawn
face a person re-points it, `null` or `"not_a_person"` deletes it (the manual tag stays). A drawn
face (`POST`) is per picture row, places its person with no detected face and survives
re-analyses. A trashed picture is a `409`, so is a face replaced meanwhile by an admin re-analysis. The model routine
and the pipeline are woken for the picture.
- `threshold` applies to the concept's active scorer; unset, it defaults to the instance's
  `ml_concept_threshold` (`0.003`) for zero-shot and `ml_probe_threshold` (`0.5`) once a probe is learned.

---

### 6.2 Pictures — Upload

Upload is a three-step process for each file: begin (get a presigned S3 URL), PUT directly to S3, then complete. For batch uploads, step 1 can be
combined for all files in a single call.

#### Step 1a (single): `POST /api/authenticated/pictures/uploads`

**Request:**

```ts
{
    filename: string;  // must be non-empty
    size: number;      // byte size of the file — the URL accepts exactly that many bytes
}
```

**Response `200`:**

```ts
{
    picture_id: string;   // UUID — use in step 3
    presigned_url: string; // PUT the file bytes here directly
}
```

**Storage quota (feature 22).** The backend rejects the presign with `413` if `size` would push the
caller over quota, and otherwise reserves the bytes for the presign→complete window. A request without
`size` is refused (`422`), a negative one too (`400`). `NULL` quota = unlimited.

#### Step 1b (batch): `POST /api/authenticated/pictures/uploads/batch`

Presigns multiple upload slots in one round-trip. Returns results in the same order as the input array. Capped at 100 files per call.

**Request:**

```ts
{
  files: Array<{
    filename: string;       // non-empty
    file_hash?: string;     // SHA-256 lowercase hex of the bytes — enables upload-time dedup
    size: number;           // byte size of the file — the URL accepts exactly that many bytes
  }>;                         // 1–100 entries
  initial_tags ? : string[];    // ltree wire-form paths — assigned (manual) to deduplicated pictures
  upload_label ? : string;      // single ltree label (`Uploaded.YYYY_MM_DD_HH_MM`), fixed per batch
                              // by the front — tags the import (feature 15, see below)
}
```

**Response `200`:**

```ts
Array<{
  picture_id: string;          // new picture (for a fresh file) or the existing one (for a dedup)
  presigned_url: string | null; // PUT the bytes here; null when duplicate is true
  duplicate: boolean;          // true ⇒ the hash already matched an existing owned picture
  was_deleted: boolean;        // true ⇒ the matched picture is in the trash (NOT auto-restored)
}>
```

**Deduplication.** When a file carries a `file_hash` that already matches one of the caller's
**owned** pictures, that slot comes back with `duplicate: true`, a `null` `presigned_url`, and
`picture_id` set to the existing picture — the client must **not** upload it. A matched picture that
was **trashed** comes back with `was_deleted: true` and is **not** un-deleted (feature 15); the client
surfaces these and offers to restore them. Any `initial_tags` are assigned (as `manual` tags) to those
existing pictures atomically, so re-uploading a photo still lands the user's intended tags on the
copy they already hold. The pipeline is woken when a tag assignment happened. Dedup also
applies **within a single batch**: two files sharing a hash (even when neither is in the DB yet) mint
one slot — the later copies come back `duplicate: true` pointing at that first slot's `picture_id`.
New (non-duplicate) files get a normal slot and receive their `initial_tags` later, on `complete`.

**Import tagging (feature 15).** When `upload_label` is set, duplicates are tagged here:
`<label>.AlreadyExisting` (live) or `<label>.AlreadyExisting.Deleted` (trashed). Brand-new files are
tagged with the bare `<label>` on `complete`. The label must be a single ltree label (no `.`); the
front fixes it once per batch so the whole import shares one date. The `<label>.AlreadyExisting.Deleted`
tag is assigned even though the picture stays trashed, so the user can find and restore that subset.

Use this for multi-file uploads to avoid N serial requests before any S3 PUT can begin. The complete step (step 3) is still called individually per
file as each S3 upload finishes — do not wait for all files to finish before completing any.

#### Step 2: PUT the file

The client PUTs the raw file bytes to `presigned_url`. No auth header needed (presigned URL has embedded credentials). Include `Content-Type` matching
the file's MIME type.

#### Step 3: `POST /api/authenticated/pictures/uploads/{id}/complete`

**Path params:** `id: string` — the `picture_id` from step 1.

**Request:**

```ts
{
    mime_type ? : string;
    file_size ? : number;      // bytes (i64) — advisory only; the authoritative size is read from S3
    file_hash ? : string;      // SHA-256 lowercase hex of the file — provisional ETag/dedupe key
    width ? : number;          // pixels (i32)
    height ? : number;
    exif_data ? : object;      // arbitrary EXIF key-value pairs
    captured_at ? : string;    // ISO 8601 datetime
    original_file_created_at ? : string; // source file creation time (feature 30 §10), naive datetime; suggestion-only, never applied to captured_at (the web client leaves it unset — browsers expose no creation date)
    initial_tags ? : string[]; // ltree wire-form paths — assigned as manual tags atomically with picture creation
    upload_label ? : string;   // single ltree label (`Uploaded.YYYY_MM_DD_HH_MM`) — also assigned as a manual tag (feature 15)
  defer_pipeline ? : boolean; // default false — when true, this completion does NOT wake the pipeline
}
```

All fields are optional — the backend fills in EXIF fields from worker extraction if omitted.
`initial_tags` paths are validated and must not start with `SharedToMe` (reserved prefix); an
invalid path returns `400`. `file_size` is **advisory**: the backend reads the real size from S3
(`HEAD`) and stores that, so a client cannot under-report it. `file_hash` should be the SHA-256
(lowercase hex) of the uploaded bytes — the same digest the worker computes — and is stored as a
provisional ETag/dedupe key until `gen_thumbnail` re-confirms it. A worker that finds another hash logs a
warning on the backend, and its hash replaces the declared one.

**Complete files only.** The stored object must have exactly the size declared at `begin`; otherwise the backend
deletes it and returns `400` when it is smaller, `413` when it is larger. Start again from step 1.

**Storage quota (feature 22).** The authoritative S3 size drives a hard check: if it would exceed the
caller's quota, the backend deletes the staged object, releases the reservation, and
returns `413`. On success the trigger commits the bytes and the reservation is released.

The completion wakes the pipeline through the **debounced** path, so a batch upload's per-file
completions automatically coalesce into a single pipeline run (`PIPELINE_DEBOUNCE_MS` window) — no
need to defer and wake once at the end. `defer_pipeline: true` is an opt-out for a caller that wants
to drive the wake itself (e.g. via `POST /pictures/pipeline/wake`).

**Response `200`:**

```ts
{
    id: string
}  // picture UUID
```

**Side-effects:** creates the picture row, assigns any `initial_tags` as `manual` source tags, enqueues a `gen_thumbnail` job (EXIF extraction +
thumbnail generation), and wakes the pipeline (unless `defer_pipeline` is true). All of these happen atomically in a single DB transaction.

#### `POST /api/authenticated/pictures/pipeline/wake`

Explicitly wake the caller's tagging pipeline. Used by the tagging-editor "Force run" control and by
any caller that completed uploads with `defer_pipeline: true` (the upload path otherwise wakes the
pipeline via the debounced window on its own).

**Response `200`:** `{ woken: true }`

---

### 6.3 Pictures — List & Details

#### `GET /api/authenticated/pictures`

Paginated picture list.

**Query params:**
| Name | Type | Default | Description |
|---|---|---|---|
| `page` | `number` | `1` | Page number (1-indexed) |
| `page_size` | `number` | `50` | Items per page |
| `sort` | `"captured_at" \| "ingested_at" \| "updated_at" \| "file_size" \| "filename" \| "time_near" \| "geo_near" \| "semantic_near"` | `"ingested_at"` | Sort field.
Ordering is stable (`NULLS LAST`, `id` tiebreaker). `time_near`/`geo_near`/`semantic_near` are proximity sorts (feature 29 §6): always nearest-first, `order` ignored,
and rows **missing the sort field are excluded** (undated for `time_near`, ungeotagged for `geo_near`, unanalysed for `semantic_near`) |
| `order` | `"asc" \| "desc"` | `"desc"` | Sort direction (ignored for proximity sorts) |
| `include_tags` | `string` | — | Comma-separated ltree paths the picture must match (inclusive `<@`), combined per `match`. For a single tag, pass one entry |
| `exclude_tags` | `string` | — | Comma-separated ltree paths; reject the picture if it has any (inclusive) |
| `exact` | `string` | — | **One** ltree path matched as the picture's **deepest** tag (carries `p` and nothing strictly under it, feature 35 §2) — the timeline's per-section scope; combined with `include`/`exclude` per `match`. Single-valued: a comma is part of the path and therefore a `400` |
| `match` | `"all" \| "any"` | `"all"` | Combinator over `include_tags`/`exact` (`all` = AND, `any` = OR) |
| `untagged` | `boolean` | `false` | Only pictures with no stored tag of any source. **AND-ed** with the tag arms (so the root view can still carry cross-cutting `include_tags`/`exclude_tags`, feature 35 §7); an include alongside it is simply an empty result |
| `owned_only` | `boolean` | `false` | Only show pictures owned by this user |
| `shared_with_me` | `boolean` | `false` | Only show pictures received via incoming shares |
| `trash` | `"exclude" \| "include" \| "only"` | `"exclude"` | Trash membership: `exclude` = live only (default), `include` = live + trashed, `only` =
trashed only (the trash view). A filter over the main view — there is no separate trash endpoint |
| `captured_after` | `string` | — | ISO 8601 datetime — lower bound on capture date |
| `captured_before` | `string` | — | ISO 8601 datetime — upper bound on capture date |
| `gps` | `"any" \| "present" \| "missing"` | `"any"` | Presence filter over GPS (feature 29 §4). `present` = both coords set; `missing` = either
NULL. AND-composed |
| `capture_date` | `"any" \| "present" \| "missing"` | `"any"` | Presence filter over `captured_at`. AND-composed |
| `missing_any` | `boolean` | `false` | OR convenience: `(gps missing OR capture_date missing)`. **400** if combined with a non-`any` `gps`/
`capture_date` |
| `sensitive` | `"any" \| "present" \| "missing"` | `"any"` | Presence filter over the derived `sensitive` flag (feature 38 §5). A Hidden-mode
client sends `missing`; the server never infers it from the user's setting |
| `incomplete` | `"any" \| "present" \| "missing"` | `"any"` | `present` = originals that are possibly incomplete (feature 45), `missing` = all the others,
unchecked ones included |
| `near_time` | `string` | — | **Naive** datetime (no offset, e.g. `2025-09-17T23:06:20`) reference for `sort=time_near`, compared against the naive
`captured_at` — pass a picture's `captured_at` straight through (**400** if that sort is set without it) |
| `near_lat` / `near_lng` | `number` | — | Reference point. Required for `sort=geo_near` (**400** if that sort is set without both); may also be given
with **any** sort to get per-row `distance_m` without reordering (feature 30 date-fix overlay) |
| `semantic` | `string` | — | Text query (1–200 chars, any language) for `sort=semantic_near` (feature 40 §13.2): embedded by the backend text encoder
(cached), **503** when the encoder is unavailable |
| `similar_to` | `uuid` | — | Reference picture for `sort=semantic_near` ("more like this"; the reference itself ranks first): **404** when not the
caller's or trashed, **409** until it is analysed. `semantic` and `similar_to` are exclusive, and each requires `sort=semantic_near` (and vice versa): **400** |
| `undated_first` | `boolean` | `false` | Date-fix mode (feature 30 §4): float undated pictures (`captured_at IS NULL`) to the top of the current
sort, with a `filename, id` tiebreak |
| `thumbnail` | `"original" \| "small" \| "medium" \| "large"` | — | If set, each item includes a `thumbnail_url` presigned for this variant |

**Response `200`:**

```ts
{
    total: number;       // i64
    page: number;
    page_size: number;
    items: PictureListItem[];
}

interface PictureListItem {
    id: string;
    filename: string | null;
  mime_type: string | null;      // lets the client flag playable media (video/audio) in the grid
    width: number | null;
    height: number | null;
    captured_at: string | null;
    ingested_at: string;
    updated_at: string;            // both are SortFields, so the timeline buckets them client-side (feature 35 §6)
    file_size: number | null;      // bytes
    original_file_created_at: string | null; // source file creation time at ingest (feature 30 §10); suggestion-only
    has_gps: boolean;              // derived gps_lat & gps_lng presence (owned + received) — feature 29 §3
    sensitive: boolean;            // at or under one of the holder's sensitive tags — feature 38 §5
    file_incomplete?: boolean;     // the original is a JPEG possibly cut short (feature 45); absent when unknown, and on received pictures
    distance_m?: number;           // great-circle metres from near_lat/near_lng; present whenever a
                                   // near_lat/near_lng reference is given (any sort), omitted otherwise
    score?: number;                // semantic_near only (feature 40 §13.2): the concept_score value of the
                                   // `semantic` text, or the similar_to (cosine) value of the reference
    blurhash: string | null;
    orientation: number | null;    // EXIF orientation (1–8); thumbnails are raw pixels — the client rotates them
    thumbnail_url: string | null;  // presigned URL for the `thumbnail` variant; null when that param
                                   // is unset OR the picture has no generated thumbnail (pending, or
                                   // a non-thumbnailable format like a PDF) — render a file-type icon
    owned: boolean;                // false for received (shared-to-me) pictures
    owner_username: string | null; // set when owned=false
    owner_instance: string | null; // global domain of the owning instance
    creator: string;               // resolved creator credit (override → stored → owner default);
                                   // parse by leading sigil: @user:domain / #name / plain (feature 26)
    exif_sync_status: ExifSyncStatus;
  deleted_at: string | null;        // the holder's own local soft-delete (trash); null when not trashed
  owner_deleted_at: string | null;  // received only: the owner's soft-delete (grace-window badge)
  owner_purge_at: string | null;    // received only: the owner's announced purge deadline
}
```

---

#### `GET /api/authenticated/pictures/{id}`

Full picture details including version history.

**Path params:** `id: string` — UUID

**Response `200`:**

```ts
{
    id: string;
    filename: string | null;
    mime_type: string | null;
    file_size: number | null;      // bytes (i64)
    width: number | null;
    height: number | null;
    captured_at: string | null;
    ingested_at: string;
    updated_at: string;
    original_file_created_at: string | null; // source file creation time at ingest (feature 30 §10); suggestion-only
    gps_lat: number | null;        // f64
    gps_lng: number | null;
    gps_alt: number | null;        // metres (i32)
    gps_accuracy_m: number | null; // horizontal error radius, metres (feature 36); null = unstated, 0 = exact
    orientation: number | null;    // EXIF orientation value (i16), 1–8
    blurhash: string | null;
    sensitive: boolean;            // as on the list item (feature 38 §5)
  exif_data: object;             // arbitrary EXIF fields (camera make/model, focal length, etc.);
                                 // for video, read-only tech metadata: duration_s, video_codec,
                                 // audio_codec, frame_rate. Video EXIF edits are DB-only (unsupported sync)
    exif_sync_status: ExifSyncStatus;
    owner_username: string | null;
    owner_instance_domain: string | null;
  creator: string;                    // resolved creator credit for display (override → stored → owner default)
  creator_origin: string;             // propagated creator (no override) — what "reset to original" restores
  creator_value: string | null;       // raw owner-authoritative column (null = owner default); owned "reset to owner"
  creator_override: string | null;    // raw recipient-local override (received only, null = none)
  deleted_at: string | null;          // the holder's own local soft-delete (trash); null when not trashed
  owner_deleted_at: string | null;    // received only: the owner's soft-delete (grace-window badge)
  owner_purge_at: string | null;      // received only: the owner's announced purge deadline
  local_exif_overrides: object | null;// received only: the recipient's sticky per-field EXIF overrides
  exif_origin: object | null;         // received only: owner-authoritative EXIF the overrides sit on — what dropping one restores
  file_exif: object | null;           // owned only: last EXIF snapshot read back from the file (feature 31)
  exif_fields_differing_from_file: string[]; // fields whose library value is not the file's, its rounding allowed for (names as
                                      // `fields` in unwritten-edits, whatever the sync status); empty without a `file_exif`
  file_incomplete: boolean | null;    // owned only: the original is a JPEG possibly cut short (feature 45); null = unknown
    versions: PictureVersion[];
}

interface PictureVersion {
    id: string;
    picture_id: string;
    version_number: number;
    file_size: number | null;
    mime_type: string | null;
    created_at: string;
}
```

**Errors:** 404 if picture not found or not accessible by the current user.

---

#### `GET /api/authenticated/pictures/{id}/url`

Get a presigned download URL for a picture variant.

**Path params:** `id: string`

**Query params:**
| Name | Type | Required | Description |
|---|---|---|---|
| `variant` | `PictureVariant` | yes | Which variant to fetch |

`PictureVariant`: `"original" | "small" | "medium" | "large"`

- `small` — WebP thumbnail, ~150px height
- `medium` — WebP thumbnail, ~500px height
- `large` — WebP thumbnail, ~1000px height
- `original` — original uploaded file at full resolution

**Response `200`:**

```ts
{
    url: string | null;   // null for a thumbnail variant (small/medium/large) when the picture has
                          // no generated thumbnail (pending, or non-thumbnailable). `original` is
                          // always a URL.
    variant: PictureVariant;
}
```

The URL is a presigned S3 URL valid for a limited time (~15 minutes). Cache it; do not request a new URL per render. The `PhotoGrid` component should
batch-presign via the `thumbnail` query param on the list endpoint instead.

**Important for received pictures:** the presigned URL may point to a different backend (the original owner's S3). The frontend must follow redirects
and not assume the URL is on the current backend domain.

---

### 6.4 Pictures — EXIF Editing

EXIF edits are **write-through**: the DB is updated synchronously at request time, and a background `edit_picture` job reconciles the embedded EXIF in
the S3 file. The `exif_sync_status` field tracks whether the file is up-to-date.

#### `POST /api/authenticated/pictures/{id}/edit`

Edit a single picture's EXIF.

**Path params:** `id: string` — must be an owned picture.

**Request:**

```ts
{
    set ? : Partial<ExifOverrides>;   // fields to set (null values in `set` are ignored — use `clear`)
    clear ? : ExifField[];            // fields to explicitly null out
}

interface ExifOverrides {
    captured_at: string | null;
    gps_lat: number | null;
    gps_lng: number | null;
    gps_alt: number | null;
    gps_accuracy_m: number | null;
    orientation: number | null;
    camera_brand: string | null;
    camera_model: string | null;
    focal_length_mm: number | null;
    f_number: number | null;
    iso_speed: number | null;
    exposure_time_num: number | null;
    exposure_time_den: number | null;
}

type ExifField = "captured_at" | "gps_lat" | "gps_lng" | "gps_alt" | "gps_accuracy_m" | "orientation" |
    "camera_brand" | "camera_model" | "focal_length_mm" | "f_number" |
    "iso_speed" | "exposure_time_num" | "exposure_time_den";
```

A `set` of exactly `gps_lat: 0, gps_lng: 0` is rejected `400`: the read path treats it as the
"receiver had no fix" sentinel and drops it (30 §12.11), so it cannot also mean a location. One
zero axis (equator, prime meridian) is a normal coordinate. `gps_accuracy_m` outside
`[0, 20 000 000]` is `400`. Clearing any coordinate also clears `gps_accuracy_m`; clearing
`gps_accuracy_m` alone keeps the location (feature 36 §2). A `set` is rounded to what the file holds
— `focal_length_mm` to an integer, `f_number` and `gps_accuracy_m` to 2 decimals (feature 37 §3.2) —
so the stored value is what a re-read returns. Shared by every EXIF write path (owned, recipient
override, batch).

**Response `200`:**

```ts
{
    id: string;
    exif_sync_status: ExifSyncStatus;
    captured_at: string | null;
    gps_lat: number | null;
    gps_lng: number | null;
    gps_alt: number | null;
    gps_accuracy_m: number | null;
    orientation: number | null;
    exif_data: object;
    updated_at: string;
    job_id: string | null;  // null if format is "unsupported" (no file reconcile needed)
}
```

When `exif_sync_status` is `"unsupported_mime"` (the format cannot embed EXIF) or `"unsupported_file"`
(no engine could open it), the DB is still updated but no job is enqueued. A `409` means the picture
is `"extracting"` — its metadata is still being read, and an edit would be overwritten by it.

---

#### `PATCH /api/authenticated/pictures/exif`

Batch EXIF edit over a **selection** (feature 14 §5–§6). See [§6.11](#611-batch-operations-feature-14)
for the `PictureSelection` model. Owned pictures take a **deferred-job** write-through (a single
set-based `UPDATE` stamps `exif_sync_status = "pending_job_creation"`; a background drain creates the
`edit_picture` reconcile jobs and flips them to `pending`). Received pictures take a recipient-local
override merge — or, in `mode: "suggest"` where the share grants editing, a propose-to-owner edit.
Because jobs are created by the drain, **no per-picture `job_id` is returned**; convergence is tracked
through the `exif_sync` histogram from `POST /pictures/aggregate`.

**Request:**

```ts
{
    selection?: PictureSelection;     // the selection (or use picture_ids)
    picture_ids?: string[];           // legacy explicit set (used when selection is absent)
    set ? : Partial<ExifOverrides>;
    empty ? : ExifField[];            // override to empty/null; owned + suggest fold it into clear
    clear ? : ExifField[];
    mode?: "local" | "suggest";       // default "local" (§6.1)
    dry_run?: boolean;                // default false
}
```

**Response `200` (apply):**

```ts
{
    affected: number;        // total pictures touched
    edited: number;          // owned, write-through (now pending_job_creation)
    suggested: number;       // received, proposed to owner (suggest mode + grant)
    local_override: number;  // received, recipient-local override
    unsupported: number;     // owned, format cannot embed EXIF
}
```

**Response `200` (dry-run):** the [§6.11 dry-run breakdown](#611-batch-operations-feature-14).

---

#### `POST /api/authenticated/pictures/{id}/exif/resync`

Re-enqueue a stuck EXIF sync (picture stuck in `exif_sync_status = "pending"` or `"write_failed"` with no active job), or write the
library's metadata of a `synced` picture whose file lacks an edit (feature 31 §3.5).

**Path params:** `id: string`

**Response `200`:** Full `Job` object (the newly enqueued job).

---

#### `POST /api/authenticated/pictures/{id}/exif/reextract`

Re-read the picture's EXIF **from the file** into the row (feature 33 §8) — the opposite direction to
`/exif/resync`, which pushes the row into the file. Enqueues a `gen_thumbnail` job with
`is_initial = true` and sets `exif_sync_status = "extracting"`.

**Path params:** `id: string` — must be an owned picture.

**Errors:** `409` when the row is `pending`, `pending_job_creation` or `write_failed` (extraction
makes the file authoritative and would silently discard the unsynced DB edit — sync or revert it
first), when it is `synced` but its file lacks an edit (feature 31 §3.5), or when a `gen_thumbnail` job is already in flight for the picture.

**Response `200`:** Full `Job` object (the newly enqueued job).

---

#### `POST /api/authenticated/pictures/{id}/exif/revert`

Reset the picture's metadata in the database to match its physical file state (`file_exif`). Synchronous DB-only operation.

**Path params:** `id: string` — must be an owned picture with a known `file_exif`.

**Errors:** `409` when the picture has no `file_exif` snapshot yet, or while a reconcile job is in
flight (it would write the pre-revert target back to the file).

**Response `200`:**

```ts
{
    id: string;
    exif_sync_status: ExifSyncStatus;
    captured_at: string | null;
    gps_lat: number | null;
    gps_lng: number | null;
    gps_alt: number | null;
    gps_accuracy_m: number | null;
    orientation: number | null;
    exif_data: object;
    updated_at: string;
}
```

---

#### `POST /api/authenticated/pictures/{id}/exif`

Edit a **received** picture's EXIF (`set`/`clear`, same shape as an owned edit) in one of two modes
(`doc/features/10_recipient_exif_editing.md §4.1`):

```ts
{
    mode?: "local" | "propose";   // default "local"
    set?: Partial<ExifOverrides>;
    empty?: ExifField[];          // local mode: claim-as-empty (null)
    clear?: ExifField[];
}
```

- `mode: "local"` (default) — a **recipient-local** override. DB-only; no `edit_picture` job, no file
  reconcile (the recipient does not own the file). Three per-field verbs: `set` claims a sticky
  value; `empty` claims the field as **empty/`null`**, shadowing a present owner value with emptiness;
  `clear` drops the claim so the owner's value flows through again. The effective `exif_data` (+
  promoted columns) is `merge(owner snapshot, overrides)`. Always permitted. Returns `200`.
- `mode: "propose"` — **propose the edit to the owner**, who auto-applies it to the authoritative
  picture and re-announces so all recipients converge (owner is the serialization point;
  last-write-wins). Requires the incoming share to grant editing
  (`IncomingShareResponse.allow_exif_edit = true`), else `403`. On success the proposed fields'
  local overrides are cleared (the owner's value is authoritative). Any `empty` fields are folded
  into `clear` (owner-side clear nulls the column). The change lands asynchronously, so this returns
  `202 Accepted`.

**Path params:** `id: string` — must be a received (`owned = false`) picture.

**Response `200` (local) / `202` (propose):**

```ts
{
    id: string;
    captured_at: string | null;
    gps_lat: number | null;
    gps_lng: number | null;
    gps_alt: number | null;
    gps_accuracy_m: number | null;
    orientation: number | null;
    exif_data: object;                  // the materialised merge
    local_exif_overrides: object | null;
    updated_at: string;
}
```

**Errors:** `400` if the picture is owned (use `/edit` instead); `403` (`propose` only) if the share
does not authorise editing; `404` if not found; `409` (`propose` only) if the owner's picture is
still in initial extraction.

---

#### `POST /api/authenticated/pictures/{id}/creator`

Set a picture's **creator** attribution credit (`doc/features/26_picture_creator.md §7`).

```ts
{
    value: string | null;         // null/blank ⇒ reset to owner default (owned) / clear override (received)
    mode?: "local" | "propose";   // received pictures only; default "local"
}
```

- **Owned** picture (`mode` ignored) — sets the owner-authoritative `creator`. `value` null/blank
  resets to the owner default (`creator = NULL ⇒ @username:global_domain`). The edit bumps
  `updated_at` and re-announces to recipients through the normal metadata-delta path.
- **Received**, `mode: "local"` (default) — sets the recipient-local `creator_override` (DB-only,
  never propagates). `value` null/blank clears the override (reset to the origin's creator).
- **Received**, `mode: "propose"` — **phase 2**, not yet implemented → `403`.

**Validation:** a manual `value` may not begin with `#` (system-owned, feature-27 contributions) and
a leading `@` is accepted **only** as a well-formed `@username:domain` identity (a bare/malformed
`@…` → `400`). The frontend contact autocomplete resolver-verifies a picked identity; creator grants
no access, so the server accepts any well-formed identity.

**Path params:** `id: string`

**Response `200`:**

```ts
{
    id: string;
    creator: string;              // resolved display (override → stored → owner default)
    creator_origin: string;       // propagated creator (no override)
    creator_value: string | null; // raw owner-authoritative column (null = owner default)
    creator_override: string | null; // raw recipient-local override (received only)
    updated_at: string;
}
```

**Errors:** `400` on a `#` sigil or malformed `@…`; `403` on `mode: "propose"` (phase 2); `404` if not found.

---

#### `PATCH /api/authenticated/pictures/creator`

Batch-set the creator over a selection (feature 26 batch integration). Owned pictures get the
authoritative `creator` (re-announced via the pipeline); received pictures get the recipient-local
`creator_override`. Propose mode is not offered in batch.

```ts
{
    selection?: PictureSelection;   // or a legacy explicit `picture_ids: string[]`
    picture_ids?: string[];
    value: string | null;           // null/blank ⇒ reset owned to owner default + clear received overrides
    dry_run?: boolean;
}
```

Same `value` validation as the single-picture endpoint (a `#` sigil / malformed `@…` → `400`).

**Response `200`** (apply): `{ affected, edited, local_override }` (owned edited vs received overridden).
With `dry_run: true`: the same breakdown as a `BatchDryRun` (`{ affected, edited, local_override }`).

---

### 6.5 Pictures — Trash

Soft-delete is deferred for owned pictures (purged after `trash_retention_days`) and local-only for
received pictures (never physically deleted). Trashing an **owned** shared picture keeps it in share
coverage and re-announces it carrying the owner-deletion lifecycle (recipients show a grace-window
badge) until the purge sweep removes it. See `doc/features/09_trash_and_exif_overrides.md §5`.

#### `POST /api/authenticated/pictures/{id}/trash`

Soft-delete a picture the user holds (owned or received).

**Response `200`:** `{ id: string; deleted_at: string }`

#### `POST /api/authenticated/pictures/{id}/restore`

Restore a soft-deleted picture (clears `deleted_at`). For an owned picture this re-announces with the
lifecycle flag cleared.

**Response `200`:** `{ id: string; deleted_at: null }`

**Errors (both):** `404` if the user holds no such picture.

#### `POST /api/authenticated/pictures/trash` · `POST /api/authenticated/pictures/restore`

Batch soft-delete / restore over a **selection** (feature 14 §6). One set-based write (no per-picture
loop). See [§6.11](#611-batch-operations-feature-14) for the request/response shape. Restore must
target a selection that includes the trashed rows (e.g. the trash view's `trash: "only"` query, or
explicit ids).

**Response `200`** (apply): `{ affected: number; picture_ids: string[] }` — the pictures that changed
state; those already in the target state are left alone and not counted.

#### `POST /api/authenticated/pictures/{id}/copy`

Copy ("rescue") a received (or owned) picture into the caller's library as a **new, independent owned
picture** (feature 11 §3). The new picture never reuses the source id; its `copy_source_*` records
the provenance **root** (the genuine original's owner identity, resolved across copy chains). Bytes
are copied server-side — within S3 when the source file lives on this backend (owned or same-backend
received), or fetched via the source's per-picture presign for a cross-instance owner (which must be
reachable). EXIF is seeded from the source's *effective* values at copy time (a copy is a snapshot);
`gen_thumbnail` then fills `content_hash`/`file_hash`/thumbnails and the dedup reconciler runs.

**Path params:** `id: string` — a picture the caller holds.

**Response `200`:** `{ id: string }` — the new owned picture's id.

**Errors:** `404` if the caller holds no such picture; `401`/`5xx` if a cross-instance owner is
unreachable. Once owned, the copy behaves like any owned picture (shareable, editable, versioned).

#### `GET /api/authenticated/pictures/{id}/copies`

The picture's **content-dedup group** (feature 11 §5.5): the visible survivor plus its hidden
siblings (duplicates, trashed, rejected). Each row carries both hashes so the client can tell
"same image, EXIF-only difference" (same `content_hash`, different `file_hash`) from "different
image".

**Response `200`:**

```ts
{
  copies: Array<{
    id: string;
    filename: string | null;
    content_hash: string | null;
    file_hash: string | null;
    state: "live" | "manual" | "boomerang" | "content_dedupe" | "deleted";
    updated_at: string;            // last edit
    owned: boolean;
    owner_username: string | null; // received rows
    owner_instance: string | null;
    copy_source_owner_username: string | null;  // a physical copy's provenance root
    copy_source_owner_instance: string | null;
    copy_source_picture_id: string | null;
  }>;
}
```

`live` = the shown survivor; `manual` = the single recoverable trash representative; `content_dedupe`
/ `boomerang` = hidden (a dedup duplicate, or a rejected copy of content the user deleted).

#### `POST /api/authenticated/pictures/{id}/copies/keep`

Make this picture the **kept (live) survivor** of its content-dedup group, hiding the others as
`content_dedupe` (lifting any rejection). The reconciler leaves a correct single-live group
untouched, so the choice sticks. **Response `200`:** `{ kept: string }`. `404` if not held.

The picture-detail response (`GET /pictures/{id}`) additionally carries `content_hash`,
`copy_source_owner_username`, `copy_source_owner_instance`, and `copy_source_picture_id` (all `null`
for a normal upload/received row). **Content dedup** is automatic and transparent: byte-identical
copies are grouped by `content_hash` (or `file_hash` for unstrippable formats), one live survivor is
kept and the rest hidden, and a copy matching content the user previously **manually** deleted is
routed straight to (recoverable) trash. None of this needs a client call — hidden rows are simply
excluded from every default view. See `doc/features/11_physical_copy_and_dedup.md`.

---

### 6.6 Pictures — Jobs

#### `GET /api/authenticated/pictures/{id}/jobs`

List all processing jobs for a picture.

**Path params:** `id: string`

**Response `200`:** `Job[]`

---

#### `GET /api/authenticated/jobs/{id}`

Get the status of a specific job.

**Path params:** `id: string`

**Response `200`:**

```ts
interface Job {
    id: string;
    owner_id: string;
    job_type: JobType;
    status: JobStatus;
    config: object;         // JobConfig, job-type-specific
    result: object | null;  // set on completion
    error_message: string | null;
    retry_count: number;
    max_retries: number;
    idempotency_key: string | null;
    picture_id: string | null;
    claimed_by: string | null;
    claim_token: string | null;
    created_at: string;
    started_at: string | null;
    completed_at: string | null;
}
```

**Errors:** 404 if not found or job belongs to a different user.

---

### 6.7 Tags

#### `GET /api/authenticated/tags`

List tags. Behavior varies by query params.

**Query params:**
| Name | Type | Default | Description |
|---|---|---|---|
| `picture_id` | `string` | — | When set, returns tags for that specific picture only |
| `with_sources` | `boolean` | `false` | Adds per-source provenance. With `picture_id` it replaces the folded set; on the whole-library branch it triggers the heavier path×source query (feature 34 §11) |

**Response `200` — all user tags (no `picture_id`):** the enriched tree (feature 34 §4) — one
payload carrying everything needed to render, name, order, date and group the tag tree, fetched once
at app start and on a 5-minute interval.

```ts
{
    tags: Array<{
        path: string;              // ltree path; "" is the root view (feature 34 §3.3)
        count: number;             // ancestor-inclusive, live pictures only
        exact_count: number;       // pictures whose deepest tag here is this path (feature 35 §2)
        date_from: string | null;  // MIN(captured_at) over the subtree
        date_to: string | null;    // MAX(captured_at)
        trashed?: {                // omitted when the tag has no trashed pictures
            count: number; exact_count: number;
            date_from: string | null; date_to: string | null;
        };
        sources?: Array<{ source: TagSource; count: number }>;  // only with with_sources=true
        meta: TagMeta | null;      // the decorative row (feature 34 §3), null when absent
        cover?: {                  // resolved cover (feature 40 §12); omitted when none
            picture_id: string;
            focus: number[] | null;  // [x, y, w, h] normalised, raw-pixel frame
            source: "explicit" | "group" | "recent";
            // The picture's display fields (feature 34 §3.5), so a cover draws without a picture query.
            width?: number; height?: number; orientation?: number; blurhash?: string;
            sensitive: boolean;
        };
        unnamed?: true;            // an auto-named person's path with neither display_name nor group_name (feature 40); sorted last
        group_name?: string;       // a view tree's group path: the display_name at the group's primary path
    }>;
}
```

`cover` resolves in order: the explicit `meta.cover_picture_id` (+ `cover_focus`); for a grouping
group's path, the group's derived cover; else the most recent capture carrying the tag **directly**.
Past the explicit one, a non-sensitive candidate wins over a sensitive one (feature 38), and the recent
capture is itself non-sensitive first. An ancestor with no direct picture has none — the client uses
its first child's cover (non-sensitive first). Derived covers are local (never shared) and may be
received pictures.

`group_name` (feature 40 §10.4): a group's name lives at its primary tree's path; a read-only view
tree's path of the same group carries it here, and the client shows it when the path has no
display name of its own.

`TagMeta` mirrors the `tag_metadata` columns: `tag_path`, `display_name`, `description`,
`cover_picture_id`, `cover_focus`, `color`, `date_from`, `date_to`, `show_when_empty`, `sort_index`,
`children_order`, `children_order_desc`, `view_mode`, `subtag_placement`, `grouping`,
`webdav_dir_name`, `sensitive`, `children_collapsed`, `children_shape`, `children_thumbnails`.

Ancestors are expanded server-side. Tags with no live pictures appear iff they carry
`show_when_empty = true` or have trashed pictures — the client hides the latter unless the trash
filter is `include`/`only`. The root (`path: ""`) is always returned; its counts are zero and
meaningless.

Served from a per-user Redis blob with a 60 s TTL plus explicit busts (end of a pipeline run,
`PATCH /tags`, the rename cascade, tagging-service CRUD, trash/restore/purge, `captured_at` edits,
share accept/revoke/reject, and any `tag_metadata` write). WebDAV `PUT`/`MKCOL` bust it too.

**Response `200` — picture tags (`picture_id` set, `with_sources=false`):**

```ts
{
    tags: string[];  // deepest distinct tag paths for this picture (folded — ancestors omitted)
}
```

**Response `200` — picture tags with provenance (`picture_id` set, `with_sources=true`):**

```ts
{
    tags: Array<{
        path: string;
        sources: Array<{
            source: TagSource;   // "manual" | "rule" | "segment" | "share_mapping" | "incoming_share" | "grouping"
            source_id: string | null;  // tagging service UUID, or null for manual
            removable: boolean;  // manual, or a primary grouping tree's row other than its `unmatched` bucket
        }>;
    }>;
}
```

`TagSource` values:

- `"manual"` — assigned by the user directly
- `"rule"` — assigned by a `RuleTaggingService`
- `"segment"` — assigned by a `SegmentationTaggingService`
- `"share_mapping"` — assigned by a `SharedTagMappingService`
- `"incoming_share"` — assigned automatically when a share was accepted (the `/SharedToMe/...` tag)
- `"grouping"` — projected by a `grouping` service from its model (feature 40 §8)

---

#### `PATCH /api/authenticated/tags`

Add or remove tags across a **selection** (feature 14 §6.4). See
[§6.11](#611-batch-operations-feature-14) for the `PictureSelection` model. Removal deletes `manual`
rows and **primary grouping rows**, the latter recorded as rejections (feature 40 §10.3); the dry-run
`removed` counts pictures holding such a removable row. Every other non-manual row (rule, segment,
share, read-only grouping trees, an `unmatched` bucket) stays.

**Request:**

```ts
{
    selection?: PictureSelection;   // the selection (or use picture_ids)
    picture_ids?: string[];         // legacy explicit set (used when selection is absent)
    add_tags ? : string[];     // ltree paths (dot-separated) to add as "manual" tags
    remove_tags ? : string[];  // ltree paths to remove — only removes "manual" tags
    dry_run?: boolean;         // default false
}
```

Tag paths must not start with `SharedToMe` (protected prefix).

**Response `200` (apply):** `{ ok: true; affected: number; changes: TagChanges }`

```ts
interface TagChanges {   // the rows really written, by tag
    added: Array<{ tag: string; picture_ids: string[] }>;    // manual rows
    removed: Array<{ tag: string; picture_ids: string[] }>;  // manual and primary grouping rows
}
```

**Response `200` (dry-run):** the [§6.11 dry-run breakdown](#611-batch-operations-feature-14)
(`added` = pictures that gain a tag; `removed` = pictures holding a manual row under a removed path).

**Side-effects:** Pipeline is invalidated for all affected pictures and woken; the cached tag tree is
busted.

#### `POST /api/authenticated/tags/changes`

Apply an exact set of tag rows: the `changes` of an edit with `added` and `removed` swapped undo it
(feature 47 §5). Unlike `PATCH /tags`, a removal leaves the subtags alone and records no rejection.

**Request:** `TagChanges`; `SharedToMe` is refused, pictures the caller does not hold are ignored.

**Response `200`:** `{ changes: TagChanges }` — what was written, to redo it. Same side-effects as
`PATCH /tags`.

#### `PUT /api/authenticated/tags/meta`

Partial upsert of the decorative tag metadata (feature 34 §11). Takes an array because the frontend's
write queue flushes a coalesced batch (§4.1); a single-item array is the common case. ltree paths
carry dots, so they travel in the body rather than a URL segment.

**Request:**

```ts
{
    items: Array<{
        tag_path: string;   // "" addresses the root view; reserved prefixes are allowed here
        // Every other field is optional. Absent = leave unchanged; explicit null = clear.
        display_name?: string | null;   // trimmed 1–128, emoji allowed, control chars rejected
        description?: string | null;    // trimmed ≤2000, newlines kept, other control chars rejected
        cover_picture_id?: string | null;  // must belong to the caller
        // [x, y, w, h] in [0, 1], needs a cover. A new cover without it drops the old focus and,
        // when the tag is a group placed on a face of that picture, takes the face's box.
        cover_focus?: number[] | null;
        color?: string | null;          // "#RRGGBB"
        date_from?: string | null;      // override; null restores the derived value
        date_to?: string | null;
        show_when_empty?: boolean;
        sort_index?: number | null;     // a drag is an ordinary write — there is no reorder endpoint
        children_order?: "manual" | "date_from" | "date_to" | "path" | "display_name" | "count";
        children_order_desc?: boolean;  // direction for the above (feature 34 §7)
        view_mode?: "direct" | "subtag" | "all";
        subtag_placement?: "top" | "in_sections" | null;
        grouping?: Record<GroupingField, GroupingKind>;  // keys and kinds are validated per field
        webdav_dir_name?: string | null; // no "/", no control chars, ≤255
        sensitive?: boolean;            // veil the subtree in the web viewer (feature 38); 400 on the root
        // How the children show (feature 34 §3.5): subtag blocks never auto-expand, tile shape in
        // the recursive view, cover thumbnails on the sidebar rows (same shape).
        children_collapsed?: boolean;
        children_shape?: "landscape" | "portrait" | "round";
        children_thumbnails?: boolean;
    }>;
}
```

The patch is merged onto the stored row and the **merged** result is validated (so `date_from <=
date_to` holds across a one-sided write). A merged row equal to every column default is **deleted**
instead of written, so browsing with default view settings never litters the table (§2).

**Response `200`:** `{ ok: true; items: TagMeta[] }` — the rows that survived the prune.

**Side-effects:** busts the cached tag tree.

#### `DELETE /api/authenticated/tags/meta`

*Reset metadata* (feature 34 §6): drop the rows, keep the tags.

**Request:** `{ tag_paths: string[] }` · **Response `200`:** `{ ok: true; deleted: number }`

#### `POST /api/authenticated/tags/rename`

Rename a tag subtree everywhere the user references it (edge case §7, "Tag rename cascade"). A real
search-and-replace: manual picture tags, outgoing-share tags, tagging-service gates + config
(SharedTagMapping included), hierarchy configs and the tag's own `tag_metadata` row all have the
`old_tag` prefix swapped for `new_tag` (the root metadata row is excluded — `'' @> anything`). Changed services are invalidated and covered pictures marked dirty; the pipeline is woken
to re-derive service tags and re-announce shares under the renamed tag (the share tracking table is
untouched, so any pending announce/unannounce delta survives).

**Request:**

```ts
{
    old_tag: string;   // ltree path (dot-separated), non-reserved
    new_tag: string;   // ltree path (dot-separated), non-reserved
}
```

Both paths must be valid non-`SharedToMe` ltree paths, must differ, and neither may be an ancestor of
the other. Under a grouping root (feature 40 §10.4) it is `409` when the path is under a read-only
tree, leaves its primary root, is the `unmatched` bucket, or moves a group under a path that is not a
group; renaming a group onto a free label renames (or moves) it, onto an existing sibling merges it,
and renaming a root rewrites the tree's `root`.

**Response `200`:** `{ ok: true }` — the cascade runs asynchronously (tag-rename routine); the ack is
immediate.

**Side-effects:** Runs the tag-rename cascade, then wakes the pipeline if any service/share changed or
any picture was marked dirty.

---

### 6.8 Tagging Services

The tagging pipeline is an ordered list of services that automatically assign tags to pictures based on rules. Services run in order; each has
optional `requires`/`excludes` gates. See `doc/01_GENERAL_SPECIFICATIONS.md §3` for full semantics.

#### `GET /api/authenticated/tagging-services`

List all tagging services with their rules, in pipeline execution order.

**Response `200`:** `ServiceDetailResponse[]` — tagged union on `service_type`.

```ts
type ServiceDetailResponse =
    | SharedTagMappingServiceDetail
    | RuleServiceDetail
    | SegmentationServiceDetail
    | GroupingServiceDetail;

// Common fields on all service types:
interface ServiceBase {
    id: string;
    name: string;        // user-facing label (may be empty; UI falls back to a type label)
    service_type: ServiceType;
    requires: string[];  // ltree paths — service only fires if picture has ALL of these tags
    excludes: string[];  // ltree paths — service only fires if picture has NONE of these tags
    enabled: boolean;
    position: number;    // execution order (lower = earlier)
    // Feature 39 §4: remove a manual tag whose exact path this service also produces, down to the
    // deepest gate arm it alone satisfies (or a keep_manual_tags floor). Default false.
    prune_shadowed_manual_tags: boolean;
    keep_manual_tags: string[];  // ltree paths; inert while pruning is off
    last_error_at: string | null;   // last pipeline failure on this service (e.g. a missing
    last_error_msg: string | null;  // concept_score prompt or similar_to reference), cleared once it runs again
    created_at: string;
    updated_at: string;
}

// One service per incoming share (feature 20 §10.1). `is_broken` is **derived** (not stored):
// true when the referenced incoming share is absent or no longer active.
interface SharedTagMappingServiceDetail extends ServiceBase {
    service_type: "shared_tag_mapping";
    incoming_share_id: string;
    assign_tags: string[];   // ltree paths assigned to pictures from this share
    is_broken: boolean;
}

interface RuleServiceDetail extends ServiceBase {
    service_type: "rule";
    rules: RuleTaggingRule[];  // array order = display order
}

// Calendar segmentation (feature 20): a captured_at → tag partition operator.
interface SegmentationServiceDetail extends ServiceBase {
    service_type: "segmentation";
    config: SegmentationConfig;   // see doc/features/20_calendar_segmentation.md §3
}

interface GroupingServiceDetail extends ServiceBase {
    service_type: "grouping";
    config: GroupingConfig;       // see below
}

interface RuleTaggingRule {
    id: string;
    predicate: RulePredicate;   // structured predicate tree (see below)
    assign_tag: string;
}
```

`SegmentationConfig` is the band-list config documented in
`doc/features/20_calendar_segmentation.md §3` (an ordered, flat list of bands, each rendering a
`captured_at`-derived tag under a single `root_tag`; first covering band wins).
Template levels are separated by `/`; a level's text becomes the tag's `display_name` when it differs from
the label, and its `webdav_dir_name` with `bind_dir_name: true` (default `false`, then omitted). Names the
user set are kept (34 §5.1).

The **`ServiceConfig`** accepted by create / `PUT …/config` is the type-specific payload, validated
against the service's `service_type`:

```ts
type ServiceConfig =
    | { rules: { id?: string; predicate: RulePredicate; assign_tag: string }[] }  // rule (id server-assigned if omitted)
    | SegmentationConfig                                                          // segmentation
    | { incoming_share_id: string; assign_tags: string[] }                        // shared_tag_mapping
    | GroupingConfig;                                                             // grouping

// feature 40 §8: projects one grouping model into one tag tree under `root`.
interface GroupingConfig {
    model_id: string;
    primary?: boolean;        // the model's editable tree; default: on for its first tree
    root: string;             // may not overlap another grouping root or the model's scope gates
    unmatched?: string;       // slug of the bucket for in-scope pictures with nothing under the root
    unnamed?: boolean;        // default true
    min_group_size?: number;  // default 1
    select?: {
        include?: string[]; exclude?: string[];  // group ids of the model
        subtree?: string;                        // concepts
        categories?: string[];                   // people: of the model's categories
        kinds?: ("events" | "zones")[];          // timeline (series go with events)
        min_days?: number;                       // timeline: events / series spanning ≥ n days
        abroad_only?: boolean;                   // timeline: country ≠ the largest zone's
    };
    by_category?: boolean;    // people: People.<category>.<person>; the level is renamed only via display_name (409)
    faces_per_picture?: { min?: number; max?: number };  // people: eligible unflagged faces
    min_face_size?: number;   // people views: in (0, 1], see below; absent = any size
    layout?: ("country" | "region" | "year" | "series")[];  // timeline: distinct levels, any order
    leaf?: "event" | "series";  // timeline: "series" tags a whole series in place of its events
}
```

`min_face_size` ignores the faces whose size, √(w · h) of the normalised box, is below it, pinned
and drawn ones included (a person tagged but on no known face counts); members, `unmatched` and `faces_per_picture` read what is
left (feature 44). On a primary tree it is a `400`, not cleared: a view turned primary must drop it in
the same save, and so must a model's first tree.

A people primary tree created without `unmatched` gets `"Unknown"`. A primary tree takes no
filtering: `select` (but `select.subtree`, which roots its paths), `faces_per_picture`,
`min_group_size` and `unnamed: false` are cleared on save. It takes no gates either: a create or
`PUT …/config` making a gated tree primary, or a `PATCH` setting gates on a primary, is a `400`
(move them to the model's scope gates). Kind options on a tree of
another kind (people, `select.subtree`, timeline) are a `400`. Timeline levels: the series level only
for an event in a series, no year for a zone, an unknown place skips its levels; derived levels
(years, countries, regions) are renamed only via `display_name` (`409`).

**`RuleTaggingRule.predicate` — structured predicate tree (feature 13):**

A recursive JSON value combining logical nodes, spatial predicates, and typed field conditions.
See `doc/features/13_better_rules.md` for the full model; the backend validates the tree on
create/update (unknown keys, type-incompatible conditions, bad ranges, invalid regex, depth > 10).

```ts
type RulePredicate =
        | { and: RulePredicate[] }              // all children match (empty ⇒ always)
        | { or: RulePredicate[] }               // any child matches (empty ⇒ never)
        | { not: RulePredicate }                // inverts the child
        | { gps_bbox: { lat_min; lat_max; lon_min; lon_max } }
        | { gps_radius: { lat; lng; km } }
        | { concept_score: { prompt: string; min?: number } }  // feature 40 §11, see below
        | { similar_to: { picture_id: string; min: number } }   // feature 40 §11, see below
        | { person: string; min_face_size?: number }  // a member of the people model (group id; 400 if unknown, merged ids resolve)
        | { people_count: { ids?: string[]; category?: string; min?: number; max?: number; min_face_size?: number } }
        | ({ field: string } & Record<string, unknown>);  // typed field condition leaf
```

`min_face_size` (∈ (0, 1]) makes a people leaf ignore a person on a smaller face, as in a view tree above.

`concept_score` matches when the picture's SigLIP 2 zero-shot score on `prompt` (trimmed, 1–200
chars, any language) is ≥ `min` (∈ [0, 1], default `0.003`); a picture without an analysis never
matches. Creating or updating a rule embeds its prompts: `503` when the text encoder is unavailable.
Should one still be missing at evaluation, that service keeps its current tags and reports it in
`last_error_msg` until it runs again.

`similar_to` matches when the cosine similarity of the picture's image embedding to the reference
picture's is ≥ `min` (∈ [0, 1], required); a picture without an analysis never matches. The
reference must be one of the caller's live pictures (`400`) and analysed when the rule is saved (`409`);
should its analysis be gone at evaluation (purged, or re-pending after an orientation edit), the
service keeps its tags and reports it in `last_error_msg`, as for a missing prompt.

Fields: `captured_at` / `ingested_at` / `updated_at` (date), `gps_lat`/`gps_lng`/`gps_alt`,
`iso_speed`, `f_number`, `focal_length_mm`, `exposure_time` (s), `orientation`, `camera_brand`,
`camera_model`, `filename`, `mime_type`, `file_size`, `width`, `height`, `is_owned` (bool),
`owner` (str — the resolved owner identity `@user:domain`), `creator` (str — the resolved displayed
creator, `coalesce(override, creator, owner default)`, feature 26). `owner` and `creator` are
**non-nullable** (always resolve to a value), so they reject the `is_present` presence condition.
Conditions by base type:

- **int/float** — `eq`, `min`, `max` (combine `min`+`max` for a range)
- **str** — `eq`, `contains`, `starts_with`, `ends_with`, `regex` (RE2). All string comparisons are
  **case-sensitive by default**; add a sibling `ignore_case: true` on the leaf to fold case (feature
  15 — replaces the old `eq_ic` operator and the previously-implicit case-insensitivity of
  `contains`/`starts_with`/`ends_with`)
- **date** — `year`, `month` (1–12), `season` (`spring|summer|autumn|winter`),
  `date_range: {from, to}` (each bound `YYYY-MM-DD` for a full day, or `YYYY-MM-DDTHH:MM:SS` for a
  precise instant), `time_range: {from, to}` (`HH:MM`, may cross midnight)
- **bool** — `eq`
- **any nullable field** — `is_present: boolean` (rejected on the non-nullable `owner`/`creator`)

Example: `{"and": [{"field": "camera_brand", "eq": "fujifilm", "ignore_case": true}, {"field": "iso_speed", "min": 100, "max": 800}]}`.

---

#### `GET /api/authenticated/tagging-services/{id}`

Get a single tagging service with rules.

**Path params:** `id: string`

**Response `200`:** `ServiceDetailResponse` (single item, same tagged-union shape).

**Errors:** 404 if not found or not owned by current user.

---

#### `POST /api/authenticated/tagging-services`

Create a new tagging service.

**Request:**

```ts
{
    service_type: ServiceType;    // "rule" | "segmentation" | "shared_tag_mapping" | "grouping"
    name ? : string;              // optional user-facing label
    requires ? : string[];
    excludes ? : string[];
    prune_shadowed_manual_tags ? : boolean;  // default false (the web client pre-checks it)
    keep_manual_tags ? : string[];
    config ? : ServiceConfig;     // type-specific config (see below); defaults to the empty config
}
```

`config` is the same type-specific object the service detail returns and `PUT …/config` accepts,
validated against `service_type`:

- **rule** → `{ rules: RuleInput[] }` where `RuleInput = { id?: string; predicate; assign_tag }`
  (omit `id` for new rules — the server assigns one). Defaults to `{ rules: [] }`.
- **segmentation** → a full `SegmentationConfig`. Defaults to an empty config rooted at `Photos`
  (replace it with `PUT …/config`).
- **shared_tag_mapping** → `{ incoming_share_id, assign_tags }`. `incoming_share_id` must be one of
  the caller's incoming shares (404 otherwise). No default — must be supplied.
- **grouping** → a `GroupingConfig`. The model must be the caller's (404), at most one tree per model
  is `primary`, roots never overlap, unknown options and foreign group ids are `400`.
  `prune_shadowed_manual_tags` is refused (`400`, also on `PATCH`). No default.

Predicates, assigned tags, and segmentation bands are all validated; a `400` names the offending
node / band index.

**Response `200`:** `ServiceDetailResponse` (the created service with its normalized config).

New service starts enabled at `position = max(existing)+1`.

**Side-effects:** Pipeline is woken — all pictures are dirty against the new service. In the same
transaction, a people `grouping` tree gives its root and, with `by_category`, each category level the
`tag_metadata` view defaults (feature 40 §19: no grouping, children by count descending, portrait
tiles, and collapsed when the row is new), keeping every field already set. A `PUT …/config` does
the same for the levels it adds (a new root or model, `by_category` turned on), and a people
model's `PATCH` for a new category.

---

#### `PATCH /api/authenticated/tagging-services/{id}`

Update a service.

**Path params:** `id: string`

**Request:**

```ts
{
    name ? : string;        // rename the service
    enabled ? : boolean;
    requires ? : string[];  // replaces the entire current list
    excludes ? : string[];  // replaces the entire current list
    prune_shadowed_manual_tags ? : boolean;
    keep_manual_tags ? : string[];  // replaces the entire current list
    promote_tags ? : boolean;  // with enabled = false: promote the tags to manual (default false)
}
```

**Response `200`:** `ServiceResponse` (flat, without config).

**Side-effects:**

- Setting `enabled = false` immediately removes all tags this service assigned — or, with
  `promote_tags: true`, converts them to manual tags (feature 39 §4.7: with pruning on, the manual
  copies are gone, so a disable otherwise drops the tags until re-enable).
- Any change invalidates the service and wakes the pipeline for a full re-evaluation.

> The type-specific config (rules / segmentation bands / mapping tags) is **not** edited here — use
> `PUT /tagging-services/{id}/config` below.

---

#### `PUT /api/authenticated/tagging-services/{id}/config`

Replace a service's whole type-specific config — the **single, uniform** config-editing path for all
three service types. There are no per-rule / per-band / per-mapping sub-resources: the array (rules)
or band order in the submitted config *is* the stored order, so reordering / adding / removing is
just a `PUT` with the new array.

**Path params:** `id: string`

**Request:** `{ config: ServiceConfig }` — the full config for the service's stored type (same
shapes as the create `config`, validated identically).

**Response `200`:** `ServiceDetailResponse` (the service with its normalized config — rule `id`s
filled in).

**Errors:** `400` if the config is invalid (the message names the offending node / band index);
`404` if the service is not found, or (for a mapping) the `incoming_share_id` is not the caller's.

---

#### `DELETE /api/authenticated/tagging-services/{id}`

Delete a tagging service.

**Path params:** `id: string`

**Query params:**
| Name | Type | Required | Description |
|---|---|---|---|
| `promote_tags` | `boolean` | **yes** | When `true`, the service's assigned tags are converted to manual user tags (user keeps the curation). When
`false`, they are deleted. |

**Response `200`:**

```ts
{
    deleted: true
}
```

---

#### `POST /api/authenticated/tagging-services/reorder`

Set the execution order of Rule and Segmentation services. `SharedTagMapping` services are always first and must not be included.

**Request:**

```ts
{
    ordered_ids: string[];  // complete list of Rule + Segmentation service UUIDs in desired order
}
```

**Response `200`:**

```ts
{
    reordered: true
}
```

---

### 6.9 Sharing

Shares allow one user to give another access to all pictures under a tag path. The sharing model is federated — the recipient may be on a different
instance.

See `doc/01_GENERAL_SPECIFICATIONS.md §6` for full sharing semantics including ShareBack, transitive sharing, and revocation.

#### `POST /api/authenticated/shares/outgoing`

Create an outgoing share.

**Request:**

```ts
{
    tag_path: string;                // ltree path — all pictures under this tag are shared
  name: string;                    // required, ≤ 64 chars — short human-readable name shown to both parties
  message ? : string;                // optional, ≤ 1000 chars — free-text note for the recipient
    recipient_username: string;
    recipient_instance: string;      // global domain (e.g. "other.example.com")
    allow_share_back ? : boolean;      // default true — if true, auto-accepts a ShareBack from the recipient
    allow_exif_edit ? : boolean;       // default false — let recipients propose EXIF edits the owner auto-applies
    future ? : boolean;                // default true — automatically share pictures added to the tag later
  shareback_of ? : string;           // marks this as a ShareBack — the `outgoing_share_id` of the
                                     // incoming share being shared back (i.e. the original sender's
                                     // OutgoingShare id)
}
```

**Response `200`:**

```ts
interface ShareResponse {
    id: string;
    tag_path: string;
  name: string;
  message: string | null;
    recipient_username: string;
    recipient_instance: string;
    status: ShareStatus;
    allow_share_back: boolean;
    allow_exif_edit: boolean;        // whether recipients may propose EXIF edits the owner auto-applies
    future: boolean;
    shareback_of: string | null;     // provenance: the original OutgoingShare this share answers
    last_error_at: string | null;    // ISO — last failed announcement (while errored/recovering)
    next_retry_at: string | null;    // ISO — next scheduled retry (while errored/recovering)
    created_at: string;              // ISO
    revoked_at: string | null;       // ISO — when closed (revoked or rejected); null while live
}
```

`ShareStatus` values and meaning:

- `"pending"` — share announced, waiting for recipient to accept
- `"pending_first_announcement"` — accepted; pipeline is announcing current pictures
- `"active"` — fully operational; pictures are being announced
- `"errored"` — a delivery failed; pipeline will retry automatically with backoff
- `"revoked"` — sender revoked the share
- `"tombstoned"` — recipient rejected the share

**Side-effects:** The federation handshake and share announcement run synchronously. If federation delivery fails, the share creation is rolled back.

**Errors:** `400` if `recipient_instance` is not a valid bare domain (schemes, ports, paths, IP
literals, and local domains are rejected — this guards the outbound federation call), if `name` is
blank / exceeds 64 chars or `message` exceeds 1000 chars, or if the recipient resolves to the caller
themselves (a share with yourself loops the announcement pipeline). `429` when the sender already
holds the maximum number of `pending` outgoing shares.

---

#### `GET /api/authenticated/shares/outgoing`

List all outgoing shares.

**Response `200`:** `ShareResponse[]`

---

#### `POST /api/authenticated/shares/outgoing/{id}/revoke`

Revoke an outgoing share. Immediately removes shared pictures at the recipient and invalidates presign tokens.

**Path params:** `id: string`

**Response `200`:**

```ts
{
    revoked: true
}
```

---

#### `GET /api/authenticated/shares/incoming`

List all incoming shares.

**Response `200`:**

```ts
interface IncomingShareResponse {
    id: string;
    sender_username: string;
    sender_instance: string;
  name: string;                    // propagated from the sender's share
  message: string | null;          // propagated from the sender's share
    outgoing_share_id: string;
    status: ShareStatus;
    allow_share_back: boolean;       // whether the sender allows a ShareBack
  allow_exif_edit: boolean;        // propagated — whether the sender lets you propose EXIF edits
  future: boolean;                 // propagated — whether the sender auto-announces new pictures
  shared_tag_path: string | null;  // local /SharedToMe/<sender>/… tag (wire form) these land under;
                                   // set at creation, refreshed on each announcement
  last_announcement_received_at: string | null;  // ISO — last picture announcement from the sender
  shareback_of: string | null;     // provenance: the recipient's own OutgoingShare this answers
    local_mapping_service_id: string | null;  // linked SharedTagMappingService (if set up)
  created_at: string;              // ISO — when the incoming share was received
  revoked_at: string | null;       // ISO — when closed (revoked by sender or rejected); null while live
}
```

---

#### `POST /api/authenticated/shares/incoming/{id}/accept`

Accept an incoming share (`pending → active`). Pictures are announced asynchronously by the sender's pipeline after acceptance.

**Path params:** `id: string`

**Response `200`:**

```ts
{
    accepted: true
}
```

---

#### `POST /api/authenticated/shares/incoming/{id}/reject`

Reject an incoming share. Moves it to `tombstoned` status.

**Path params:** `id: string`

**Response `200`:**

```ts
{
    rejected: true
}
```

---

### 6.9b Public shares (feature 27)

Link-gated **pull** shares served entirely by the owner backend. Coverage is resolved live per request
(`picture tag <@ tag_path`, owned by the owner, not deleted/hidden) — no `IncomingShare`, no per-picture
tokens. The **owner management** + logged-in-visitor **Convert** endpoints are authenticated
(`/api/authenticated/shares/public`); the **view + anonymous contribution** endpoints are unauthenticated
and token-gated (`/api/public/shares/{token}`, §5).

#### `POST /api/authenticated/shares/public` — create a public link

**Body:**

```ts
{
    tag_path: string            // covered tag (wire ltree; may be a SharedToMe/... received tag)
    name: string                // ≤ 64
    message?: string | null
    password?: string | null    // optional access gate (argon2-hashed server-side)
    expires_at?: string | null  // optional NaiveDateTime
    allow_originals: boolean     // download + save-a-copy + convert (OFF ⇒ view-only gallery)
    allow_upload: boolean        // anonymous contribution (forces allow_share_back on)
    allow_share_back: boolean
    conv_allow_exif_edit: boolean // inherited by the derived share on Subscribe
    conv_future: boolean          // inherited by the derived share on Subscribe
}
```

**Response `200`** — the share incl. the secret `token`, `has_password`, `permissions`, `status`,
`derived_share_count`, `contribution_count`.

#### `GET /api/authenticated/shares/public`

List the caller's public links (with `derived_share_count` / `contribution_count`).

#### `PATCH /api/authenticated/shares/public/{id}`

Same body as create, plus `keep_password: boolean` (keep the stored hash; else `password` sets/clears it).
`tag_path` is immutable.

#### `POST /api/authenticated/shares/public/{id}/revoke`

Body `{ cascade_derived: boolean, trash_contributions: boolean }`. Coverage cut is instant.
Response `{ revoked, derived_revoked, contributions_trashed }`.

#### `POST /api/authenticated/shares/public/{id}/contributions/trash`

Body `{ contributor?: string | null }` (a `#name`, or omit for all). Trashes the owner's `#`-contributions
under the album tag. Response `{ trashed: number }`.

#### `POST /api/authenticated/shares/public/save-copy` (Convert)

Body `{ owner_username, owner_instance, token, unlock_token?, picture_id }`. `unlock_token` is the JWT from the
owner backend's `unlock`, required for a password-gated share (`403` when missing, expired or for another
share). Feature-11 copy of a covered picture into the
caller's library (**same-backend now**; cross-instance ⇒ `403`, subscribe instead). Response `{ id }`.

#### `POST /api/authenticated/shares/public/subscribe` (Convert)

Body `{ owner_username, owner_instance, token, unlock_token? }` (`unlock_token` as for `save-copy`). Mints a derived `OutgoingShare` on the owner backend
(recipient-initiated `shares/public/claim`, or a same-backend short-circuit) and creates the caller's
active `IncomingShare`. Response `{ outgoing_share_id, name, tag_path, allow_share_back }`.

---

### 6.10 Hierarchies

A hierarchy maps a filtered view of the tag graph to a navigable directory tree. It stores **no
pictures** — every directory resolves to a tag-set predicate and its picture list is derived live.
The `config` is an ordered tree of nodes (`mirror` / `query` / `static` / `drop`); see
`doc/01_GENERAL_SPECIFICATIONS.md §4`, `doc/features/05_hierarchies.md`,
`doc/features/18_hierarchy_improvements.md` and `doc/features/39_hierarchy_writeback_and_projection.md`
for the full model.

Write operations (move/copy/upload/delete) ship with WebDAV and are **not** part of this API yet;
the `config` already declares the write-back model so no schema change is needed when WebDAV lands.

#### `config` shape

```ts
interface HierarchyConfig {
    version: number;                              // schema version (currently 3; v1/v2 blobs read forward)
    safeDeleteMode: "singleBranch" | "fullDelete"; // hierarchy default
    naming: "original" | "date" | "id";           // hierarchy default (WebDAV file naming)
    writeBack: boolean;                            // master switch (hard ceiling); false ⇒ read-only
    trashedDuplicate?: "restore" | "ignore";       // root seed of the node tri-state (default restore)
    nodes: Node[];                                 // ordered root-level tree
}

// Common node fields + a kind discriminator. Both tri-states inherit the nearest explicit ancestor:
// writeBackEnabled: true | false | null (root seed = master);
// trashedDuplicate: "restore" | "ignore" | null (root seed = config.trashedDuplicate) — a PUT whose bytes match a
// trashed picture restores + tags it, or leaves the delete standing (feature 39 §6).
interface NodeCommon {
    id: string; name?: string; naming?; safeDeleteMode?;
    writeBackEnabled?: boolean | null;
    trashedDuplicate?: "restore" | "ignore" | null;
}
type Node = NodeCommon & (
    | { kind: "mirror"; tagRoot: string; keepDir?: boolean;
        collapsed?: string[];       // must be <@ tagRoot
        exclude?: string[];         // <@ tagRoot prunes the subtree; foreign = picture-membership cut
        include?: string[];         // foreign arms every directory requires (+ assigned on write)
        minDepth?: number;          // shallowest generated level below tagRoot (1 = its children); 0/absent = 1
        maxDepth?: number;          // 0/absent = unrestricted; cap N levels below tagRoot
        deeperMode?: "collapse" | "exclude"; } // pictures below the cut (default collapse)
    | { name: string; kind: "query"; match?: "all" | "any"; include?: string[]; exclude?: string[];
        matchUntagged?: boolean; writeBack?: WriteBack | null; children?: Node[]; }
    | { name: string; kind: "static"; children?: Node[]; }
    | { name: string; kind: "drop"; onAdd: Array<{ op: "assign" | "remove"; path: string }>; });

interface WriteBack {
    onAdd: Array<{ op: "assign" | "remove"; path: string }>;
    onRemove: Array<{ op: "assign" | "remove"; path: string }>;
}
```

- **`mirror`** — expands the live tag subtree under `tagRoot`. `keepDir` keeps the `tagRoot` label as
  a directory level; `collapsed` subtrees roll their pictures up to the nearest enabled ancestor;
  a **sub-tag** `exclude` removes the subtree entirely, a **foreign** `exclude` (not under `tagRoot`)
  just rejects pictures carrying it (no directory effect); `include` requires foreign tags on every
  picture shown (and is assigned by its write-back). `minDepth`/`maxDepth` bound the generated levels
  (`minDepth: 2` hoists level 2 to the node; pictures above the cut are dropped; colliding projected
  leaves are named `Leaf (suppressed.levels)`) and `deeperMode` (`collapse`|`exclude`) governs
  pictures below the `maxDepth` cut. A mirror with a foreign `include`/`exclude` hides directories
  none of its matching pictures reach. Leaf in the authored JSON.
- **`query`** — explicit predicate; may nest. Effective predicate = own ∧ all ancestors. `match`
  combines `include` (AND/OR); `exclude` rejects; `matchUntagged: true` means "no stored tag of any
  source" (requires empty `include`/`exclude`, but **may** now carry a free-form `writeBack`).
  `writeBack: null` ⇒ read-only directory.
- **`static`** — pure container, no predicate, no direct pictures, read-only (its `writeBackEnabled`
  still seeds descendants' inherited default).
- **`drop`** — write-only inbox (feature 18): always shown, applies the fixed `onAdd` to every upload;
  always writable (ignores `writeBackEnabled` and the master switch). Over WebDAV it lists only its
  recent uploads (feature 39 §7). In `tree`, a drop dir is always shown with `child_count: 0`,
  `picture_count: 0` (when `counts=true`), and `writable: true`; `browse` returns an empty page.

Validation (server-side, on create/update) rejects: duplicate node ids, duplicate sibling names,
`collapsed` not under `tagRoot`, `minDepth > maxDepth` (when `maxDepth` is set), an unknown
`trashedDuplicate`, `matchUntagged` with a non-empty `include`/`exclude`, and a (non-untagged)
`writeBack` op-list that cannot satisfy/break the predicate. Mirror `include`/`exclude` entries,
`drop.onAdd`, and untagged `writeBack` op-lists only need to parse as tag paths.

#### `GET /api/authenticated/hierarchies`

List the user's hierarchies.

**Response `200`:** `Array<{ id: string; name: string; enabled: boolean }>`

#### `POST /api/authenticated/hierarchies`

Create a hierarchy. `config` defaults to an empty node tree when omitted; the server stores the
**normalized** config (defaults filled in).

**Request:**

```ts
{
    name: string;
    config ? : HierarchyConfig;
}
```

**Response `200`:**

```ts
interface HierarchyDetail {
    id: string;
    name: string;
    enabled: boolean;
    config: HierarchyConfig;
    created_at: string;
    updated_at: string;
}
```

**Errors:** 400 on invalid `config` or empty `name`; 409 if a hierarchy with that name already exists.

#### `GET /api/authenticated/hierarchies/{id}`

Get one hierarchy with its full `config`. **Response `200`:** `HierarchyDetail`. 404 if not found.

#### `PATCH /api/authenticated/hierarchies/{id}`

Update name / enabled / config (any subset; omitted fields unchanged). A supplied `config` is
re-validated.

**Request:** `{ name?: string; enabled?: boolean; config?: HierarchyConfig }`

**Response `200`:** `HierarchyDetail`.

#### `DELETE /api/authenticated/hierarchies/{id}`

**Response `200`:** `{ deleted: true }`. 404 if not found.

#### `GET /api/authenticated/hierarchies/{id}/tree`

Resolve the directory tree at a path (no pictures — cheap; for the sidebar).

**Query params:**
| Name | Type | Default | Description |
|---|---|---|---|
| `path` | `string` | `""` (root) | Slash-separated directory **names** (not ids), e.g. `Photos/Travel` |
| `depth` | `number` | `1` | How many levels of children to return |
| `counts` | `boolean` | `false` | When true, compute `picture_count` per directory and hide empty directories |

**Response `200`:**

```ts
{
    path: string;                  // echo of the resolved path
    directories: DirEntry[];
}

interface DirEntry {
    name: string;                  // append to `path` to navigate
    writable: boolean;
    child_count: number;           // number of child directories
    picture_count: number | null;  // null unless counts=true (count of this dir's direct files)
    children?: DirEntry[];         // present when depth > 1
}
```

Directory addressing uses **names**, not node ids. 404 if `path` does not resolve.

#### `GET /api/authenticated/hierarchies/{id}/browse`

Paginated pictures of one directory. The server resolves `path` into the directory's "most-specific
node wins" predicate and reuses the picture list machinery — the client only ever sends a `path`.

**Query params:** `path` (default root) plus the same pagination/filter params as
`GET /pictures`: `page`, `page_size`, `sort`, `order`, `trash`, `owned_only`,
`shared_with_me`, `captured_after`, `captured_before`, `gps`, `capture_date`, `missing_any`,
`sensitive`, `incomplete`, `near_time`, `near_lat`, `near_lng`, `thumbnail` (same presence/proximity semantics and
400s). Semantic search is not offered here (`sort=semantic_near` is a **400**).

**Response `200`:** identical shape to `GET /pictures` (`{ total, page, page_size, items }`). A
`static` directory (no direct files) returns an empty page.

#### WebDAV mount (token management)

Each hierarchy can be mounted as a WebDAV drive at `{scheme}://{back_domain}/webdav/{slug}`
(`slug` = the slugified hierarchy name). The mount is authenticated with HTTP **Basic** — the
username is the `@user` and the password is the per-hierarchy **token** below. The token is
stored encrypted at rest and shown here so the owner can paste it into a client. A `PUT` that ingests
a new picture honours an `X-OC-CTime` request header (unix seconds — the file's creation time, sent by
Nextcloud/ownCloud-style clients), stored as the picture's `original_file_created_at` source-file date
(feature 30 §10). A `PUT` returns `400` and stores nothing when it carries `Content-Range`, or when its body is
shorter than the length announced in `X-Expected-Entity-Length` or `OC-Total-Length`. So is a possibly incomplete
JPEG over an existing one that is not (`doc/features/45_incomplete_photos.md` §4). See `doc/features/06_webdav.md` §7.

```ts
interface WebdavResponse {
  url: string;          // mount URL — {scheme}://{back_domain}/webdav/{slug}
  token: string;        // Basic-auth password
  use_redirect: boolean; // true ⇒ reads 302-redirect to presigned URLs; false ⇒ backend proxies bytes
  enabled: boolean;      // mount is disabled when the hierarchy is disabled
}
```

#### `GET /api/authenticated/hierarchies/{id}/webdav`

Returns the mount URL and token, **minting a token on first access**.

**Response `200`:** `WebdavResponse`. 404 if the hierarchy is not found.

#### `POST /api/authenticated/hierarchies/{id}/webdav/regenerate`

Rotate the token (invalidates any currently-mounted client).

**Response `200`:** `WebdavResponse` with the new `token`.

#### `PATCH /api/authenticated/hierarchies/{id}/webdav`

Toggle the read strategy. **Request:** `{ use_redirect: boolean }`. **Response `200`:** `WebdavResponse`.

---

### 6.11 Batch operations (feature 14)

Every batch endpoint speaks one **selection descriptor**: a `query` (a homogenized
[`PictureFilter`](#picturefilter)) plus explicit id deltas. The effective set is
`(resolve(query) ∪ include_ids) \ exclude_ids`, always scoped server-side to the caller. Resolution
runs at **apply time** (`Ctrl+A` = "everything this query matches now"); the dry-run re-resolves
through the same path so the previewed count cannot diverge from the apply. See
`doc/features/14_better_batch_editing.md`.

```ts
interface PictureSelection {
  query?: PictureFilter | null;   // null ⇒ pure explicit set
  include_ids?: string[];         // pictures explicitly added
  exclude_ids?: string[];         // pictures subtracted from the query result
}
```

<a id="picturefilter"></a>

```ts
type PictureFilter =
  | { kind: "flat"; include_tags?: string[]; exclude_tags?: string[];
      exact?: string[];  // exactly-matched paths (strict tag nav)
      match?: "all" | "any"; untagged?: boolean;
      // shared scope/date/presence params:
  owned_only?: boolean; shared_with_me?: boolean;
  trash?: "exclude" | "include" | "only";
      captured_after?: string; captured_before?: string;
      gps?: "any" | "present" | "missing"; capture_date?: "any" | "present" | "missing";
      missing_any?: boolean;   // e.g. target "everything missing GPS" for a batch action
      sensitive?: "any" | "present" | "missing";   // Hidden mode: select-all skips veiled rows (feature 38)
      incomplete?: "any" | "present" | "missing" } // possibly incomplete originals (feature 45)
  | { kind: "hierarchy"; hierarchy_id: string; path: string;
      /* + the same shared scope/date/presence params */ };
```

The `flat` form mirrors `GET /pictures` (tag lists as arrays here, not comma strings). The
`hierarchy` form resolves the directory `path` to its "most-specific node wins" direct predicate,
AND-ed with the scope/date/presence params. Proximity **sorts** don't apply to a selection (a set,
not an ordered page); the same `missing_any` mutual-exclusion 400 applies.

Endpoints accepting a selection (all also accept a legacy `picture_ids` array as a pure explicit
set, and `dry_run: true`): `PATCH /tags`, `PATCH /pictures/exif`, `PATCH /pictures/creator`,
`POST /pictures/trash`, `POST /pictures/restore`, `POST /pictures/aggregate`.

**Dry-run breakdown** (returned by every batch write when `dry_run: true`, §6.1):

```ts
{
  affected: number;
  // EXIF batch only:
  edited?: number; suggested?: number; local_override?: number; unsupported?: number;
  // tags batch only:
  added?: number; removed?: number;
}
```

<a id="batch-download"></a>

#### `POST /api/authenticated/pictures/download`

The files of a selection, by capture date (undated last), for the client to fetch and zip (feature 46).

**Request:** `{ selection: PictureSelection }`

**Response `200`:**

```ts
Array<{
  id: string;
  filename: string | null;
  mime_type: string | null;
  file_size: number | null;
  captured_at: string | null;
}>
```

#### `POST /api/authenticated/pictures/download/urls`

Presigned originals. Ask for them as the download advances: they expire like those of `GET /pictures/{id}/url`.

**Request:** `{ picture_ids: string[] }` (at most 200, else `400`)

**Response `200`:** `Record<string, string>`, URL by picture id. A picture that cannot be fetched (not the caller's, grant
withdrawn, owner's backend unreachable) is absent.

#### `POST /api/authenticated/pictures/aggregate`

Type-aware aggregation over a selection (§4) — a server-side GROUP BY / conditional aggregate, so a
select-all of 10k pictures is never materialised or downloaded.

**Request:**

```ts
{
  selection: PictureSelection;
  sections?: Array<"summary" | "tags" | "exif">;   // default ["summary"]
  tag_provenance?: boolean;                          // default false; only meaningful with "tags"
}
```

**Response `200`:**

```ts
{
  // summary — always returned (all from the pictures row, zero joins)
  count: number; owned_count: number; received_count: number;
  total_file_size: number; trashed_count: number; owner_deleting_count: number;
  thumbnail_pending_count: number; duplicate_count: number;
  owners: Array<{ username: string; instance: string; count: number }>;  // distinct remote owners
  exif_sync: Record<ExifSyncStatus, number>;        // histogram incl. pending_job_creation
  creator?: FieldAggregate;                          // resolved-creator histogram (distinct), feature 26

  // tags — only when "tags" requested; ancestor-inclusive counts
  tags?: Array<{
    path: string; count: number; manual_count: number;
    removable_count: number;  // pictures holding a removable row here (manual or primary grouping)
    sources?: Array<{ source: TagSource; count: number }>;  // only when tag_provenance=true
  }>;

  // exif — only when "exif" requested; per-field, type-aware
  exif?: Record<string, FieldAggregate>;
}

type FieldAggregate =
  | { type: "distinct"; common: unknown | null; distinct: Array<{ value: unknown; count: number }>;
      distinct_overflow: number; null_count: number }
  | { type: "numeric"; min: number | null; max: number | null; avg: number | null; null_count: number }
  | { type: "date";    min: string | null; max: string | null; avg: string | null; null_count: number }
  | { type: "gps";     bbox: { lat_min; lat_max; lng_min; lng_max } | null;
      centroid: { lat; lng } | null; null_count: number };
```

`count == total` ⇒ the tag is on every selected picture; `count < total` ⇒ on some.
`removable_count` drives the remove affordance (batch remove deletes `manual` rows and primary
grouping rows, feature 40 §10.3).

---

### Invites & the invitation graph (feature 23 §6)

Per-user invite management, gated by the current `registration_mode`: `open`/`invite` → any user, `admin_invite` → admins only. **In resolver mode
these calls transparently forward to the resolver** (invites live in the resolver's DB; the invitee is `instance_pin`ned to the caller's backend), so
the frontend uses one surface across topologies.

**Invite-code semantics.** A `code` is 9 lowercase base36 chars, shown grouped (`ABC-DEF-GHI`). `max_uses`: `n>0` capped, `0` uncapped invitation,
`null` a **tracking referral link** — unlimited but valid only in `open` mode (a pure provenance link; inactive otherwise).

#### `POST /api/authenticated/invites`

Mint an invite. `403` if the current mode forbids the caller from minting. In **open** mode the body is ignored and a single, never-expiring tracking
referral link is returned (the caller's existing one if any — one referral per user). In gated modes a proper invitation is created. **Behind a
resolver
the resolver's `registration_mode` is authoritative** — the backend queries it (`/api/public/registration-info`) rather than trusting its own
standalone-only setting.

**Request:** `{ max_uses?: number | null; expires_in_days?: number | null }` (`max_uses` per the semantics above; `expires_in_days` null/omitted =
never).

**Response `200`:**

```ts
interface InviteResponse {
    code: string;
    max_uses: number | null;     // null = tracking referral, 0 = unlimited, n = capped
    uses: number;
    expires_at: string | null;   // ISO 8601
    created_by: string;          // minter username → the redeemer's invited_by
}
```

#### `GET /api/authenticated/invites`

List the caller's own invites. Returns `InviteResponse[]`.

#### `DELETE /api/authenticated/invites/{code}`

Revoke an invite. `403` unless the caller is the minter.

**Response `200`:** `{ "revoked": true }`.

#### `GET /api/authenticated/me/invitations`

The caller's invitation trace.

**Response `200`:** `{ invited_by: string | null; invited: string[] }`.

---

## 7. Admin Endpoints

All endpoints require a user JWT with `is_admin = true`. The admin check is on the `is_admin` JWT claim — there is no separate admin token type.

---

### `GET /api/admin/instance`

Instance health check.

**Response `200`:**

```ts
{
    global_domain: string;
    back_domain: string;
    db_connected: boolean;
    redis_connected: boolean;
    last_worker_activity_at: string | null;  // RFC3339 timestamp
}
```

---

### `GET /api/admin/stats`

Instance-wide analytics. **Cached for 60 seconds** in Redis.

**Response `200`:**

```ts
{
    user_count: number;
    owned_picture_count: number;
    received_picture_count: number;
    total_storage_bytes: number;
    job_counts: {
        pending: number;
        processing: number;
        completed: number;
        failed: number;
    }
    ;
    errored_share_count: number;
    pending_first_announcement_count: number;
    dirty_picture_count: number;
    last_worker_activity_at: string | null;
}
```

---

### `GET /api/admin/consistency`

Consistency check — identifies stuck/broken system state.

**Response `200`:**

```ts
{
    stuck_exif_pending_count: number;     // pictures with exif_sync_status='pending' but no active edit job
    pictures_without_thumbnail_count: number;  // pictures >30min old with no thumbnails
    broken_mapping_count: number;         // SharedTagMappingService rows whose IncomingShare was revoked
}
```

---

### `GET /api/admin/ml`

ML analysis backlog and storage (feature 40 §15).

**Response `200`:**

```ts
{
    enabled: boolean;                 // ml_enabled
    faces_enabled: boolean;           // ml_faces_enabled
    model_set: string;
    status: { pending: number; analyzed: number; unsupported: number; failed: number };  // untrashed rows
    live_jobs: number;                // ml_analyze jobs pending or processing
    analyses: number;
    reanalyzing: number;              // analyses flagged by `reanalyze-ml`, not yet replaced
    faces: number;
    storage_bytes: number;            // ml_analyses + ml_faces, indexes included
    oldest_pending_at: string | null; // ingest time of the oldest pending row
}
```

---

### `GET /api/admin/users`

List all users with storage usage.

**Response `200`:**

```ts
interface AdminUserResponse {
    id: string;
    username: string;
    email: string;
    display_name: string;
    is_admin: boolean;
    storage_bytes: number;            // billed total (maintained counter, feature 22)
    quota_bytes: number | null;       // null = unlimited
    breakdown: {                      // feature 22 four-cell breakdown
        originals_bytes: number;
        originals_trashed_bytes: number;
        versions_bytes: number;
        versions_trashed_bytes: number;
    };
    usage_ratio: number | null;       // storage_bytes / quota, null when unlimited
}
```

Returns `AdminUserResponse[]`. `storage_bytes` and `total_storage_bytes` (in `/admin/stats`) are the
maintained `user_storage` counter, no longer a live `SUM(file_size)`.

---

### `POST /api/admin/users`

Create a user (admin override, bypasses resolver routing).

**Request:**

```ts
{
    username: string;
    email: string;
    display_name: string;
    password: string;
    is_admin ? : boolean;  // default false
}
```

**Response `200`:** `AdminUserResponse`

---

### `PATCH /api/admin/users/{id}`

Update a user's display name, admin role, quota or password.

**Path params:** `id: string`

**Request:**

```ts
{
    display_name ? : string;
    is_admin ? : boolean;
    storage_quota_bytes ? : number | null;  // feature 22: omit = unchanged; null = unlimited; number = cap
    password ? : string;  // policy as at creation, else 400; applied first; revokes all the user's refresh tokens
}
```

Lowering `storage_quota_bytes` below current usage leaves stored bytes intact and blocks new writes
until the user frees space.

**Response `200`:** `AdminUserResponse`

---

### `DELETE /api/admin/users/{id}`

Delete a user.

**Path params:** `id: string`

**Response `200`:**

```ts
{
    deleted: true
}
```

---

### `GET /api/admin/users/{id}/stats`

Per-user analytics. **Cached for 120 seconds** in Redis.

**Path params:** `id: string`

**Response `200`:**

```ts
{
    owned_picture_count: number;
    received_picture_count: number;
    storage_bytes: number;            // billed total (maintained counter, feature 22)
    quota_bytes: number | null;
    originals_bytes: number;
    originals_trashed_bytes: number;
    versions_bytes: number;
    versions_trashed_bytes: number;
    usage_ratio: number | null;
    job_counts: {
        pending: number;
        processing: number;
        completed: number;
        failed: number;
    }
    ;
    outgoing_share_counts: Record<ShareStatus, number>;
    incoming_share_counts: Record<ShareStatus, number>;
    dirty_picture_count: number;
    errored_share_count: number;
}
```

**Errors:** 404 if user not found.

---

### `GET /api/admin/users/{id}/storage-audit`

The S3 truth check (feature 22 §8.3). Walks the user's files of each kind, whichever
buckets hold them, and returns measured `(object_count, bytes)` per kind alongside the DB breakdown and a drift figure.
**Redis-cached** (listing cost scales with object count); the only way to see thumbnail bytes
(untracked in the DB).

**Path params:** `id: string`

**Response `200`:**

```ts
{
    buckets: {
        pictures: { object_count: number; total_bytes: number };
        versions: { object_count: number; total_bytes: number };
        thumbnails_small: { object_count: number; total_bytes: number };
        thumbnails_medium: { object_count: number; total_bytes: number };
        thumbnails_large: { object_count: number; total_bytes: number };
        staging: { object_count: number; total_bytes: number };
    };
    thumbnails_bytes: number;         // small + medium + large (free, untracked)
    db_breakdown: { originals_bytes; originals_trashed_bytes; versions_bytes; versions_trashed_bytes };
    db_billed_bytes: number;
    s3_billed_bytes: number;          // measured originals + versions
    drift_bytes: number;              // db_billed - s3_billed; nonzero → drift to reconcile
}
```

---

### `GET /api/admin/users/{id}/shares`

Get all shares (outgoing and incoming) for a user. Useful for diagnosing stuck/errored shares.

**Path params:** `id: string`

**Response `200`:**

```ts
{
    outgoing: OutgoingShareRow[];
    incoming: IncomingShareRow[];
}

interface OutgoingShareRow {
    id: string;
    owner_id: string;
    tag_path: string;
    recipient_username: string;
    recipient_instance: string;
    allow_share_back: boolean;
    future: boolean;
    status: ShareStatus;
    created_at: string;
    revoked_at: string | null;
}

interface IncomingShareRow {
    id: string;
    recipient_id: string;
    sender_username: string;
    sender_instance: string;
    outgoing_share_id: string;
    local_mapping_service_id: string | null;
    status: ShareStatus;
    allow_share_back: boolean;
    created_at: string;
    revoked_at: string | null;
}
```

**Errors:** 404 if user not found.

---

### `POST /api/admin/users/{id}/pipeline/wake`

Force-wake the tagging pipeline for a specific user immediately (bypasses the coalescing delay).

**Path params:** `id: string`

**Response `200`:**

```ts
{
    woken: true
}
```

**Errors:** 404 if user not found.

---

### `GET /api/admin/jobs`

List jobs with optional filters.

**Query params:**
| Name | Type | Default | Description |
|---|---|---|---|
| `status` | `JobStatus` | — | Filter by job status |
| `type` | `JobType` | — | Filter by job type |
| `user_id` | `string` | — | Filter by owner UUID |
| `limit` | `number` | `50` | Max results (1–200) |
| `offset` | `number` | `0` | Pagination offset |

**Response `200`:** `AdminJobResponse[]`

```ts
interface AdminJobResponse {
    id: string;
    owner_id: string;
    owner_username: string;
    job_type: JobType;
    status: JobStatus;
    retry_count: number;
    max_retries: number;
    error_message: string | null;
    picture_id: string | null;
    claimed_by: string | null;
    created_at: string;
    started_at: string | null;
    completed_at: string | null;
}
```

Note: `config` and `result` JSONB columns are not included in admin responses.

---

### `GET /api/admin/jobs/stale`

List jobs currently stuck in `processing` state beyond the processing timeout (default 600s).

**Response `200`:** `AdminJobResponse[]` ordered by `started_at ASC`.

---

### `POST /api/admin/jobs/{id}/reset`

Force-reset a non-completed job back to `pending`. Clears claim state and resets `retry_count` to 0.

**Path params:** `id: string`

**Response `200`:** `AdminJobResponse` (updated row).

**Errors:** 404 if not found or already `completed`.

---

### `POST /api/admin/jobs/{id}/cancel`

Permanently fail a job (admin force-cancel). Sets `status = "failed"`.

**Path params:** `id: string`

**Response `200`:** `AdminJobResponse` (updated row).

**Errors:** 404 if not found or already in a terminal state.

---

### `POST /api/admin/pictures/regenerate-thumbnails`

Bulk (re)enqueue `gen_thumbnail` jobs — which also (re)compute the metadata-stripped `content_hash`
(feature 11). Useful to repair pictures whose thumbnail job failed, or to backfill `content_hash`
across the library.

**Request:**

```ts
{
  scope?: "missing" | "all";   // default "missing"
  reextract_exif?: boolean;    // default false
  limit?: number;              // 1–100000, default 10000
}
```

- `scope: "missing"` — owned pictures with a **thumbnailable** MIME, no thumbnail, older than
  30 minutes (failed/never-run jobs). Non-thumbnailable formats are skipped so they aren't
  re-enqueued forever.
- `scope: "all"` — every owned picture (e.g. to recompute `content_hash` library-wide).
- `reextract_exif: true` also re-extracts EXIF from the file (`is_initial`) and stamps the touched
  rows `extracting`, so an edit cannot race the in-flight extraction (feature 33 §8); the default
  recomputes thumbnails/hashes/`content_hash` only, leaving stored EXIF and status untouched. It skips the
  pictures whose file lacks an edit of the library (feature 31 §3.5).

Pictures with an in-flight `gen_thumbnail` job are skipped. Received pictures are never included.

**Response `200`:** `{ enqueued: number }`

---

### `POST /api/admin/pictures/recheck-exif`

Re-extract EXIF for pictures whose stored verdict may be stale (feature 33 §8) — after an allowlist
bump, an engine upgrade, a tool outage, or the extractor learning a new field. The work is handed to
the `exif_recheck` routine, which drains the scope in bounded batches (`exif_recheck_batch`) along a
keyset cursor, so a library-wide match cannot enqueue a million jobs at once and no row is re-read
twice in one sweep. Returns as soon as the sweep is triggered.

**Request:**

```ts
{
  scope?: "mime" | "file" | "failed" | "synced";  // default "mime"
  mime_types?: string[];               // optional narrowing of `mime` to the MIMEs that just became supported
}
```

- `scope: "mime"` — rows in `unsupported_mime`; the normal case after an allowlist bump.
- `scope: "file"` — rows in `unsupported_file`, after a read-engine upgrade. Rare and mostly futile.
- `scope: "failed"` — rows in `extract_failed`, after a tool outage.
- `scope: "synced"` — rows in `synced` that have observed their own file (`file_exif` set), after
  the extractor learns a new field (feature 36 §5). Those listed by `unwritten-edits` below are skipped,
  and their number is logged.

Rows holding unsynced DB edits (`pending`, `pending_job_creation`, `write_failed`) are never in
scope, and rows with a `gen_thumbnail` job already in flight are skipped. Each swept row is stamped
`extracting`. A row that already has thumbnails is re-read **without** regenerating them.

**Response `200`:** `{ started: true }`

---

### `GET /api/admin/pictures/unwritten-edits`

Pictures marked `synced` whose file lacks a metadata edit of the library (feature 31 §3.5), in the order they were
added. Read-only; it compares stored values and reads no file.

**Query params:** `limit` (default 50, 1–200), `offset` (default 0).

**Response `200`:**

```ts
{
    total: number;           // all of them, whatever the page
    pictures: {
        picture_id: string;
        owner_id: string;
        owner_username: string;
        mime_type: string | null;
        // What differs, never the values: "captured_at" | "gps_lat" | "gps_lng" | "gps_alt" | "gps_accuracy_m" | "orientation" |
        // "camera_brand" | "camera_model" | "focal_length_mm" | "f_number" | "iso_speed" | "exposure_time"
        fields: string[];
    }[];
}
```

---

### `POST /api/admin/pictures/unwritten-edits/write`

Queue the library's metadata of all of them to be written to their files, through the usual reconcile: they become
`pending_job_creation`, then `synced`, or `write_failed` when the format cannot hold a value. No body.

**Response `200`:** `{ queued: number }`

---

### `GET /api/admin/pictures/incomplete-scan`

Scan for possibly incomplete originals (feature 45 §3). Counts only: nothing says which photos.

**Response `200`:**

```ts
{
    scan: {                      // null until a first scan is started
        status: "running" | "stopped" | "finished";
        checked: number;         // photos visited; the next three are part of it
        incomplete: number;
        undecided: number;       // read, but the check cannot tell
        failed: number;          // could not be read; a new scan tries them again
        started_at: string;      // naive UTC datetime
        finished_at: string | null;
    } | null;
    users: {                     // those with at least one of the two, by name; trashed photos do not count
        user_id: string;
        username: string;
        incomplete: number;
        unchecked: number;       // JPEG originals without a verdict
    }[];
}
```

### `POST /api/admin/pictures/incomplete-scan/start`

Start a scan, or resume a stopped one. It runs in the background, one photo every `incomplete_scan_pause_ms`, and
survives a restart. No effect on a running one. No body. **Response `200`:** as the `GET`.

### `POST /api/admin/pictures/incomplete-scan/stop`

Stop it after the current photo. No body. **Response `200`:** as the `GET`.

---

### `POST /api/admin/pictures/retry-ml`

Retry ML analysis (feature 40 §5.3): every live picture whose `ml_status` is `failed` goes back to
`pending` (the owner pull of a received one is asked afresh), in bounded batches (`ml_drain_batch`),
then the `ml_drain` routine is woken to enqueue the `ml_analyze` jobs. `unsupported` pictures need
no retry: one that gains a thumbnail is re-pended by the drain. No body.

**Response `200`:** `{ reset: number }`

---

### `POST /api/admin/pictures/reanalyze-ml`

Re-analyse every picture (feature 40 §5.3): every **local** analysis of the current model set that a
live, analysed, analysable row carries is flagged (`ml_analyses.reanalyze`, one statement), then
`ml_drain` is woken. Received analyses are left to the owner pull. A flagged analysis stays in use
until its replacement lands; the drain enqueues its key, and clears flags no row can reach any more.
The new result replaces it in place: each old face is matched one-to-one to a new face (greedy by
IoU, ≥ 0.5) and its pins, holds, *not a person* flags and owner hints move to it; the unmatched ones
are dropped. A job that dies keeps the old analysis and clears the flag. `GET /api/admin/ml` counts
the flagged ones (`reanalyzing`). No body. A `PUT /pictures/{id}/faces/{face_id}` racing the
replacement of its face is a `409`.

**Response `200`:** `{ flagged: number }`

---

### `GET /api/admin/shares/errored`

List all outgoing shares in `errored` state across all users.

**Response `200`:**

```ts
interface ErroredShareResponse {
    id: string;
    owner_id: string;
    owner_username: string;
    tag_path: string;
    recipient_username: string;
    recipient_instance: string;
    next_retry_at: string | null;
    last_error_at: string | null;
    created_at: string;
}
```

Returns `ErroredShareResponse[]`.

---

### `POST /api/admin/shares/outgoing/{id}/force-reconcile`

Clear the retry backoff on an `errored` or `pending_first_announcement` share and immediately wake the owner's pipeline.

**Path params:** `id: string`

**Response `200`:**

```ts
{
    reconcile_triggered: true
}
```

**Errors:** 404 if share not found or not in a recoverable state.

---

### `GET /api/admin/federation/instances`

List all remote federated instances known to this backend (derived from share records).

**Response `200`:**

```ts
interface FederationInstanceResponse {
    instance: string;               // global domain
    outgoing_share_count: number;
    incoming_share_count: number;
    errored_share_count: number;
}
```

Returns `FederationInstanceResponse[]`.

---

### `GET /api/admin/rate-limits`

Recent rate-limit-rejection activity for the admin "Rate limiting" tab (feature 28 §9.3). Rejections
are recorded per-minute per category in Redis (`login`, `public_unlock`, `register`, `public_upload`, `federation`,
`presign`), retained for `RATE_LIMIT_EVENT_RETENTION_SECS`.

**Response `200`:**

```ts
interface RateLimitsResponse {
    buckets: { category: string; minute_epoch: number; count: number }[]; // newest first
    attack_suspected: boolean;   // a category exceeded the threshold in the last few minutes
}
```

---

### Runtime settings (feature 23 §4)

The operational half of the backend's config lives in a layered runtime engine (`default → env(locks) → DB override`), hot-swapped and editable from
the admin dashboard. Core secrets/topology stay env-only. See [`03_BACKEND_ARCHITECTURE.md`](03_BACKEND_ARCHITECTURE.md) and
[`doc/features/23_resolver_admin_and_runtime_config.md`](features/23_resolver_admin_and_runtime_config.md).

#### `GET /api/admin/settings`

Every runtime field with its value, provenance and metadata for the dashboard.

**Response `200`:** `FieldMeta[]`, each:

```ts
interface FieldMeta {
    key: string;
    env: string;                                  // the env var that sets/locks it
    group: string;                                // UI grouping ("Routines", "Sharing", …)
    value?: unknown;                              // omitted for a secret
    is_set: boolean;
    default_value: unknown | null;
    source: "default" | "env" | "db";
    locked: boolean;                              // source == "env" → read-only ("defined by environment")
    runtime_editable: boolean;                    // false = core/env-only (secrets, topology)
    restart_required: boolean;
    secret: boolean;
    nullable: boolean;
    kind: string;                                 // "string" | "u64" | "bool" | "enum" | …
    variants?: string[];                          // for enum fields
    routine?: string;                             // the routine this field tunes, if any
    description: string;
    example: string;
}
```

#### `PATCH /api/admin/settings`

Set a DB override for one field. Rejects unknown (`400`), core/non-editable (`400`), env-locked (`409`), or mistyped (`400`) values; otherwise
coerces, persists, and hot-swaps the snapshot.

**Request:** `{ key: string; value: unknown }` **Response `200`:** the refreshed `FieldMeta[]`.

#### `DELETE /api/admin/settings/{key}`

Clear a field's DB override (revert to env/default). `409` if the field is env-locked (no override to clear).

**Response `200`:** the refreshed `FieldMeta[]`.

#### `GET /api/admin/routines`

Live status of every background routine plus the settings fields that tune it (for inline editing).

**Response `200`:**

```ts
interface RoutineInfo {
    name: string;
    last_started_at: number | null;   // epoch seconds
    last_finished_at: number | null;
    last_error: string | null;
    in_flight: number;
    total_runs: number;
    settings: FieldMeta[];            // the routine's interval/batch fields
}
```

Returns `RoutineInfo[]`.

#### `POST /api/admin/routines/{name}/trigger`

Manually fire a routine's sweep now (e.g. the purge sweep or pipeline). `404` for an unknown routine name.

**Response `200`:** `{ "triggered": true, "routine": string }`.

### Invites (feature 24)

#### `GET /api/admin/invites`

Every **local** invite (the dashboard groups them by `created_by`). In resolver mode invites live on the resolver, so this is empty and invites are
managed from the fleet dashboard. Returns `InviteResponse[]` (see §6 Invites).

#### `DELETE /api/admin/invites/{code}`

Revoke **any** local invite (admin). **Response `200`:** `{ "revoked": true }`.

---

## 8. Federation & Worker Endpoints (for reference only)

These endpoints are called by other backend instances and workers respectively. The frontend **never calls these directly**. They are documented here
for completeness.

### Federation (`/api/federation/*`)

All require a federation JWT (pairwise, issued by the target instance).

| Method | Path                               | Description                                                                          |
|--------|------------------------------------|--------------------------------------------------------------------------------------|
| `POST` | `/api/federation/auth/request`     | Request a federation JWT from another instance (`400` for anything but a plain domain, `429` per client IP, `503` when the domain cannot be reached) |
| `POST` | `/api/federation/auth/grant`       | Receive a federation JWT (`ttl_secs`, relative — feature 28 §4.4)                    |
| `POST` | `/api/federation/message`          | The single typed, versioned message envelope (feature 28 §5) — see below             |
| `POST` | `/api/federation/pictures/presign` | Get presigned URLs using per-picture tokens (no JWT required); response `expires_at` |

**One message envelope (feature 28 §5).** The eight per-verb routes
(`shares/announce|accept|reject|revoke`, `shares/public/claim`, `pictures/announce|unannounce|edit_request`)
were replaced by one authenticated `POST /api/federation/message`. The body is
`{ "msg_version": <u16>, "type": "<verb>", ...verb fields }`; the response is a tagged
`FederationResponse` (`{ "type": "ack" | "share_announce" | "pictures_announce" | "public_share_claim" | "picture_edit" | "pictures_ml_analyses" , ... }`).
`type` ∈ `share_announce`, `share_accept`, `share_reject`, `share_revoke`, `public_share_claim`,
`pictures_announce`, `pictures_unannounce`, `picture_edit_request`, `pictures_ml_analyses`.

**`public_share_claim`** `{ token, unlock_token?, requester_username, requester_instance }`: the owner
answers `403` for a password-gated share unless `unlock_token` is its own unlock JWT for that share.

**`pictures_ml_analyses` (feature 40 §14, v1).** Sent by a recipient's backend to the **origin
owner's** backend. Authorised per item by the picture token (as `presign`), not by the peer, so a
transitive recipient asks the origin. Hardcoded ceiling `MAX_ML_ANALYSES_BATCH = 1_000` items (the
sender batches 100).

```ts
// request
{ items: { picture_token: string; ml_key: string }[] }
// response: one item per request item
{ items: ({ picture_token: string; ml_key: string /* echoed */ } & (
    | { status: "analysis"; model_set: string; embedding: number[]; faces: MlFace[];
        hints: { face_index: number; bbox: [number, number, number, number];
                 identity?: string /* @user:domain */; name?: string /* exactly one */ }[] }
    | { status: "not_yet" }        // the owner may still analyse it, or its key differs for now
    | { status: "unavailable" }    // owner ML off, unknown token, trashed / unsupported / failed picture
  ))[] }
```

Hints cover faces the owner's people model placed on a person linked to an identity, or named with
`share_name` on (its display name, else its slug; unnamed `Person_N` never), and only when the owner's
faces are on. The recipient validates dimensions, finite values, unit norm (± 0.01), at most
`MAX_REMOTE_FACES = 256` faces, boxes inside [0, 1] with a positive area, landmarks and scores in
[0, 1], and analyses locally on anything invalid; hints beyond the face count, with a bad box or
`face_index`, a malformed identity or a blank name are dropped.

- **Protocol version — per-message, exact match (§5.4).** Each type owns a `VERSION` (currently `1`). A
  mismatch returns **`426 Upgrade Required`** with body
  `{ "error": "version_mismatch", "message_type", "receiver_version" }`; the caller turns that into a
  directional "your/their instance is out of date" error.
- **Errors (§6.2).** Connect/timeout/peer-`5xx` → `503` ("recipient unreachable — try later"); peer-`4xx`
  keeps its specific meaning (`404`/`403`/`409`/`400`).
- **Rate limiting (§9).** Per-peer-domain frequency limit (`FEDERATION_RATE_MAX`/`_WINDOW_SECS`) +
  hardcoded `MAX_ANNOUNCE_BATCH = 10_000` on inbound `pictures`/`picture_ids`.

The `presign` endpoint is notable: it is called by the **recipient backend** on behalf of the recipient's frontend when fetching a picture owned by
the sender. The frontend does not call it directly — the `GET /api/authenticated/pictures/{id}/url` endpoint handles cross-instance presigning
transparently. Per-IP rate-limited (`FEDERATION_PRESIGN_RATE_MAX`), hardcoded `MAX_PRESIGN_BATCH = 10_000`,
and each result now carries an `expires_at` so the recipient caches under a truthful lifetime (§10). A
picture whose owner backend is unreachable is flagged `owner_reachable=false` on the `GET /pictures` list
item (§3) and yields `503` on `GET /pictures/{id}/url` (not `500`).

### Worker (`/api/worker/*`)

All require a worker JWT (`WORKER_JWT_SECRET`, 300s TTL).

| Method | Path                             | Description                                                              |
|--------|----------------------------------|--------------------------------------------------------------------------|
| `GET`  | `/api/worker/jobs/next`          | Claim next pending job (`?types=` csv filter; lowest `priority`, then oldest); returns job + presigned S3 URLs + `claim_token` |
| `POST` | `/api/worker/jobs/{id}/respond`  | The single terminal response for a claimed job (replaces `/complete` + `/fail`) |

`JobResponse` is `claim_token` plus two flattened enums:

```ts
// `outcome` — how the job ended. Replaces `/complete` vs `/fail` and its `permanent` bool.
{ outcome: "done" }
{ outcome: "retry",  error: string }   // transient; retried while the budget lasts
{ outcome: "failed", error: string }   // terminal; skips the retry budget

// `job` — what it produced, per job type. An ML job has no picture fields at all.
{ job: "gen_thumbnail", exif, thumbnails_generated, blurhash, file_size, file_hash, file_incomplete?, content_hash, width, height }
{ job: "edit_picture",  ...same }
{ job: "ml", analysis: MlAnalysis | null }   // null when the job died before producing it
```

An `ml_analyze` claim (feature 40 §5.2) binds `config.ml_key` / `config.orientation` to the picture's
live state and `config.faces` to the instance `ml_faces_enabled` (persisted on the job), and sets
`presigned_read` to the **`large` thumbnail** (`mime_type` is `null`), or `null` when there is none or it
cannot be presigned. When another instance gave that URL, the claim has `peer_read: { allowed_networks:
string[]; https_only: boolean }`, the rules the worker must fetch it under (feature 07 §2.13); the field is
absent for a file in the backend's own storage. The product is recorded for the bound key (every row carrying it turns `analyzed`);
an analysis from another model set, with wrong dimensions or non-finite values is a `400`, and a dead
job fails the key's pending rows:

```ts
type MlAnalysis = { model_set: string; embedding: number[] /* 768 */; faces: MlFace[] };
type MlFace = {
  bbox: [number, number, number, number];  // x, y, w, h — raw-pixel frame, normalised to [0, 1]
  landmarks: number[];                     // 5 × (x, y): right eye, left eye, nose, mouth corners
  score: number; eligible: boolean; embedding: number[] /* 512 */;
};
```

The product is reported **whatever the outcome**: a job that extracted EXIF and then died on the
thumbnailer still records its read (feature 33 §6.5), and on `edit_picture` the `exif` variant is
what separates `unsupported_mime` from `unsupported_file` (§4.4). A `retry` that still has budget
re-queues the job and settles nothing. `409` if the `claim_token` is stale or the job is not
`processing`.

### Resolver provisioning (`/api/resolver/*`) & heartbeat (feature 23 §3)

Called by the resolver, not the frontend. As of feature 23 these are authed by a **backend-signed `ResolverDelegation`** token (the backend is the
token authority; the resolver replays the token it received via its last heartbeat), not the old shared-secret. The backend also runs a
`ResolverHeartbeat` routine that `POST`s a fresh delegation token + fleet metrics to the resolver's `POST /api/backends/heartbeat`. The full resolver
surface (`/api/resolver-admin/*`, resolution, registration routing, config-matrix, per-instance proxy) is catalogued in
[`07_RESOLVER_ARCHITECTURE.md`](07_RESOLVER_ARCHITECTURE.md).

---

## 9. Bootstrap & resolution (`/archypix-resolver/*`, feature 25)

Two fixed, CORS-open, directly-callable paths at whatever domain is queried. They replace the old
`.well-known/webfinger` (dropped entirely — no RFC-compliant use here, and it risked colliding with
real WebFinger/Matrix discovery). **Both a resolver and a backend answer both routes**: a backend
serves `resolve` too so a single-domain deployment whose backend domain differs from the global domain
(and runs no resolver) can forward `/archypix-resolver/` from the global domain to the backend and
still resolve in one hop. Everything else on a resolver is nested under the same
`/archypix-resolver/` prefix (see [`07_RESOLVER_ARCHITECTURE.md`](07_RESOLVER_ARCHITECTURE.md)); the
backend keeps its own `/api/*` unprefixed.

### `GET /archypix-resolver/info`

**Auth:** None. Bootstrap discovery — the frontend calls this once against a domain before
login/register to learn where the heavier surface lives and whether a fleet dashboard exists.

**Response `200`:**

```ts
{
    is_resolver: boolean;   // true ⇒ a resolver fronts this domain (a fleet dashboard exists)
    api_url: string;        // base for ${api_url}/api/public/register (always) and
                            // ${api_url}/api/resolver-admin/... (when is_resolver).
                            // resolver ⇒ "https://example.com/archypix-resolver";
                            // standalone backend ⇒ its own public URL "https://archypix.example.com"
    version: string;        // the answering resolver's / backend's version + build commit,
                            // e.g. "1.0.0 (a1b2c3d4e5f6)"
    demo?: {                // feature 42: only on a backend in demo mode
        username: string;   // the demo account, prefilled by the login page
        password: string;
        status: "seeding" | "processing" | "ready" | "failed";
        error?: string;     // when failed
        warnings?: string[];// e.g. a person left unnamed
    };
}
```

Every backend serves this route at its own domain (so the front can read its version even behind a
resolver); `resolve` below is served by a standalone backend only. `demo.status`: `seeding` while the
demo accounts are rebuilt and people named, `processing` while their jobs, ML backlog or pipeline
still run, `ready` once idle, `failed` on an invalid fixture or a failed reset/upload.

### `GET /archypix-resolver/resolve`

**Auth:** None. The federation/login **hot path** — resolves `@user:domain` to its owning backend in
one HTTP call. A resolver returns the mapped backend; a backend confirms the user lives here and
returns **its own** public URL (same shape).

**Query params:**
| Name | Type | Required | Description |
|---|---|---|---|
| `user` | `string` | yes | The username to resolve |
| `domain` | `string` | yes | Must match this server's global domain |

**Response `200`:** `{ backend_url: string }` — the owning backend URL (scheme + host).

**Errors:** `404` for an unknown user or a mismatched domain. Federation clients treat a `404` as "no
`resolve` endpoint here at all" (no resolver, prefix not forwarded) and fall back to the domain itself
as the backend, so a bare standalone instance still resolves.

---

## 10. Shared Type Reference

```ts
// Job types
type JobType = "gen_thumbnail" | "edit_picture" | "ml_analyze";

// Job statuses
type JobStatus = "pending" | "processing" | "completed" | "failed";

// Share statuses
type ShareStatus =
    | "pending"                      // announced, awaiting recipient acceptance
    | "pending_first_announcement"   // accepted, pipeline is delivering pictures
    | "active"                       // fully operational
    | "errored"                      // delivery failed, pipeline will retry with backoff
    | "revoked"                      // sender revoked the share
    | "tombstoned";                  // recipient rejected the share

// Tagging service types
type ServiceType = "shared_tag_mapping" | "rule" | "segmentation" | "grouping";

// Versioning modes
type VersioningMode =
    | "none"             // never snapshot
    | "original_copy"    // snapshot the original once (on first edit)
    | "full_versioning"; // snapshot before every visual edit

// EXIF sync status. Every value is set by an observation, never by a schema default (feature 33 §4);
// the column has no DEFAULT and each insert path states its own.
type ExifSyncStatus =
        | "synced"               // no outstanding sync work
        | "pending"              // edit_picture job is in flight reconciling the file
        | "pending_job_creation" // batch edit applied set-based; the drain will create the reconcile job (feature 14 §5)
        | "extracting"           // the file has not been read yet — the only state that refuses edits (409)
        | "extract_failed"       // the extraction never returned an answer; edits are allowed and repair the row
        | "unsupported_mime"     // format cannot receive EXIF writes; DB is updated, file is not
        | "unsupported_file"     // both read engines ran and neither could open the file
        | "write_failed";        // the file write failed permanently; DB and file diverge (feature 31)

// `pending_job_creation` is an internal worklist marker and renders as "pending"; received rows
// carry no meaningful value (they never reach the write path) and render no sync badge at all.

// Picture variants (thumbnail sizes)
type PictureVariant = "original" | "small" | "medium" | "large";

// Tag sources (for provenance display)
type TagSource = "manual" | "rule" | "segment" | "share_mapping" | "incoming_share";

// Editable EXIF fields
type ExifField =
    | "captured_at"
    | "gps_lat"
    | "gps_lng"
    | "gps_alt"
    | "gps_accuracy_m"
    | "orientation"
    | "camera_brand"
    | "camera_model"
    | "focal_length_mm"
    | "f_number"
    | "iso_speed"
    | "exposure_time_num"
    | "exposure_time_den";
```

---

## 11. Key Frontend Behaviours

**Tag paths** — all requests and responses use wire form (`Photos.Travel.Alps`). Display form is `/Photos/Travel/Alps`. Convert via
`src/lib/utils.ts:TagPath`.

**Picture orientation** — thumbnails/originals are raw pixels; the client rotates at display time from the `orientation` field (1–8). Rotating is a
normal EXIF edit (`set: { orientation }`).

**Presigned URLs** — valid ~15 minutes; cache with `staleTime ≤ 10 min`. Use the `thumbnail` query param on `GET /pictures` to embed URLs in list
items and avoid per-card round-trips.

**Pipeline wakeup** — these mutations wake the tagging pipeline asynchronously: `POST /uploads/{id}/complete`, `PATCH /tags`, `POST /tags/changes`,
`POST /tags/rename`, `PATCH /tagging-services/{id}`, `POST /tagging-services`, `DELETE /tagging-services/{id}`. Tags converge in the background; the
frontend does not need to poll.

**EXIF sync polling** — after `POST /pictures/{id}/edit`, if `exif_sync_status = "pending"`, poll `GET /jobs/{job_id}` until `completed` or `failed`. A completion can land on `pending_job_creation` (an edit arrived while the job ran — the drain enqueues the follow-up) or on `write_failed`, where the sync failed permanently: show the error and offer Retry (`/exif/resync`) or Revert to file (`/exif/revert`). A row in `extract_failed` offers Re-extract (`/exif/reextract`) instead — nothing ever read the file, so the fix is a read, not a write.
Use exponential backoff (1s, 2s, 4s, …, stop ~30s).

**Received pictures** — `owned = false` indicates a received picture; `owner_username`/`owner_instance` identify the true owner.
`GET /pictures/{id}/url` handles cross-instance presigning transparently. Received pictures cannot have EXIF edited.

**Share workflow** — outgoing share: `pending` → recipient accepts → `pending_first_announcement` → pipeline delivers → `active`. ShareBack: pass
`shareback_of = <incoming_share_id>`; if `allow_share_back = true` on the original share, the new share auto-activates and a `SharedTagMappingService`
rule is created automatically.
