# Feature 41: Onboarding, opinionated defaults & PWA

## 0. Status

**Implemented** (backend, frontend, tests). The choices made with the user are in §7, the deviations taken while building in §10.

Two roadmap items under *Toward a real product*, the last before v1.0:

- **Onboarding & opinionated defaults** — a fresh account organizes itself out of the box, advanced
  concepts stay out of sight until needed, and the UI speaks the user's words.
- **PWA viewer** — install on a phone, view / receive / organize without a native app.

## 1. Problem

A new user today lands on an **empty, unstructured** library:

- No tagging service, hierarchy, grouping model or tree exists. Uploads sit untagged at the root; the
  people model only appears on first use (40 §7); concepts and timeline models must be created by
  hand, each with a tree whose options (primary, `unmatched`, `layout`) need feature 40 to understand.
- WebDAV needs a hierarchy, which needs nodes, which need tags. The *Phone camera sync* preset exists
  but is buried in *New hierarchy*.
- The first screen exposes the engine: *Tagging services*, *Models*, *Hierarchies*, nodes, predicates,
  write-back, scope gates, primary trees, `SharedToMe`, source names. All correct, none legible to
  someone who wants their photos sorted.
- On a phone the app is a website: no install, no icon, no safe-area handling, no way to send photos
  to it from the system share sheet.

## 2. Starter setup (what a fresh account gets)

### 2.1 Where it lives: one backend-defined pack, seeded at registration

The defaults are a **starter pack** defined once in the backend (`services::starter`), built from the
existing domain types and validated by the same code as the CRUD endpoints. It is applied:

- **at account creation**, inside `services::users::create_user` — so it covers standalone register,
  resolver-forwarded register (`api/resolver/handlers.rs`) and admin-created users alike, and a user
  who only ever syncs over WebDAV or the demo instance (v1.0 step 2) still gets an organized library;
- **on demand** by `POST /api/authenticated/me/starter` `{add, remove}`, for existing accounts and for
  re-adding a piece the user deleted (*Settings → Organisation*) or dropping one from the Welcome dialog.

Rejected: running it as a template from the front (N non-atomic calls, invisible to WebDAV-only and
admin-created users, a second copy of config shapes the backend already validates).

Each piece is **idempotent by its tag root**: it is skipped when that root is already in use (any
service root, grouping root, or tag under it), so applying the pack to an organized library never
collides. An instance setting `starter_pack` (list of piece ids, default all) lets an operator
trim it; `[]` disables seeding.

### 2.2 The pieces (balanced, with disabled extras)

| Piece      | What is created                                                                                                                                         | Tags produced                         |
|:-----------|:--------------------------------------------------------------------------------------------------------------------------------------------------------|:--------------------------------------|
| `years`    | Segmentation service `Years` (feature 20): one band `{year}`, catch-all `Undated`                                                                        | `Years.2024`, `Years.Undated`         |
| `timeline` | Timeline model (40 §7.3, default thresholds) + three trees: primary `Timeline` (`layout: [year]`, events and zones: where corrections go), read-only views `Trips` (`select.kinds: [events]`, `layout: [year]`) and `Places` (`select.kinds: [zones]`) | `Timeline.2024.Rome_2024_05`, `Trips.2024.Rome_2024_05`, `Places.Lyon` |
| `people`   | People model + primary tree `People`, flat, `unmatched: Unknown`, unnamed on. **Only when `faces_enabled`**; turning faces on later offers it.             | `People.Alice`, `People.Person_3`     |
| `kinds`    | Concepts model + primary tree `Kinds`, flat groups from `ml_concepts_default_list` (screenshot, document, receipt, whiteboard, meme, food…), no `unmatched` | `Kinds.Screenshot`                    |
| `library`  | Hierarchy *Library* (§2.3)                                                                                                                              | `Camera` on upload                    |
| *(each)*   | `tag_metadata` on the piece's roots: a colour, `show_when_empty` on them so the tag tree is not blank before the first upload, a `sort_index` for the root order (the root sorts *manual* by default): Trips, Places, People, Years, Kinds, Timeline, Camera | —        |

