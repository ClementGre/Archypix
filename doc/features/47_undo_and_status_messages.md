# Feature 47: Undo and status messages

## 0. Status

Built. No migration.

## 1. Goals

- **Undo and redo** (⌘/Ctrl+Z, ⌘/Ctrl+Shift+Z) for the everyday actions on photos and tags.
- **Status messages** in the bottom bar for what is nice to know but fine to miss, instead of a toast over the page.
- A **history** of both, that the keyboard can walk through.

## 2. What goes where

| Message | Where |
|---|---|
| A routine confirmation, undoable or not: moved to the trash, tag added, saved, link copied, refreshed | Bottom bar, then the history |
| An error, or something to read or act on: a new version to load, files missing from a zip | Toast |
| Anything on a page without a bottom bar (login, registration, setup) | Toast |

A message shows for 6 seconds as a green pill in the bar's free space, with *Undo* when it can be undone; a newer one
replaces it. Below `lg` it covers the bar for that time. The photo viewer covers the bar and the fleet dashboard has none, so both
show the message themselves. A public share shows messages too, without a history.

*Refresh* waits for the data, then names what was refreshed.

## 3. The history

The button at the right of the free space, before the current view, or **H**, opens the last 30 messages, newest first.

- **↑/↓**, **Home/End** move through them; **Enter** on an undoable one undoes **everything back to it**, on an undone one
  redoes everything up to it. **H** or **Escape** closes. The undo and redo keys work inside.
- Undoing only in order is what keeps each step valid: a step assumes the state its action left.
- A new undoable action drops the undone ones: they cannot be redone any more and only stay as messages.
- It lives in the tab: gone on reload and on logout.
- A step that fails (photo purged meanwhile, network) shows an error toast and stops being undoable; older ones stay.

Undo rests while typing, where the key is the browser's own.

## 4. What can be undone

| Action | How it is undone |
|---|---|
| Trash, restore; one photo or many | The opposite call on the ids that changed (§5) |
| Adding, removing, moving tags on photos; one or many | The exact inverse of the rows that changed (§5) |
| Date, location, other EXIF, rotation of one photo; also from the fix panels | An ordinary edit with the previous values; on a received photo, the previous local overrides |
| Creator of one photo | The previous value |
| Tag name, description, colour, cover, dates, options and order | The previous values, through the write queue (feature 34 §4.1) |

Not covered: batch EXIF and creator edits and the bulk fix (the previous values are not loaded; see *EXIF edit history* in the
roadmap), edits suggested to another owner, *Revert to file*, creating, renaming, resetting or deleting a tag, how a tag's
photos are displayed, shares, automations, smart group and face edits. A creator credit starting with `#` (public
contribution) is reserved to the system, so replacing one cannot be undone.

- Undoing an EXIF edit on an owned photo writes its file again, like any edit.
- Undoing the removal of a smart group's tag brings it back as a **manual** tag. The rejection stays recorded, and a
  manual tag wins over it (feature 40 §10.3). Face pins dropped by the removal are not restored.

## 5. Backend

The browser cannot know what a batch changed: a select-all trash no longer matches its own query, some photos were already
in the trash or already had the tag, adding `A.B` drops a manual `A`, and removing `A` removes its subtags. So the writes
answer with what they changed (see 06):

- `POST /pictures/trash` and `/restore` only touch photos in the other state, and return their `picture_ids`.
- `PATCH /tags` returns `changes`: the manual rows added, and the manual and smart group rows removed, by tag.
- `POST /tags/changes` applies such a set exactly: a removal leaves the subtags alone and records no rejection. It answers
  with its own `changes`, from which the redo is made.

**Restore and duplicates.** Trashing a photo that has hidden copies rejects the whole content group, and another copy may
become the one shown in the trash (feature 11 §5.3). Restoring any row now lifts the rejection from all of its group;
otherwise the reconciler would trash it again.

The dry run of a tag edit now counts in `added` the photos that would really gain a tag; it used to count them all.

## 6. Confirmations

Undo replaces the confirmation for a hand-picked selection: trash, restore and tag edits apply at once. A **select-all**
still confirms with its real count. Dropping photos on a sibling tag still asks whether to add or to move.

## 7. Frontend

- `stores/history.ts`: the messages and their steps. `notify(text, step?)` is the one entry point; a step is `{undo, redo}`.
  Undos run one after the other, so a repeated key never overlaps two of them.
- The hooks that write build the step (`useTrashMutations`, `useEditTags`, `useEditExif`, `useOverrideExif`,
  `useSetCreator`, `useEditTagMeta`, `useFixApply.applyTo`), so every surface using them is covered. `lib/exifUndo.ts` computes the inverse of an EXIF edit.
- `components/layout/StatusMessage.tsx` and `HistoryMenu.tsx`.

## 8. Work breakdown

- [x] Backend: ids and changes returned, `POST /tags/changes`, group-wide restore, exact `added`
- [x] History store, status message, history menu, shortcuts and their list
- [x] Steps for trash, tags, photo edits, tag metadata
- [x] Routine toasts moved; confirmations kept for select-all only
