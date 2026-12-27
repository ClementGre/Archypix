# Feature 44: Face size filter

## 0. Status

Approved for V1; built except the check on real pictures (B5). Not available on a primary tree in V1 (§4.1). Depends on 40 (people
model, grouping trees) and 13 (rules).

## 1. Motivation

Someone tiny in the background of a landscape is recognised like anyone else, so the picture gets
`People.Alice` and matches rules about Alice. The user wants a **minimum face size**: three presets
plus a manual value, in people rules and in the **view trees** (non-primary) that turn the people
model into tags. The primary tree (*Main view*, `People`) keeps showing everyone recognised.

A grouping service has one config for its whole tree, so there is no root-to-node inheritance.

**Non-goals.** This filters what is *projected*. Detection, eligibility, clustering, prototypes, faces
mode, the model's board and federation see every face, as today.

## 2. The metric

> **face size** = √(w · h) of the stored box `bbox = [x, y, w, h]`, normalised to [0, 1] on each axis.

That is √(face area ÷ picture area): the share of the picture the face takes, as a length. A face of
size 0.12 covers 0.12² ≈ 1.4 % of the picture.

- **Everything needed is stored:** `ml_faces.bbox`, `user_faces.bbox` for drawn faces. No migration, no ML re-run, no `width` / `height`
  (nullable on received rows, and not the analysed frame of a video).
- **Rotation:** swapping `w` and `h` changes nothing, so the raw-pixel frame needs no orientation.
- **Portrait / landscape:** a crop turned 90° gives the same value. A fraction of the picture's height
  would not.
- **Panorama:** a face shrinks with the area around it, which matches how small it looks when the
  whole picture is on screen.
- **Cut faces:** boxes are clamped to the picture, so a half-visible face counts for its visible part.

**Floor.** Automatic placement already needs an eligible face: box short side ≥ 40 px on the 1000 px
high analysed thumbnail (40 §4.3). That is a size of about 0.04 in landscape, 0.05 in 3:4 portrait and
0.06 in 9:16. A lower threshold changes nothing, and a filter cannot bring back fainter faces.

### 2.1 Presets

| Label                    | Minimum | 3:2 landscape: what is just kept | 3:4 portrait: what is just kept |
|:-------------------------|:--------|:---------------------------------|:--------------------------------|
| **Any size** (default)   | absent  | everything recognised            | everything recognised           |
| **No background people** | 0.07    | full body, ~90 % of the height   | full body, ~60 % of the height  |
| **Clearly visible**      | 0.12    | knees up                         | full body, filling the height   |
| **Close-ups only**       | 0.25    | head and shoulders               | waist up                        |
| **Custom…**              | 1–100 % |                                  |                                 |

The values are **estimates, tunable**: geometry with a face box about 1/9 of the body height and 0.77
as wide as tall, not measured on YuNet output. Check them on real pictures before release (§10, B5).
In a landscape group shot, one row of six people sits around 0.075: the first preset keeps it,
*Clearly visible* drops people from about four per row.

**The number is persisted, not the preset name.** The backend knows one value, a retuned preset never
silently rewrites existing tags, and the API needs no enum. The client shows the preset whose value
equals the stored one, else *Custom*.

**Absent means any size.** Existing configs and rules are untouched and behave exactly as before.

## 3. Semantics

One rule, everywhere:

> With a minimum `m`, a face **smaller than `m`** is ignored, as if it were not on the picture, whoever
> placed the person on it.

| Case | Result |
|:-----|:-------|
| person on a face ≥ `m` | counts |
| person on a face < `m`, recognised, tagged under the main view or pinned | does not count |
| drawn face | same rule, on the drawn box |
| face unknown (tagged, on no known face) | counts: there is no size to test |
| several faces | each is tested alone: a small Bob goes, a large Alice stays. The solver places a person at most once per picture, on one face; that face is the one tested, so a mirror reflection is not searched for a bigger one |
| unnamed person (`Person_N`) | same rule |
| `NOT` in a rule | `not (Alice ≥ m)` matches when Alice is absent **or only small**. As today, missing people data makes the leaf false, so its `not` is true |
| received picture | same rule on the recipient's own model and threshold. An owner's identity hint gives an automatic placement, so it is filtered. Tags arriving by share are not |

**Why a user decision is not an exception.** A tag under the main view or a pin says *who* is on the
picture, not that they matter in every view. The first version exempted them: in a library whose faces
were named by hand, the filter then kept most small faces. To keep an exception in one view, tag the
picture under that view's root.

## 4. Grouping trees

