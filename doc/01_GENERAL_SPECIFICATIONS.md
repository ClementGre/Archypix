# Full specification

## 1. Core Model: Tags

Tags are hierarchical paths. A picture can carry any number of tags.

```
/Photos/Travel/Alps
/Images/Icons/Profile
/SharedToMe/alice@instance.com/Photos/Travel/Alps
```

**Rules:**

- Tag paths are case-sensitive and slash-delimited. Authorized characters are `[A-Za-z0-9_]` and `/` as a delimiter.
- A tag implicitly includes all its ancestors: assigning `/Photos/Travel/Alps` means the picture also has `/Photos/Travel` and `/Photos`. Ancestor
  tags are virtual — only the explicitly assigned tag is stored; ancestors are derived on read.
- Each stored tag records its **source** (`manual`, `rule`, `segment`, `share_mapping`, `incoming_share`). The same path may be asserted independently
  by several sources on one picture (e.g. a manual tag plus a rule that also matches), so storage is keyed per-source rather than per-path. Default
  reads fold these to the deepest distinct paths; a provenance view can list every source behind a tag.
- The global unique identifier for a picture is the composite key `(owner, picture\_id)`, where `picture\_id` is unique within an instance. This key
  is used everywhere: tag records, federation messages, WebDAV virtual entries, share announcements.
- **Owner vs. creator.** The *owner* is the user whose library holds the picture (the authorization
  principal); the *creator* is an editable, propagated attribution credit that may differ (a friend's
  camera roll, a shared family camera, an anonymous public contribution). Creator defaults to the
  owner, is carried on share announcements, and is locally overrideable by a recipient. It is pure
  attribution — never an access principal. See `doc/features/26_picture_creator.md`.
- A tag may carry optional **metadata** — a display name, description, colour, cover, date range,
  ordering and view preferences, keyed `(user_id, tag_path)`. It is **purely decorative**: the
  pipeline, hierarchy resolver, sharing and federation all continue to see only the stored tags, so
  an absent row means exactly today's behaviour. The one deliberate exception is WebDAV directory
  *naming* and the *existence* of an empty directory (both presentation of the path set, not
  membership). Metadata also lets a tag exist with no pictures at all. See
  `doc/features/34_tag_metadata.md`.
- A tag may be marked **sensitive**: every picture at or under it is veiled in the web viewer
  (blurred, redacted or hidden, per the viewer's setting) until revealed for the tab. It is a curtain,
  not access control — sharing, WebDAV and downloads are unaffected, and the flag never leaves the
  instance. See `doc/features/38_sensitive_pictures.md`.

 --- 

## 2. Deletion and Trash

Deletion is never immediate for received pictures, and is deferred for owned pictures. Owned and
received "trash" are **separate rows** (`pictures.local_user_id`): the owner's `deleted_at` lives on
the owner's row, the recipient's on the recipient's row. Every delete records a `deleted_reason`
(currently always `manual`).

| Picture type      | On delete                                  | Physical removal                                                                                                                  |
|:------------------|:-------------------------------------------|:----------------------------------------------------------------------------------------------------------------------------------|
| Owned             | Marked `deleted\_at = <timestamp>`         | After user-configured retention (`trash_retention_days`, default 30), a recurring purge sweep permanently deletes it from storage |
| Received (shared) | Marked `deleted\_at = <timestamp>` locally | Never physically deleted — the file lives on the sender's storage                                                                 |

A deleted picture retains all its tag records internally but is excluded from all views and WebDAV
listings. The trash is a separate UI view. Restoring a picture from trash clears `deleted\_at`.

**Owner-deletion propagation.** An owner's trash does **not** make the picture vanish from recipients:
it stays in share coverage and is re-announced carrying the owner's `owner_deleted_at` and a derived
`owner_purge_at` (`deleted_at + trash_retention_days`), so recipients show a red "owner will delete
this on *X*" grace-window badge. Only **physical purge** unannounces it (the row is removed →
recipients lose it). To remove a shared picture from recipients *immediately*, the owner **revokes**
the share (the hard-remove). An owner *restore* before purge re-announces with the flags cleared.

