# Feature 40: ML analysis & grouping models

## 0. Status & how to use this document

**Implemented** (all 12 phases; deviations per phase in §19). Built over 14 design rounds; this is a
clean rewrite with every decision taken. §19 cuts the work into **12 phases**. Each phase is sized for one agent, leaves the
tree compiling with its tests passing, and is followed where relevant by a frontend phase that
exercises it. The phases run one by one, in order.

Rules for every phase agent:
- Read `AGENTS.md` first, then 03 §I (back/worker) or 05 §11 (front), then this document's §1–§3 and
  your phase in §19. Only then read the sections your phase cites.
- Never start or stop Docker containers. If the dev Postgres is down, stop and report it.
- Never run `cargo fmt` workspace-wide. Format only the files you touched.
- After a migration: `cargo sqlx migrate run && cargo sqlx prepare -- --tests` from `back/`, then
  regenerate `back/migrations/schema.sql` (03 §I).
- Keep comments short (AGENTS.md). Put rationale here, not in code.
- Update the docs your phase lists, `doc/99_ROADMAP.md`, and this document's §19 checklist (tick your
  phase, and note any deviation under it).
- Finish with one commit on `main` (no push).

The pgvector Postgres image is already in place (§6.1).

---

## 1. Goals & non-goals

Give Archypix "smart library" features **without breaking the tag-first model**. ML never becomes a
parallel organisation system. What it concludes surfaces as **tags** (through pipeline services) or
as **query primitives** (rule predicates, search, sorts), so hierarchies, WebDAV, sharing and rules
keep working unchanged.

Delivered by this feature:
- **People:** faces detected and grouped into people, named by the user, projected as tags
  (`People.Alice`).
- **Concepts:** pictures classified into user-defined, learnable concepts (`Kinds.Screenshot`,
  `Kinds.Document.Receipt`).
- **Semantic search:** text query ("dog on a beach", any language) and "more like this".
- **Timeline:** zones (home, work), events (trips) and series (recurring places), projected as tags
  (`Trips.2024.Rome_2024_05`, `Zones.Home`).
- **Federation:** analyses travel to share recipients; a person can carry an identity hint.

**Non-goals:** cloud inference APIs, generative edits, pets as identities, training anything beyond
a per-concept linear probe, GPU images, model-set upgrades (§20).

---

## 2. Vocabulary

| Term | Meaning |
|:-----|:--------|
| **Analysis** | Per-picture ML output: one image embedding plus detected faces (box, landmarks, score, embedding). Content-keyed and shared by every row, user and instance showing the same bytes. |
| **Model** | A user-level grouping model of one **kind**: `people` (exactly one per user), `concepts` or `timeline` (any number). Holds **groups**, learning settings, **scope gates** and corrections. |
| **Group** | One person, one concept, or one zone / event / series. Stable id, plus a **slug** (its tag label). |
| **Grouping service (tree)** | A tagging service of type `grouping` that projects **one** model into **one** tag tree under its **root**, with its own gates, selection and layout. A model may have any number of trees. |
| **Primary** | The model's **at most one** editable tree. Manual tags under its root are the model's decisions, its grouping tags are removable as corrections, and the face API writes there. Every other tree is a **read-only view**. |
| **Decision** | User truth: a **manual tag** under the primary root (positive), a **rejection** (negative, from a removal), a **face pin** (face-level pick), a **face flag** (*not a person*). |
| **Derived member** | A solver result: picture (and face, for people) → group, with how it was placed (`pin` / `manual` / `auto`). Never user truth; cached only to diff and list. |
| **Scope gates** | The model's `requires` / `excludes`: what it learns from and may tag at all. |
| **Tree gates** | A service's ordinary `requires` / `excludes`: which in-scope pictures get *that* tree's tags. |

---

## 3. Architecture & invariants

```
 worker ml_analyze ──► ml_analyses / ml_faces  (content-keyed, federated by pull)
                            │
                 model routines (per model)  ── read: analyses, decisions, stored tags
                            │   write: model state (prototypes, probes, partitions), derived cache
                            ▼
 pipeline (per user) ── per picture: solve each needed model (pure fn) ──► grouping trees ► tags
                                                                     └──► rule predicates
```

**Invariants**
1. **The pipeline never runs image inference and never writes model state.** It only reads the
   models and writes tags. (A text prompt missing from the embedding cache is embedded on the spot,
   §4.4.)
2. **Every membership is derived** from decisions + model state by pure functions
   (`domain::grouping::{people,concepts,timeline}::solve`). Nothing user-made is overwritten, and a
   derived row can always be recomputed.
3. **Manual tags are never deleted by a grouping service.** `prune_shadowed_manual_tags` is not
   offered for `grouping`.
4. **Only the primary tree's grouping tags are removable** (as rejections). Rule, segmentation,
   share and non-primary grouping tags stay locked. The `unmatched` bucket is never removable.
5. **Subtags are free.** Below a group's path, other services' tags are ignored by the model, and a
   manual subtag asserts its group and is kept.
6. **Grouping roots never overlap** (any two grouping services, validated on save), so every manual
   tag belongs to at most one model.
7. **Invalidation is intrinsic to the write** (03 §E): recording an analysis, writing a rejection,
   pin or flag, and a routine flipping a derived member all re-NULL `last_pipeline_run_at` on the
   affected rows.
8. **Pipeline ↔ routine handshake.** When the pipeline's solution for a picture differs from the
   derived cache, it wakes that model's routine (debounced). The routine recomputes, rewrites the
   cache, and invalidates only flipped pictures. This converges.

---

## 4. ML stack

### 4.1 The canonical model set

Federated analyses must be comparable, so the model set is a **protocol constant**, not an admin
choice: `MODEL_SET = "2026.1"` in `archypix-ml`. It pins every file (URL at a fixed Hugging Face
revision, sha256, size), the preprocessing, and the thresholds (§4.3).

| Role            | Model                                         | Licence    | Output                       |
|:----------------|:----------------------------------------------|:-----------|:-----------------------------|
| Image embedding | **SigLIP 2** base patch16-256, vision tower   | Apache-2.0 | 768-d, L2-normalised         |
| Text embedding  | SigLIP 2 base patch16-256, text tower + Gemma tokenizer (`tokenizers`) | Apache-2.0 | 768-d, multilingual |
| Face detection  | **YuNet** 2023mar (OpenCV zoo)                | MIT        | boxes + 5 landmarks + score  |
| Face embedding  | **AuraFace v1** (fal, `glintr100.onnx`)       | Apache-2.0 | 512-d, ArcFace-style         |

- Use existing ONNX exports when they exist; otherwise export once with `optimum` and host the
  files at a pinned revision. Either way, record URL, sha256 and size in the registry.
- **Non-commercial weights are excluded.** Archypix is AGPL and may sell hosted storage. InsightFace
  `buffalo_l` / SCRFD / their ArcFace packs are non-commercial.
- **No instance language setting.** Image embeddings are language-agnostic, and the text tower is
  multilingual.

### 4.2 Libraries

| Need                     | Crate                                                    | Where          |
|:-------------------------|:---------------------------------------------------------|:---------------|
| ONNX inference           | `ort` 2.x (CPU EP; prebuilt runtime via `download-binaries`) | `archypix-ml` |
| Tokenizer                | `tokenizers`                                             | `archypix-ml`  |
| Decode / resize / warp   | `image`, `fast_image_resize` (5-point similarity warp hand-rolled) | `archypix-ml` |
| Vectors in Postgres      | `pgvector` (features `sqlx`, `halfvec`)                  | `back`         |
| Assignment               | `pathfinding::kuhn_munkres` (similarities scaled to integers) | `back` (domain) |
| Clustering               | `petal-clustering` (HDBSCAN)                             | `back`         |
| Reverse geocoding        | `kiddo` k-d tree over GeoNames `cities500` + admin1/2 (CC-BY 4.0, attributed in the UI; downloaded once per instance, unpinned) | `back` (phase 11) |

Pin exact crate versions when adding them. Check on the crate page that each is at least two weeks
old.

### 4.3 Thresholds

They live in `archypix_ml::thresholds`, versioned with the model set. Names and starting values:

| Constant              | Meaning                                                    | Start |
|:----------------------|:-----------------------------------------------------------|:------|
| `FACE_MIN_SCORE`      | YuNet score to keep a detection                            | 0.60  |
| `FACE_ELIGIBLE_SCORE` | score for an **eligible** face (may be auto-assigned)      | 0.80  |
| `FACE_ELIGIBLE_PX`    | min box short side, in analysed-image pixels               | 40    |
| `SIM_AUTO`            | cosine to a prototype for automatic placement              | 0.40  |
| `SIM_PLAUSIBLE`       | looser floor for placing an asserted (manually tagged) person | 0.25 |
| `SIM_SAME`            | bootstrap: every kept face similar to the others           | 0.35  |
| `SIM_MERGE`           | auto-merge an unnamed cluster into a named person          | 0.50  |
| `MARGIN`              | "clearly better than the runner-up"                        | 0.05  |
| `CONCEPT_DEFAULT_THRESHOLD` | zero-shot sigmoid threshold                          | 0.003 |
| `PROBE_MIN_POSITIVES` | positives from which a learned probe replaces zero-shot    | 3     |
| `PROBE_DEFAULT_THRESHOLD` | a probe's probability threshold (balanced classes)     | 0.5   |

The `SIM_*` values are calibrated on LFW (§19, follow-up after phase 8), the concept threshold in
phase 3. `SIM_*`, `CONCEPT_DEFAULT_THRESHOLD` and `PROBE_DEFAULT_THRESHOLD` are only defaults: an
instance overrides them with the §17 settings (env or admin dashboard), read through
`thresholds::get()`.

**Display.** Zero-shot sigmoids are tiny (real mountains score ~0.04 on *mountains*), so the
frontend shows zero-shot scores and thresholds through odds anchored at 0.01 = 50 %:
`shown = sigmoid(logit(p) − logit(0.01))` (0.1 → 92 %, 0.003 → 23 %, 0.001 → 9 %). Probe
probabilities and image cosines show as plain percentages. The API keeps raw values.

### 4.4 The `archypix-ml` crate

A new workspace crate used by the worker (vision) and the backend (text):

```rust
pub const MODEL_SET: &str;
pub mod registry;      // ModelFile { name, url, sha256, size }; ensure_files(dir) -> Result<Paths>
pub mod preprocess;    // decode, orientation (EXIF 1–8), resize/normalise, 5-point face alignment
pub mod thresholds;
pub trait ImageEmbedder: Send + Sync { fn embed(&self, rgb: &RgbImage) -> Result<Vec<f32>>; }
pub trait FaceDetector:  Send + Sync { fn detect(&self, rgb: &RgbImage) -> Result<Vec<Detection>>; }
pub trait FaceEmbedder:  Send + Sync { fn embed(&self, aligned_112: &RgbImage) -> Result<Vec<f32>>; }
pub trait TextEmbedder:  Send + Sync { fn embed(&self, text: &str) -> Result<Vec<f32>>; }
pub mod onnx;          // cfg(feature = "onnx"): the real engines
pub mod stub;          // deterministic engines (vectors derived from a hash of the input), for tests
pub fn analyse(engines: &Engines, image: &RgbImage, orientation: u8) -> Result<Analysis>;
```

- `analyse` rotates to upright, embeds, detects, aligns, and embeds faces. It maps boxes and
  landmarks back to the **raw-pixel frame, normalised to [0, 1]**, and sets `eligible` per §4.3.
- `onnx` is a cargo feature: on in the worker and back release builds, off in unit tests. The stub
  engines make every downstream test deterministic and model-free.
- Models download on first use into `ML_MODELS_DIR` (checksum-verified, atomic rename), or are
  pre-placed there for air-gapped installs.
- The worker needs the vision files, the backend only the text tower and tokenizer.

---

## 5. Analysis

### 5.1 Keys and statuses

- `pictures.ml_key` is a **generated column**:
  `coalesce(content_hash, file_hash, 'pic:' || id) || ':' || coalesce(orientation, 1)`.
  - Content-keyed: copies, dedup siblings and received duplicates share one analysis.
  - Orientation-aware: an orientation edit (EXIF-only, so `content_hash` is unchanged) yields a new
    key and a re-analysis, because faces are detected upright.
- `pictures.ml_status ∈ {pending, analyzed, unsupported, failed}`, default `pending`. A picture is
  analysed iff an `ml_analyses` row exists for `(ml_key, MODEL_SET)`.

### 5.2 The `ml_analyze` job

- Replaces the three empty stubs (`ml_style`, `ml_people`, `ml_group_location`), which encode no
  design. The `job_type` enum is rebuilt to `{gen_thumbnail, edit_picture, ml_analyze}`.
