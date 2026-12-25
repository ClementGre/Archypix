# Feature 44: Face size filter

## 0. Status

Spec only, nothing built. Planned for V1. Depends on 40 (people model, grouping trees) and 13 (rules).

## 1. Motivation

Someone tiny in the background of a landscape is recognised like anyone else, so the picture gets
`People.Alice` and matches rules about Alice. The user wants a **minimum face size**: three presets
plus a manual value, in people rules, in the trees that turn the people model into tags, and "maybe
even in the root tree if possible".

**Interpretation of "root tree".** A grouping service has one config for its whole tree. There are no
per-node settings, so there is no root-to-node inheritance to build. What the request points at is the
model's **primary** tree (*Main view*, `People`): the one whose filters are locked today (40 §8).
It is possible there, because this filter never drops a person the user placed (§3).

**Non-goals.** This filters what is *projected*. Detection, eligibility, clustering, prototypes, faces
mode, the model's board and federation see every face, as today.

## 2. The metric

> **face size** = √(w · h) of the stored box `bbox = [x, y, w, h]`, normalised to [0, 1] on each axis.

That is √(face area ÷ picture area): the share of the picture the face takes, as a length. A face of
size 0.12 covers 0.12² ≈ 1.4 % of the picture.

- **Everything needed is stored:** `ml_faces.bbox`. No migration, no ML re-run, no `width` / `height`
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

> With a minimum `m`, a face **smaller than `m` on which the user placed nobody** is ignored, as if it
> were not on the picture.

"The user placed" means a person pin, or a person from a manual tag (`how = pin | manual`). `hold` is
not a placement.