**Coverage is decoupled from local trash.** A relayer's local `deleted_at` on a *received* picture
never unannounces it downstream (coverage is by tag membership); a relayer always forwards the
**owner's** authoritative lifecycle, never its own local trash. Retention is finite (no
infinite/archive option); the purge deadline is derived at sweep/announce time, so a retention change
takes effect with no backfill.

--- 

## 3. TaggingServices

A TaggingService assigns tags to pictures according to a rule. Services are ordered into a **pipeline** that runs in sequence. Each service may
declare `requires` and `excludes` lists of tags that gate whether the service fires on a given picture. A service fires only when the picture has *
*all** tags in `requires` and **none** of the tags in `excludes`. Tag presence is evaluated inclusively against virtual ancestors: a picture with
stored tag `/Photos/Travel/Alps` satisfies `requires: [/Photos]`.

### 3.1 Pipeline Execution

The pipeline is event-driven. Each event carries one or more **labels**, and each service declares which labels trigger it. This avoids full pipeline
re-runs on every event.

| Event                                          | Labels              |
|:-----------------------------------------------|:--------------------|
| `IncomingShare` created or updated             | `incoming-share`    |
| New picture ingested (upload or WebDAV)        | `ingest`            |
| Picture metadata edited (EXIF, filename)       | `metadata`          |
| Manual tag assigned or removed                 | `manual-tag`        |
| `RuleTaggingService` definition edited         | `rule-edit`         |
| `SegmentationTaggingService` definition edited | `segmentation-edit` |

Each service declares its trigger labels. When an event fires, only services whose labels intersect the event's labels are re-run, and only on the
affected pictures, in the order given here:

### 3.2 SharedTagMappingService

Operates exclusively on `/SharedToMe/...` tags. Maps pictures received via an `IncomingShare` to local tags, allowing the user to integrate foreign
pictures into their own tag hierarchy.   
**Trigger labels:** `incoming-share`

There is **one `SharedTagMappingService` per `IncomingShare`** (feature 20 §10.1); its config is a
scalar `incoming_share_id` plus the list of tags to assign:

```
SharedTagMappingService:
  incomingShareId: is-001     # the IncomingShare this maps
  assignTags: [/Photos/Holidays/2024]
```

- All `assignTags` are applied to every picture received via that share.
- This service is index-based: it looks up pictures by `IncomingShare` id rather than scanning all tags, making it efficient.
- **Brokenness is derived, not stored:** a mapping is broken (and flagged in the UI) when its
  `IncomingShare` is no longer active (revoked / tombstoned / absent). A broken mapping yields no
  tags — revocation removes the share's `incoming_share` tags, so the share id is simply absent.

### 3.3 RuleTaggingService

Assigns tags based on predicates over EXIF fields, filename patterns, GPS bounding boxes, etc.   
**Trigger labels:**  (`incoming-share`), `ingest`, `metadata`, `manual-tag`, `rule-edit`

```
RuleTaggingService:
  rules:
    - predicate: "gps_within_bbox(45.8, 6.8, 46.1, 7.1)"
      assignTag: /Photos/Places/Chamonix
      requires: [/Photos]
```

### 3.4 SegmentationTaggingService — calendar segmentation

A **partition operator** over `captured_at`: it auto-generates date buckets and drops each picture
into **exactly one** of them, as a subtag of a single `root_tag`. The user declares an ordered, flat
list of **bands** (one bucket-per-year here, per-season there, per-decade before that, with custom
overrides); buckets are produced dynamically as pictures arrive — no hand-authored range per bucket.
Everything is a pure function of `captured_at` + the static config, so it slots into the per-picture
evaluator with no population pass.   
**Trigger labels:** (`incoming-share`, `ingest`, `metadata`, `manual-tag`, `rule-edit`), `segmentation-edit`

```jsonc
SegmentationTaggingService:           // config = SegmentationConfig
  root_tag: Photos.Travel
  catch_all: { name: Undated, include_undated: true }
  bands:                              // ordered; first covering band wins
    - { from: 2015-08-01, to: 2016-08-01, template: "School_year_15_16" }
    - { from: 2020-01-01, to: null,       template: "{season}_{year}" }
    - { from: 2000-01-01, to: 2020-01-01, template: "{year}" }
```

- **First covering band wins:** for a picture, the first band whose half-open `[from, to)` range
  contains `captured_at` renders its tag; no other band is consulted. A picture therefore receives
  **at most one** segment tag from a service (the §1 overlap concern is structurally impossible).
