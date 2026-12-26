# Feature 31: Robust EXIF State-Based Synchronization

## 1. Overview & Goals

Feature 14 introduced EXIF batch edits with a "deferred command" model: the DB was updated
immediately and a background routine (`exif_drain`) later created a reconcile job carrying a delta to
apply to the file. That model had three flaws:

1. **State loss** — a batch update overwrote the previous values before the reconcile job existed,
   losing the revert baseline.
2. **Fragile revert** — the automatic revert on failure trusted the job config's `previous`, which
   was empty or wrong for batch edits.
3. **Complex concurrency** — successive edits needed delta "folding" plus follow-up jobs.

Feature 31 replaces the command model with a **state model**:

- The DB records the last EXIF state known to be *in the file* (`pictures.file_exif`).
- Syncing means bringing the file from `file_exif` to the DB's `full_exif()`.
- A permanent write failure is surfaced (`write_failed`) instead of silently reverted; the user
  retries, edits again, or reverts the DB to the file.

## 2. Structural Changes

### 2.1 Database schema

New migration (`0013_robust_exif_sync`, per 03 §I — never edit an applied migration):

```sql
ALTER TABLE pictures ADD COLUMN IF NOT EXISTS file_exif JSONB;  -- NULL for received pictures
ALTER TYPE public.picture_exif_sync_status ADD VALUE IF NOT EXISTS 'write_failed';
```

The migration **backfills** `file_exif` from the promoted columns + `exif_data` for owned, extracted
rows already marked `synced`, so revert-to-file works on the existing library without waiting for a
re-extraction. `ADD VALUE` is never *used* in the same migration, so it is transaction-safe.

### 2.2 Domain model (`back/src/domain/picture.rs`)

```rust
// Feature 33 §4 adds Extracting / ExtractFailed / UnsupportedFile and renames Unsupported.
pub enum ExifSyncStatus { Synced, Pending, Unsupported, PendingJobCreation, WriteFailed }

pub struct Picture {
    pub file_exif: Option<Json<FullExif>>, // the file's own snapshot; None until first extraction
}
```

## 3. The State-Based Sync Workflow

### 3.1 Ingestion & extraction

A `gen_thumbnail` job with `is_initial` returns an extraction **outcome** (feature 33 §5). On success
`update_from_worker` writes it to the promoted columns **and** `exif_data`'s camera keys **and**
`file_exif`, and sets `synced`. The row sits in `extracting` until then — an observed state, not a
schema default — and the terminal-verdict `CASE` is gone: extraction only runs on new bytes, so a
success is evidence against a stale verdict (33 §6.3).

### 3.2 Editing (single or batch)

1. The backend updates the `pictures` row (promoted columns + `exif_data`).
2. **`file_exif` is left untouched** — it still describes the file.
3. Status becomes `pending` (single) or `pending_job_creation` (batch; the drain creates the job).
4. The work outstanding is the difference between `full_exif()` and `file_exif`.

An edit is refused (409) while the extraction is still running, since the extraction would overwrite
it — the set-based batch path applies the same rule by skipping those rows (04 §11.2). Both now gate
on the `extracting` status rather than the `thumbnails_generated_at` proxy (feature 33 §4.1).

### 3.3 Reconcile job lifecycle

`ExifEdit` carries a single `target: FullExif`, and the enqueuing side stores a placeholder.

**At claim.** The backend rebinds `target` to the picture's current `full_exif()`, hands that to the
worker, **and persists it on the job row**. Five edits between enqueue and claim collapse into one
write of the latest state, and the completion handler knows exactly which state the file reached.

**At completion.**

1. The worker rewrote the file to `target`, read the file back, checked that every value it set is
   there (within the tags' rounding) and every value it removed is gone (otherwise the write
   failed), and returned that read-back.
2. The backend stores the read-back in `file_exif`.
3. It compares the **DB row** against the **job's target**:
   - equal → `synced`;
   - different (an edit landed mid-flight) → `pending_job_creation`, and the drain enqueues the
     follow-up.

The read-back is deliberately *not* the convergence criterion: EXIF stores GPS and exposure as
rationals, so a round-trip never returns the exact `f64` it was given, and an equality test against
it would leave every picture permanently `pending`. `file_exif` is what the file holds (for revert
and for the diff badges); the target is what the sync intended.

**On permanent failure.** No auto-revert: the DB keeps the user's edit, the file keeps `file_exif`,
and the status becomes `write_failed`. A reconcile whose retry budget is exhausted by the **job
watchdog** never reaches `fail_job`, so the watchdog marks those pictures itself.

### 3.4 Write semantics (worker)

`write_exif_target` makes the file match the target exactly: every `Some` field is written, every
absent one deleted. Deletion is **grouped**: GPS (lat/lng/alt) and exposure (num/den) share one tag
group in both writers, so they are only cleared when every member is absent — a target with
coordinates but no altitude writes the coordinates and drops just the altitude tag.

Consequence, by design: a field the extractor cannot represent is dropped from the file on the first
sync, because the DB is the source of truth for every editable field. Only tags the extractor reads
are ever cleared, so this is limited to rows whose EXIF was seeded from somewhere other than the file
(e.g. a physical copy, feature 11).

### 3.5 Edits taken for written

Until the worker checked the written file (37 §3.3), a write that ExifTool refused, or from which it dropped a
value, could end in `synced`. The read-back was stored all the same, so `file_exif` tells: such a picture's columns
**differ** from it (`FullExif::differing_from`, with the tolerance the worker checks a write with, a value on one
side only included). No file is read.

- **Finding them** — `GET /api/admin/pictures/unwritten-edits`: owned, `synced`, out of the trash, in a writable
  format (or an unknown one), with a `file_exif`. Received pictures, copies that never observed their file, videos and
  DB-only edits are left out. It names the fields, never their values.
