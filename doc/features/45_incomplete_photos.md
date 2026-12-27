# Feature 45: Incomplete photos

## 0. Status

Built.

## 1. Motivation

A client can hold a photo whose end is missing, for instance after a cancelled download, and upload it in full: the
size matches, so only the content tells. The photo then opens with its lower part grey, and nobody notices until the
good copy is gone. This feature marks such originals, lists them, and never lets one replace a good file over WebDAV.

**Possibly incomplete** is the wording everywhere: a file that only lacks its end marker is flagged too. Only JPEG
originals are judged; the rules and limits of the check are in `06_webdav.md` §7.

## 2. The flag

`pictures.file_incomplete`: `true`, `false`, or `NULL` when not checked or when the check cannot tell.

- **Set** from each extraction (`is_initial`), as reported, `NULL` included. An older worker reports nothing.
- **Reset** to `NULL` when a WebDAV write replaces the original, until its extraction answers.
- **Kept** by edits and other jobs: an edit gives a cut file a proper ending, not its missing part.
- **Copied** with the bytes to a physical copy.
- It never refuses, hides or alters a picture, and a verdict on unchanged bytes does not move `updated_at`, so
  recipients get no new announcement.
- **For the owner only**: on their list items and detail, and as the `incomplete=present|missing` filter of the gallery,
  the hierarchy browser and selections. It is not in federation messages or public links. A received picture has `NULL`.

## 3. Scan of older photos

An admin starts it once after the upgrade (`/api/admin/pictures/incomplete-scan`, see 06). The `incomplete_scan` routine
visits the JPEG originals whose flag is `NULL` or `true`, one at a time in id order, `incomplete_scan_pause_ms` (300)
apart, and only writes the flag.

- **Little is downloaded:** the first 256 KiB and the last 64 KiB prove most complete files so. The others are read whole.
- **A `true` is only cleared for a Samsung trailer** at the end of the file (`06_webdav.md` §7), which takes one small read:
  earlier versions marked complete Samsung panoramas. Any other ending proves nothing, as an edit may have added it. A mark
  that stays is counted as found again.
- **Its state is one row** (`incomplete_scan`: status, cursor, counters), so it resumes after a restart and a stop, and
  visits each photo once per scan, even those that stay `NULL`.
- A failed read leaves the flag as it was and is counted. A new scan tries it again.
- A verdict is stored only if the row still has the hash it was read under.
- The admin sees counts per user, never which photos.

## 4. WebDAV guard

A write (PUT, or the MOVE/COPY that ends an atomic save) of a JPEG found cut over an existing JPEG original is a `400`,
before anything is snapshotted, stored or replaced, unless the current original is found cut too. A current one with
`NULL` is checked at that moment, and a `true` as in §3; if that cannot tell, it is kept. As a new picture, a cut file is
accepted and marked.

An atomic save is checked while its bytes are staged, and the verdict kept with the scratch marker.

## 5. Web app

- An amber corner mark on the grid tile, and in the details panel a sentence saying how to fix it.
- *Metadata → Possibly incomplete* (Any / Yes / No) filters the gallery and the hierarchy browser (`incomplete` in the URL).
- The scan is in *Admin → Jobs*.

**Replacing one:** a web upload of the complete original is a new photo, without the tags and edits of the other, so the
user copies those over and moves the first to the trash. Written over the same path by WebDAV, it replaces the file in place.

## 6. Metadata edits of Samsung panoramas

Their image data runs into Samsung's trailer without an end marker (EOI), and ExifTool then refuses the file ("JPEG EOI
marker not found"), or repeats part of the trailer when that happens to contain one. So around ExifTool's write, on the
worker's own copy (`metadata::write_target`), the marker is put right before the trailer and taken out again afterwards.
The uploaded file differs from the previous one in its metadata only, and its content hash (11 §4) stays.

- **Where the trailer starts** is computed as ExifTool does: the directory's position minus its largest entry offset. The
  marker is added only if every block fits in the file, the first one starts with the type its entry names, and the
  point lies in the image data of a scan.
- **Any other file is untouched**: one with its end marker, a cut one, or one whose trailer does not add up. ExifTool
  answers for those as before.
- Bytes before the first listed block, if any, stay with the image data, and gaps between blocks with the trailer.
- Each step replaces the copy whole, and an error fails the job before the upload.

An edit that failed so before this fix is `write_failed`: its owner retries it with *Retry* (31 §4).

## 7. Work breakdown

- [x] Column, worker report, resets, copies (`tests/incomplete_photos.rs`).
- [x] Field and `incomplete` filter.
- [x] Admin scan.
- [x] WebDAV guard.
- [x] Samsung panoramas are complete; a new scan clears their marks.
- [x] Metadata edits of Samsung panoramas.
- [x] Web app (05): badge, filter, admin panel.