`GroupingConfig` gains one optional field, for non-primary people trees only:

```jsonc
{ "model_id": "<people>", "primary": false, "root": "Portraits_of", "min_face_size": 0.25,
  "faces_per_picture": { "min": 1, "max": 1 } }
```

- **Members, `unmatched` and `faces_per_picture` all read the reduced face list.** A picture with only
  tiny strangers does not get the view's bucket, and a portrait with a tiny passer-by still has one
  face. A small Alice next to a large unknown face gives the bucket.
- **Independent per tree.** A view reads the model, not another tree's tags. A service that should
  follow a view's minimum gates on that view's tag (`requires: [Portraits_of.Alice]`).
- **Concepts and timeline trees** have no faces: the field is a `400`, as for the other people options
  (`people_options`).

**No flapping.** The solver never reads the minimum, so `derived_members`, prototypes and the
pipeline ↔ routine handshake are unaffected. Projection stays a pure function of the solution and the
config. Tagging a small Alice under the primary (tag, WebDAV drag, faces mode) leaves the views as they
are.

**Unchanged:** `member_count`, the board grids, `min_group_size`, derived covers and suggestions
describe the model. Raising a view's minimum removes grouping tags of that view only: its WebDAV
folders and the shares on its tag follow, as with any projection change.

### 4.1 Primary trees

- **Setting it on a primary is a `400`** (*min_face_size is not available on the main view*), not a
  silent clear: a caller must not believe a filter is active.
- **A view that becomes primary** must drop the field in the same save, else the `400` above. The
  editor clears it along with the other filters. Every recognised person is tagged on the next run.