A timeline model always computes zones (they are what makes an event "away"), so an events-only
model is impossible, and its primary tree cannot be filtered (40 §8). Hence one model, three trees:
the primary holds everything and takes corrections, and the two filtered views give the clean
`Trips` / `Places` split the Library needs (§2.3).

**Extras, created disabled** so they show what exists without tagging anything (one switch in
*Automations* turns each on):

| Piece      | What is created (`enabled: false`)                                                     | Tags once enabled        |
|:-----------|:---------------------------------------------------------------------------------------|:-------------------------|
| `videos`   | Rule service `Videos`: `mime_type` starts with `video/`                                 | `Videos`                 |
| `portraits`| Rule service `Portraits`: `face_count = 1`                                              | `Portraits`              |

ML pieces are created even when `ml_enabled` is off: the models stay idle and the trees empty, and
switching ML on later needs no setup.

### 2.3 WebDAV layout (`library` hierarchy)

The Library is a **sync target**, so every picture is listed **exactly once**: a phone or desktop
sync client mirroring it never downloads a picture twice. Precedence is **Kinds > Trips > Years**,
expressed with mirror foreign `exclude`s (39 §5.4: a pure membership cut, no directory effect):

```
Library/                (writeBack on, safeDeleteMode singleBranch, naming original)
  Camera/               drop: onAdd assign Camera; lists the last 10 min of uploads (39 §7)
  Kinds/                static folder
    Screenshot/         mirror Kinds.Screenshot
    Document/           mirror Kinds.Document   exclude Kinds.Screenshot
    Receipt/            mirror Kinds.Receipt    exclude Kinds.Screenshot, Kinds.Document
  Trips/                mirror Trips            exclude the shown kinds; writeBackEnabled off
  Years/                mirror Years            exclude Trips + the shown kinds
```

- **Trips is the events-only view**, so zone pictures (home, work) are not in it and fall to
  Years. Being a read-only view, a manual tag under it would be ignored by the model, so the folder
  is **not editable**: a move into or out of it is refused rather than silently becoming a manual
  tag. Corrections go through the board or the `Timeline` tags.
- **Shown kinds** are a fixed list (`screenshot`, `document`, `receipt`) intersected with the
  model's groups; the model keeps the whole starter list for browsing in the app, and an unshown
  kind (food, landscape…) stays in Trips or Years. Each kind mirror excludes the kinds before it,
  so a picture matching two kinds is listed once.
- **No `Unsorted` folder** is needed: the `Years` calendar has an `Undated` catch-all, so every
  picture carries a `Years` tag.
- **People is not in the Library** — a group photo would be listed once per person.
- **Camera is a `drop` node:** uploads are accepted and filed by the automations; the `Camera` tag
  keeps the provenance (findable in the app) without a listing that would duplicate Years/Trips.
  Sync clients still verify through the 10-minute window. The existing *Phone camera sync* preset
  (a listing `query` node) stays available for clients that need a permanent listing.

## 3. First run

### 3.1 Welcome dialog (one screen, shown once)

After the first login of an account whose `user_settings.onboarded_at` is null, `AppShell` opens a
**Welcome** dialog — one screen, not a multi-step wizard:

- what was set up for you (the seeded pieces, each with a short line and a switch; switching one off
  deletes it — nothing is tagged yet);
- *Recognize faces* (`faces_enabled`) and *Hemisphere* (`hemisphere`), the two settings a default
  cannot guess;