- **Writing them** — `POST …/unwritten-edits/write` stamps them `pending_job_creation`; from there it is the ordinary
  reconcile, library → file, with its versions, quota and `write_failed`. A value that the format cannot hold thus ends as
  `write_failed`, which its owner sees.
- **An admin's action**, on every library at once: the fault was the server's, the values are those the owners chose,
  and nothing is shown of them. An owner can still have one picture written with *Retry* (`exif/resync` accepts it), or
  take the file's values with *Revert to file*.
- **Nothing re-reads them** — `exif/reextract` answers 409, and the recheck sweep and
  `regenerate-thumbnails` with `reextract_exif` skip them: a read would undo the edit.

Not detectable: edits older than `file_exif` itself, which migration 0013 filled in from the library.

## 4. User Actions on Failure

A `write_failed` picture offers:

1. **Retry** — `POST /pictures/{id}/exif/resync` (also for a `synced` picture of §3.5) re-enqueues the reconcile (target rebound at claim).
2. **Edit** — a new edit enqueues a job as usual.
3. **Revert to file** — `POST /pictures/{id}/exif/revert` rewrites the row's EXIF columns from
   `file_exif` and marks it `synced`. Refused (409) with no snapshot, or while a job is in flight —
   that job would write its pre-revert target back and re-diverge the row. The panel disables the
   action outright when `file_exif` is null, since it could only 409.
4. **Revert one field** — draft-only, in the field's popup: the field takes its `file_exif` value (nothing, when the picture has no snapshot) and Save
   writes it through as an ordinary edit. This
   cannot clear `write_failed` on its own — only a successful write or (3) does.

## 5. External Overwrites (WebDAV)

A file overwritten through WebDAV (or re-uploaded) enqueues an extraction (`is_initial = true`). The
backend then updates **both** `file_exif` and the picture's metadata columns from the new file and
sets `synced`: an external overwrite is a new source of truth and resets Archypix-side edits that had
not yet reached the file.

*Known gap:* a reconcile already claimed when the overwrite lands will still write its (older) target
onto the new file. Rare, and self-correcting on the next extraction. Feature 33 §6.4 narrows it: that
job's completion no longer overwrites the fresh `file_exif` or the `extracting` status with its
read-back of the pre-overwrite bytes.

## 6. Refined Unsupported Handling

Feature 33 §4.3–4.4 splits the single `unsupported` value in two, because the two facts have different
meanings and different re-check triggers: `unsupported_mime` (the format cannot receive EXIF writes —
"n/a") and `unsupported_file` (both engines ran and neither could open the file — "unreadable").

- **MIME preflight** moves to **insert** (33 §4.1): a format that is neither EXIF- nor video-readable
  is stamped `unsupported_mime` at ingest. Video ingests readable, reaches `synced`, and becomes
  `unsupported_mime` only when an edit first tries to write it.
- **Worker-detected** — only a file the metadata library cannot *open at all* yields
  `WorkerError::UnsupportedFormat`, which sets `unsupported: true` in the fail body →
  `unsupported_file`. A write that fails on a file that opened fine is `WorkerError::Exif` →
  `write_failed`; a read-back failure after a successful write is downgraded to `write_failed` for
  the same reason.
- **Tool unavailable** — a missing or unspawnable `exiftool` is a worker-environment fault, not a
  file verdict: `WorkerError::ToolUnavailable` is *retriable*, so the picture stays `pending` and
  only reaches `write_failed` via the watchdog once the retry budget is spent.
- **Terminal states** — the backend sets one of the two `unsupported_*` values rather than
  `write_failed`; retrying can never help. Revert-to-file still works, and a later edit on such a row
  stays DB-only (no job is enqueued). They are left only by new bytes or the admin recheck
  sweep (33 §8).

## 7. Batch Edit & Drain Robustness

`ExifDrainRoutine` finds `pending_job_creation` rows, creates one reconcile job each, and flips them
to `pending`. It carries no delta, so any number of batch edits collapse into a single job whose
target is bound at claim-time. Because `file_exif` is preserved throughout, the "before" state is
never lost.

## 8. Implementation Status

- [x] Edits taken for written: listed and written again by an admin, spared by every re-read (§3.5).
- [x] Frontend: admin list and button (*Jobs*); Retry / Revert on the owner's picture (§3.5).
- [x] Migration: `file_exif` + `write_failed`, with a backfill for already-synced rows.
- [x] `PictureRepository`: `file_exif` in every read, `update_from_worker` (extraction),
      `set_file_exif` (read-back); revert reuses `write_exif_snapshot`.
- [x] Claim-time target binding, persisted on the job row.
- [x] Completion convergence against the bound target; mid-flight edits return to the drain.
- [x] `fail_job` → `write_failed` / `unsupported`; watchdog marks retry-exhausted reconciles.
- [x] Narrow `unsupported` to open failures; retriable `ToolUnavailable`; edit path skips job
  creation for `unsupported` rows.
- [x] Batch path skips still-extracting rows (04 §11.2 parity).
- [x] `POST /api/authenticated/pictures/{id}/exif/revert`.
- [x] Worker: `write_exif_target` with grouped clears + read-back.
- [x] Frontend: `write error` badge, Retry / Revert actions, per-field `diff` badges (numeric
      tolerance), `write_failed` count in the batch panel.
- [x] Extraction-done flag: the observed `extracting` state replaces the `thumbnails_generated_at`
      proxy in both edit paths (feature 33 §4.1).
- [x] Tests: `worker_contract.rs` (binding, convergence, failure states, extraction overwrite),
      `services_jobs.rs` (revert + resync), `batch_editing.rs` (extraction guard),
      `worker/src/imaging/exif.rs` (clear grouping).