- The `template` renders the path under `root_tag` from placeholders (`{year}`, `{month}`,
  `{season}`, `{quarter}`, `{week}`, `{day}`, `{weekday}`, `{daypart}`, `{iso_year}`) with per-part
  `stride`/`format` and a band `offset`. A higher-precedence band overrides (literal template) or
  subdivides (`{year}/{month}`) a broader one.
- `/` separates the levels. A level's text (emojis, dashes, spaces…) becomes the tag's display name, its
  slug the label; `bind_dir_name` also names the WebDAV directory. Names the user set are never touched.
- Data-derived boundaries (trip/event clustering by capture-time gaps or GPS) are **out of scope** —
  reserved for a future clustering service type.

Full model, grammar, validation, and worked examples: `doc/features/20_calendar_segmentation.md`.

### 3.5 Tag removal

Pipeline-assigned tags are **live** — re-derived on every run. Previously-stored `rule`/`segment`/`share_mapping`/`grouping` tags no longer produced are removed
atomically. `incoming_share` tags are never touched. `manual` tags are touched only by a service that opted in to
**shadow pruning** (`prune_shadowed_manual_tags`, default off): when it produces the *identical* path, the redundant manual row is
removed — reduced, when the gates of the services that fired depend on it, to the deepest gate arm it alone satisfied (or a
`keep_manual_tags` floor), never below. See [`doc/features/39_hierarchy_writeback_and_projection.md`](features/39_hierarchy_writeback_and_projection.md) §4.

Because tags are stored per-source, dropping one source's deep tag never disturbs another source's row for the same path.

- **Disabling** a service removes its tags (or promotes them to `manual` with `promote_tags`); re-enabling re-adds them on the next run.
- **Deleting** a service promotes its tags to `manual` (pre-existing manual tag for the same path wins, redundant row dropped), or removes them —
  controlled by a `promote_tags` flag.

### 3.6 ML analyses

Each picture gets one **analysis** (an image embedding plus detected faces), computed by a worker from
its `large` thumbnail. It is keyed by content and orientation (`ml_key`), so copies, dedup siblings and
received duplicates share it, and an orientation or content change re-analyses. A picture's
`ml_status` is `pending`, `analyzed`, `unsupported` (no thumbnail) or `failed`. Analyses never become
tags by themselves: grouping services project what models conclude from them. A **received** picture
first asks its origin owner for the analysis (the audience of the picture token, so a transitive
recipient asks the origin), and only analyses it locally when the owner cannot serve it. The owner's
answer carries **identity hints** — who its people model placed on each face, when that person is
linked to an `@identity` or named with *share name* on — which steer the recipient's people model but
never override a name the recipient chose. See
[`doc/features/40_ml_workers.md`](features/40_ml_workers.md) §5.

### 3.7 Grouping services and models

A **model** is a user-level grouping of one kind — `concepts`, `people` (one per user), `timeline` —
holding **groups** (a concept tree: `Document › Receipt`, with prompts, a threshold and an
`exclusive` flag), **scope gates** (`requires` / `excludes` over tags: what it learns from and may tag)
and settings. A **grouping service** (a tagging service of type `grouping`) projects one model into
one tag tree under its `root` (`Kinds.Document.Receipt`); it computes nothing. Roots never overlap.

- **Primary tree:** at most one per model (the first by default). Manual tags under its root are the
  model's **decisions**: a manual tag asserts its group (and the group's ancestors; a deeper suffix is
  a free subtag), and a new top-level label seeds a new group. Other trees are read-only views.
- **Membership** (concepts): `manual ∨ (score ≥ threshold ∧ not rejected)`, top-down (a child only
  where its parent holds; an exclusive parent keeps its best child, a manual one wins). Below three
  positives the score is SigLIP 2's zero-shot probability of the picture against the prompts; from
  three positives the model routine trains a per-concept **probe** (logistic regression over the
  embedding: positives and prompts against rejections and a sample of unlabelled in-scope pictures),
  retrained when the examples change and applied retroactively to every in-scope picture.