| Case | Result |
|:-----|:-------|
| automatic person, face ≥ `m` | counts |
| automatic person, face < `m` | does not count |
| manually tagged, pinned or confirmed person | **always counts**, whatever the size |
| face unknown, or a drawn face | counts: both are user decisions (a drawn box's size is not read) |
| several faces | each is tested alone: a small Bob goes, a large Alice stays. The solver places a person at most once per picture, on one face; that face is the one tested, so a mirror reflection is not searched for a bigger one |
| unnamed person (`Person_N`) | same rule |
| `NOT` in a rule | `not (Alice ≥ m)` matches when Alice is absent **or only small**. As today, missing people data makes the leaf false, so its `not` is true |
| received picture | same rule on the recipient's own model and threshold. An owner's identity hint gives an automatic placement, so it is filtered. Tags arriving by share are not |

**Why a user decision wins.** A manual tag keeps `People.Alice` on the picture anyway, so a primary
that dropped its half would be the disagreement 40 §8 forbids. Using the same rule in view trees and
rules gives one answer everywhere, and a way to keep an exception: tag the person.

## 4. Grouping trees

`GroupingConfig` gains one optional field, for people trees only:

```jsonc
{ "model_id": "<people>", "primary": true,  "root": "People",   "min_face_size": 0.07 }
{ "model_id": "<people>", "primary": false, "root": "Portraits_of", "min_face_size": 0.25,
  "faces_per_picture": { "min": 1, "max": 1 } }
```

- **Members, `unmatched` and `faces_per_picture` all read the reduced face list.** A picture with only
  tiny strangers gets no `People.Unknown`, and a portrait with a tiny passer-by still has one face.
  A picture with a small automatic Alice and a large unknown face gets `Unknown`.
- **Allowed on the primary**, unlike the filters it clears. Those can drop a group the user's manual
  tag still names; this one cannot. `without_filters` keeps it.
- **Independent per tree.** No inheritance: a view tree reads the model, not the primary's tags. A
  service gated on `People.Alice` follows the primary's threshold through the tag, with no setting.
- **Concepts and timeline trees** have no faces: the field is a `400` there, as for the other people
  options (`people_options`).

**No flapping.** The solver never reads the threshold, so `derived_members`, prototypes and the
pipeline ↔ routine handshake are unaffected. Projection stays a pure function of the solution and the
config.

| Action on a picture whose small Alice is filtered out | Result |
|:-----|:-------|
| tag or drag it into `People/Alice` | the solver places Alice from the tag: `People.Alice` (M+S), stable |
| then remove `People.Alice` | manual deleted + rejection, as P12. The face goes to the next person, filtered if small |
| label the face in faces mode | pin + manual tag: counts |
| raise or lower the threshold | only automatic placements move; no rejection is recorded |

**Unchanged:** `member_count`, the board grids, `min_group_size`, derived covers and suggestions
describe the model, so the board may list more pictures than the tag holds. The editor says so.

**Visible consequence.** Raising the threshold on `People` removes automatic tags, so those files leave
the matching WebDAV folders and pictures shared through the tag are unannounced. This is ordinary
projection (nothing is deleted, lowering it restores them), but the editor hint mentions it.

## 5. Rules

Rules already see people directly: the `person` and `people_count` leaves read the per-picture solution,
not tags (13 §2.5). They take the same optional key:

```jsonc
{"person": "<id>", "min_face_size": 0.12}
{"people_count": {"category": "Family", "min": 4, "min_face_size": 0.07}}
```

- For `person` it is a sibling key, like `ignore_case` on a field leaf.
- **Independent of the trees:** a rule with no minimum still matches a small Alice even when the primary
  filters her. To follow the primary, gate the service on `People.Alice` and position it later.
- Pipeline order is unchanged: people are solved once per picture on the base tags, before services run.
- `prune_shadowed_manual_tags` (39 §4) reacts as to any edit that makes a rule stop matching.
- `face_count` / `unknown_face_count` keep counting every eligible face in V1 (§9).

## 6. Backend

- **Size:** `Face::size(&self) -> f64` in `domain::grouping::people`.
- **Solution:** `FaceSolution` keeps one entry per eligible, unflagged face (id, size, placed by the
  user, free, held). `eligible`, `free_eligible` and `pool` become methods over it.
- **One filter:** `Solution::without_small_faces(min)` returns the solution with ignored faces and their
  automatic members removed. `BatchModels::project` applies it first; the rest of `project` is
  unchanged. An automatic member is always on an eligible face, so the entries hold every size needed.
- **Rules:** `PeopleFacts.persons` entries gain `size: Option<f64>` (`None`: the user placed them, always
  counts). `Predicate::Person` becomes `{ id, min_face_size }`, and `PeopleCount` gains the field.
- **Validation:** one shared `parse_min_face_size`: a finite number in (0, 1], else `400`. *Any size* is
  the absent key, never 0.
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
  *Smaller faces are ignored, unless you tagged the person yourself.* Below 4 %: *Faces this small are
  rarely recognised anyway.*
- `FACE_SIZE_PRESETS` and `faceSizeLabel(value)` in `lib/faces.ts`.

Placement:

- **`GroupingEditor`:** *Smallest face to count* in the *People* card, **outside** `PrimaryLocked`, next
  to *By category*. `GroupingBasics` clears it on a model change, like the other people options.
  Becoming primary keeps it. On the main view, the hint adds that the smart group still lists every
  picture, and that folders and shares follow the tags.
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
- **DB, `back/tests/people.rs`:** primary with a minimum (small automatic face → no tag, no `Unknown`;
  add then remove the manual tag, two runs each, no flap); becoming primary keeps the field;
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
- **A maximum size**, or a minimum per person or category.

**Rejected:** a model-level default with per-tree override (a second place to look, for one field);
raising the eligibility floor instead (needs a re-analysis, and starves clustering); a preset enum in
the API (§2.1).

## 10. Work-breakdown

**V1 cut:** everything below. If time runs short, drop F3 with B3: trees alone cover the request in
part, and rules can gate on the filtered tag.

Backend:

1. [ ] B1 — `Face::size`, `FaceSolution` entries, `without_small_faces`, unit tests.
2. [ ] B2 — `GroupingConfig.min_face_size`: validation, `people_options`, kept by the primary, used in
   `project`; DB tests.
3. [ ] B3 — predicate leaves, `PeopleFacts` sizes, parsing and tests.
4. [ ] B4 — documentation (§11).
5. [ ] B5 — check the presets on real pictures (the sizes of a real library's `ml_faces` against what
   the eye says); adjust the constants in `lib/faces.ts` and §2.1.

Frontend (F2 needs B2 deployed, F3 needs B3: older backends refuse the key):

6. [ ] F1 — `FACE_SIZE_PRESETS`, `faceSizeLabel`, `FaceSizeSelect`, types.
7. [ ] F2 — `GroupingEditor` and the model-change reset.
8. [ ] F3 — `PredicateBuilder`, `lib/predicate.ts`.

## 11. Documentation updates

- **This repo:** 01 §3.7 (the filter, the user-decision rule); 03 §E (people projection); 05 §7
  (`FaceSizeSelect`, the two editors); 06 (`GroupingConfig`, the primary-filter paragraph,
  `RulePredicate`); feature 13 §2.5; feature 40 §8 (option table, and the exception to *a primary is
  never filtered*) and §11; README (People and Rules lines); 99_ROADMAP.
- **Website repo:** the people and rules pages (presets, what a manual tag overrides).