- `JobConfig::MlAnalyze { picture_id, ml_key, orientation }`. The key and orientation are **bound at
  claim** (like feature 31's EXIF target) and persisted on the job.
- **Claim** returns a presigned GET for the **`large` thumbnail** (1000 px high, raw-pixel):
  - owned: the local large bucket;
  - received: `services::pictures::presign_variant_for_picture` (proxies to the owner).
- **Worker:** `jobs/ml.rs` downloads, decodes, calls `archypix_ml::analyse`, and returns
  `JobProduct::Ml(MlAnalysis { model_set, embedding, faces: [{ bbox, landmarks, score, eligible,
  embedding }] })`.
  - A missing or undecodable thumbnail → `failed` (permanent).
  - A network or model-load fault → `retry`.
- **Recording** (`respond_job`, new branch, `services::ml::record_analysis`):
  - validate `model_set`, dimensions and finite values;
  - insert the analysis for the bound key, or keep the existing row if a concurrent job won;
  - set `ml_status = analyzed` and re-NULL `last_pipeline_run_at` on **every row with that
    `ml_key`**;
  - after commit, wake the pipeline (debounced) and the model routines of every affected user.
- **Priority:** `jobs.priority smallint` (0 for `gen_thumbnail` / `edit_picture`, 10 for
  `ml_analyze`). `claim_next` orders by `priority, created_at`, and the partial pending index
  follows.
- **Worker throughput:** `MAX_CONCURRENT_ML_JOBS` (default 1). While the ML slots are full, the claim
  loop drops `ml_analyze` from `ClaimQuery.types`.
- **Worker capability:** a worker whose engines fail to load (no models, no network) never claims
  `ml_analyze`, and its `/health` reports `ml: false`.

### 5.3 The `ml_drain` routine

A `()`-keyed routine (pattern: `routines::exif_drain`), triggered after thumbnail completions and
picture ingests, with an interval backstop (`ml_drain_interval_secs`, 60). Each pass, in bounded
batches (`ml_drain_batch`, 500):
1. **Reuse:** a `pending` row whose `ml_key` already has an analysis is set to `analyzed`, with its
   pipeline invalidated.
2. **Unsupported:** an owned row whose thumbnail job finished without thumbnails is set to
   `unsupported`.
3. **Stale:** an `analyzed` row with no analysis for its current `ml_key` (an orientation or content
   change) is set back to `pending`.
4. **Enqueue:** one `ml_analyze` job per distinct pending `ml_key`, interleaving users (round-robin),
   with the idempotency key `ml:{ml_key}:{MODEL_SET}`.
   - Owned rows need `thumbnails_generated_at`.
   - Received rows are enqueued directly (phase 8 inserts the owner pull before this step).
5. **Trash:** trashed rows are skipped. They keep any analysis they have.

With `ml_enabled = false` the drain does nothing.

`failed` rows are not retried by the drain (a received one is, by its owner pull's backoff). The admin
*Retry ML analysis* (`POST /admin/pictures/retry-ml`) sets every `failed` row back to `pending`.
`unsupported` needs no retry: a row that gains a thumbnail is re-pended by the stale step.

**Re-analyse all** (`POST /admin/pictures/reanalyze-ml`, admin) flags (`ml_analyses.reanalyze`)
every **local** analysis the drain can reach: a live, `analyzed` row carries its key and is
analysable (thumbnailed, or received). Received analyses stay the owner pull's (§14). A flagged
analysis stays live: readers keep using it and its rows stay `analyzed`, while the enqueue step
takes its key from the flags. Each pass also clears the flags no row can reach any more, so the
admin's `reanalyzing` count drains to 0.

When the result lands, `record_analysis` replaces the analysis **in place**, in the response's
transaction: the new faces are inserted at their indexes (the `(analysis_id, face_index)` uniqueness
is deferred to commit), each old face is matched **one-to-one** to a new face, greedily by IoU in
the raw frame from 0.5 (`domain::ml::match_faces`), its pins, holds, *not a person* flags and owner
hints move to it, and the old faces are deleted with whatever had no match (counted in the log).
The embedding is updated and every row of the key invalidated. A job that dies withdraws the flag
and keeps the old analysis; a job run with faces off keeps the old faces. A face edited while it is
being replaced is a `409`. This is also how an analysis recorded with faces off gains faces once
they are back on.

### 5.4 Garbage collection

A daily `ml_gc` sweep deletes analyses whose `ml_key` no picture row carries. Faces cascade. Pins on
those faces are remapped first (§7.1, *re-analysis*), so the sweep never drops a remappable pin.

---

## 6. Storage

```sql
-- content-keyed analyses (phase 2)
ml_analyses (id uuid PK, ml_key text, model_set text, origin text CHECK (origin IN ('local','remote')),
             embedding halfvec(768), analyzed_at timestamp, UNIQUE (ml_key, model_set),
             reanalyze bool -- admin re-analysis pending (§5.3))
            -- UNIQUE (analysis_id, face_index) is DEFERRABLE INITIALLY DEFERRED (§5.3 swap)
ml_faces    (id uuid PK, analysis_id uuid REFERENCES ml_analyses ON DELETE CASCADE, face_index smallint,
             bbox real[4], landmarks real[10], score real, eligible bool, embedding halfvec(512))
            -- HNSW index on embedding (halfvec_cosine_ops)
pictures    + ml_key text GENERATED ALWAYS AS (...) STORED, + ml_status ml_status NOT NULL DEFAULT 'pending',
            + index (ml_key)
jobs        + priority smallint NOT NULL DEFAULT 0
ml_text_embeddings (model_set, text, embedding halfvec(768), PRIMARY KEY (model_set, text))   -- prompt cache

-- models (phase 3)
grouping_models (id, user_id, kind grouping_kind, name, requires ltree[], excludes ltree[],
                 settings jsonb, created_at, updated_at)
                -- partial unique (user_id) WHERE kind = 'people'
model_groups    (id, model_id REFERENCES grouping_models ON DELETE CASCADE, slug text, parent_id NULL,
                 hidden bool, merged_into NULL, member_count int, cover_picture_id NULL,
                 cover_focus real[4] NULL, data jsonb, created_at, updated_at,
                 UNIQUE NULLS NOT DISTINCT (model_id, parent_id, slug))
                -- data: people {identity, share_name, category, prototypes}, concepts {prompts,
                --       probe, bias, threshold, exclusive}, timeline {kind, series_id, place,
                --       starts_at, ends_at}
rejections      (model_id, picture_id, group_id, created_at, PRIMARY KEY (model_id, picture_id, group_id))
derived_members (model_id, picture_id, group_id, face_id NULL, how text, score real,
                 PRIMARY KEY (model_id, picture_id, group_id))
tagging_services.service_type + 'grouping';  tag_source + 'grouping'

-- people (phase 6)
face_pins   (model_id, face_id REFERENCES ml_faces ON DELETE CASCADE, person_id NULL, state text,  -- 'pinned' | 'hold'
             PRIMARY KEY (model_id, face_id))
face_flags  (user_id, face_id, not_a_person bool, PRIMARY KEY (user_id, face_id))
-- prototypes live in model_groups.data as base64 halfvec arrays (≤ 4 per person)

-- covers (phase 4)
tag_metadata + cover_focus real[4] NULL
```

- **One generic group table** (`model_groups`) with a kind-specific `data` JSONB, rather than three.
  Every model kind needs id, slug, hierarchy (concept tree, series → event), hidden, merge, count and
  cover. Kind-specific fields are small and read whole.
- **Display names** come from `tag_metadata.display_name` (feature 34). Slugs obey the tag charset
  (`Elodie_Dupont`).
- **`ml_faces.id` is the face identity** for pins and flags. Pins and flags key on face ids and are
  remapped by IoU when an analysis is replaced.

### 6.1 Postgres with pgvector

The compose files use `pgvector/pgvector:0.8.2-pg18-trixie` (official `postgres:18-trixie` + the PGDG
`postgresql-18-pgvector` package).
- **From `postgres:18[-trixie]`:** swap the image and restart.
- **From `postgres:18-alpine`:** run `REINDEX DATABASE <db>;` once per database (musl → glibc
  collation).
- **The extension:** the phase-2 migration runs `CREATE EXTENSION IF NOT EXISTS vector`. If the
  Archypix role may not create extensions (a shared server), an admin runs it once per backend
  database. The resolver database does not need it.

---

## 7. Models

Common to every kind:
- **Creation:**
  - The **people model** is created on first use (*New model*, first people service, or face API).
  - **Concepts and timeline models** are created by the user, or by "new model" while creating a
    grouping service.
- **Scope gates** (`requires` / `excludes` over tags):
  - **For learning,** the routine evaluates them on **stored** tags.
  - **For projection,** a service evaluates them at its own pipeline position, on the gating tags
    accumulated so far (manual + incoming_share + upstream outputs), as for any gate. A scope that
    names another service's tag therefore needs that service positioned earlier.
  - A scope gate may not reference a path under one of the model's own trees (a cycle, checked on
    save).
- **The routine** is per model, serial, debounced, keyed by model id. It is woken by recorded
  analyses, the handshake (§3 inv. 8), decision writes and settings changes. Each run:
  1. refresh model state;
  2. re-solve the pictures that may have changed;
  3. diff against `derived_members`;
  4. rewrite flipped rows, update `member_count` and the derived cover;
  5. invalidate the flipped pictures and wake the pipeline.
- **Seeding:** a manual tag under the primary root whose **first** label (below the layout levels)
  names no group gets a top-level group with that slug; a deeper unknown label is a free subtag of
  the deepest group it reaches. The `unmatched` label never seeds.
- **Deleting a model** deletes its trees (each promoting or removing its tags, as today) and its
  state, after confirmation. Deleting a tree leaves the model. If it was the primary, the model reads
  no tag decisions until another tree is made primary.

### 7.1 People

**Faces and eligibility.** Faces come from the analysis. A face is **eligible** per §4.3 and not
flagged *not a person*. Ineligible faces are never auto-assigned, but may be pinned.

**Prototypes.** Each person keeps ≤ 4 prototypes, k-medoids over its **anchored** faces:
- pinned faces;
- faces placed from a manual tag **with certainty** (a forced or clearly-best placement, §9.2);
- automatic placements above `SIM_AUTO + MARGIN`.

Weaker automatic faces never feed prototypes, which prevents drift.

**Discovery.**
- HDBSCAN (`min_cluster_size = 3`) over the **pool** (eligible, unplaced, unflagged, unheld faces)
  proposes new unnamed people, slugged `Person_N`. `N` is a per-model counter, never reused.
- It runs when the user's ML backlog is drained, else at most hourly. The user's last
  pending row ending (analysed, failed, unsupported or trashed) wakes the people model for this
  alone (`wake_grow`: no picture re-solved).

**Bootstrap — a new person's first face from group photos.** It applies when person P has no
prototype and ≥ 3 pictures where P is manually tagged but unplaced:
1. For each candidate face *f* (free or automatically placed) in those pictures, score(*f*) is the
   sum over the other pictures of *f*'s best similarity to their candidates.
2. Each picture keeps its best-scoring face.
3. Accept only if every kept face has ≥ `SIM_SAME` to all the others **and** beats its picture's
   runner-up by `MARGIN`.

The kept faces become P's first prototypes. This is a pure function, unit-tested alone. When it is
not conclusive, nothing happens.

**Auto-merge.** An unnamed person whose prototypes come within `SIM_MERGE` of a **named** person is
merged into it. An unnamed person the user tagged is neither merged nor merged into. Two named
(or tagged) people are only ever *suggested*: the routine keeps the board's suggestions in
`grouping_models.state` (§15), recomputing the pairs only when the people, their prototypes or
`SIM_MERGE` changed; a dismissal is kept.

**Incremental routine.** The model re-solves only pictures that may have changed:
- new analyses;
- pictures whose decisions changed;
- pictures with faces within `SIM_PLAUSIBLE` of a **changed prototype**, found by pgvector KNN on
  `ml_faces` restricted to the model's in-scope pictures;
- pictures carrying a manual tag of a person whose prototypes changed (face-unknown retries).

A full re-solve happens only on a threshold or settings change.

**Re-analysis** (orientation or content change). Pins move to the new analysis's face with IoU ≥ 0.5
in the raw frame; otherwise they are dropped (the manual tag stays). Flags are remapped the same way.

**Categories** are model settings: `categories: [names]`, `default_category` (default `Others`). Each
person has at most one category; a person without one is in the default category.

**Identity.** `identity` (`@user:domain`, from the feature-26 contact autocomplete) and `share_name`
(default on) are used by federation hints (§14).

**Settings:** `after_removal: reassign | hold` (default `reassign`), the categories, and scope.

### 7.2 Concepts

- **The concept tree** is the model's groups, with `parent_id`. A concept has optional `prompts`
  (text, any language), an `exclusive` flag (its children compete), a `threshold`, and a learned
  `probe`.
- **Examples are decisions.** Positives are pictures with a manual tag at or under the concept's path
  in the primary tree (a tag implies its ancestors). Negatives are its rejections.
- **Scoring** (`domain::grouping::concepts::score`, one Rust function used by both the pipeline and
  the routine):
  - **< 3 positives:** zero-shot, `sigmoid(t · (x·p) + b)`, max over prompts (`t`, `b` = SigLIP 2's
    logit scale and bias).
  - **≥ 3 positives:** a logistic-regression **probe** over the embedding, trained in the routine
    with the prompt embedding as an extra positive (closed-form-free gradient descent, a few hundred
    iterations, milliseconds).
  - A concept with no prompt and fewer than 3 positives scores nothing; only its manual tags count.
- **Hierarchy:** a child is scored only on pictures its parent holds.
- **Membership:** `in(G) = manual(G) ∨ (score ≥ threshold ∧ ¬rejected(G))`. In an exclusive parent,
  only the best child above threshold (a manual child always wins).
- **The routine** streams the in-scope embeddings once per run and scores every concept, so learning
  is retroactive. Only flipped pictures are invalidated.
- **Prompt embeddings** come from `ml_text_embeddings`. A miss is embedded by the backend text
  encoder (§13.1) and cached.
- **Starter list:** an instance setting (`ml_concepts_default_list`, multilingual: screenshot,
  document, receipt, whiteboard, meme…) offered when creating a concepts model.

### 7.3 Timeline

Input: owned **and received** in-scope pictures with `captured_at`; GPS when present. The routine
recomputes the whole partition (sorting is linear) and runs three steps in order:
1. **Zones** (home, work, parents' house): DBSCAN on geotagged pictures (`zone_radius_m`, default
   1000). A cluster is a zone when its pictures spread over ≥ `zone_min_days` distinct days across
   ≥ `zone_min_months` months, rather than a few multi-day blocks. Zones are named from the geocoder
   (`Lyon`, `Lyon_2`) and renamed by the user.
2. **Events:** time segmentation of the out-of-zone pictures (`max_gap_hours`, default 36), with
   `min_pictures` (default 10). An event may span places.
   - Pictures without GPS join an event by time adjacency.
   - A GPS-less stretch falls back to time-only bursts.
   - `events_in_zones` (off by default) also detects dense bursts inside zones.
3. **Series:** events whose main place (medoid of geotagged members) lies within `series_radius_m`
   (default 20000) of another event's form a series (≥ 2 events).

- **Names:** templates reusing segmentation placeholders plus `{place}`, `{country}`, `{region}`.
  Defaults: event `{place}_{year}_{month}`, series `{place}`, zone `{place}`. `{place}` is the
  dominant city, widening to region or country when members spread further. Slugs are ASCII.
- **Decisions:**
  - A picture manually tagged with an event or zone is fixed in it (newest tag wins; the model is
    exclusive).
  - A new label creates an event made of exactly its tagged pictures.
  - A rejection keeps a picture out of that group.
- **Stability:** new groups are matched to old ones by maximum overlap, so names, merges and splits
  survive. A filled gap that would merge two named events keeps both and flags it.
- **Place-level corrections** (board): *is a zone / is not a zone*, *split series*.
- **Settings:** the thresholds above, the name templates, `series_removal: picture | event | series`
  (default `picture`), and scope.

---

## 8. Grouping services (trees)

A service of type `grouping` projects one model into one tag tree. It computes nothing.

```jsonc
{ "model_id": "<people>", "primary": true,  "root": "People", "unmatched": "Unknown", "by_category": true }
{ "model_id": "<people>", "primary": false, "root": "Alone",  "faces_per_picture": { "min": 1, "max": 1 } }
{ "model_id": "<people>", "primary": false, "root": "Family", "select": { "categories": ["Family"] } }
```

| Option              | Meaning                                                                    | Default |
|:--------------------|:---------------------------------------------------------------------------|:--------|
| `model_id`          | the model shown                                                            | required |
| `primary`           | the editable tree (§2); at most one per model, validated on save           | on for a model's first tree |
| `root`              | where the tree goes; may not overlap any other grouping root               | required |
| `requires/excludes` | tree gates (the service's existing columns)                                | none |
| `select`            | `include` / `exclude` group ids, plus kind filters below                    | all |
| `layout`            | nesting levels above the group                                             | flat |
| `unnamed`           | also tag auto-named groups (`Person_N`, …)                                  | on |
| `unmatched`         | slug of a bucket for in-scope pictures with **no tag under the root from any source** (people: and an eligible free face) | people primary: `Unknown`; else none |
| `min_group_size`    | groups with fewer members produce no tag                                   | 1 |

| Kind     | Kind options                                                                                     |
|:---------|:-------------------------------------------------------------------------------------------------|
| people   | `by_category` (nest under the category; no category → the default category: `People.Family.Alice`, `People.Others.Carol`); `select.categories`; `faces_per_picture {min, max}` over eligible unflagged faces; `min_face_size` (views only, feature 44) |
| concepts | `select.subtree` (a concept); the concept tree is the layout                                     |
| timeline | `select.kinds` (events / zones); `select.min_days`; `select.abroad_only` (country ≠ the main zone's); `layout` ⊂ {`country`, `region`, `year`, `series`} in any order; `leaf: event \| series` |

- **Hidden groups** (a model-level flag set from the board) produce no tag in any tree, unless a
  tree names them in `select.include`.
- **Timeline layout:** the `series` level is skipped for an event outside any series;
  `leaf: series` tags a whole series as one; a multi-country event sits under its dominant country.
- **Derived levels** (`year`, `country`, `region`, `category`) are renamed only through
  `tag_metadata.display_name`. Renaming the level tag is refused (409).
- **A primary is never filtered:** every group must be represented, else a manual tag would keep a
  group the tree drops. Its `select` (but `subtree`, which is layout: it roots the paths),
  `faces_per_picture`, `min_group_size` and `unnamed: false` are cleared on save, also when an
  existing tree becomes primary; `min_face_size` is refused (`400`, feature 44 §4.1). Tree gates are **refused** (`400`: dropping them would tag pictures
  they kept out); they belong in the model's scope gates. Migration 0035 cleared the existing
  primaries and ANDed their gates into their model's scope. Filtered views are non-primary trees.
  Hiding a group on the board still applies.
- **Read-only trees:** their grouping tags are not removable (no ×, WebDAV 409). Manual tags under
  their roots are allowed and ignored by the model.
- **No primary:** the model still learns and its page works. Face edits write pins only, and no
  manual tag is a decision.

### 8.1 Common cases

**People** (one model; each row is a tree unless it says *rule* or *hierarchy*)

| Case                                    | Representation                                                    | Tags |
|:----------------------------------------|:------------------------------------------------------------------|:-----|
| everyone by name                        | primary, flat                                                     | `People.Alice` |
| not identified yet                      | `unnamed` on; `unmatched: Unknown`                                | `People.Person_12`, `People.Unknown` |
| strangers / people to leave out         | board *hide*                                                      | — |
| me                                      | a person linked to my own `@identity`                             | `People.Me` |
| nested by category                      | categories + `by_category`                                        | `People.Family.Alice`, `People.Others.Carol` |
| one category as its own sharable tree   | tree `{root: Family, select.categories: [Family]}`                | `Family.Alice` |
| a hand-picked set                       | tree with `select.include`                                        | `Close.Alice` |
| someone alone                           | tree `{root: Alone, faces_per_picture: {1, 1}}`                   | `Alone.Alice` |
| group shots per person                  | tree `{root: Group_shots, faces_per_picture: {min: 3}}`           | `Group_shots.Alice` |
| no crowds                               | a view tree `faces_per_picture: {max: 10}` (never the primary)    | `Small_groups.Alice` |
| a person by year                        | a segmentation service rooted at `People.Alice` (subtags are free) | `People.Alice.2019` |
| portraits / group shots, flat           | *rule* `face_count = 1` / `≥ 5`                                   | `Portraits` |
| Alice with Bob                          | *hierarchy* query node, or a *rule*                               | — |
| family gathering                        | *rule* `people_count(category: Family) ≥ 4`                       | `Family_gatherings` |

**Concepts**

| Case                                    | Representation                                                    | Tags |
|:----------------------------------------|:------------------------------------------------------------------|:-----|
| kinds of pictures                       | concepts model + primary tree                                     | `Kinds.Screenshot` |
| sub-kinds                               | nested concepts                                                   | `Kinds.Document.Receipt` |
| one kind per picture                    | `exclusive` on the parent                                         | — |
| one subtree as its own tree             | tree with `select.subtree`                                        | `Documents.Receipt` |
| an independent grouping                 | another concepts model                                            | `Subjects.Cars` |
| everything else                         | `unmatched: Other`                                                | `Kinds.Other` |
| a static detector, no learning          | *rule* `concept_score("sunset") ≥ 0.8`                            | any |

**Timeline**

| Case                                    | Representation                                                    | Tags |
|:----------------------------------------|:------------------------------------------------------------------|:-----|
| trips by year / by country / both       | `layout: [year]` / `[country]` / two trees on one model           | `Trips.2024.Rome_2024_05`, `Countries.Italy.…` |
| recurring places                        | `layout: [series]`; `leaf: series` for one tag per place          | `Trips.Brittany_House.Brittany_2023_08` |
| home, work, parents'                    | tree `{select.kinds: [zones]}`                                    | `Zones.Home` |
| only real trips / abroad only           | `select.min_days`, `min_group_size` / `select.abroad_only`        | — |
| birthdays at home                       | model `events_in_zones` + a tree                                  | `Events.2024_06_12` |
| an independent timeline                 | another timeline model                                            | `Their_trips.…` |

---

## 9. Projection in the pipeline

`routines::pipeline::evaluation::run_for_user` gains:

1. **Per batch:**
   - the batch's analyses (by `ml_key`), faces and flags;
   - per model in use (referenced by an enabled grouping tree, or by a rule with people or concept
     predicates): model state, rejections, pins and derived members for the batch.
2. **Per picture, per model, lazily on first need:** `solve` returns the picture's members.
3. **At a grouping tree's position:**
   - check scope gates ∧ tree gates on the accumulated gating tags;
   - emit `root + layout + slug` for each member passing `select` / hidden / `min_group_size` /
     `faces_per_picture`;
   - then the `unmatched` bucket if due;
   - feed the outputs to `GateHistory` like any service.
4. **Rule predicates** read the same per-picture solution (§11).
5. **Handshake:** if a solution differs from the batch's derived members, mark the model for a
   debounced routine wake after the batch.

### 9.1 Decisions as read by the solver

The **asserted** groups of *p* are the groups named by *p*'s manual tags under the primary root:
- skip the tree's layout levels;
- take the group label;
- a deeper manual tag asserts its group, and its suffix is ignored by the model;
- only an unknown first label seeds a group (§7); concepts: the concept tree is walked label by label.

Manual tags under read-only roots are ignored. A manual tag beats a rejection of the same group.

### 9.2 The people solver

Inputs: *p*'s faces (embedding, eligible, bbox), flags, the model's pins on them, the asserted
people, the rejected people, prototypes, thresholds.

```
1. flagged faces are out; pinned faces are fixed (person, or "hold" = never auto-assigned)
2. asserted people not already pinned are placed on free faces (a face is free unless pinned or
   flagged; automatic picks do not reserve it):
     joint assignment (kuhn_munkres), maximising total similarity, every asserted person mandatory
     a person WITH prototypes is placed when its face is ≥ SIM_PLAUSIBLE
     a person without a plausible face (or WITHOUT prototypes) is placed only when FORCED:
       - as many free eligible faces remain as unplaced asserted people, with at most one of them new
       - or exactly one free face is ORPHANED (its nearest person is rejected on p) for one person
     anyone left is "face unknown" (asserted, no face)
3. remaining free ELIGIBLE faces get automatic people: nearest prototype ≥ SIM_AUTO, excluding
   people already on p and people rejected on p, each person at most once. An orphaned face
   follows after_removal: reassign (as above) or hold
4. faces left unplaced are the pool
```

- **Capacity** falls out of step 2: on a one-face picture, a manually tagged Bob takes the face from
  an automatic Alice.
- Two manual people on a one-face picture both keep their manual tags; only the better match is
  placed.
- **Members:** placed people (`how` = pin / manual / auto). Face-unknown people are members with
  `face_id = NULL, how = manual`. They are emitted as tags too, so the tree shows M+S; the board lists
  them as *face unknown*.
- **`unmatched`** is due when *p* has an eligible free face and no row of any source under the root.

### 9.3 The concepts and timeline solvers

- **Concepts:** §7.2 membership, per picture, from the embedding and the model state.
- **Timeline:** the asserted group if any; else the cached partition member unless rejected; else
  none.

---

## 10. Corrections

### 10.1 Tag states

For a picture *p* and a path P under a primary root R:

| State   | Rows                                    | Meaning |
|:--------|:----------------------------------------|:--------|
| **S**   | `grouping`                              | the model placed it |
| **M**   | `manual`                                | the user says so; the model has not placed it (concepts) |
| **M+S** | both                                    | agreed; reads fold them into one path, and provenance shows both (people: also a face-unknown person, emitted on no face, §9.2) |
| **+L**  | plus a locked row (rule, segment, share) | P stays whatever happens to S / M |

Stale paths are accepted: after a layout change or a re-dated event, a manual tag keeps its old path
(`Trips.2023.Rome`) while S moves on. It still asserts its group by label. Tidying is a later,
explicit user action (§20).

### 10.2 Adding

**Nothing intercepts a manual add.** Every add path (`TagRepository::assign_inner`: tag editor, batch,
WebDAV transitions, uploads, dedup handoffs) already invalidates the picture. The next pipeline run
solves it with the new decision.

### 10.3 Removing

`services::grouping::reject_under(tx, user, picture_ids, paths)` is called in the existing
transaction, before `TagRepository::batch_remove`, from the **two** user-intent removal paths:
`services::tags::batch_edit_tags` and `services::vfs::dirops::apply_transition`. For each path T
under a **primary** root, on each picture, it:
1. records a **rejection** for every group whose projected path, or asserting manual tag, lies at or
   under T;
2. drops that model's pins to those people on the picture;
3. deletes the matching `grouping` rows at once and invalidates the picture, so a WebDAV client never
   sees the file linger after its MOVE;
4. **refuses** the `unmatched` bucket and paths under **read-only** roots:
   - batch: counted as not removable;
   - WebDAV DELETE: 409;
   - exception: inside a WebDAV transition that also adds under the same root
     (`Unknown/x` → `Bob/`), the bucket's removal is a no-op.

Removing a path strictly below its group's path (a subtag, `Kinds.Screenshot.Mine`) records no
rejection: only that tag goes (inv. 5). The asserting-manual-tag clause above covers stale paths.

After removing T, no grouping tree produces anything at or under T for *p*, except the `unmatched`
bucket, which may reappear. A later manual tag for the group wins over the rejection; the routine
garbage-collects rejections shadowed this way.

**Hardcoding inventory:**

| Place | Change |
|:------|:-------|
| `batch_edit_tags`, `apply_transition` | call `reject_under` before `batch_remove` |
| `apply_transition` | the 409 check becomes `has_locked_tag_under`: non-manual rows other than primary grouping rows, plus `unmatched` unless the transition adds under its root |
| `count_selection_with_manual_under`, `aggregate_tags` | `removable_count` = manual ∪ primary grouping, minus `unmatched` |
| tag sources (`GET /tags?with_sources`, picture detail) | each source carries `removable: bool` |
| `services::tags::cascade_rename` + `POST /tags/rename` handler | the handler validates through `grouping::validate_rename` (409 on derived levels, read-only roots, or leaving the root); the cascade calls `grouping::rename` |
| frontend `SelectionPanel`, `MultiSelectionPanel` | read `removable` / `removable_count` instead of testing `'manual'` |

### 10.4 Rename, merge, delete

- **Rename a group path** under the primary (tag rename, or board rename):
  - target label free → slug rename; the cascade renames the manual rows;
  - target label is an existing group of the same parent → **merge**: rejections, pins and
    derived members move to the target, `merged_into` is set, prototypes are rebuilt;
  - renaming the root → the existing config rename rewrites `root`.
- **Names:** a group named from free text (board rename, new person from a face) gets a label in the
  tag charset (accents stripped, other characters `_`, `_2`… past a taken sibling) and keeps the text
  as `tag_metadata.display_name` at its primary path; the rename cascade carries it. Every surface
  shows the display name, the label as fallback; a view tree's path of the group shows the primary's
  name (`group_name` in `GET /tags`) unless it has its own. Without an (enabled) primary there is
  no path, so no name, on view trees either.
- **Board delete** (after confirmation): deletes the group's manual tags under the primary (else they
  would re-seed it), its rejections and pins. Its faces return to the pool. To silence a group, hide
  it instead.

### 10.5 The face API

`GET /pictures/{id}/faces` returns:
- boxes, eligibility, flags;
- for the people model: each face's person and how (pin / manual / auto, confidence);
- for the people model: each face's `suggestions`, the nearest *other* people by cosine to their nearest
  prototype, best first, 5 at most. The floor is `MARGIN` under `SIM_PLAUSIBLE`, and `likely` marks those
  at `SIM_PLAUSIBLE` or above. Hidden people and those rejected on the picture are left out; a drawn or
  *not a person* face has none. Only shown, never applied;
- the face-unknown people.

`PUT /pictures/{id}/faces/{face_id}` takes `{ "person": <id> | {"new": "<label>"} | "not_a_person" |
null }` (`null` = unpin and unflag). One transaction, through the same tag services, so tags stay the
record everywhere. It returns the re-solved faces.

| Action | Pin / flag | Tags (under the primary root, when one exists) |
|:-------|:-----------|:-----------------------------------------------|
| f → Bob | pin f → Bob | add manual `Bob`. The previous person keeps their manual tag and is re-placed, or becomes face unknown. **On a one-face picture only**, the previous person's manual tag is removed (+ rejection) |
| f → new "Dan" | create Dan, pin | add manual `Dan`; previous person as above |
| f → *not a person* | flag (per user) | none; f stops counting as a face, and a manual previous person becomes face unknown |
| unpin | drop pin and flag | none |
| *rest not people* | flag every detected face nobody is on or pinned to | none |
| draw a face → Bob | a **drawn face** (below) on Bob | add manual `Bob` |
| *use as cover* | — | the person's `tag_metadata` cover + `cover_focus` (§12) |

**Drawn faces** (a face the detector missed): a `user_faces` row per picture row (so per user, never
in the content-keyed analysis), with its box and a person, and **no embedding**. The solver reads it
as a decision (`Decisions.drawn`): its person is placed with `how = pin` and no face, reserving no
detected face. It is a membership only: never a prototype, a match, discovery or merge material, nor
a federation hint, and it counts no face (`face_count`, `faces_per_picture`). It survives
re-analysis, follows its person on a merge, and goes with the person, the picture, a removal of the
person's tag on the picture, or *unpin* / *not a person* on it.

**Auto-named people** (`data.unnamed`, `Person_N`): picking someone else for one of their faces asks
first. *Create "name"* defaults to renaming the person (all its faces follow); picking X defaults to
merging it into X; *only this face* applies the face edit alone.

### 10.6 Behaviour catalogue (acceptance cases)

`People` primary (`Unknown` on), a WebDAV mirror over `People`, and a *Family* hierarchy node (a
`static` node with one `mirror` per person). *f1*, *f2* are *p*'s faces.

| #   | Start | Action | End |
|:----|:------|:-------|:----|
| P1  | f1 auto Alice, f2 pool | add `People.Bob` (known, plausible on f2) | Alice(S), Bob(M+S) |
| P2  | one face, f1 auto Alice | add `People.Bob` (known or new) | Bob(M+S); Alice gone (forced) |
| P3  | one face, f1 pinned Alice | add `People.Bob` | Alice(S), Bob(M+S) face unknown |
| P4  | one face, Alice(M+S) | add `People.Bob` | both M; S on the better match |
| P5  | f1 auto Alice 0.6, f2 auto Carol 0.9 | add `People.Bob` (known) | Carol(S), Bob(M+S); Alice gone |
| P6  | same | add `People.Bob` (new) | Alice(S), Carol(S), Bob(M+S) face unknown |
| P7  | Unknown(S), f1 pool | add `People.Bob` | Bob(M+S) |
| P8  | Unknown(S), f1, f2 pool | add `People.Bob` (new) | Bob(M+S) face unknown; Unknown gone |
| P9  | Alice(S) | add `People.Alice` | Alice(M+S); f1 anchored |
| P10 | Alice(S) | add `People.Alice.Childhood` | Alice(S) + Alice.Childhood(M) |
| P11 | f1 auto Alice | remove `People.Alice` | rejection; f1 orphaned → reassign (Person X) or hold → Unknown |
| P12 | Alice(M+S) | remove `People.Alice` | manual deleted + rejection; as P11 |
| P13 | Unknown(S) | remove `People.Unknown` | refused |
| P14 | Alice(S) + a rule asserting `People.Alice` | remove | rejection; Alice(L) stays |
| P15 | read-only `Alone.Alice` | remove | refused |
| W1  | — | MOVE `People/Alice/x` → `People/Bob/` | f1 orphaned → Bob(M+S), even when Bob is new |
| W2  | — | MOVE `People/Unknown/x` → `People/Bob/` | as P7 / P8 |
| W3  | one-face picture | COPY `People/Alice/x` → `People/Bob/` | acts as a move (capacity) |
| W4  | — | DELETE `People/Unknown/x` | 409 |
| W5  | — | PUT into `People/Bob/` | Bob(M+S) face unknown until analysed, then solved |
| W6  | — | MOVE `Family/Alice/x` → `Family/Bob/` | the folders are `People.*` tags: as W1 |
| F1  | f1 Alice(M+S), f2 auto Carol | f1 → Bob | Bob(M+S); Alice forced onto f2 when it is the only free eligible face (Carol gone), else plausible there, else Alice(M+S) face unknown |
| F2  | one face, Alice(M+S) | f1 → Bob | Alice's tag removed + rejection; Bob(M+S) |
| F3  | f1 manual Alice | f1 → *not a person* | Alice(M+S) face unknown; f1 out of capacity and `Unknown` |
| G1  | — | rename `People.Person_12` → `People.Alice` (free) | slug rename |
| G2  | — | same, Alice exists | merge |
| G3  | — | rename `Trips.2024` | 409 |
| D1  | — | Bob tagged on 3 group photos, face unknown | bootstrap gives Bob prototypes; the pictures become M+S |
| D2  | — | `Person_7` within `SIM_MERGE` of named Alice | auto-merged |
| C1  | — | add `Kinds.Screenshot` | a positive; Screenshot(M+S); in an exclusive parent, manual wins |
| C2  | — | add `Kinds.Van` (new) | concept Van seeded |
| C3  | — | remove `Kinds.Screenshot` | rejection = a negative; only flipped pictures re-run |
| T1  | *p* auto in Rome | add `Trips.2024.Naples_2024_05` | fixed in Naples; Rome gone |
| T2  | — | add `Trips.Day_at_lake` (new) | a new event of exactly its tagged pictures |
| T3  | — | remove a series-level tag | per `series_removal` |

---

## 11. Rule predicates (feature 13)

New `domain::predicate` leaves, evaluated on `PipelineInput`, which gains an `ml` block filled from
the batch:

| Leaf | Kind | Reads | Phase |
|:-----|:-----|:------|:------|
| `face_count`, `unknown_face_count` | `Field` (Int) | eligible unflagged faces; pool faces | 6 |
| `person(id)` | `Predicate::Person` | the people model's members for *p* | 6 |
| `people_count(ids \| category) {min, max}` | `Predicate::PeopleCount` | same | 6 |
| `concept_score(prompt) ≥ t` | `Predicate::ConceptScore` | embedding vs the prompt embedding (cache) | 4 |
| `similar_to(picture_id) ≥ t` | `Predicate::SimilarTo` | embedding vs the reference picture's | 9 |
| `place_country`, `place_region`, `place_city` | `Field` (Str) | offline geocoding of GPS | 11 |

- **No leaves name a concept or timeline group.** Concepts are queried by text, and those results
  are tags that rules reach through gates.
- `person` and `people_count` take an optional `min_face_size` (feature 44 §5).
- People leaves need no service reference (one people model per user).
- They are order-independent: they read the per-picture solution, not tags.
- A picture outside the people scope, or with ML off, reads as missing.

---

## 12. Covers

There is **no separate face-thumbnail system**. A group's picture is its tag's feature-34 cover.
- **`tag_metadata.cover_focus`** is an optional normalised box in the raw-pixel frame. It travels with
  the cover in share metadata.
- **The cover component** (`OrientedCoverImage`) crops to the focus, inside the existing orientation
  transform. It picks the smallest variant where the box is ≥ 96 px.
- **Set as thumbnail** (selection panel, or faces mode *use as cover*) fills `cover_focus`
  automatically when the tag is a person placed on a face of that picture.
- **Default cover** when none is set (revisits feature 34 §2's "no auto-derived cover"):
  1. the explicit `tag_metadata` cover;
  2. for a group path: the group's derived cover, computed by its routine:
     - person: most typical face, the eligible face nearest the main prototype, with its box;
     - concept: the highest score;
     - event: the temporal middle;
     - zone: the spatial centre;
     - series: its latest event's cover;
  3. for any other tag: the most recent capture under it, from one `DISTINCT ON (tag_path)` over the
     user's direct tags, cached with the tag payload. The client walks down to the first child's
     cover for an ancestor with no direct picture.
- Derived covers are local (never shared), may be received pictures, and prefer non-sensitive
  pictures (feature 38); a sensitive one is only chosen when nothing else exists, veiled by the
  curtain like any cover.

---

## 13. Semantic search

### 13.1 Backend text encoder

`services::ml::text` (in `AppState`) holds the SigLIP 2 text tower:
- loaded lazily on first use, and unloaded after `ml_text_idle_unload_secs` (300) without use;
- behind `Arc<dyn TextEmbedder>`, so tests inject `archypix_ml::stub`;
- every embedding cached in `ml_text_embeddings`;
- neither downloaded nor loaded while `ml_enabled` is off: cached prompts still answer, others are `503`.

### 13.2 Search

`GET /pictures` gains:
- `semantic=<text>` with sort `semantic_near`;
- `similar_to=<picture_id>` with the same sort.

Both compose with `push_filters` like feature 29's proximity sorts, so filters, selections and batch
actions all work. Rows without an analysis are excluded under these sorts. Per user, the query is an
**exact** scan over the user's analysed rows (fine to ~100k), not a global HNSW followed by a
filter. A `score` field is returned per item.

---

## 14. Federation of analyses & identity hints

- **New verb** `PicturesMlAnalyses` on the feature-28 envelope, with its own `VERSION`.
  - **Request:** `{ items: [{ picture_token, ml_key }] }`.
  - **Response per item:** `analysis {model_set, embedding, faces[], hints[]}` | `not_yet` |
    `unavailable` (owner ML off, or a model-set mismatch).
- **Owner side:** resolve the token to the owner's picture, check the key matches, and serve the
  analysis. Faces carry **hints** `{face_index, bbox, identity | name}` for faces placed on a person
  who is:
  - the owner (identity = own handle);
  - linked to an `@identity`;
  - free-text named with `share_name` on.

  Hints are only sent when the owner's faces are enabled.
- **Recipient side:** step 0 of `ml_drain` for received pending rows asks each origin owner in
  batches of 100. A transitive recipient asks the origin, never the relayer.
  - `analysis` → stored with `origin = remote` after validation (dimensions, finite, unit norm ± ε),
    then recorded as in §5.2.
  - `not_yet` → back off (`ml_retry_at`); after 24 h, analyse locally.
  - `unavailable` or owner offline → analyse locally (owner offline: retry first).
- **Applying hints** (recipient people model, in-scope pictures):
  - a hinted face joins the person carrying the same identity at `SIM_PLAUSIBLE` (soft must-link);
  - an unnamed person whose faces carry one consistent hint is named from it (the identity's
    username, or the free-text name);
  - user-chosen names are never overridden;
  - conflicting hints → a `hint_conflict` board suggestion (each hint with its face count); naming
    stays the user's.
- **Owner re-analysis** (§5.3) does not reach the readers' copies: a received analysis is pulled
  once and never refreshed. Deferred.
- **Trust:** remote vectors and hints are untrusted input. At worst they cause a wrong tag or a wrong
  suggestion on a received picture. Remote analyses are bounded (≤ 256 faces, the worker's geometry
  ranges, unit vectors), and a hint names a person only when **≥ 2** of its faces carry it and none
  conflicts; `identity` is only ever linked from identity hints.

---

## 15. API summary

All under `/api/authenticated` unless noted; documented in 06 by the phase that adds them.

| Endpoint | Phase |
|:---------|:------|
| `GET /ml/status` — the user's `ml_status` counts (progress indicator) | 2 |
| `GET /admin/ml` — backlog, oldest pending age, analyses / faces counts, storage | 2 |
| `POST /admin/pictures/retry-ml` — `failed` rows back to `pending` | after 12 |
| `POST /admin/pictures/reanalyze-ml` — re-run every analysis, face corrections carried over; `/admin/ml` counts `reanalyzing` | after 12 |
| `GET/POST /grouping-models`, `GET/PATCH/DELETE /grouping-models/{id}` (name, scope, settings) | 3 |
| `GET /grouping-models/people` — get-or-create the people model | 6 |
| `GET /grouping-models/{id}/groups` — slug, display name, parent, hidden, count, cover, kind data | 3 |
| `POST /grouping-models/{id}/groups` — create a concept (prompts, parent) | 3 |
| `PATCH /grouping-models/{id}/groups/{gid}` — rename, hidden, prompts / threshold / exclusive, category / identity / share_name | 3 / 6 |
| `POST /grouping-models/{id}/groups/{gid}/merge` `{into}` | 3 |
| `DELETE /grouping-models/{id}/groups/{gid}` | 3 |
| `GET /grouping-models/{id}/pictures?group=&state=` — `PictureListItem` pages (`state`: members / face_unknown / pool / unmatched) | 3 / 6 |
| `GET /grouping-models/{id}/suggestions`, `DELETE …/suggestions/{key}` (dismiss) — named-pair merges, hint conflicts | 8+ |
| `GET /pictures/{id}/faces`, `PUT /pictures/{id}/faces/{face_id}` | 6 |
| `POST /pictures/{id}/faces` (draw), `POST /pictures/{id}/faces/not-a-person`; `PATCH …/groups/{gid}` `name` | after 0.2.0 |
| `GET /pictures?semantic=…|similar_to=…&sort=semantic_near` | 9 |
| tagging-service create/update accepts `service_type: grouping` (+ validation) | 3 |
| `POST /tags/rename` — grouping validation (409s) | 3 |
| tag sources `removable`, aggregate `removable_count`, tag payload `cover` resolution + `cover_focus` | 3 / 4 |
| federation `PicturesMlAnalyses` | 8 |

---

## 16. Frontend

Reuse first (05 §11, AGENTS.md):
- **Grids** are `PhotoGrid` with a `pictureSource` built on `GET /grouping-models/{id}/pictures`.
- **Viewing** is the existing `Lightbox`.
- **Covers** are `OrientedCoverImage`.
- **Service editing** extends `components/tagging` (`serviceTypes.ts`, `NewServiceMenu`,
  `ServiceEditor`).

| Surface | Phase |
|:--------|:------|
| Removable flags in `SelectionPanel` / `MultiSelectionPanel`; `grouping` source label and colour | 5 |
| `grouping` service editor: model picker / "new model", primary toggle, root, select, layout, unnamed, unmatched, min size, kind options | 5 (generic + concepts), 7 (people), 12 (timeline) |
| `/models` (list), `/models/:id` **model page**: settings + scope gates, the **group board** (groups with covers and counts, hide / rename / merge / delete, concept tree with prompts / threshold / exclusive), members grid | 5 |
| Focused and default covers in `OrientedCoverImage` / `SubtagBlock` | 5 |
| ML progress indicator (from `/ml/status`); admin ML card; user *faces* toggle | 5 |
| The people model page (`/models/{id}`; no separate page since the feedback after 12): categories, identity / share_name, face-unknown and pool grids, suggestions | 7 |
| Lightbox **faces mode** (`F`, top-bar toggle): `FaceOverlay` boxes inside `ZoomableArea`, popover (person picker, new person, not a person, unpin, use as cover), face-unknown chips; *Draw a face*, *Rest not people*, the auto-named prompt, videos on their analysed frame (after 0.2.0) | 7 |
| Details panel **Faces** section (people with face crops, face-unknown chips, unknown count, *Edit faces*) | 7 |
| Semantic search as a gallery header filter (text box, ranked grid, "more like this" action in the Lightbox and the selection panel; a `/search` page until the feedback after 12) | 10 |
| Timeline model page specifics (zones / events / series board, place corrections, GeoNames attribution) | 12 |

---

## 17. Settings, privacy, progress

**Instance settings** (DB-editable, group *ML*):

| Key | Default |
|:----|:--------|
| `ml_enabled` | true |
| `ml_faces_enabled` | true (detection itself; off means no faces are computed instance-wide) |
| `ml_faces_default_for_new_users` | true |
| `ml_drain_interval_secs`, `ml_drain_batch` | 60, 500 |
| `ml_gc_interval_secs` | 86400 |
| `ml_text_cache_ttl_days` | 30 (unused search texts; prompts in use are kept) |
| `ml_text_idle_unload_secs` | 300 |
| `ml_models_dir` (env-only, core) | `/models` |
| `ml_concepts_default_list` (JSON) | the starter list |
| `ml_sim_auto`, `ml_sim_plausible`, `ml_sim_same`, `ml_sim_merge`, `ml_concept_threshold`, `ml_probe_threshold` | the §4.3 constants; a change re-solves every model |

- **Worker settings:** `ML_ENABLED` (true), `ML_MODELS_DIR` (`/models`), `MAX_CONCURRENT_ML_JOBS`
  (1).
- **Compose:** a `ml_models` volume mounted at `/models` in the backend and worker services.
- **User setting:** `faces_enabled` (default from the instance). Turning it off **deletes** the people
  model (groups, pins, rejections, derived members) and the user's face flags. Manual `People.*` tags
  stay: they are ordinary tags.
- **Progress:** `/ml/status` counts drive an "N pictures awaiting analysis" indicator.
- **GDPR (not legal advice):**
  - Face embeddings used for identification are Art. 9 biometric data; individuals organising their
    own photos fall under the household exemption.
  - A hosted provider keeps faces opt-out-able and deletable, with a default-off option for stricter
    jurisdictions.
  - Analyses and hints only travel to recipients holding the picture token, the same audience as the
    pixels.
  - Free-text names travel only with the per-person `share_name` switch.

---

## 18. Edge cases

- **Trash:** analyses are kept (restore is free); trashed rows are out of models, search and drains;
  a purge leads to GC.
- **Dedup / copies:** the analysis is shared by `ml_key`. Decisions are per picture row, like tags
  (the dedup handoff moves the manual tags).
- **Non-thumbnailable formats** → `unsupported`. Videos use the poster frame (often faceless).
- **Faces in posters, screens, statues; children ageing; twins; masks:** eligibility, *not a
  person*, pins and prototypes per period. No auto-merge between named people.
- **Sensitive pictures (38):** covers, face crops, boards and search results honour the curtain.
- **Public shares (27):** never expose people, concepts, timeline data or vectors. Anonymous
  contributions are analysed like owned pictures.
- **Timeline:** undated pictures join nothing. A wrong camera clock shifts gaps, and fixing the date
  (feature 30) re-runs the model. A time-zone-naive `captured_at` can split or merge long-haul trips.
- **Multi-replica backends:** model routines need the same per-key exclusivity as the pipeline (the
  separate multi-replica follow-up).

---

## 19. Phases

Phases run in numeric order. **Depends** lists the hard prerequisites (useful if the order is ever
changed). Each phase lists **Depends**, **Scope**, **Tests** (what must pass) and **Docs**. "Done"
means: the
workspace builds (`cargo check --workspace --tests`, `SQLX_OFFLINE=true` for back), every existing
and new test passes, and for front phases `npm run build` passes with lint clean on changed lines.

### Phase 1 — `archypix-ml` crate and worker `ml_analyze`
- **Depends:** —
- **Scope:**
  - New crate `archypix-ml` (§4.4): registry with the four model files pinned, preprocessing
    (orientation, resize, normalise, 5-point alignment), thresholds, traits, `onnx` engines behind the
    feature, `stub` engines, `analyse`.
  - `common`: `JobType::MlAnalyze`, `JobConfig::MlAnalyze`, `JobProduct::Ml(MlAnalysis)`; delete the
    three stubs.
  - Migration: rebuild the `job_type` enum (delete stub rows first), `jobs.priority`, and
    `pictures.ml_key` (generated, §5.1) + `ml_status` + index. No pgvector yet.
  - `JobRepository::claim_next` orders by `priority, created_at`.
  - Claim for `ml_analyze` binds `ml_key` / orientation and presigns the large thumbnail (owned, and
    received through `presign_variant_for_picture`).
  - `respond_job` accepts the ML product (stored in the job result only).
  - Worker: `jobs/ml.rs`, ML settings, engine loading with capability on `/health`,
    `MAX_CONCURRENT_ML_JOBS` via `ClaimQuery.types`.
  - Worker Dockerfile ships the ONNX Runtime.
  - Compose `ml_models` volume.
- **Tests:**
  - unit: preprocessing (orientation round-trip of a box, alignment shape), `analyse` with stubs,
    eligibility;
  - `back/tests/worker_contract.rs`: an inserted `ml_analyze` job claims with a large-thumbnail URL
    and accepts an `Ml` product;
  - claim priority order;
  - `#[ignore]` real-model test: a sample face image gives ≥ 1 eligible face and unit-norm vectors.
- **Docs:** 04 (module layout, ML job), 02 (worker ML capability), 06 §8 (worker endpoints).

### Phase 2 — analyses in the backend
- **Depends:** 1
- **Scope:**
  - Migration: `CREATE EXTENSION vector`, `ml_analyses`, `ml_faces` (+ HNSW), `ml_text_embeddings`.
  - `pgvector` in back.
  - `services::ml::record_analysis` + invalidation of all rows sharing the key.
  - `ml_drain` routine (reuse / unsupported / stale / enqueue, round-robin) and its triggers (thumbnail
    completion, ingest).
  - `ml_gc` sweep.
  - Instance settings (§17).
  - `GET /ml/status`, `GET /admin/ml`.
  - A `ModelRoutines` wake hook in `Routines` with no models yet (a no-op registry phase 3 fills).
- **Tests** (DB, `back/tests/ml_analyses.rs`, stub vectors):
  - recording sets every sharing row `analyzed` and dirty;
  - a second job for the same key reuses;
  - an orientation change makes the row stale, then pending;
  - unsupported rows;
  - GC;
  - drain round-robin;
  - `ml_enabled = false` → no jobs.
- **Docs:** 03 §E/§H (drain, GC, invalidation), 06 (`/ml/status`, `/admin/ml`), 01 (analysis model, a
  short paragraph).

### Phase 3 — models framework, grouping trees, concepts (zero-shot)
- **Depends:** 2
- **Scope:**
  - Migration: `grouping_models`, `model_groups`, `rejections`, `derived_members`, enum values
    (`service_type` grouping, `tag_source` grouping).
  - `ServiceType::Grouping`, `ServiceConfig::Grouping(GroupingConfig)` parse + validate (model exists
    and belongs to the user, single primary, root overlap, kind options).
  - Pipeline integration (§9): batch loading, lazy per-model solve, projection, `unmatched`,
    `GateHistory` feed, handshake.
  - The generic model routine (per model key) + routines registry.
  - Concepts model: tree, prompts, zero-shot scoring, seeding, exclusive, members.
  - Backend text encoder service (§13.1) + prompt cache; the back Dockerfile ships the ONNX Runtime.
  - Corrections: `reject_under` in both removal paths, `has_locked_tag_under`, removable flags /
    `removable_count`, `validate_rename` + `grouping::rename` / merge, board delete.
  - Model / group / pictures endpoints (§15).
- **Tests** (DB, `back/tests/grouping.rs`, stub text and vectors):
  - primary uniqueness and root-overlap validation;
  - C1–C3;
  - P13 / P15-style refusals on a concepts tree (unmatched, read-only);
  - WebDAV removal → rejection and 409s (`vfs.rs` suite);
  - rename / merge / derived-level 409;
  - handshake convergence: a manual tag → pipeline → routine → stable after one more run;
  - scope gates vs tree gates;
  - subtags from a segmentation under a group are ignored.
- **Docs:** 01 §3 (grouping service, models, removable grouping tags), 03 §E (projection,
  handshake), 06 (models, groups, service config, rename 409s, removable fields). 05 comes with
  phase 5.

### Phase 4 — concept learning, `concept_score`, covers (backend)
- **Depends:** 3
- **Scope:**
  - Probe training (≥ 3 positives) and retroactive scoring by streaming.
  - Concept threshold calibration note.
  - `Predicate::ConceptScore` (+ editor-facing validation).
  - Covers: `tag_metadata.cover_focus`, derived group covers in the routines, tag payload cover
    resolution (explicit → group → most recent), set-as-thumbnail focus fill.
- **Tests:**
  - a probe flips a borderline picture after 3 positives, and only flipped pictures are invalidated;
  - `concept_score` matches above / below threshold;
  - cover resolution order;
  - `cover_focus` round-trip and share propagation.
- **Docs:** feature 34 (§2 revisited, `cover_focus`), feature 13 (new leaf), 06 (tag payload cover),
  01 (concepts paragraph).

### Phase 5 — frontend: grouping trees, model pages, concepts, covers, ML status
- **Depends:** 4
- **Scope:** §16 rows marked 5 — removable flags, the grouping service editor (generic + concepts),
  `/models` + model page with the group board and concept tree editing, members grid via
  `pictureSource`, covers with focus and defaults, `concept_score` in `PredicateBuilder`, progress
  indicator, admin ML card, user faces toggle.
- **Tests:** `npm run build`; lint clean on changed lines. Manual check list for the user: create a
  concepts model + primary tree, tag / untag a picture, see the board update.
- **Docs:** 05 (routes, components, the board), 06 cross-check.

### Phase 6 — people model (backend)
- **Depends:** 3, 4 (runs after phase 5 in sequence)
- **Scope:**
  - Migration: `face_pins`, `face_flags`; get-or-create people model.
  - Solver (§9.2) with `kuhn_munkres`; prototypes; incremental routine (KNN on changed prototypes);
    discovery (HDBSCAN); bootstrap; auto-merge.
  - Categories / default category; identity / share_name fields.
  - `after_removal`.
  - People tree options (`by_category`, `faces_per_picture`, `select.categories`).
  - Face API (§10.5).
  - Pin remap on re-analysis.
  - Derived person cover with focus.
  - Predicates `face_count`, `unknown_face_count`, `Person`, `PeopleCount`.
  - `faces_enabled` user setting + deletion.
  - `SIM_*` calibration (`#[ignore]` test) recorded in §19.
- **Tests** (DB, `back/tests/people.rs`, stub face vectors constructed to be near or far):
  - P1–P12, P14, W1–W6, F1–F3, G1–G2, D1–D2 from §10.6;
  - the bootstrap pure function;
  - solver unit tests (forced, orphaned, capacity);
  - `faces_enabled = false` deletes the model.
- **Docs:** 01 §3 (people), 03 (people routine), 06 (face API, people endpoints), feature 13 (leaves).

### Phase 7 — people frontend
- **Depends:** 6
- **Scope:** §16 rows marked 7 — `/people` page (categories, identity / share_name, face-unknown /
  pool grids, suggestions), Lightbox faces mode + `FaceOverlay`, details Faces section, people
  options in the service editor, people predicates in `PredicateBuilder`.
- **Tests:** `npm run build`; lint; a manual check list (relabel a face, *not a person*, unpin, use
  as cover, `F` toggling across ←/→).
- **Docs:** 05 (Lightbox faces mode, Faces section, People page).

### Phase 8 — federation of analyses and identity hints (backend)
- **Depends:** 6
- **Scope:** the `PicturesMlAnalyses` verb (owner serve + hints; recipient pull as drain step 0,
  `ml_retry_at`, 24 h fallback, validation), applying hints in the people routine.
- **Tests** (federation suite, two backends): received rows get the owner's analysis without a job;
  `not_yet` back-off then local fallback; `unavailable` → local; hints name an unnamed recipient
  person but never override a chosen name; invalid vectors are rejected.
- **Docs:** 01 §6 (analyses + hints travel), feature 28 (new verb), 06 §8.

### Phase 9 — semantic search (backend)
- **Depends:** 3 (text encoder, prompt cache)
- **Scope:** `semantic` / `similar_to` list params, `PictureSortField::SemanticNear`, per-item
  `score`, `Predicate::SimilarTo`.
- **Tests:** ranking with stub vectors (nearest first), composition with a tag filter and a
  selection, rows without analyses excluded, `similar_to` leaf.
- **Docs:** 06 (list params), feature 29 (new proximity sort), feature 13 (leaf).

### Phase 10 — semantic search (frontend)
- **Depends:** 9
- **Scope:** the `/search` page (text box → grid with scores, filters reuse), a "more like this"
  action in the Lightbox and the selection panel, `similar_to` in `PredicateBuilder`.
- **Tests:** `npm run build`; lint; a manual check list.
- **Docs:** 05.

### Phase 11 — timeline (backend)
- **Depends:** 3, 4 (covers)
- **Scope:**
  - GeoNames loader (download to `ml_models_dir`, k-d tree, ASCII names).
  - `place_*` predicate fields.
  - Timeline model (zones, events, series, names, stability matching, decisions, place-level
    corrections, `series_removal`).
  - Timeline tree options and layouts.
  - Derived covers.
- **Tests:** synthetic timelines (home cluster + two trips + a recurring place): zones / events /
  series detected; layouts; T1–T3; stability under a new picture filling a gap; `abroad_only`;
  `place_*` leaves.
- **Docs:** 01 §3 (timeline), 06, feature 20 (template reuse), feature 13 (place fields).

### Phase 12 — timeline frontend
- **Depends:** 11
- **Scope:** the timeline model page (zones / events / series board, place corrections, GeoNames
  attribution), timeline options in the service editor, `place_*` fields in `PredicateBuilder`.
- **Tests:** `npm run build`; lint; a manual check list.
- **Docs:** 05; roadmap: ML workers → done.

### Checklist

- [x] Phase 1  - [x] Phase 2  - [x] Phase 3  - [x] Phase 4  - [x] Phase 5  - [x] Phase 6
- [x] Phase 7  - [x] Phase 8  - [x] Phase 9  - [x] Phase 10 - [x] Phase 11 - [x] Phase 12

*Deviations and calibration results are recorded here by each phase.*

**Phase 1.**
- Model files (all existing exports, fp32, pinned revisions): SigLIP 2 `onnx-community/siglip2-base-patch16-256-ONNX`
  `vision_model.onnx` (372 MB), `text_model.onnx` (1.13 GB) + `tokenizer.json`; YuNet `opencv/face_detection_yunet`;
  AuraFace `fal/AuraFace-v1` `glintr100.onnx`. Stored under `ML_MODELS_DIR/<MODEL_SET>/`. The same revision has an
  int8 text tower (283 MB) if the backend's memory matters in phase 3. SigLIP's `logit_scale` / `logit_bias` are not in
  the tower exports: phase 3's zero-shot sigmoid needs them recorded as constants.
- `JobProduct::Ml { analysis: Option<MlAnalysis> }` rather than `Ml(MlAnalysis)`: the product is sent whatever the
  outcome, and a job that died has no analysis.
- `MlFace.bbox` is `[x, y, w, h]`; `landmarks` are 5 × `(x, y)` in YuNet order. Both normalised, raw-pixel frame.
- `ensure_files(dir, files)` takes the file group (`VISION_FILES` / `TEXT_FILES`) and returns `()`; engines resolve
  paths with `ModelFile::path`. The text engine (`onnx::SiglipText`) is built now, used from phase 3.
- The `calibrate` thresholds carry provisional values until phases 3 / 6.
- Claim presign: `presign_variant_for_picture(…, PresignFor::Worker)` — owned and same-backend received rows go
  through the **worker** S3 endpoint (uncached); only cross-instance rows use the owner's presign. A permanent
  presign refusal claims with no read URL (the job fails); a transient one re-queues the job (retry budget).
- A missing thumbnail fails the job permanently, also while its `gen_thumbnail` is still running: **phase 2's drain
  must enqueue `ml_analyze` only once `thumbnails_generated_at` is set.**
- ONNX Runtime is linked statically by `ort`'s `download-binaries` at build time: the Dockerfiles ship no `.so`.
- The worker loads models only when `JOB_TYPES` admits `ml_analyze`, once (a failure lasts until restart).
- Not verified end to end on the docker stack (nothing enqueues `ml_analyze` before phase 2); the real-model
  `#[ignore]` test passed on a group selfie (55 faces, eligible ones found, unit-norm vectors).
- `ml_faces_enabled` is not carried to the worker yet: it always computes faces (phase 2 decides how the switch
  reaches the job).

**Phase 2.**
- Faces switch: `MlAnalyzeConfig.faces` (absent → `true`), bound at claim from the instance `ml_faces_enabled` like
  the key; `archypix_ml::analyse(…, faces)` skips detection when off. An analysis recorded with faces off stays
  faceless when the switch is turned back on (the key is `(ml_key, model_set)`); the admin *Re-analyse all* (§5.3, after 12) now re-runs it.
- Settings: `ml_enabled`, `ml_faces_enabled`, `ml_drain_interval_secs`, `ml_drain_batch` (step size),
  `ml_queue_cap` (live-job cap, new, 500), `ml_gc_interval_secs` (group *ML*). The rest of §17 lands with its consumer: `ml_faces_default_for_new_users` with the user
  `faces_enabled` (phase 6), `ml_models_dir` / `ml_text_idle_unload_secs` / `ml_concepts_default_list` with the
  backend text encoder (phase 3).
- Enqueue **tops up** the live `ml_analyze` jobs to `ml_queue_cap` once fewer than half are live, instead of
  adding a batch per pass, so the candidate query does not run every pass of a backlog. `jobs.created_at` defaults
  to `clock_timestamp()` (migration 0026), so a burst inserted in one transaction keeps its round-robin claim
  order. Every ML response and dead ML job re-triggers the drain. Step order is stale → reuse → unsupported. Live jobs are found by idempotency key **across owners** (new partial index
  `idx_jobs_live_idempotency`): the unique live index is per owner, and rows of one key may belong to several users.
- Stale is index-driven: every flip writes `pictures.ml_status_key` (the `ml_key` the status was decided for);
  stale = not `pending` and `ml_status_key IS DISTINCT FROM ml_key`, or `unsupported` with a thumbnail (an admin
  regeneration), under the partial index `idx_pictures_ml_stale`. `ml_status_key` holds the key only, not
  `MODEL_SET` (a partial index cannot take the parameter): the model-set upgrade (§20) resets statuses in its
  migration.
- `failed`: a dead job (response or watchdog) fails the bound key's `pending` rows that were analysable (received,
  or owned with thumbnails) and still have no analysis. Reuse also takes `failed` rows, and a key change makes them
  stale, so they recover; a received row failed by an owner outage with no other route to an analysis stays failed
  (phase 8's owner pull is the retry). An invalid analysis is a `400` (the transaction rolls back; the job is left
  to the watchdog).
- Claim-time rebinding leaves the job's idempotency key on the enqueue-time key: a redundant job for the new key is
  possible, and harmless (the recording keeps the first analysis, `ON CONFLICT`).
- Triggers: thumbnail and edit completions, ML responses, and the cross-instance announce handler. Same-backend
  deliveries (inside the pipeline) rely on the interval backstop; they usually share the owner's key, which
  recording already covers.
- `ml_gc` deletes in batches of 1000 (pin remapping comes with phase 6). Only `ml_faces` gets the HNSW index;
  phase 9 adds what semantic search needs on `ml_analyses`.
- The backend depends on `archypix-ml` (without `onnx`) for `MODEL_SET` and the dimensions; `pgvector =0.4.2`
  (`sqlx`, `halfvec`), vector writes use runtime-checked queries.
- Verified end to end on the docker stack (thumbnailed uploads reach `analyzed`, ~1 s per job on CPU). That run
  found a phase-1 worker bug: an idle claim loop held the single ML slot through its sleep, so two backend loops
  polling in lockstep starved each other. The slot is now released before idling.
- ML-only flips do not bump `pictures.updated_at` (the trigger skips updates that change `ml_status` /
  `ml_status_key`), so analyses never re-announce shared pictures; the tag-rename cascade's invalidation is
  unaffected.
- **No pipeline invalidation yet:** status flips leave `last_pipeline_run_at` alone (the pipeline reads no
  analysis before phase 3), so the "sets every row dirty" test checks the opposite. **Phase 3** must invalidate in
  the flips for users with a grouping service (`TODO(phase 3)` in `repository/ml.rs`, §3 invariant 7).

**Phase 3.**
- Only `concepts` models can be created (`people` / `timeline` are a `400` until phases 6 / 11), so
  only concepts trees validate; their kind options (`by_category`, `layout`, …) are unknown fields
  (`400`). G3 (derived-level 409s) has no concepts case and lands with those kinds.
- **Seeding:** only an unknown *first* label under the primary root seeds a top-level group; a deeper
  unknown label is a free subtag of the deepest matching group (child concepts are created through
  the API). The `unmatched` label never seeds.
- **Removing a subtag** strictly below its group's path (`Kinds.Screenshot.Mine`) rejects nothing: §10.3's
  "asserting manual tag" clause is read as covering stale paths only (the group's path is not an
  ancestor of the removed one), so subtags stay free (inv. 5).
- **Wakes:** picture-level changes (a decision write, a recorded analysis) only invalidate the picture
  and wake the pipeline; its handshake wakes the model **for those pictures only** (ids merged in a
  shared pending map while the routine debounces — the routine input keeps only the latest trigger),
  and the refresh re-solves just them. Board edits, tree saves, model / scope / settings edits and
  renames (after the cascade commits) wake a full re-solve; so does startup (`All` → users →
  models). No interval backstop. **Phase 4 must add** a direct routine wake (or a slow backstop) on
  manual decision changes for pictures the pipeline does not re-run (e.g. a decision on a picture out
  of every tree's gates, which probes must still learn from). Trashed rows are out on both sides; the pipeline gates scope on accumulated tags, the
  routine on stored tags — a disagreement costs one extra routine run, never a loop (the routine only
  invalidates flips).
- **Encoder failures:** `TextEncoder::embed_cached` returns the cache hits and lists the misses it
  could not embed; the pipeline scores those prompts as nothing (never embedded, so no tag derives
  from them yet), the routine refuses to refresh (error, retried on the next wake) so no flip comes
  from a missing prompt. The idle unloader skips while the tower is loading (`try_lock`).
- The `unmatched` bucket is held while a picture has no analysis (no churn before it can be scored);
  any first label equal to the bucket is neither a group nor a seed, and a concept may not take a
  tree's bucket slug (`400`).
- Renames: a rename at or above a grouping root re-checks root overlap (inv. 6) and the model's
  renamed scope with the renamed root (`409`); the cascade also rewrites `grouping_models.requires` /
  `excludes`.
- `min_group_size` ≤ 1 skips the count check (counts trail the routine); a count crossing a larger
  minimum invalidates that group's members.
- A merge leaves a tombstone whose slug is freed (set to its id) so the label can name a group again.
  Under a primary tree, board renames and merges *are* the tag rename of the group's path (async
  cascade, same `409`s); without one they apply directly. Children of a merged concept follow it
  (merging into same-slug children); prompts are united.
- Invalidation carry-over: SQL `reads_analyses(user)` (an enabled grouping tree) gates the re-NULL in
  `mark_analyzed`, `reuse_pending` and `reset_stale`; `mark_failed` / `mark_unsupported` gain or lose no
  analysis and leave the row alone.
- `GET /grouping-models/{id}/pictures` supports `state=members|unmatched`; `face_unknown` / `pool`
  come with phase 6. Per-source `removable` is on the picture-level `GET /tags?picture_id&with_sources`
  only (the whole-library provenance is aggregated per source, not per service).
- SigLIP 2 `logit_scale` / `logit_bias` read from `google/siglip2-base-patch16-256@3f9f96cb`
  `model.safetensors` (header range request): `exp(4.7265129) = 112.90118`, bias `-16.771803`
  (`archypix_ml::{SIGLIP_LOGIT_SCALE, SIGLIP_LOGIT_BIAS, zero_shot}`).
- Text tower kept **fp32** (the protocol pins it; int8 changes the vectors). 1.13 GB on disk, ~1.2 GB
  resident while loaded; `ml_text_idle_unload_secs` drops it after 300 s unused, so a backend pays it
  only around prompt edits and new prompts. The `back` crate's default `onnx` feature links ONNX
  Runtime statically; the back Dockerfile now also copies `ml/src` (it was missing).
- **`CONCEPT_DEFAULT_THRESHOLD = 0.01`** (was a provisional 0.10). `onnx::tests::calibrate_concept_threshold`
  (`#[ignore]`) scores a labelled folder against every label's prompt. On 12 synthetic labelled images
  (ImageMagick-rendered documents, receipts, UI screenshots, a meme, a whiteboard, and sky / landscape /
  sunset / abstract textures as negatives): SigLIP 2 zero-shot probabilities are small — positives
  0.007–0.62 with bare-word prompts (the starter list's form), cross-concept negatives ≤ 0.0043. The
  best single cut is 0.005 on the five starter concepts (all correct), 0.015 over all nine labels
  (104 / 108); 0.01 leans to precision (one screenshot at 0.0074 is missed). Bare words beat
  `"a photo of a {}"` here (that template lifts a document to 0.026 on *screenshot*). Real photos were
  not available offline: re-run it on a real labelled set before relying on recall; phase 4 probes take
  over after three positives anyway. **Lowered to 0.003** after use on real photos: mountains score
  ~0.04 on *mountains*, *landscape* tops out at 0.006, so 0.01 left groups empty.

**Phase 4.**
- **Probe negatives:** rejections alone cannot place a boundary (most concepts have none), so the
  probe trains positives against the rejections, the **siblings' positives** (concepts of the same
  parent compete) and a **background sample** taken where the concept is scored: up to
  `PROBE_BACKGROUND` (500) analysed pictures by (random v4) id among the parent's cached members, or
  the whole scope for a top concept, minus the concept's examples. Weights per sample: rejection 4,
  sibling positive 2, background 1, image positive 1, prompt text embedding 0.25 (a cross-modal hint);
  classes balanced. Inputs are centred (the centre folded into the bias), L2 `1e-3`, full-batch
  gradient descent (rate 2) until the loss improves by < `1e-6` (≤ 1000 steps), in `spawn_blocking`;
  deterministic. No negative at all → an **untrained marker** (no weights, digest kept) so the run
  does not retrain every time; zero-shot stays.
- **Storage:** `data.probe` = `{weights (base64 f32 LE), bias, positives, negatives, examples}`,
  written only by the routine (`set_group_data_key`, in the refresh transaction); `update_group`
  replaces `data` in SQL except the `probe` key. The board shows `data.learned {positives,
  negatives}` instead.
- **Retraining** is gated by `examples`, a digest salted with the training version (`probe-v2`) over
  the analysed decided ids (positives, rejections, siblings' positives) and the prompt vectors: the
  background drifting does not retrain. A probe whose scoring changes widens the run to a full
  re-solve (a marker does not); only flips invalidate. Each run reads the decided pictures (manual tag
  under the primary root, or a rejection) by id only, and their vectors plus the backgrounds only
  when a digest changed. Seeding moved to that pass.
- **Threshold calibration note:** a probe's output is a balanced-class probability, not on the
  zero-shot scale, so `threshold` unset defaults per scorer (`CONCEPT_DEFAULT_THRESHOLD` 0.003 zero-shot,
  `PROBE_DEFAULT_THRESHOLD` 0.5 probe). A user threshold applies to whichever scorer is active: an
  override tuned for zero-shot is far too low once a probe takes over — phase 5's editor should show
  `learned` and offer a reset. Probe calibration on real photos is open (stub-vector tests only).
- **Carry-over wake:** done in the pipeline, not in the tag writers: every decision write already
  invalidates its picture, so after a picture's services ran, `BatchModels::settle` wakes each model
  that did not solve it when it caches a member for the picture, or when the picture is live, in the
  model's scope (final gating tags) and holds a primary manual tag or a rejection (out of every
  tree's gates). No interval backstop.
- **`concept_score`:** `{"concept_score": {"prompt", "min"?}}` (default `CONCEPT_DEFAULT_THRESHOLD`;
  one `concepts::validate_prompt` for rule and concept prompts), zero-shot only, pre-scored per
  picture into `PipelineInput::concept_scores`; prompts are collected once by `ServiceConfig::parse`.
  A rule save embeds its prompts and is a `503` when the encoder cannot (the persistent cache makes
  later misses rare). In the pipeline a still-missing prompt **fails closed for that rule service
  only**: it keeps its stored rows (no add, no removal), records `last_error_msg` (cleared once it
  runs again) and the rest of the run proceeds.
- **Covers:** `model_groups.cover_*` is the routine's derived cover, the best-scored live member for
  every kind (`refresh_covers`, focus = the member's face box; run only when rows were rewritten or a
  scoring probe changed; index `derived_members (group_id, score DESC)`; phase 11 replaces it for
  timeline kinds). `GET /tags` items gain `cover {picture_id, focus, source}`; group covers come from
  every enabled tree's group paths, and the most-recent query skips paths already covered.
  `tag_metadata.cover_focus real[4]` (migration 0028); a deleted cover leaves its focus, dropped on
  read. `PUT /tags/meta` accepts `cover_focus` (faces-mode *use as cover*); a new cover without it
  takes the face box of the group placed on that picture (empty until phase 6 places faces).
  `SharedTagMeta.cover_focus` is additive (`ShareAnnounce` stays v1).

**Phase 5.**
- **User *faces* toggle not built:** the backend has no user `faces_enabled` yet (phase 2 moved it to phase 6
  with `ml_faces_default_for_new_users`); phase 6 adds the setting, phase 7 the toggle on the Profile page.
- **Members grid:** `FlatStream` (factored out of the hierarchy browse) over `GET /grouping-models/{id}/pictures`
  with the shared `PhotoCards` / Lightbox, rather than a `PictureSource` (that abstraction is presign + detail,
  not listing). A selection opens the regular `SelectionPanel` beside it; ⌘A / select-all is not offered there
  (no `PictureFilter` expresses model membership). Without a pick the grid lists every member.
- **Model settings:** concepts models have no `settings` keys, so the page edits name and scope gates only.
  The concepts kind options of a tree are the generic ones plus `select.subtree`; `unnamed` is not shown for
  concepts (always named).
- **New model** creates a concepts model, one concept per checked starter (capitalised slug, the label as its
  prompt) and optionally a primary tree, in one dialog — the shortest path to the manual check.
- **Covers:** `OrientedCoverImage` crops a `focus` to a square around the box (rotation-invariant, so it covers
  any tile once oriented), on the smallest variant (150 / 500 / 1000 px long edge) giving ≥ 96 px across. Subtag
  blocks now always fetch a cover (the payload's `cover`, an ancestor taking its first child's), not only an
  explicit one. The board's *use selected photo as cover* writes the group path's `tag_metadata` cover (the
  server fills `cover_focus`).
- **Backend:** `ServiceResponse` gains `last_error_at` / `last_error_msg` (stored already, never exposed) so a
  rule blocked by a missing `concept_score` prompt shows its error; 06 updated. A `503` on a rule save gets a
  dedicated toast.
- `useGalleryParams.update` off `/` now navigates to the gallery with the patch (the selection panel on a model
  page links tags there).
- Not checked in a browser (no dev account); `npm run build` and lint on the changed lines only.

**Phase 6.**
- **`SIM_*` not calibrated:** no labelled face-pair set was fetched (LFW has no clear licence, and
  downloading needed a go-ahead this run did not have). `onnx::tests::calibrate_face_thresholds`
  (`#[ignore]`, LFW layout: `ML_FACE_PAIRS` + `ML_FACE_DIR`) prints the cosine and TAR at FAR 10 /
  5 / 1 / 0.5 / 0.1 %. Suggested mapping: `SIM_AUTO` at FAR 1 %, `SIM_PLAUSIBLE` at 10 %, `SIM_SAME`
  at 1 %, `SIM_MERGE` at 0.1 %. Values stay provisional (0.45 / 0.30 / 0.50 / 0.55); the tests derive
  their vectors from the constants.
- **Solver reading of §9.2 / §10.6:** a known person is placed on a plausible face first; the joint
  assignment weighs each pair by `sim − the automatic pick it displaces`, so it takes the weakest
  automatic pick's face (P5). Then forcing (capacity) places the rest, known people included, when as
  many free **eligible** faces remain as unplaced people with at most one new (P2, W3), or on the one
  orphaned face (held, or nearest person rejected at ≥ `SIM_PLAUSIBLE`) for one person (W1). F1 is
  reworded: Alice is forced onto f2 when it is the only free eligible face, even over Carol.
  Manual placements anchor when they beat the person's runner-up face by `MARGIN`; an automatic
  placement stays anchored while it stays put (hysteresis, from the cached member).
- **Face-unknown people are emitted as tags** (§9.2); §10.1 / §10.6 now say M+S face unknown (the
  face API lists them under `face_unknown`). A tree with `faces_per_picture` shows only people on a
  face.
- **`after_removal: hold`** is a `hold` pin written by `reject_under` on the faces the removed person
  sat on; a held face is never auto-assigned nor in the pool, but stays available to asserted people
  (so W1 also works under hold) and counts for `unmatched`.
- **Schema additions:** `derived_members.anchored` (prototype material), `grouping_models.state`
  (routine-owned: the `Person_N` counter, discovery's last run and pool digest), `user_settings.faces_enabled`
  (NOT NULL; a trigger on `users` writes the instance's `ml_faces_default_for_new_users` when a user is
  created, migration 0030 backfilled existing users with it), `bbox_iou()`. Faces off deletes the
  people model and flags in one transaction; the pipeline and the routine skip the people model of
  a user whose faces are off. Prototypes are `data.prototypes = [{face, vector (base64 f32)}]`, main first;
  `update_group` preserves them like `probe`.
- **Re-analysis:** a pending row keeps its previous `ml_status_key`; `remap_face_refs` copies pins and
  flags (IoU ≥ 0.5) before the row turns `analyzed` (recording and reuse); old pins are not deleted
  (a copy may still show them) and go with the GC, which spares an analysis a pending row remaps from.
- **Routine:** prototypes are rebuilt only for people whose rows changed, from a stable sample (the
  256 smallest face ids), and count as changed only when they move materially (a vector of either set
  < 0.98 to all of the other), so one more photo of Alice does not re-solve her members. A person
  with no anchored face keeps bootstrapped / discovered prototypes until first anchored (`data.anchored`),
  minus flagged or rejected faces; once anchored and left with none, they are dropped. Changed
  prototypes re-solve their pictures (one batched exact range scan, not HNSW; > 64 changed people → a
  full run), members and manual tags, ≤ 4 rounds per run; at the cap the rest is invalidated for the
  pipeline (its handshake wakes the routine). Discovery checks its gates first (backlog drained or an
  hour passed), digests the pool's ids (≤ 2000 most recent faces) and loads vectors only when the
  digest changed; HDBSCAN never returns its root, so an empty result checks the whole pool as one
  cluster; a cluster keeps faces ≥ `SIM_AUTO` to its medoid (≥ 3) and is dropped when its medoid is
  within `SIM_MERGE` of an existing person. Auto-merge skips an unnamed person with manual tags; a
  merge drops a person's duplicate pins on one picture.
- **Seeds under a category level** (`People.Family.Dan`) create the person in that category; a first
  label that is a category and no group is skipped as a layout level by every tree (stale paths).
  Moving `People.Family.Alice` → `People.Others.Alice` by rename sets the category; renaming the level
  is a `409` (G3).
- **API:** `POST /grouping-models` refuses `people` (use `GET /grouping-models/people`); board
  `POST …/groups` creates concepts only. Face endpoints and get-or-create are `409` when the user's
  faces are off; `PUT` refuses trashed pictures, and `{"new"}` naming a category or the
  bucket is a `409`. Rule person ids are validated on save (live or merged people of the model) and
  resolve through `merged_into` when evaluated.
- W1–W6 live in the `vfs.rs` suite (they need its WebDAV helpers).

**Phase 7.**
- **`/people` is the model page** (`ModelView`) on the get-or-created people model; `/models` links the people model there,
  and the nav entry shows only while faces are on. The board groups people by category (single default category: no
  header) and has no *new* (people come from tags and faces). A picked person toggles members / face unknown
  (`state=face_unknown&group=`); the model-wide lists are *Tagged, face unknown*, *Faces nobody is on* (`pool`), *Pictures with
  no one* (`unmatched`).
- **Suggestions not built:** named-people merge suggestions (and, phase 8, conflicting hints) have no API; the board
  offers manual merge only. *Open question for the user:* they need a backend endpoint that §15 does not list.
- **Faces mode** is a session flag, still images only (F stays Vidstack's full screen on video). Boxes ride
  `OrientedContainImage`'s new `overlay` (display frame, zoomed with the image), mapped through the draft orientation.
  Ineligible faces are drawn faint so they can still be pinned. *New person* sends the typed name's tag label, or a free
  `Someone_N` when that label is unusable or taken, then sets the typed name as the path's display name (without a primary
  tree, only the label, with a toast). *Superseded after 0.2.0: the server derives the label and writes the name (§10.4).* Strokes and labels keep their screen size under zoom (`--zoom`).
  The face menu portals into the fullscreen element when there is one.
- **`ModelPicker`** offers *People* (get-or-create) when the model does not exist; the rule builder and board read the existing
  model only (`usePeopleGroups`), so browsing never creates it. Rule descriptions name people from the board.
- **Faces switch** is a Profile card applied at once (off confirmed). `ChipListInput` was factored out of the concept prompts
  and edits the people categories; `useSetTagCover` serves the board's and faces mode's *use as cover*.
- Not checked in a browser (the dev login for `alice` was refused); `npm run build` and lint on the changed lines only.

**Phase 8.**
- **Pull position:** the pull runs after stale / reuse / unsupported, not as a literal step 0, so a
  key this instance already holds is never asked for; the enqueue top-up runs **before** it (a slow
  owner never holds back local work) and once more after it when it left rows local or deferred.
- **Pull state** is two columns (migration 0031): `ml_pull_since` (first unanswered ask for the current
  key) and `ml_retry_at` (next ask). *Asked, no retry due* = analyse locally, the only state in which
  enqueue takes a received row. A retry waits as long as the row has waited, clamped to 5 min – 6 h;
  `not_yet` and any send error but a version mismatch defer (an owner still starting answered `404`
  through the proxy in the docker run: a blip must not burn the pull), and a pending row unanswered for
  24 h goes local — so an owner predating the verb (`400`) is waited on for 24 h; `unavailable`, an
  invalid analysis, a `426`, a same-instance owner (`find_local_user_id`: reuse covers it) or no
  active token go local at once. Stale resets clear both
  columns. `failed` received rows are re-asked on the same back-off, forever, and stay `failed` until
  an analysis arrives (the phase-2 hand-off). The ML-only `updated_at` trigger also skips the two
  columns. One ask per `(owner, key)`; an unreachable owner is not asked again in the same pass.
- **Owner answers** (keyed by `(picture_token, ml_key)`, the key echoed, so two keys asked with one
  token stay apart): a trashed owner picture → `unavailable` (presign keeps serving trashed pictures:
  recipients still see them in trash); a token resolving to no owned picture → `unavailable` per item (not a `401` for
  the batch: one revoked share must not fail 99 others); a key mismatch → `not_yet` (the recipient's
  key usually catches up on the next announce, e.g. hashes not yet announced; a permanent mismatch falls
  back after 24 h); no analysis and `unsupported` / `failed` → `unavailable`, else `not_yet`. Not bound
  to the peer: token-gated like `presign`, so a transitive recipient asks the origin with the
  forwarded token. Ceiling `MAX_ML_ANALYSES_BATCH = 1_000`.
- **Hints:** the owner person case is the identity case (a person linked to the owner's own handle).
  A name hint sends the primary-tree display name, else the slug; unnamed `Person_N` never travel.
  Stored per recipient row in `ml_face_hints (picture_id, face_id, identity | name)`, matched to the
  stored faces by box IoU ≥ 0.5 (works when a local analysis won the race; one batched statement, the
  first hint of a face winning), not on `ml_faces`: a content-keyed row would leak a name to an
  unrelated local holder of the same bytes. Remote analyses are bounded by `validate_remote`
  (`MAX_REMOTE_FACES = 256`, boxes inside [0, 1] with a positive area, landmarks and scores in
  [0, 1], unit vectors). Invalid hints (beyond the face count, a bad `face_index` or box, a malformed
  identity, a blank or > 255-char name) are dropped. With the recipient's
  `ml_faces_enabled` off, faces and hints are stripped before recording.
- **Applying hints:** the soft must-link is in the **solver** (`PeopleModel::identities`; step 3's
  automatic bar drops to `SIM_PLAUSIBLE` for the linked person), not the routine only, so the pipeline
  and the routine agree (§3 inv. 8). Such a placement is below `SIM_AUTO + MARGIN`, so it never feeds
  prototypes. Naming runs in the routine's `grow`, after auto-merge: an unnamed person without manual
  tags takes a hint only when **≥ 2** of its hinted member faces carry it and none conflicts
  (`MIN_NAMING_HINTS`), so one remote claim never names a person. An ASCII name or username becomes
  the slug (`slugify_label`) **directly** (no tag-rename cascade: it has no manual tags); a name with
  other letters keeps the free `Person_N` label and is written as its `tag_metadata.display_name` at
  the primary path (the phase-7 fallback; skipped without a primary tree or with an existing row; the
  routine has no cache handle, so the tag tree cache refreshes on its TTL). *After 0.2.0: any name
  with letters left once accents are stripped becomes the slug, the name its display name; only a
  name with none (`李`) keeps the free label.* An identity hint also
  links `identity` unless another person already carries it; a name hint never does. Skipped when
  the slug is taken or a category label. Conflicting hints do nothing (suggestions still have no API,
  see phase 7).
- **Not done:** hints are not refreshed once a row is analysed (an owner naming a person later is
  not re-pulled).
- **Tests** (`tests/federation/ml_pull.rs`): each backend gets its **own database**
  (`common::federation::second_db`) — with the suite's shared one, reuse would hand the owner's
  analysis over by key and the pull would never run; the five tests are serialised (one extra database
  at a time) to stop connection starvation of the parallel suites.

**Follow-up after phase 8 (suggestions, thresholds).**
- **Suggestions:** `ModelState.suggestions` (routine-written at the end of `grow`) holds `merge {a, b,
  similarity}` for named pairs within `SIM_MERGE` and `hint_conflict {group, hints[{identity|name,
  count}]}` for unnamed, untagged people whose hinted faces name more than one person. The pairs are
  recomputed only when a digest of the people (ids, named flag, prototype faces, `SIM_MERGE`)
  changes; conflicts every grow. Dismissals are `state.dismissed` keys (`merge:a:b`,
  `hint_conflict:group`), appended by the API in one statement; `set_model_state` now merges
  top-level keys (`state || $2`), so the routine never clobbers them. `GET` drops suggestions on
  merged-away people and conflicts on people named since; a dismiss must name an open suggestion
  (`404`), which bounds the list. Accepting reuses the board: the merge dialog prefilled (smaller
  into larger), or the rename dialog with the hint's text (an identity is linked in the person
  editor). An unnamed person the user tagged is neither merged nor merged into (§7.1), but counts as
  named for suggestions. The routine prunes dismissals naming a person no longer live (one
  statement, so a concurrent dismissal is kept).
- **`SIM_*` calibrated on LFW** (`pairs.txt` from the scikit-learn figshare mirror, 6000 pairs, all
  faces found): genuine vs the 3000 impostor pairs, FAR 1 % at cosine 0.213 (TAR 99.4 %), 0.1 % at
  0.274; and every cross-identity pair of the ~7.7k embedded images (29.6 M, now printed by the test)
  for the open-set tail: FAR 1e-3 at 0.293 (TAR 98.4 %), 1e-4 at 0.361 (95.9 %), 1e-5 at 0.426
  (90.2 %), 1e-6 at 0.513 (75.6 %). A face is compared with every prototype (≈ 400 for 100 people), so
  per-pair FARs are chosen far below the 1 % target: `SIM_AUTO` 0.40 (≈ 2e-5, ≈ 1 % per face against
  400 prototypes; anchoring at 0.45 ≈ 1e-5), `SIM_PLAUSIBLE` 0.25 (≈ 3e-3: only among one picture's
  faces for a person the user asserted), `SIM_SAME` 0.35 (≈ 1e-4, every pair of ≥ 3 faces plus the
  margin), `SIM_MERGE` 0.50 (≈ 1e-6 per pair, best of ≤ 16: an unattended merge). LFW is celebrities;
  relatives in a family library are harder, hence the conservative picks. No published threshold
  for AuraFace / glintr100 was found (InsightFace reports TAR@FAR only).
- **Overrides:** `ml_sim_auto`, `ml_sim_plausible`, `ml_sim_same`, `ml_sim_merge`,
  `ml_concept_threshold`, `ml_probe_threshold` (group *ML*, routine `grouping_models`, env
  `ML_SIM_AUTO`…; defaults computed from the constants). The backend publishes them to a process-wide
  `archypix_ml::thresholds::{get, set}` at startup, on every admin settings write and, for other
  replicas, at the start of each pipeline and model-routine run (`settings::sync_from_db`: the DB
  overrides re-read at most every 5 s), so replicas converge within seconds (inv. 8). A write wakes
  every model of the receiving replica for a full re-solve. Writes are validated (`0 < sim_plausible
  ≤ sim_auto ≤ sim_merge ≤ 1`, `sim_same` in (0, 1], concept / probe in [0, 1]); startup refuses an
  invalid env. Unset, `get()` is the constants; tests never call `set()`. `GET /grouping-models`
  serves the concept / probe defaults in force for the concept editor. The pool digest of discovery
  also hashes `sim_auto` / `sim_merge`.

**Phase 9.**
- **Wire:** `semantic` and `similar_to` are exclusive and go with `sort=semantic_near` both ways (a
  param without the sort is a `400`, unlike feature 29's `near_lat` which also badges other sorts).
  The text is validated as a prompt (`validate_prompt`, 1–200 chars) and embedded through
  `TextEncoder::embed_all` (now returning the vectors; `503` when the encoder cannot). `similar_to`
  is `404` for another user's picture and `409` until it is analysed (`services::ml::picture_embedding`,
  shared with the rule save). The reference itself ranks first (score ≈ 1), like a feature-29
  "nearby" from a picture; phase 10 may drop it client-side. A trashed reference is a `404` (a `400`
  on a rule save). Not on hierarchy `browse` or public
  shares (`semantic_near` without a reference is the generic `400`).
- **Order and `score`:** by dot product (`<#>`, largest first; unit vectors, so cosine), `id`
  tiebreak. `score` is computed over the page in Rust and is exactly what the matching leaf compares:
  `prompt_score` (the `concept_score` sigmoid, monotonic in the dot product) for text, the dot
  product for a picture. Present only under the sort.
- **Performance — exact scan, no HNSW on `ml_analyses.embedding`.** A global ANN index serves every
  user from one graph: per-user and filter predicates are post-filters, so pgvector 0.8's iterative
  scan (`strict_order` to keep pages stable) walks most of the graph for a user holding a small share
  of the instance, `relaxed_order` breaks `OFFSET` pagination, and recall < 1 makes `total` disagree
  with the pages. The list also needs the exact `total` anyway, which scans the user's filtered rows.
  So the arm is an `EXISTS` in `push_filters` (counts and selections agree) and the page query
  **joins** `ml_analyses` (a parallel hash join; a correlated ORDER BY subquery measured 2–3× slower,
  one index probe per row) with a top-N heapsort. Measured on pgvector 0.8.2, one user holding
  100k analysed rows among 300k: ~60–160 ms for the count and ~70–250 ms for a page (warm); turning
  JIT off made no measurable difference on the join plan, so it is left on. Revisit with per-user partitioning or a `(local_user_id)`-led
  index only past ~500k rows per user.
- **`similar_to` leaf:** `{"similar_to": {"picture_id", "min"}}`, `min` **required** in [0, 1] (no
  calibrated picture-to-picture default). References are collected by `ServiceConfig::parse`
  (`RuleConfig::references`), checked on save (the user's, `400`; analysed, `409`), and loaded once
  per run (`RunModels::references`, scoped to the rule's owner) into `PipelineInput::similarities`.
  A reference without an analysis at evaluation (purged, re-pending after an orientation edit)
  **fails the service closed** like a missing prompt (`blocked`, `last_error_msg`). Recording an
  analysis bumps `last_invalidated_at` on the enabled rules referencing a picture of that key
  (`TaggingServiceRepository::invalidate_referencing`), so every picture of the owner re-runs.
- **`reads_analyses` fix:** it only counted grouping trees, so a rule-only user's newly analysed
  picture never re-ran its `concept_score` / people rules. It now also counts rules with an ML leaf
  (migration 0032, a `jsonb_path_exists` over the config).
- **Selections:** a sort does not reach a set (feature 29 §7), so *select all* over a search is the
  whole filter, analysed or not. Phase 10 should select explicit ids from a search grid.
- **Text cache GC:** `ml_text_embeddings.last_used_at` (migration 0032), touched by a hit at most
  daily; `ml_gc` deletes rows unused for `ml_text_cache_ttl_days` (30) except the (trimmed) prompts of
  enabled rules and non-merged concepts.

**Phase 10.**
- **`/search` is the gallery workspace**, not a separate page: the same route component, URL state
  (`q` / `sim` beside the gallery params), left panel, selection panel and `FlatStream` grid, so tags,
  scope, trash, dates and presence filter a search. Search has one sort: a patch asking for another
  sort, fix mode or a hierarchy returns to `/` (05 §5). The query is submitted, not typed live (each
  new text is an encoder call).
- **Select-all on a search** selects the **loaded** ids explicitly (`SelectionScope` = a filter or an
  id list, shared with the public album), so it never widens to unanalysed pictures.
- **The reference is dropped** from a "more like this" grid client-side and shown as a chip in the
  search bar instead. "More like this" is hidden on trashed pictures (`404`); an unanalysed one shows
  the `409` in the grid.
- **`similar_to` leaf:** the reference is the gallery's single selected picture (the lightbox selects
  on close), offered when the leaf is added and by **Use selected picture**; `min` defaults to **0.8**
  client-side (`SIMILAR_DEFAULT_MIN`, uncalibrated, strict on purpose). The search grid's `score`
  badge is the value the leaf compares, the way to pick a cut until a calibration exists.

**Phase 11.**
- **GeoNames source, unpinned:** timeline groups are not federated, so instances need not share a
  gazetteer. The four current files (`cities500.zip`, `admin1CodesASCII.txt`, `admin2Codes.txt`,
  `countryInfo.txt`, ≈ 15 MB) are fetched from `download.geonames.org/export/dump/` on first load into
  `ML_MODELS_DIR/<MODEL_SET>/` and kept: never re-downloaded, so names stay stable on the instance
  (pre-place them for air-gapped installs). `ensure_files` takes them as unpinned entries (empty
  `sha256`, `size` a floor; atomic `.part` write); an unreadable zip is deleted for the next attempt.
  `kiddo =6.3.0` (`ImmutableKdTree` over unit-sphere xyz), `zip =9.7.0` (deflate only).
- **The gazetteer is process-wide** (`services::ml::geo`, like `thresholds::get()`): loaded in the
  background from startup (≈ 230k cities, ASCII names; 10 min total timeout), a failed load retried
  after 5 min; callers never wait and fail closed meanwhile. Tests `install` a synthetic one
  (`domain::geo::fixtures`). Without it a timeline refresh is a `503` and rules reading `place_*`
  fail closed per service. A failed model refresh (encoder or gazetteer) is now retried by the
  routine with a doubling delay (30 s – 30 min). The nearest city wins, with no distance cut-off;
  city sections and gone places (`PPLX`, `PPLH`, `PPLQ`, `PPLW`, `PPLCH`) are skipped (`Lyon 02` →
  `Lyon`). `services::ml::geo::tests::real_gazetteer` (`#[ignore]`) checks real files end to end.
- **No migration:** group data lives in `model_groups.data` (`TimelineData`: kind, place, starts /
  ends, days, `manual`, `detached`, `conflict`); `parent_id` is series → event; timeline slugs are
  unique in the model (a new name takes `_2`, `_3`…).
- **Zones:** DBSCAN over ≈ 100 m cells (a core cell has pictures of ≥ 5 distinct days within
  `zone_radius_m`, or lies at a forced zone); defaults the spec left open: `zone_min_days` 10,
  `zone_min_months` 3. A GPS-less picture joins the zone its time-adjacent geotagged neighbours
  (within `max_gap_hours`) both lie in.
  **Events:** runs of out-of-zone pictures broken by an in-zone picture or a gap > `max_gap_hours`;
  GPS-less pictures join by time, and a GPS-less stretch is the same time segmentation (no extra
  parameter). `events_in_zones`: in-zone runs with gaps ≤ 3 h and ≥ `min_pictures`. **Series:**
  single linkage of event medoids within `series_radius_m`, skipping detached events and refused
  places.
- **Stability is sticky:** a cluster continues the previous group its pictures were in, so groups
  never split or merge on their own; a cluster overlapping several previous groups keeps each
  (pictures without one go to the nearest in time, or place for zones) and flags both `conflict`.
  `min_pictures` and the zone spread only gate *new* groups; a group goes once it has no member (its
  members are invalidated: their cached rows go with it). Runs continuing one group (a lowered gap
  or radius, a deletion mid-trip) are united into one cluster. Renames and board merges therefore
  survive. Pictures fixed by a manual tag stay out of the clustering and only describe their group.
- **Places and names:** the medoid of ≤ 64 sampled points (stored rounded to 1e-6 so the JSON reads
  back equal); `{place}` is the city, admin2 or region holding > 50 % of the sampled members, else the
  dominant country, which also places a multi-country group. Templates are `NameTemplate` (feature 20
  grammar, one label, `month` / `week` / `day` padded: `Rome_2024_05`); without a place the kind word
  stands in (`Event_2024_05`).
- **Decisions:** manual tags are read oldest first (`assigned_at`), the newest naming a timeline group
  wins (`Decisions::last`). Labels resolve wherever they sit under the root (the last label naming a
  group), so stale layouts still assert. A seed is the first label that is no derived level (a 4-digit year, a group's country or
  region): a `manual` event of exactly its tagged pictures, deleted with its last tag. A manual
  series tag keeps the picture's automatic event when it is in that series.
- **Projection and wakes:** the pipeline solve reads the derived cache (asserted, else the cached
  zone / event unless rejected, plus its series). A dirty in-scope picture wakes the model when its
  solution differs, it holds a decision, or it is dated and placed nowhere, captured outside its
  group's span, or geotagged off its zone (or into one); the model then recomputes the whole
  partition and re-solves every picture. Only flips are invalidated, plus the members of a group
  whose layout facts moved (year, country, region, days) and, when the largest zone's country
  changes, every member.
  `unmatched` is due whenever in scope. Layouts: the series level only for an event in a series, no
  year for a zone, an unknown place skips its levels; `leaf: series` still tags zones and events
  outside a series. `abroad_only` compares with the country of the zone holding the most members
  (no zone: nothing is abroad); `min_days` applies to events and series.
- **Corrections:** `PATCH …/groups/{gid}` `{correction: zone | not_zone | split_series | detach}` (phase 12 adds `reattach`);
  the first three append the group's place to the model settings' `zones` / `not_zones` /
  `no_series` (undo by editing those lists), `detach` sets the event's `detached`. T3
  (`series_removal`): `event` detaches the pictures' events, `series` appends the series place to
  `no_series`, `picture` records the rejections. A tag rename never moves a timeline event between
  series (the routine owns `parent_id`).
- **Covers** (`refresh_timeline_covers`, SQL): an event's member nearest its temporal middle, a zone's
  nearest its medoid (no focus), then a series takes its latest event's cover.
- Tests share `tag_rows` / `add_manual_tag` / `remove_tag` / `seed_dated_picture` through
  `tests/common` (the grouping and people suites now use them).

**Phase 12.**
- **One board, two sections:** zones, then trips (series with their events, lone events). Corrections
  are `…` menu items; the three place lists are edited, and undone, with the model settings on the
  same page, each entry named after the group at that point, else the nearest within 2 km, else its
  coordinates.
- **Reattach:** a new `correction: reattach` (backend) undoes `detach`; the board offers *put back in
  its series* on a detached event.
- **Model settings** (thresholds, name templates, `series_removal`) are editable on the page, beyond
  the §16 row. A timeline primary tree made from *New model* gets `layout: [year]`.
- **Merges stay within a kind** (event → event, zone → zone) in the board's merge dialog.
- **Attribution:** a GeoNames / CC BY 4.0 line under the board and the picked group's facts; the rule
  builder's `place_*` fields carry none.
- `formatRange` moved from `SubtagBlock` to `lib/utils`. Not checked in a browser.

**After phase 12 (user feedback).**
- **Search is a gallery filter**, not a page: the header's *Search* button expands into the query
  box, and "more like this" shows there as the reference chip. `/search` redirects to `/`.
- **No People page:** the people model is a model like the others, at `/models/{id}`; *New model*
  offers it (get-or-create) while the faces are on and it does not exist. `/people` redirects.
- **Score display:** zero-shot scores and thresholds show as `p / (p + 0.01·(1−p)/0.99)`, i.e. 50 %
  at 0.01 (§4.3); probes and image similarity as plain percentages. Stored values stay raw.
- `CONCEPT_DEFAULT_THRESHOLD` lowered to 0.003 (≈ 23 % shown).
- (i) explanations on the model page's settings fields; the admin *Retry ML analysis* and
  *Re-analyse all* (§5.3). The latter needed one column, `ml_analyses.reanalyze` (migration 0033):
  with the analysis keyed `(ml_key, model_set)`, nothing else could mark it for a re-run while
  keeping it live.

**After 0.2.0 (user feedback).**
- **Merge into** is a searchable list (`GroupPicker`, also the face menu's person list, the tree editor's group choices and the rule person leaves) instead of a
  select that overflowed.
- **Names end to end** (§10.4): the server derives labels from typed names (`name_label`: accents
  stripped for names only, so `slugify_label` and segmentation paths are unchanged; the name must be
  a valid display name, the label is capped at 100 characters; a concurrent create retries the next
  suffix) and writes the display name in the same transaction; the board rename sends `name` (not
  with a category change in the same edit) and offers a merge when the name matches a sibling;
  hint naming slugifies too (`Élodie` → `Elodie` + display name, refused on a taken, level or bucket
  label) and moves the person's metadata with its path; a category change moves it as well. A row
  already at the new path is stale and gives way (`move_metadata`); the tag-rename cascade keeps its
  target-wins rule for real merges. The slug leaked where the
  frontend wrote the display name in a second request (the board never refetched) and where a rename
  replaced only the label.
- **Primary trees are never filtered** (§8): fields disabled in the editor with a note, cleared server
  side (gates refused), migration 0035 for existing primaries. The service editor sends the gates
  before the config when the tree is (becoming) primary, after it otherwise.
- **Videos in faces mode** show the analysed frame (the large thumbnail) instead of the player; F
  stays Vidstack's full screen while the player shows.
- **The viewer stays open** when an edit takes the picture out of its list (a pool grid emptied by
  naming its last face); ←/→ go on from where it sat.
- **Face tools:** *Rest not people* and *Draw a face* (§10.5; `user_faces`, migration 0034: dropped
  when the picture's pixels change, deduplicated on a merge), and the auto-named person prompt (with
  a merge offered when the new name takes an existing person's label). Not checked in a browser.
- **Browsing people:** `GET /tags` flags an auto-named person's path `unnamed` (unless it carries a
  display name), and it sorts last under every tag order (34 §7), which gained `count`. A people
  tree's root and, with `by_category`, its category levels get `tag_metadata` view defaults (34
  §3.5): no grouping, children by count (descending), portrait tiles, collapsed blocks — each only
  while at its default, collapsed only on a new row. Seeded in the save's transaction on create, on
  a config adding levels (root, model, `by_category`), on a new model category, and by migration
  0036 for existing trees. The board sorts people by pictures, name or date added (remembered
  locally), unnamed last, with the same comparator. Not checked in a browser.
- **Names on view trees** (§10.4): the name lives at the primary path only, so a read-only view
  (`Trips`, `Places`, a secondary people tree) showed the raw label. `GET /tags` resolves it at read
  time instead of copying rows that a rename would leave stale: each group path of a non-primary tree
  carries `group_name`, the display name at the group's primary path (an own display name still
  wins). Derived levels keep their per-tree names. With the primary disabled there is no primary
  path, so view trees show the label.
- **Covers skip sensitive pictures** (§12, feature 38): the routines order non-sensitive members
  first (joining the owner's `sensitive_pictures()` set once, migration 0040; feature 38 §5), the
  recent fallback too (queried only for paths without an explicit or a safe group cover), and `GET /tags` prefers a non-sensitive group/recent candidate at read time so a flag set
  after the last refresh applies at once. An explicit cover stands (veiled); with only sensitive
  candidates the cover renders veiled, never as the image.

---

## 20. Later, postponed, rejected

**Later:**
- **Model-set upgrade.** Analyse under the new set while serving the old, remap pins by IoU,
  re-embed prompts, retrain probes, drop the old set. Federation peers on another set answer
  `unavailable`.
- **Embedding drawn faces:** drawn faces exist (§10.5) without an embedding; an `ml_embed_faces` job
  embedding the given boxes would let them feed prototypes and matching, and count for capacity.
- **Drawn faces across a dedup handoff:** they stay on their picture row, as pins do not move either.
- **GPU worker image** (CUDA execution provider).
- **OCR**, a dedicated NSFW head, best-shot and burst stacks, video multi-frame.
- **Several primaries per model.** Needs one home, a removal cascade and a rename cascade across
  primaries.
- **Tidying stale manual paths** after a layout change, as an explicit user action.

**Rejected:**

| Rejected | Why |
|:---------|:----|
| Python sidecar, `candle`, `tract` | `ort` covers CPU and GPU with every model |
| Admin-selectable or non-commercial models | breaks federation and paid hosting |
| Corrections in service config | whole-service invalidation, unbounded growth |
| Absorbing manual tags into stored memberships | duplicated truth, and the pipeline writing model state |
| Generic suppressions for every service type | rule tags are fixed at the rule |
| Analyses pushed inside announcements | bigger messages, and a re-announce when analysis lands late |
| A per-share ML consent flag | the recipient can already download and analyse the pixels |
| A separate ML worker image | one image for self-hosters |
| A face-crop thumbnail system | tag covers with a focus box instead |
| A grid fix mode for faces | the Lightbox faces mode pages through any view |
| Every tree's manual tags as decisions | no single owner |
| A model per service | duplicates facts |
| "Outputs" inside one service | loses per-tree pipeline machinery |
| One concepts or timeline model per user | they are choices, so several are allowed |
| Refusing manual tags under read-only trees | they are accepted and ignored |
| Concept / timeline group rule leaves | text queries and tags cover them |