- **Membership** (people): per picture, pinned faces first, then the manually tagged people on the
  free faces (a known person on a plausible face, a new one only when forced: as many free faces as
  unplaced people, or one orphaned face), then automatic people on eligible faces near their
  prototypes (≤ 4 medoids of the person's anchored faces). A tagged person on no face is *face
  unknown*. The routine bootstraps a new person's prototypes from group photos, discovers unnamed
  `Person_N` in the pool (HDBSCAN) and merges them into a named person when close. Persons carry a
  category (`by_category` trees nest `People.Family.Alice`), an identity and `share_name`. The face
  API pins a face to a person (adding the manual tag), flags *not a person*, or unpins. Users may
  turn faces off (`faces_enabled`), which deletes the people model; manual tags stay.
- **Minimum face size** (people views and people rules, never the primary): a face smaller than the
  given share of the picture (√ of its area) is ignored, even one the user named: a tag
  under the primary or a pin says who it is, not that every view shows them. It filters what a view or a rule sees, not what the model recognizes.
- **Membership** (timeline): the routine recomputes a partition of the dated in-scope pictures —
  **zones** (places photographed over many days and months: home, work), **events** (trips: the
  out-of-zone pictures between long gaps, GPS-less ones joining by time) and **series** (events whose
  places recur). Groups stick to the previous run, so names, renames and merges survive; two events a
  new picture would join are both kept and flagged. Names come from templates (feature 20
  placeholders plus `{place}`, `{country}`, `{region}`, by offline reverse geocoding over GeoNames).
  A manual tag fixes a picture in its event or zone (the newest wins), a new label is an event of
  exactly its tagged pictures. Trees lay groups out by `country` / `region` / `year` / `series`
  (`Trips.2024.Rome_2024_05`), or tag whole series; `select` filters kinds, days and `abroad_only`.
  The board corrects places (*is / is not a zone*, *split series*, *detach*).
- **Rules** can query concepts by text: `concept_score(prompt) ≥ t` (zero-shot, no group named).
  People rules: `person(id)`, `people_count`, and the `face_count` / `unknown_face_count` fields.
  Place rules: `place_country`, `place_region`, `place_city` (the GPS position, reverse-geocoded).
- **Covers:** a tag's cover is its explicit one (with an optional focus box, shared with it), else
  for a group path the group's derived cover (concepts: the best-scored member; an event: its
  temporal middle; a zone: its spatial centre; a series: its latest event's), else its most
  recent direct capture.
- **Removable grouping tags:** removing a primary tree's tag (tag editor, batch, WebDAV) deletes it at
  once and records a **rejection** (a negative); a later manual tag wins over it. Read-only trees'
  tags and the `unmatched` bucket (`Kinds.Other`: in scope, nothing under the root) are locked like
  any service tag (WebDAV 409). Renaming a group's path renames the group, or merges it into an
  existing sibling.
- Never deletes a manual tag (no shadow pruning). Trashed pictures are out of models.

See [`doc/features/40_ml_workers.md`](features/40_ml_workers.md) §7–§10.

 --- 

## 4. Hierarchies (Bidirectional WebDAV)

A Hierarchy maps a filtered view of the tag graph to a filesystem tree, consumed by two front-ends:
the webapp navigation and (later) WebDAV. It is bidirectional: reads render pictures into directory
paths; writes translate back into tag mutations. It stores **no pictures** — every directory resolves
to a tag-set predicate, so membership, counts, and listings are always derived live.

The `config` is an ordered tree of **nodes**, each rendering to a directory. Three kinds:

- **`mirror`** — dynamically expands the live tag subtree under `tagRoot`. `keepDir` keeps the
  `tagRoot` label as a directory level; `collapsed` subtrees roll their pictures up to the nearest
  enabled ancestor; `exclude` subtrees are removed entirely (pictures + directories). A mirror can
  also project a depth band (`minDepth`/`maxDepth`) and require foreign tags (`include`, feature 39).
- **`query`** — an explicit tag predicate; may nest. Effective predicate = own ∧ all ancestors.
  `match: all | any` combines a flat `include` list; `exclude` rejects; `matchUntagged` selects
  pictures with no stored tag of any source. A node is writable iff it declares a `writeBack` op-list.
- **`static`** — a pure container (no predicate, no direct pictures).
- **`drop`** — a write-only inbox (feature 18): always shown, lists nothing, applies a fixed
  `onAdd` op-list to every upload; writable even when the master switch is off.

Write-back is a per-node tri-state (`writeBackEnabled: inherit | on | off`) under the
hierarchy-wide master switch (a hard ceiling), and a `mirror` can cap its depth (`maxDepth`) and
exclude foreign tags — see [`doc/features/18_hierarchy_improvements.md`](features/18_hierarchy_improvements.md).
A write is a **transition** between node chains: the `onRemove` of every node being left, then the
`onAdd` of every node being entered — a node in both fires nothing (feature 39 §3).

```jsonc
{
  "version": 1,
  "safeDeleteMode": "singleBranch",   // singleBranch | fullDelete
  "naming": "original",               // original | date | id
  "writeBack": true,                  // master switch; false ⇒ entire hierarchy read-only
  "nodes": [
    { "id": "n_photos", "kind": "mirror", "name": "Photos", "tagRoot": "Photos",
      "keepDir": false,
      "collapsed": ["Photos.Travel.Alps.Hiking"],
      "exclude":   ["Photos.Outdoor"] },
    { "id": "n_fav", "kind": "query", "name": "Favorites", "match": "all",
      "include": ["Starred"],
      "writeBack": { "onAdd": [{"op":"assign","path":"Starred"}],
                     "onRemove": [{"op":"remove","path":"Starred"}] } }
  ]
}
```

The full data model, validation, read resolver, and write-back semantics are specified in
`doc/features/05_hierarchies.md`. The CRUD + read resolver (navigable `tree`/`browse` endpoints) are
implemented; the **write semantics ship over WebDAV** — each hierarchy mounts at `/webdav/{slug}`
with a per-hierarchy HTTP Basic token, and filesystem operations translate to the tag write-back
described below. See `doc/features/06_webdav.md`.

### 4.1 Read

Each node renders to a directory; a `mirror` node expands into a subtree of directories from the live
tag paths under `tagRoot`. A picture is a **direct file** of directory `D` iff it matches `D` and
matches **none** of `D`'s visible children ("most-specific node wins") — no parent/child duplication.
A picture with stored tag `/Photos/Travel/Alps` appears in `/Travel/Alps` (or `/Photos/Travel/Alps`
if `keepDir` is `true`). Pictures under collapsed tags surface in the nearest enabled ancestor
directory instead of disappearing; pictures under excluded subtrees disappear.

### 4.2 Write semantics

| WebDAV operation                                 | Effect                                                                                       |
|:-------------------------------------------------|:---------------------------------------------------------------------------------------------|
| Move picture from `Travel/` to `Outdoor/`        | Tag `/Photos/Travel` removed, `/Photos/Outdoor` added (ancestors shared by both stay put)    |
| Copy picture into `Outdoor/`                     | `/Photos/Outdoor` added, original tags kept                                                  |
| Upload new picture into `Travel/Alps/`           | Picture ingested, tag `/Photos/Travel/Alps` assigned, pipeline triggered with label `ingest` |
| Delete picture ( `safeDeleteMode: singleBranch`) | Only the tag for the accessed path is removed; picture survives if it has other tags         |
| Delete picture ( `safeDeleteMode: fullDelete`)   | Picture marked `deleted\_at`, moved to trash                                                 |
| Delete received picture (any mode)               | Picture marked `deleted\_at` locally; never physically deleted                               |
| Rename a directory node                          | Tag renamed cascade — see §6                                                                 |

**Received pictures** (owned by another user) can be moved, copied, and deleted via WebDAV under the same rules as owned pictures, subject to
TaggingService conflict checks (§4.3). Deletion marks them `deleted\_at` locally; the file on the sender's storage is unaffected.

### 4.3 TaggingService Conflict

If a write would contradict an active TaggingService rule (e.g. moving a picture out of a segment-assigned tag while the segment still covers its
capture date), the server returns
`409 Conflict` with a human-readable reason identifying the conflicting service and rule.

### 4.4 Starter setup

A new account is not empty: at creation it gets a **starter pack** of ordinary services, models and one
hierarchy, built through the same paths as the user's own, so it can edit or delete any of them:

- a `Years` calendar (one band `{year}`, an `Undated` catch-all);
- one timeline model with three trees: the primary `Timeline` (events by year, and zones), and the
  read-only views `Trips` (events) and `Places` (zones);
- a `People` tree (when faces are on) and a `Kinds` concepts model from the instance starter list;
- `Videos` and `Portraits` rules, created **disabled**;
- a `Library` hierarchy for WebDAV sync where every picture is listed once (Kinds › Trips › Years,
  each excluding the ones before), with a `Camera` drop node.

The pieces are idempotent by tag root (a root that already holds pictures is left alone), chosen by
the `starter_pack` instance setting, and can be added later from the profile. See
[`doc/features/41_onboarding_and_pwa.md`](features/41_onboarding_and_pwa.md) §2.

### 4.5 Demo mode

An instance with `DEMO_FIXTURE_DIR` set is a **public demo**: read-only over HTTP for everyone
(reads, login and dry runs pass; every write, registration and federation call is refused with
`403 demo_read_only`), while workers, ML and routines keep running. A `demo_seed` routine rebuilds
its demo accounts from the fixture folder (pictures + a `manifest.toml`) whenever the backend build
or the fixture changes, through the real upload path, then names the people from anchor pictures.
`/archypix-resolver/info` publishes the demo account and its status. See
[`doc/features/42_demo_mode.md`](features/42_demo_mode.md).
--- 

## 5. Federation

User identities take the form `@username:instance.com`. Each instance is an independently deployed backend. The Resolver maps usernames to backend
domains via a single-hop `/archypix-resolver/resolve` lookup.

### 5.1 Components

- **Resolver** — `/archypix-resolver/resolve` endpoint mapping `@user:instance.com` → backend domain. Backed by Postgres with an in-process TTL cache.
- **Backend** — authoritative per-instance server. Owns metadata in Postgres. Serves HTTP API and WebDAV. Handles federation messages. Enqueues jobs
  to a Postgres-backed queue; consumes results from workers via HTTP. Caches hot data in Redis.
- **Workers** — stateless Rust processes. Poll the backend for jobs (thumbnails, EXIF extraction) via HTTP. Publish results back. Never write to the
  database directly; access S3 only via presigned URLs.
- **S3/MinIO** — durable blob store for originals, derivatives, and version snapshots.
- **Frontend** — static CDN. Resolves `@username:instance.com` → backend URL via `/archypix-resolver/resolve`. All API and WebDAV calls go to the
  resolved backend.

### 5.2 Cross-Instance Picture Fetching

When a client needs to display a picture owned by `@alice:instance.com`, it resolves the backend domain via `/archypix-resolver/resolve` (using the
picture's
`owner` field), then fetches the blob directly from that backend via presigned URL. The relaying user's backend is never in the data path — it handles
only metadata: tag assignments, share announcements, and revocations.
--- 

## 6. Sharing

### 6.1 Data model

Sharing is represented by two paired records living on different backends:

- `**OutgoingShare**` — lives on the sender's backend. Declares what is shared, to whom, and under what conditions.
- `**IncomingShare**` — lives on the recipient's backend. Records what was received, from whom, and links to the `SharedTagMappingService` mapping if
  one exists.

```
OutgoingShare:
  id: os-001
  owner: "@alice:instance.com"
  tag: /Photos/Travel/Alps
  name: "Alps 2024"          # required short label shown to both parties
  message: "Hope you enjoy"  # optional free-text note (nullable)
  recipient: "@bob:other.com"
  allowShareBack: true         # if false, ShareBack creates a normal share request (no auto-accept)
  allowExifEdit: false         # if true, the recipient may propose EXIF edits the owner auto-applies
                               # and re-announces (see §6.3); propagated to the IncomingShare
  future: true                 # new pictures added to the tag are announced automatically. `false`
                               # only withholds *new additions*: metadata & deletion-lifecycle
                               # changes to already-shared pictures are always re-announced (§6.2),
                               # otherwise a recipient's own EXIF proposal (§6.3) or the owner's
                               # trash state would never reach them.
  sharebackOf: null            # if set, the original OutgoingShare this share answers (ShareBack provenance)
  status: pending              # pending | pending_first_announcement | active | errored | revoked
                               # pending_first_announcement: accepted; the pipeline announces the
                               # current pictures (ignoring `future`) then flips it to active.
                               # errored: a delivery failed; the pipeline retries a full reconcile
                               # (after a backoff) and flips back to active once fully delivered.

IncomingShare:
  id: is-001
  sender: "@alice:instance.com"
  name: "Alps 2024"            # propagated from the sender's OutgoingShare
  message: "Hope you enjoy"    # propagated (nullable)
  outgoingShareId: os-001      # reference to the sender's OutgoingShare
  allowExifEdit: false         # propagated: whether the recipient may propose EXIF edits (§6.3)
  future: true                 # propagated: whether the sender auto-announces new pictures
  sharedTagPath: /SharedToMe/alice_AT_instance_DOT_com/Photos/Travel/Alps
                               # advisory local tag the pictures land under; set at creation,
                               # refreshed on each announcement (reflects a sender-side tag rename)
  lastAnnouncementReceivedAt: null  # timestamp of the sender's last picture announcement
  localMappingServiceId: stms-007   # optional: linked SharedTagMappingService entry
  sharebackOf: null            # if set, the recipient's own OutgoingShare this is a share-back of
  status: pending              # pending | active | revoked | tombstoned
```

### 6.2 Sharing a tag

Alice shares `/Photos/Travel/Alps` with Bob → `OutgoingShare` created, `IncomingShare` (`pending`) on Bob's backend. Bob accepts → `IncomingShare` →
`active`; pictures registered as `/SharedToMe/alice_AT_instance_DOT_com/Photos/Travel/Alps`. The picture's `owner` remains `@alice:instance.com`;
Bob's client fetches blobs directly from Alice's backend. With `future: true`, new pictures Alice adds are announced automatically (if share is
`active`), re-running Bob's pipeline with label `incoming-share`.

Alice's **tag metadata** (display name, description, colour, cover) rides the share announcement and
seeds Bob's row for the `/SharedToMe/…` node on **first accept only**, so Alice tidying her own label
later never clobbers a name Bob chose. A share-mapping target is a tag Bob already owns and is never
seeded. The cover travels as Alice's picture id and is resolved through `remote_picture_id`, or
dropped when that picture is not in the share. See `doc/features/34_tag_metadata.md §10.1`.

### 6.3 Re-tagging received pictures

Bob can assign local tags to received pictures. `SharedTagMappingService` maps `IncomingShare` `is-001` to `/Photos/Holidays/2024`.
`SegmentationTaggingService` can fire on received pictures — `requires`/`excludes` evaluate against Bob's local tag set (including `/SharedToMe/...`).
None of this mutates Alice's tags or metadata.

**Recipient EXIF.** Bob may also customise a received picture's EXIF (fix `captured_at`, add geo). Two
paths: a private **local override** (DB-only, sticky per-field, never propagates) or — when Alice's
share sets `allowExifEdit: true` — a **propose-to-owner** edit that Alice auto-applies to the
authoritative picture and re-announces, so every recipient converges (the owner is the serialization
point, last-write-wins). Escalating a field to a proposal clears its local override. Full mechanism:
`doc/features/10_recipient_exif_editing.md`.

**Creator.** Each announcement carries the origin's already-resolved `creator` credit (an unset
creator resolves to the owner's `@username:domain` before it leaves the backend), so recipients see
the real author, refreshed on re-announcement. A recipient may relabel their own view with a local
`creator_override` (DB-only, never propagates — a transitive re-share always forwards the *origin's*
creator, not the relayer's override). Owner edits to `creator` re-announce through the normal
metadata-delta path. Sigils (`@`/`#`) are system-owned — a manual edit may not forge them. Full
mechanism: `doc/features/26_picture_creator.md`.

### 6.4 Transitive sharing

Bob shares `/Photos/Holidays/2024` (containing both his own and Alice's pictures) to Carol. Carol's backend assigns
`/SharedToMe/bob@other.com/Photos/Holidays/2024`. When Alice adds a picture, the announcement chain propagates: Alice → Bob → Carol. File fetching
always goes directly to the owning backend — Bob is never in the data path.

### 6.5 ShareBack

`allowShareBack: true` on Alice's `OutgoingShare` → Bob's ShareBack auto-accepts on Alice's backend: creates `IncomingShare` +
`SharedTagMappingService` mapping automatically.   
`allowShareBack: false` → normal share request requiring manual acceptance; no automatic mapping.

### 6.6 Loop prevention

Before announcing, Bob's backend checks whether the picture's `owner` matches the recipient — if so, suppresses the announcement (prevents Alice's
pictures relayed through Bob from being re-announced back to Alice). Duplicate detection also prevents loops when Alice shares to both Bob and Carol
and Bob shares transitively to Carol.

A share whose **recipient is the sender** is rejected at creation, and an existing one is skipped by the pipeline: registering its own announcement
would rewrite the rows that produced it and wake the same user's pipeline again, with no fixed point. Identity is resolved with
`find_local_user_id` — equal global domains do not imply the same instance.

A **physical copy** is a new, independent owned picture `(copier, new_id)` — never a reuse of the original id — with
`copy_source_*` recording the genuine original's identity. Because a copy *launders the owner identity*, the owner-match check above cannot catch a
copy
of content the recipient previously deleted; the **boomerang** guard closes that gap at receive time by routing such a copy straight to recoverable
trash. Byte-identical copies across a share graph are de-duplicated by a metadata-stable `content_hash` (one live survivor, the rest reversibly
hidden,
rescue-on-purge). See `doc/features/11_physical_copy_and_dedup.md`.

### 6.7 Revocation

Alice revokes via `POST /api/authenticated/shares/outgoing/{id}/revoke`. Her backend:

1. Sets `OutgoingShare` to `revoked`.
2. Notifies the recipient (same-backend: directly; cross-instance: `POST /api/federation/shares/revoke`).

Recipient backend on revocation: removes all `/SharedToMe/alice@instance.com/...` tags, deletes received-picture rows with no other active share, sets
`IncomingShare` to
`revoked`, invalidates Redis presign-token cache, propagates revocation downstream to transitive recipients. Bob's own pictures and the tag itself are
unaffected; the broken
`SharedTagMappingService` mapping is flagged in the UI.

### 6.8 Public shares (link-gated pull shares)

Every share above is a **push** share to a *named recipient backend*. A **public share** is the first
**pull** share: a capability link (`https://<frontend>/s/<global_domain>/<username>/<token>`) grants
unauthenticated, token-gated access to the pictures under a tag, served entirely by the owner's backend.
There is **no recipient backend and no `IncomingShare`** — coverage is computed **live at request time**
(picture tagged under the shared tag, owned by the owner, not deleted), so revocation is instant. A single
`allow_originals` toggle gates download / save-a-copy / convert; off ⇒ a **view-only gallery** (thumbnails
only, EXIF/GPS stripped). An anonymous visitor may **contribute** (when enabled): the upload becomes a
picture *owned by the owner*, tagged into the album, credited `#name` (feature 26), and rejected on a
byte-dedup hit. An authenticated visitor may **convert** — save a copy, or **subscribe** (a
recipient-initiated *derived* `OutgoingShare` that re-enters the normal push pipeline). Full mechanism:
`doc/features/27_public_shares.md`.
--- 

## 7. Important Edge Cases

**Tag rename cascade.** Renaming a tag subtree is a real search-and-replace across manual picture tags, outgoing-share tags, tagging-service gates +
config (SharedTagMapping included), and hierarchy configs. Runs as an async job (`tag_rename` routine, triggered by `POST /tags/rename`), not inline.
Changed services are invalidated and covered pictures marked dirty; the pipeline then re-derives service tags and re-announces shares under the new
path. Shares need no special propagation — re-announcement rides the picture `updated_at` bump, and the share tracking table is left untouched so any
pending announce/unannounce delta survives.

**Dumb WebDAV client behaviour.** Clients (e.g. Cyberduck, rclone) that see a picture in multiple paths may delete it from all locations on a local
delete. `safeDeleteMode: singleBranch` mitigates this — recommended default for hierarchies used with third-party sync clients.

**Offline sender availability.** If Alice's backend is offline, Bob and Carol cannot fetch her pictures — inherent limitation of the decentralised
model, no special handling needed.

**Source file date is not a capture date.** A picture stores `original_file_created_at` — the source
file's **creation** time captured at ingest, from the `X-OC-CTime` header WebDAV clients
(Nextcloud/ownCloud) send on `PUT` (the browser File API exposes no creation date, so ordinary uploads
leave it unset). It is **suggestion-only**: surfaced by the photos-fix tools as a candidate capture
date but **never auto-applied** to `captured_at` (a file timestamp is not a capture time). See
`doc/features/30_photos_fix_tools.md`.
