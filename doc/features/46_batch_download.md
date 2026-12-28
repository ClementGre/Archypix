# Feature 46: Batch download

## 0. Status

Built: a selection, a tag, a whole public share.

## 1. Goals

Download many originals at once as a zip, from the library or a public share that allows originals. The browser builds
the zip while it fetches the files from their presigned URLs:

- no file goes through the backend, and pictures of other instances work the same way;
- photos and videos are already compressed, so the zip only stores them;
- nothing is kept in memory, so the size is not limited (except in §4's last case).

A zip built by the server would add a `curl`-able link and downloads that survive the tab, at the cost of all that
traffic and of proxying other instances. Not planned.

## 2. What is in the zip

- The **original files**, as the owner's storage has them. A recipient's local EXIF overrides are not in them (as for a
  single download, feature 09).
- Names: characters some systems refuse become `_`; doubles become `IMG_1 (2).jpg`, without regard to case. File dates
  are the capture dates.
- A tag covers its subtags. In *Hidden* mode, sensitive pictures are left out as in the grid (feature 38).
- `_missing files.txt` lists what could not be fetched, only if there is something to list.

## 3. API

Two calls, in both the authenticated API and the public one (see 06):

- **the file list** of a selection, or of a share: every file at once, so the set, the names and the total size are fixed
  before the first byte;
- **the presigned URLs** of up to 200 of them, asked as the zip advances since they expire. A picture without a URL (grant
  withdrawn, owner unreachable) is absent from the answer.

A view-only share answers `403` to both; ids outside a share's coverage are ignored.

## 4. Getting the bytes to disk

`lib/saveStream.ts` takes the first that exists:

| Sink | Where | Limit |
|---|---|---|
| `showSaveFilePicker` | Chromium | none |
| The service worker | Firefox, Safari | none; needs HTTPS |
| A blob in memory | plain HTTP, private windows of Firefox | 1 GiB per zip, then several zips |

**Through the service worker:** the page asks `sw.js` to expect a download, then opens `download/<key>` in a hidden iframe.
The worker answers it with a stream whose chunks it asks the page for, one at a time over a `MessagePort`, so the browser's
own pace holds the page back. An iframe because in Safari a navigation cancels the page's running requests; hence
`frame-src 'self'` in the CSP. A ping every 5 s keeps the worker alive. No `Content-Length` is sent, since a skipped file
would make it wrong, so the progress shows in the app rather than in the browser.

## 5. Fetching

`lib/zipDownload.ts`, on top of `client-zip`:

- Files up to 32 MiB are fetched whole, four ahead. Larger ones are streamed, and resumed with a `Range` request when the
  connection breaks, unless the file changed meanwhile.
- An attempt is repeated after 1, 4 and 10 s, and waits while the browser is offline. Then the file is skipped, or left
  incomplete if part of it was already written, and listed.
- A refused list of URLs stops the download, except an expired unlock of a protected share: it asks for the password again.

Storage must answer CORS for `GET`, `Range` included, as for a single download.

## 6. Web app

A download icon in the selection's side panel, *Download photos…* in a tag's menu, **Download all** on a public share. A dialog gives
the number of files and their size before anything starts. The status bar then shows the progress and a cancel button.
One download runs at a time, in the tab that started it: closing the tab asks first, and stops it.

## 7. Later

- Folders by subtag, or following a hierarchy.
- Smaller files (the large thumbnails), which a view-only share could offer too if its owner allows it.
- A full library export with a metadata file.

## 8. Work breakdown

- [x] File list and URLs, authenticated and public (`tests/download.rs`).
- [x] Zip engine, sinks, service worker relay.
- [x] Dialog, progress, the three entry points.
- [ ] Check on a real iPhone (tested in the simulator), in Firefox, and in the app installed on iOS.