- *Get your photos in*: **Upload**, **Install the app** (§5.5, when installable), **Sync my phone**
  (opens the Library's WebDAV panel with the Android recipe, 39 §8.1).

*Done* or *Skip* sets `onboarded_at`; the dialog never returns on another device. *Settings → Organisation*
reopens the same pieces list later.

**Applying, then the tour.** *Done* (or **Show me around**) applies the choices — deletes the pieces
switched off, patches the settings — then shows a **progress bar** in the dialog while it refetches
everything the tour points at (tags, automations, smart groups, hierarchies). The tour starts only
once those queries have settled, so the tag tree already shows the seeded roots (§2.2 `layout`) and
the pages are populated.

### 3.2 Guided tour (optional, over the real UI)

Not a wizard of explanation pages: a handful of **coach marks** anchored to the live interface, so
the user watches the actual app while reading one line at a time. Next (or a click outside the card) /
Back / Esc; skippable at
every step; re-opened from the user menu (*Take the tour*). Steps, each skipped when its anchor is
not on screen (e.g. a collapsed panel on mobile is opened first):

1. **Left panel tabs** — *Tags* (your library's structure), *Shared with me*, *Shared by me*,
   *Folder hierarchies*.
2. **Tag tree** — click to browse a tag, `…` to filter with or without it; drag pictures onto a tag.
3. **Grid header** — View (subtags / all / direct), Sort & group by, issues filter, trash toggle.
4. **Details panel** — a picture's or selection's tags, date, place, sharing.
5. **Automations** — the calendar and rules that tag new photos, with the disabled extras.
6. **Smart groups** — people, kinds and trips learned from your photos; corrections teach them.
7. **Upload / Sync** — getting photos in.

One generic `Tour` component: a fixed card and a highlight ring that follow the first visible
`[data-tour=<id>]` element of the step (the steps a static list, the side panel — or on mobile the user
menu holding the nav — opened first); the card goes below, above, then beside its anchor, kept on
screen. No dependency.

### 3.3 Empty states

- **Gallery root, empty library** (no stored bytes): a block above the stream — *Upload photos* /
  *Sync my phone* / *Install the app* — since the seeded roots already render as empty tag blocks.
- **Smart-group board still empty:** its empty line adds how many pictures still wait for analysis
  (`/ml/status`).
- **Folder hierarchies list empty:** a pointer to the Library in *Settings → Organisation*.

### 3.4 Progressive disclosure

One per-user switch, **Advanced mode** (`user_settings.advanced_ui`, default false; on for accounts
that existed before this feature so nobody loses a screen), toggled in the user menu and Settings → Display.
Every page stays reachable — *Automations* and *Smart groups* are in the nav either way, since the
tour points at them — but simple mode folds the engine-level sections:

| Folded in simple mode                                                                 | Always shown                                                            |
|:--------------------------------------------------------------------------------------|:------------------------------------------------------------------------|
| Automation editor: *Applies to* gates, trigger labels, shadow pruning, promote-on-delete | Name, on/off, the rule's conditions / the calendar's bands, preview   |
| Smart-group settings: scope, thresholds, view options                                  | Rename / merge / hide / categories on the board                        |

A folded section is one `Advanced` disclosure (one shared component), not a removal: a user can open
it in place without switching the global mode.

Not folded:
- **The hierarchy editor.** Hierarchies serve WebDAV sync, an advanced use already; node kinds and
  conditions are the substance of a hierarchy (the default Library has both), so they always show.
- **Tag provenance** in the details panel is already off by default behind its own switch.

## 4. Terminology pass

Internal names stay in code, API and docs; only UI copy changes. One `lib/terms.ts` table holds the
labels reused across components (no string duplicated in two places).

| Internal (seen in UI today)                  | User-facing                                   |
|:---------------------------------------------|:----------------------------------------------|
| Tagging services / pipeline                  | **Automations** (an automation; *New automation*) |
| Rule service                                 | Rule                                          |
| Segmentation service                         | **Calendar**                                  |
| Mapping (`shared_tag_mapping`)               | **Shared-album filing**                       |
| Grouping service / tree                      | **Smart group view** (a *view* on its smart group’s page) |
| Primary tree                                 | **Main view** (“where your corrections go”)   |
| Model (nav, pages, pickers)                  | **Smart group** (kinds *Concepts* / *Timeline* / *People*); each page titled by its name: People, Kinds, Trips |
| Scope gates / requires / excludes            | **Applies to** / *only when tagged* / *not when tagged* |
| Predicate                                    | **Condition**                                 |
| Hierarchies                                  | **Folder hierarchies** (a hierarchy; its directories are folders) |
| Node (mirror / query / static / drop)        | Folder (*from tags* / *filtered* / *static folder* / *inbox*) |
| Write-back                                   | **Editable** (“changes in this folder update tags”) |
| Incoming shares / Outgoing shares            | **Shared with me** / **Shared by me**         |
| Share-mapping tags (on a share row)          | *File under a tag*; removing one: *Remove this tag?* |
| `SharedToMe` (tag root)                      | **Shared with me** (display name, 34 §5)      |
| Sources `manual` / `rule` / `segment` / `share_mapping` / `incoming_share` / `grouping` | by you / by a rule / by the calendar / by share filing / shared / by smart groups |
| Pipeline woken / run triggered (toasts)      | Automations re-run                            |
| Analysed / `ml_status`                       | Processed / waiting to be processed           |

The admin pages keep the engine names (pipeline, mappings, analyses): they are operator diagnostics.

## 5. PWA

### 5.1 Prefix and domain independence

v1.0 moves the app under a configurable path prefix (`/app/`) or subdomain, and the demo mode adds a
domain override query param. The prefix is chosen **at runtime** by the self-hoster
(`APP_BASE_PATH`, default `/`), so one image serves any prefix. This feature builds that plumbing,
since the PWA's scope depends on it:

- **Relative build.** Vite builds with `base: './'`, and `index.html` references everything
  relatively (`env.js`, `favicon.svg`, `manifest.webmanifest`, the bundle).
- **`<base href>`.** `index.html` ships `<base href="/">`. `docker-entrypoint.sh` rewrites it to
  `APP_BASE_PATH` (normalized to leading and trailing `/`) with one `sed`, next to writing `env.js`.
  The base tag is what makes relative assets resolve on deep routes like `/app/gallery/x`.
- **nginx serves the prefix itself** (`location ${APP_BASE_PATH}` with an `alias` to the html root and
  the SPA fallback to its `index.html`, the config templated by the entrypoint), so the container
  works behind a proxy that strips the prefix or one that does not.
- **One `APP_BASE`** in `lib/constants.ts`: `new URL('.', document.baseURI)`. `document.baseURI`
  takes the `<base href>` into account — `import.meta.env.BASE_URL` is `./` in a relative build and
  would resolve to `/` against the origin. The router `basename` (its pathname without the trailing
  `/`), the SW registration and every app-absolute URL the front builds (public share links) read it.
- **PWA files are relative.** `manifest.webmanifest` and `sw.js` live in `front/public/` beside
  `index.html` with only relative URLs (`start_url: "./"`, `scope: "./"`, `icons/…`,
  `share_target.action: "share"`), resolved against their own URL, so they need no templating. The
  SW is registered at `new URL('sw.js', APP_BASE)`; inside it every path derives from
  `self.registration.scope`.
- **Domain override.** The SW never sees it: that param only changes which resolver/backend the page
  calls, and the SW caches no cross-origin or API response (§5.2).

`env.js` is served network-first by the SW, so runtime config is never stale.

### 5.2 Service-worker caching policy

Hand-written, ~80 lines, no plugin (a precache manifest would tie the SW to the build's base):

| Request                                              | Strategy                                                               |
|:-----------------------------------------------------|:-----------------------------------------------------------------------|
| Navigation (any in-scope HTML route)                 | network-first, fallback to the cached `index.html` (the app shell)      |
| `assets/*` (Vite-hashed, immutable)                  | cache-first, cached on first fetch                                      |
| `env.js`, manifest, icons                            | network-first, cached fallback                                          |
| `POST {scope}share` (§5.4)                           | handled by the SW                                                       |
| **Everything cross-origin or under `/api`, presigned S3 URLs, resolver calls** | **not intercepted** — the browser HTTP cache only |

Rationale: presigned URLs expire and encode a credential, API responses are per-user, and a shared
device must leave nothing behind after logout. The shell caches hold no user data, so logout need not
clear them. A new SW `skipWaiting`s and the page offers *Reload to update* (sonner toast) on
`controllerchange`; old caches are dropped on `activate` by version name.

Offline: the shell loads and the app shows its existing error states. No offline photo access in v1.0.

### 5.3 Manifest & icons

- `name` *Archypix*, `short_name` *Archypix*, `display: standalone`, `background_color` /
  `theme_color` the dark theme's background, `orientation: any`, `categories: [photo]`.
- Icons generated once from `public/favicon.svg` (the square mark; `logo-*.svg` are wordmarks used for
  the in-app header, not icons) with Inkscape and committed: `icons/icon-192.png`, `icon-512.png`,
  `icon-maskable-512.png` (mark on a full-bleed background, 80 % safe zone),
  `apple-touch-icon-180.png`; plus the SVG as `sizes: any`.
- `index.html`: `<link rel="manifest">`, `<meta name="theme-color">` (updated by `stores/theme.ts`),
  `mobile-web-app-capable`, `apple-touch-icon`, `viewport-fit=cover`.

### 5.4 Web Share Target (“receive”)

Feasible on Chromium-based Android (installed PWA); not supported by iOS Safari, where *Sync my phone*
(WebDAV) remains the path.

- Manifest: `share_target { action: "share", method: "POST", enctype: "multipart/form-data",
  params: { files: [{ name: "media", accept: ["image/*", "video/*"] }] } }`.
- The SW intercepts that POST, puts the files in a `share-inbox` cache under a random key, and
  redirects (303) to `./?received=<key>`. Entries never picked up (an abandoned sign-in) are purged after 10 min on the next app load.
- `GalleryPage` reads `received`, takes the files out of the cache, deletes the entry, drops the param,
  and opens the existing upload dialog with them (`stores/upload.ts` `openDialog(files)`). Not logged
  in: the param survives the login redirect.
- Without an active SW (first visit) the POST would reach nginx: `nginx.conf` answers `POST …/share`
  with a 303 to `./` so it fails soft.

### 5.5 Install prompt

`lib/pwa.ts` keeps the `beforeinstallprompt` event; an **Install app** item appears in the user menu
and in the Welcome dialog only when it is available (Chromium). On iOS Safari, not standalone, the
same item opens a one-line *Share → Add to Home Screen* hint. Never a banner or an automatic prompt.

### 5.6 Mobile layout gaps

- **Safe areas:** `env(safe-area-inset-*)` padding on `TopBar`, `StatusBar`, the overlay drawers and
  the Lightbox chrome once `viewport-fit=cover` is on.
- **Navigation:** in standalone mode there is no browser back button; `TopBar` shows a back arrow on
  non-gallery routes under `md`. Primary nav stays in the user menu (no bottom bar in v1.0).
- **Lightbox:** horizontal swipe for previous/next and swipe-down to close (pointer events, ignored
  while zoomed — `ZoomableArea` already owns pan).
- **Touch targets:** grid-header controls at least 40 px on a coarse pointer.
- **Pull to refresh** is off in standalone (`overscroll-behavior-y: none` on the body); the
  existing Refresh button covers it.

## 6. API & schema

- Migration `0037_onboarding`: `user_settings.onboarded_at timestamp null`,
  `user_settings.advanced_ui bool not null default false`; existing rows backfilled with
  `onboarded_at = now()`, `advanced_ui = true`.
- `GET/PATCH /api/authenticated/settings`: `onboarded_at` and `advanced_ui` in the response; the patch
  takes `onboarded: bool` (`true` stamps `onboarded_at` once, `false` clears it) and `advanced_ui`.
- `GET /api/authenticated/me/starter` → every piece `{ id, present, available }`;
  `POST /api/authenticated/me/starter { add?: [...], remove?: [...] }` removes, then adds the missing
  available ones, and returns the new states.
- Instance setting `starter_pack` (group *Registration*), default every piece.

## 7. Decisions

1. **Seeded by the backend** at account creation, plus `/me/starter` for later (§2.1).
2. **One Welcome dialog for the choices + an optional guided tour over the real UI** (§3.1–3.2),
   rather than a multi-step wizard of explanation pages; plus empty states.
3. **Balanced, with the extras created disabled** so they are discoverable (§2.2).
4. **Names:** *Automations* (tagging services), *Smart groups* (models), *Folder hierarchies*
   (hierarchies stay a concept); the rest of §4 as listed.
5. **Library without duplicates** (§2.3): Kinds > Trips > Years, People left out, the Kinds model
   keeps the full starter list but the Library shows only screenshot / document / receipt; Camera is
   a `drop` node that assigns `Camera`.
6. **The tour waits** for the applied choices and the refetch, behind a progress bar (§3.1).
7. **Simple mode leaves the hierarchy editor whole**; provenance already has its own switch (§3.4).
8. **Runtime prefix** through `APP_BASE_PATH`: `<base href>` written by the entrypoint, nginx serving
   the prefix itself, `APP_BASE` from `document.baseURI` (§5.1).
9. Taken as recommended, not discussed: advanced mode in `user_settings` (cross-device); the share
   target included (Android only).


## 8. Work-breakdown

1. [x] Migration + `UserSettings` fields + settings API.
2. [x] `services::starter`: piece builders over the shared create paths (`services::tagging::create_service`
   extracted from the handler), idempotency by root, `starter_pack` setting; seeded from the three
   account-creation handlers.
3. [x] `GET/POST /me/starter`; tests (`back/tests/starter.rs`): the whole pack, re-applying adds
   nothing, a root with pictures is left alone, faces off ⇒ no people, the setting trims the pack,
   removal, the endpoint and the onboarding settings.
4. [x] Front: Welcome dialog, Starter setup and Advanced mode cards in Profile, empty states.
5. [x] Front: `Tour` component, the step list and `data-tour` anchors, user-menu entry.
6. [x] Front: advanced mode (`Advanced` disclosure, user-menu switch); `lib/terms.ts` and the copy pass.
7. [x] Runtime prefix: `base: './'`, `<base href>`, entrypoint `sed` + generated nginx config,
   `APP_BASE`, router `basename`, app-absolute links.
8. [x] PWA: manifest, icons, `sw.js`, `lib/pwa.ts` (register, update toast, install).
9. [x] Share target: SW handler, gallery `received` param, nginx fallback.
10. [x] Mobile gaps: safe areas, back arrow, lightbox swipes, grid-header touch targets.
11. [x] Prefix leftovers: `Logo` resolves against `APP_BASE`; `uuid()` replaces `crypto.randomUUID`
    (missing on plain-http origins); `SharedToMe` shows as *Shared with me* (§4) through the one name
    resolver; help texts without internal labels (`Person_N`, `Rome_2024_05`); lightbox top bar fits
    a phone (secondary controls and metadata from `sm` up).
12. [x] Label sweep: the remaining service / mapping / tree / model / analysed strings to the §4 terms,
    reused labels in `lib/terms.ts` (`newAutomation`, `sharedAlbumFiling`, `newSmartGroup`, …).

## 9. Documentation updates

- [x] `01_GENERAL_SPECIFICATIONS.md` — a short *Starter setup* paragraph (what a new account owns).
- [x] `05_FRONTEND_ARCHITECTURE.md` — routes/params, stores, onboarding and PWA behaviour.
- [x] `06_API_REFERENCE.md` — settings fields, `/me/starter`.
- [x] `02_INFRASTRUCTURE_DESIGN.md` — front container: relative build, `APP_BASE_PATH`.
- [x] `99_ROADMAP.md` — both items to Done.

## 10. Deviations taken while implementing

- **Seeding sits in the handlers, not in `create_user`.** It needs the `AppState` (text encoder,
  settings, routines), and the test suite seeds users through `create_user` on a bare pool, which
  would otherwise grow a starter pack in every test.
- **Pieces:** `timeline` (one model, three trees) replaces `trips` + `places`; there is no `layout`
  piece — each piece decorates its own roots, and removing it drops that metadata.
- **`received`, not `share`,** carries the Web Share Target key: `share` already highlights an
  incoming share in the gallery. The login redirect now keeps the query so it survives a sign-in.
- **The tour centres its card** when a step's anchor is not on screen (e.g. the *Tags* tab not open,
  a hidden panel) instead of skipping the step; on mobile, nav steps hold the user menu open on its
  entry.
- **Empty folder-hierarchies list** points to *Settings → Organisation* for the Library rather than
  embedding the preset picker.
- **Touch targets:** enlarged for the grid header only (`pointer-coarse`); the tag-tree row actions
  are unchanged.
- **iOS status bar** stays `default` rather than `black-translucent`, so the top bar needs no
  safe-area offset (every sticky offset reads `--spacing-topbar`); the sides and the footer take the
  insets.
- **`Advanced` in the automation editor** also moved the type-specific config above the gates, so the
  folded section sits at the bottom.