- **A primary that becomes a view** has no minimum: *Any size* until the user sets one.
- `primary` resolves on save (on for a model's first tree), so the check runs on the resolved value: a
  first people tree created with a minimum and no explicit `primary` is a `400` too.
- **To filter what others see,** make a view with a minimum and share or gate on that one.

**Later, if asked for:** the primary could take a minimum provided hand-placed people stay in it, an
exception §3 does not make. It is left out because automatic tags would then come and go beside
manual ones under the same root, which is hard to read.

## 5. Rules

Rules already see people directly: the `person` and `people_count` leaves read the per-picture solution,
not tags (13 §2.5). They take the same optional key:

```jsonc
{"person": "<id>", "min_face_size": 0.12}
{"people_count": {"category": "Family", "min": 4, "min_face_size": 0.07}}
```

- For `person` it is a sibling key, like `ignore_case` on a field leaf.
- **Independent of the trees:** a rule uses its own minimum only, whatever the views use.
- Pipeline order is unchanged: people are solved once per picture on the base tags, before services run.
- `prune_shadowed_manual_tags` (39 §4) reacts as to any edit that makes a rule stop matching.
- `face_count` / `unknown_face_count` keep counting every eligible face in V1 (§9).

## 6. Backend

- **Size:** `Face::size(&self) -> f64` in `domain::grouping::people`.
- **Solution:** `FaceSolution` keeps one entry per eligible, unflagged face (id, size, free,
  held), and `sizes`, the size of the face each member is on (drawn ones included). `eligible`, `free_eligible` and `pool` become methods over it.
- **One filter:** `Solution::without_small_faces(min)` returns the solution with ignored faces and their
  members removed. `BatchModels::project` applies it first; the rest of `project` is
  unchanged. A pin may be on an ineligible face, so `sizes` does not come from the entries.
- **Rules:** `PeopleFacts.persons` entries gain `size: Option<f64>` (`None`: on no known face, always
  counts). `Predicate::Person` becomes `{ id, min_face_size }`, and `PeopleCount` gains the field.
- **Validation:** one shared `parse_min_face_size`: a finite number in (0, 1], else `400`. *Any size* is
  the absent key, never 0. The primary check (§4.1) sits in `validate_tree`, after `primary` resolves
  and before `without_filters`.
- **Type:** `f64` in config and predicate. An `f32` would turn 0.07 into 0.07000000029… through
  `serde_json::to_value`, and the client's preset match would fail. Comparison is `size >= min`.
- **Re-evaluation:** nothing new. Saving a config or a rule already calls `touch_invalidated`, which
  re-runs the user's pictures.
- **Cost:** faces are already loaded per batch. No query, index, migration or `.sqlx` change.

**API.** No new endpoint. `min_face_size?: number` on `GroupingConfig`, the `person` leaf and
`people_count`.

## 7. Frontend

One control, `components/grouping/FaceSizeSelect.tsx`, `{value?: number, onChange, compact?}`:

- a `Select` with *Any size*, the three presets and *Custom…*; *Custom* shows the existing `ScoreInput`
  (`scale="linear"`), starting from the last preset;
- in the full layout, a small 3:2 frame with a square of the chosen size (pure CSS), and the hint:
  *Smaller faces are ignored, including the ones you named yourself.* Below 4 %: *Faces this small are
  rarely recognised anyway.*
- `FACE_SIZE_PRESETS` and `faceSizeLabel(value)` in `lib/faces.ts`.

Placement:

- **`GroupingEditor`:** *Smallest face to count* in the *People* card, inside `PrimaryLocked`, next to
  *Faces on the picture*. A model change and turning *Main view* on both clear it (`GroupingBasics`,
  `setBasics`). The hint adds that the smart group still lists every picture.
- **`PredicateBuilder`:** the compact select on the `person` and `people_count` rows.
- **`lib/predicate.ts`:** `serialize` and `deserialize` must carry the key (a dropped key would silently
  widen the rule on the next save). `describePredicate` adds *(face ≥ 12 %)*.

**No live match count in V1.** There is no dry run for rules or trees to reuse (feature 14's covers batch
edits only). See §9 for the cheap version.

## 8. Testing

- **Pure:** `size` under all 8 orientations and with `[0.1, 0.1, 0.2, 0.2]` → 0.2; the filter's §3 table;
  a face exactly at the minimum counts; `min = None` returns the solution unchanged.
- **Predicate:** parse errors (0, negative, > 1, string, key on another leaf); both leaves with and
  without the key; `not`; a merged person id; `reads_people` / `person_ids` still see the leaf.
- **DB, `back/tests/people.rs`:** a view with a minimum (small automatic face → no tag there, still
  tagged by the primary; no bucket; add then remove the manual tag, two runs each, no flap); `400` on a
  primary, on a view turned primary with the field, and on a first tree with `primary` unset;
  `faces_per_picture` with a small passer-by; a config change re-tags; `400` on concepts and timeline;
  0.07 reads back as 0.07; `derived_members` identical before and after.
- **Regression:** existing people and rule tests pass unedited, apart from the `Person` shape.
- **Frontend:** `npm run build` and lint; by hand: preset ↔ custom, reload shows the preset, editing an
  old rule changes nothing.

## 9. Later

- **`min_face_size` on `face_count` / `unknown_face_count`**, so a *Portraits* rule (one face) ignores
  passers-by. First follow-up. Until then a view tree with `faces_per_picture` does it.
- **Live count:** one query over `derived_members` ⋈ `ml_faces` returning a size histogram of the
  automatic placements; the client then counts for any value without a round trip.
- **Face size in faces mode** (popover: *Face size 7 %*), computed client-side, to help choose a value.
- **A minimum on the primary** (§4.1).
- **A maximum size**, or a minimum per person or category.

**Rejected:** a model-level default with per-tree override (a second place to look, for one field);
raising the eligibility floor instead (needs a re-analysis, and starves clustering); a preset enum in
the API (§2.1).

## 10. Work-breakdown

**V1 cut:** everything below. New accounts stay on *Any size*.

Backend:

1. [x] B1 — `Face::size`, `FaceSolution` entries, `without_small_faces`, unit tests.
2. [x] B2 — `GroupingConfig.min_face_size`: validation, `people_options`, `400` on a primary (§4.1),
   used in `project`; DB tests.
3. [x] B3 — predicate leaves, `PeopleFacts` sizes, parsing and tests.
4. [x] B4 — documentation (§11).
5. [ ] B5 — check the presets on real pictures (the sizes of a real library's `ml_faces` against what
   the eye says); adjust the constants in `lib/faces.ts` and §2.1.
6. [x] B6 — the minimum applies to every face with a known box, whoever placed the person (§3).

Frontend (F2 needs B2 deployed, F3 needs B3: older backends refuse the key):

6. [x] F1 — `FACE_SIZE_PRESETS`, `faceSizeLabel`, `FaceSizeSelect`, types.
7. [x] F2 — `GroupingEditor` and the model-change reset.
8. [x] F3 — `PredicateBuilder`, `lib/predicate.ts`.

## 11. Documentation updates

- **This repo:** 01 §3.7 (the filter, the user-decision rule); 03 §E (people projection); 05 §7
  (`FaceSizeSelect`, the two editors); 06 (`GroupingConfig`, the primary `400`,
  `RulePredicate`); feature 13 §2.5; feature 40 §8 (option table) and §11; README (People and Rules lines); 99_ROADMAP.
- **Website repo:** the people and rules pages (presets, what a manual tag overrides).
