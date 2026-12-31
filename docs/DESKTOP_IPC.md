# Desktop command surface (IPC), version 1

The native app's one command surface: typed requests and responses, events, and
decrypted files as streams. The desktop app exposes it to its page (§11) and
to integration tests over stdin with an isolated test profile; the iPhone app
exposes a part of it to its page (§12).

| Piece | Where |
|---|---|
| Dispatcher, request/response/event types, streams | `src/control.rs` (library crate `gleanash`) |
| The list's views, filters, order, counts | `src/listing.rs` |
| Element edits (`edit`) | `Session::edit`, `session::ItemEdit` (`src/session.rs`) |
| Open / create / join | `src/open.rs` |
| Settings | `src/config.rs` (`config.json` in the app data folder) |
| stdin transport (tests only) | `desktop-tauri/src/control_stdin.rs` |
| Unit tests | `src/control_tests.rs` (`cargo test -p gleanash --lib control`) |
| Tauri transport, `gl://` protocol, window, tray (§11) | `desktop-tauri/` (`gleanash-desktop`) |
| The same for iPhone and iPad (§12) | `mobile-tauri/` (`gleanash-mobile`) |

## 1. Dispatcher and test transport

- `Control::owned(Options { app, sync, dpapi, relay, roles })`: the dispatcher
  opens, creates, joins and closes the library itself, starts its sync engine
  (`sync`), keeps the key for the Windows account if the setting says so
  (`dpapi`), lets the person choose this device's role (`roles`: the iPhone app;
  a computer is always an archive), and receives every reply of the session. This
  is the Tauri shells' mode and the unit tests' (with `sync: false, dpapi: false` and an `app`
  folder of their own: tests never touch `%APPDATA%\Gleanash`).
- The stdin transport requires both `GLEANASH_TEST_CONTROL=1` and a separate
  `GLEANASH_APPDATA` folder. It reads JSON request lines and writes answers
  and events as JSON lines prefixed with `@`.
- **Test mode and every `GLEANASH_TEST_*` variable exist only in debug builds
  and in builds with the `test-hooks` feature**
  (`cargo build --release -p gleanash-desktop --features test-hooks`, what
  tools that drive a release-profile exe need). A release
  (`packaging/build-release.ps1`) ignores them. `GLEANASH_TEST_FETCH_ALLOW`
  is stricter: debug builds only.

## 2. Envelope

One request is one JSON object (one line on the stdin transport):

```json
{"v": 1, "id": 7, "cmd": "list", "query": {"view": "folder", "arg": "f1"}, "offset": 0, "limit": 200}
```

`v` (optional; if present it must be 1), `id` (any JSON value, echoed back),
`cmd` and the command's fields at the top level. Unknown fields are ignored.

Answers:

```json
{"v": 1, "id": 7, "ok": true, "result": …}
{"v": 1, "id": 7, "ok": false, "code": "no_library", "error": "no library open"}
```

Events (no `id`):

```json
{"v": 1, "ev": "library", "rev": 12, "full": false, "items": […], "removed": [], "replaced": [], "name": "…", "folders": […]}
```

On the stdin transport every answer and event line starts with `@`; other
lines are the program's log. The first line is `@{"v":1,"ev":"control"}`. Requests run one after the
other; one with `"async": true` runs on a thread of its own and its answer comes when it ends, so a long job (an import)
does not hold the next line (a test that asks `update_apply` while one runs).

Rust: `Control::handle_json(&str) -> Value`, `Control::handle_value(Value) ->
Result<Value, Error>`, `Control::dispatch(Request) -> Result<Value, Error>`,
`Control::subscribe() -> Receiver<Event>`, `control::answer`, `control::event_json`.

## 3. Errors

`code` is stable; `error` is a message for the person, in the interface
language (it may be shown as is).

| code | when |
|---|---|
| `bad_request` | not JSON, missing or mistyped field, invalid value (short password, bad relay address, not base64 …) |
| `unknown_command` | no such `cmd` |
| `version` | `v` is not 1 |
| `no_library` | the command needs an open library |
| `already_open` | `open` / `create` / `join` while one is open |
| `password_needed` | `open` without a password and no key remembered (state `locked`) |
| `wrong_password` | `open`, `join`, `unlock`: the password does not open it. Also `restore_plan`, `restore_to`, `fill_originals` with a `password` that opens no backup key of the folder |
| `blocked` | `restore_to` that cannot start: a device that overwrote records is still a member, a disconnect is still being followed, or the generation is today's (the answer's `message` says which; `restore_plan` gives the same as its `blocked` field) |
| `not_found` | no such item |
| `not_here` | a file is not on this computer (see §6) |
| `range` | a stream range outside the file |
| `not_yet` | `stream` of an original that is still arriving: the bytes asked for are not verified here yet. The answer also has `generation` (the download's); ask again when more arrived, or the original is in place |
| `part_changed` | the same, when the download was discarded or restarted (or finished) since the request began: `generation` is the new one; start the request over |
| `no_relay` | `pair_offer` without a relay |
| `demo` | `pair_needs` or `pair_offer` while the demo library is open: the demo never syncs, so a device paired to it would get nothing. The page also hides "기기 추가", the device list and the sync settings for the demo |
| `relay_check` | `set_settings` with a changed `relay` whose pre-check failed: not a Gleanash relay (`/health`), the relay refuses the Go origin (its `ALLOWED_ORIGINS`), or nothing answered within 10 s. Nothing was saved; `error` says which. Not raised when the library has no sync (`sync: false`) |
| `empty` | `paste` with nothing usable on the clipboard |
| `refused` | `wipe` while this device was not disconnected |
| `not_ready` | `update_apply` with no downloaded update waiting, or in a build without update values (message in English) |
| `in_use` | `open`, `create`, `join`: another Gleanash process has the folder open (the store's lock file); the message says to close it there. `status.error` keeps it |
| `not_chosen` | Tauri shell only: a path the person did not choose (§11.4) |
| `failed` | anything else the session refused or that went wrong (message says what) |

## 4. Threading: what may block

`dispatch` runs on the caller's thread, synchronously, and may block:

| Blocks for | Commands |
|---|---|
| ~1–2 s (PBKDF2 600,000 rounds) | `open` (with a password), `create`, `join`, `lock`, `unlock`, `old_key`, `password` |
| seconds per file (decode, preview, seal) | `add`, `upload`, `paste`, `paste_image`, `web_drop` |
| network | `import_url`, `refind_pdf`, `web_drop` without `files`, `join`, `repair`, `fetch_original` (up to 90 s without progress) |
| streaming decryption of a whole file (a segment at a time, docs/FILE_FORMAT.md) | `read`, `export`, `copy`, `open_external`, `prepare_drag`; a stream request decrypts only the segments of its range (≤ `MAX_CHUNK`) |
| a commit (fsync) | every edit |

Everything else answers from the dispatcher's model in microseconds to
milliseconds (`list` sorts once per query and library change, then pages from
the cached order). `Control` is `Send + Sync`; transports call it from worker
threads, never from a UI thread (Tauri: `async` commands or
`spawn_blocking`; the stdin transport: one thread per request).

Events are sent to every subscriber's channel from the thread that produced
them (a commit's caller, the session's watcher, the sync engine, the pairing
thread); a transport drains its `Receiver<Event>` and forwards.

## 5. Commands

Items in answers and events are the shared `Item` (`shared/src/lib.rs`) as
JSON **without `fk`**, plus `file` (it has an original of its own: not an address-only item, not a clip, not a link item and not a mood board), `link` (a link item: the web page at `url` is the content, `ext` is "url" and the preview is the page's; absent for every other item), `ch` (a link item only: the hash of the address its preview was made for, `gleanash_core::link::link_hash`; the page says a new preview is being fetched while it does not match `url`), `board` (a mood board: `{n, bbox: [x, y, w, h], rev}`, the summary of its elements; absent for every other item), `clip` (a clip of a video: `{src, sch?, a, b}`, the record id of the original's entry, its content hash when it had one, and the span in ms on the original's timeline; absent for every other item), `pending` (address-only,
not downloaded), `vault` (the locked folder it is in), `siblings` (concurrent versions shown merged, if any).
Items carry no "only on this device" flag: that card sign warns about the browser's best-effort storage and is the
web app's alone; the desktop keeps only the counts (`sync.local_only`, `erase_info.local_only`) for its warnings.
On a native `cache` the sync status names them (`only_here.ids`).
`palette_w` is the share of each `palette` colour in percent (absent when not recorded).
`cite` is a paper item's metadata (`gleanash_core::cite::Cite`: `type?, title?, author?: [{family?, given?, literal?}], more?, issued?, container?, volume?, issue?, page?, publisher?, doi?, arxiv?, pmcid?, abstract?, pdf?, src?`; empty fields are absent, and it is absent on items without one).
`taken` is the date taken from the item's own metadata (wall clock where it was taken
written as if it were UTC, milliseconds; absent when not known) and `taken_off` its UTC
offset in minutes east when known (absent otherwise).
Folders are `{id, name, parent, color, created, locked, open}`.

### Surface and lifecycle

| cmd | request | result |
|---|---|---|
| `hello` | – | `{v, app, version, owned}` |
| `status` | – | `{state: "closed"\|"locked"\|"open", loaded, name, items, dir, error, demo}` (`demo`: the open library is the demo). Tauri shell on macOS only: while `state` is `closed` and the last scrapbook folder could not be found at the start (its security-scoped bookmark does not resolve), also `missing: {dir, volume, name}`; the page shows the "cannot be found" screen. The shell ops `library_retry` (resolve and open again; `{missing}`) and `library_missing_clear` belong to that screen |
| `open` | `dir?` (default: the last library), `password` ("" = the remembered key) | `{name}`; `password_needed` / `wrong_password` keep the folder in state `locked` |
| `create` | `dir`, `name`, `password` (≥ 8 characters), `role?` (as in `join`) | `{name}` |
| `join` | `dir`, `code` (12 characters, dashes optional), `relay?` (default: the setting), `password`, `role?` (`archive`\|`cache`: what this device becomes, where the person chooses it, `Options::roles`; absent: an archive. Ignored on the desktop, which is always one) | `{name}`; after `wrong_password` the same code may be retried (the bundle it brought is kept) |
| `close` | `forget?` (default false) | `null`; event `closed`. `forget`: also stop opening automatically on this Windows account (the library's remembered key is deleted and the `remember_key` setting goes off, so the next start asks the password); no effect on the demo |
| `demo` | – | `{name}`: the sample library (also available via `--demo`) as a real library in `%TEMP%\gleanash-demo\<pid>-<time>\library`, with its own app data beside it (`app\`: the profile is never touched), a random password nobody needs, not synced, never remembered as the last library; `pair_needs` and `pair_offer` answer error `demo` while it is open; `close` (and so every exit) deletes the folder; leftovers of a crash go at a later `demo` once 6 hours old. 23 drawn pictures in 8 folders with tags, ratings and addresses, one more in the trash (no folder with a password: its password could not be told) |
| `quit` | – | `null` (owned: stops syncing and closes the store; the host exits) |

### Reading

| cmd | request | result |
|---|---|---|
| `list` | `query` (below), `offset` (0), `limit` (200, at most 1000) | `{rev, total, offset, items}` |
| `date_hist` | `query` (as `list`; its `filters.date` is left out), `by`: `added`\|`modified`\|`taken`, `bounds?`: ascending ms interval edges | `{rev, min, max, none, counts}`: the calendar's timestamps of the query's items under `by` (0 left out), `min`/`max` null for none; `none` is how many items are stamped 0 (no date); `counts` null without `bounds`, else one count per interval `[bounds[i], bounds[i+1])` (an empty array for fewer than two edges). One pass over the cached list and one sweep of the sorted timestamps (`listing::date_hist`; the phone's `date_hist` does the same, fixed vectors `web/tests/fixtures/date_vectors.json`) |
| `counts` | – | `{all, uncat, untagged, trash, tags: [[tag, n]…], exts: [[ext, n]…], folders: {id: n}}` (live items; a folder counts its sub-folders) |
| `item` | `id` | the item, plus `records`, `preview_here`, `original_here` |
| `folders` | – | `[folder…]` |
| `info` | – | `{name, dir, device, hidden, broken, needs_key: [{kid, folder, folder_name, items}], unlocked, siblings}` |
| `state` | – | everything at once (end-to-end checks): `{open, loaded, start, name, rev, items, folders, hidden, device, devices, sync, v (version vector), digest, records}` |
| `refresh` | – | `null`; the session re-sends everything (event `library` with `full`) |
| `blob_info` | `id`, `which`: `preview`\|`original` | `{here, len}` (sealed length) |
| `read` | `item`, `which`: `thumb`\|`original` | `{len, sha256}` of the decrypted file (checks; bytes go through streams) |
| `fetch_original` | `id` | `null` once the original is here (events `original_wait`); `direct_only` when it may only come over a direct path; `not_here` with "원본은 ○○에 있음 · 오프라인" |
| `focus_original` | `id?` (string or `null`; missing = `null`) | `null`. The viewer shows the original of `id` (a video) now, or nothing that needs one (`null`: the viewer closed, shows a picture, or its window is hidden). The sync engine serves that original first on its own request slot and moves the other originals the user opened to the background, where they keep coming (`Input::FocusOriginal`). The engine is handed the same record `fetch_original` asks for (`original_source`: for a merged entry the record held here, else the representative). Needs an open library (`no_library`); no answer is waited for and it does nothing when no engine runs; the same value twice does nothing, and its order against `fetch_original` is free |
| `video_track` | `id` | `{video}`: the original of `id` has a video track (a `trak` whose `hdlr` is `vide`; MP4 / QuickTime only, false for the rest). The viewer asks when a `<video>` has its metadata and no picture, to tell a picture that cannot be decoded from a file with sound only. Read from the `moov` once per original, shared with the `lhvC` masking of `/o/<id>`. `not_here`, `not_yet` (still arriving and the `moov` does not read) as for the stream |
| `set_preview` | `id`, `width`, `height`, `palette?` (`[[r,g,b]…]`, at most 8), `palette_w?` (the share of each colour, 0..100; one per colour or left out, else `bad_request`), `data` (the picture, base64) | `{ok}`: a preview the window made for an item that has none (a video's frame, a PDF's first page, or a picture the shell's decoders do not read — the `image` crate, then Windows WIC: a format this PC cannot read such as AVIF, HEIC, JXL or SVG — `web/js/5h-video.js`). Sealed under the item's own file key and written with its size, palette and shares in the file group; `{ok: false}` when the item already has one or is gone (another device's frame may be better). See `docs/ARCHITECTURE.md` §3 "Files" |

`query`: `{"view": "all"|"uncat"|"untagged"|"recent"|"random"|"tags"|"trash"|"folder"|"tag"|"onlyhere", "arg": <folder id | tag | random seed>, "search": "", "filters": {"tags": [], "folders": [], "shape": "landscape"|"portrait"|"square"|"panorama"|null, "shapes": [], "min_star": 0, "exts": [], "kind": "image"|"video"|"audio"|"link"|"board"|null, "color": {"h": 0..360 (decimal), "s": 0..100 (decimal), "v": 0..100 (decimal), "dh": 0..180, "ds": 0..100, "dv": 0..100}|null, "date": {"by": "added"|"modified"|"taken", "from": ms|null, "to": ms|null}|null}, "sort": "Added"|"Name"|"Size"|"Star"|"Modified"|"Pixels"|"Taken", "desc": false}`.
Every field may be left out. `onlyhere`: the items whose original is only on this device, on a `cache` (`only_here.ids` of the sync status; empty on an archive). The desktop list uses `listing::select`. `filters.kind`: image = not a video, not audio, not a link and not a mood board; video = `mime` video/*; audio = `mime` audio/*; link = an address-only entry or an `url` file; board = a mood board.
The filters combine (all must hold): `tags` — every one of them; `folders` — any of them, sub-folders included; `shape` — that shape; `shapes` — any of them; `min_star` — at least; `exts` — any of these extensions. `color` — a chosen colour and a half-width per axis, all in OKLCH terms: `h` the hue in degrees, `s` = chroma / the chroma of that hue's cusp (the most colourful sRGB colour of the hue) and `v` = OKLab L, both in percent. A palette colour is in range when every axis holds: hue distance round the circle ≤ `dh` (180: not judged; a colour with OKLab chroma < 0.02 has no hue and passes only then), saturation within ±`ds` (100: not judged), value within ±`dv` (100: not judged). An item passes when the palette colours in range weigh at least 20 % of it; the weight of a colour is the item's `palette_w` (its share of the picture); an item without it (none, another length than the palette, all zero) weighs by rank (40, 22, 15, 10, 8, 5 for the first to sixth colour, as far as the palette goes, as shares of their sum). `dh`, `ds`, `dv` left out are 30, 35, 35. The old form `{"rgb": [r,g,b], "acc": 0..100}` is still read: that colour with the default ranges (a grey gets hue 0), `acc` ignored. An item with an empty palette never passes while the filter is on. `null` or absent: no colour filter. The same rule runs in the phone's data source (`colorMatches`, `web/js/1-core.js`); `listing::tests::color_vectors` and `web/tests/tauri_adapter.mjs` check the same fixed vectors (`web/tests/fixtures/color_vectors.json`). Landscape: width/height > 1.05, portrait < 0.95, square in between, panorama ≥ 2 (a panorama is also landscape); an item without a size matches no shape. One pass over the items per query and library change (`listing::tests::filters_at_50k`: every filter at once over 50,000 items; `control_tests.rs` `demo_library_and_filters`). The phone's data source applies the same rules in memory (`web/js/1f-source.js`); `web/tests/tauri_adapter.mjs` compares its lists with recorded dispatcher answers. `date` — a half-open range `[from, to)` of Unix ms on `added`, `modified` or `taken` (the same values the sorts use); `null`/absent bound is open, and an item stamped 0 has no date and passes no date filter. `taken` is floating wall-clock time written as if UTC, so the web's calendar days for `by: "taken"` are UTC days: `dateBounds` takes UTC midnights (`Date.UTC`) and `dayKey` reads UTC getters, so a picture keeps its day taken in every time zone; for `added` and `modified` they stay local calendar days. The web keeps calendar days (`{by, from: "YYYY-MM-DD"|"", to: "YYYY-MM-DD"|""}`) and turns them into ms with `dateBounds` (`web/js/1-core.js`: from 00:00 of the first day to 00:00 of the day after the last, so the end day is included and DST days are right); Rust knows no time zone. Both sides are pinned by `web/tests/fixtures/date_vectors.json` (`listing::tests::date_vectors`, `web/tests/tauri_adapter.mjs`). The `Taken` sort puts items without a date taken last whichever the direction (among them newest `added` first, then `id`); dated items are ordered by `taken`, then `added`, then `id` (`desc` reverses that key).

**Paging and change events**: a client asks pages of a
query; each answer carries `rev`. Every change of the library is one
`library` event with the next `rev`: if `full`, the client asks its pages
again; otherwise it applies `items` (upserts, as `list` shows them),
`removed` and `replaced` ([old id, new id]: an entry now shown under another
id; selection and open views follow) and asks again only the pages whose
membership or order may have changed (an upserted item may move in or out of
the query or change place). `list` answers are always made from one `rev`, so a
page fetched after an event reflects it.

### Adding

| cmd | request | result |
|---|---|---|
| `add` | `path`, `folder?` | the new item's id (an existing equal file: that entry's id) |
| `upload` | `paths`, `folder?` | `{message, ids?}` (events `progress`). `ids`: the entries the files became, in the order of `paths`, failed ones left out; for a file already in the library the entry it was merged into. A mood board puts them on itself |
| `add_clip` | `src`, `a`, `b` (ms), `preview?` (`{width, height, palette?, palette_w?, data}` as `set_preview`) | `{id, existed}`: a clip of the video `src` (any record of its entry), the span `a`–`b` of the original's own timeline (also when `src` is a clip: the new clip names the real original, and the span must lie inside the clip). One new item with `clip`, the video's ext, mime and picture size, its own new file key for its `preview` (sealed in the same commit; without one the clip has none yet and `set_preview` can add it), no original (`file: false`, size 0), `ch` = clip hash (`gleanash_core::clip::clip_hash`), name `<original name> m:ss–m:ss`, tags and folders copied once from `src`. The same span of the same original again writes no record: `{id: <that entry>, existed: true}` (out of the trash if it was in it). `bad_request`: `a` not before `b`, `b` over 100 days, shorter than 0.5 s, `src` not here / not a video or an audio file (`NotMedia`; an audio file's clip has no preview) / without a file yet, a span outside the clip it is made from, a bad preview. Web: `merge.add_clip` |
| `add_frame` | `src`, `name`, `data` (PNG or JPEG, base64) | `{id, existed}`: a frame of the video `src` (any record of its entry, or a clip) as a picture of its own: an ordinary item whose original is `data`, with nothing that points to the video. Folders and tags are copied once from `src`, in the same commit (from a locked folder it is sealed under that lock at once). The very same picture in that lock scope again makes no record: `existed: true`, that entry gets the folders and tags and leaves the trash. `bad_request`: `data` not base64 or neither PNG nor JPEG, `src` not here or no video. Web: `addFrameOf` (`web/js/1b-session.js`) |
| `address` | `url`, `folder?` | id of an address-only item (filled in the background) |
| `import_url` | `url`, `folder?` | `{message, ids?}` (`ids` as in `upload`): a video page becomes a link item, as does an X post whose page has no tags (X's reduced preview of the post is its preview), else the file or the page's picture is downloaded, else the address is kept |
| `refind_pdf` | `id` (a paper link item: `cite` present, no original) | `{message}` (empty on success): "PDF 다시 찾기". Runs the paper resolver on the record's address again through the session fetcher (the `open_copy` setting applies) and, when a PDF comes, stores its original and replaces the record's file group in one commit: `cite`, name, address, tags and folders stay, and it is no longer a link item. Background fill does not retry paper link items (`wants_fill`); this command and a connected device's `fetch_url` for such a record do. `failed` with "PDF를 찾지 못했습니다" when no PDF comes (or the request does not answer); `not_found` for no such record |
| `web_drop` | `files?` (`[{name?, data}]`: the files the drag carried, `data` base64), `url?` (the address of the link the picture was in), `src?` (the address of the picture itself), `folder?` | `{message, ids?}` (as in `upload`): a picture dragged out of a browser. The items are made at once from `files`, nothing downloaded: one per file, its address `src`, else `url`; a name that is empty or `image.png` (jpg, gif, webp) becomes a pasted picture's. When `url` is a video page (`gleanash_core::link::embed_link`; on X only with a `src` of a video thumbnail) it is one link item at `url` with the first file as its preview. Only `http(s)` addresses are kept. With no `files` it is `import_url` of `src`, else `url` (`url` for a video page). `bad_request`: `data` not base64. A shell in the same process passes the bytes to `Control::web_drop(files: Vec<(name, bytes)>, url, src, folder)` instead, without base64 |
| `paste_image` | `width`, `height`, `rgba` (base64, width×height×4), `source?` (address it came from), `folder?` | `{message, ids?}` (as in `upload`): the bitmap goes in at once as a PNG; the file at `source` replaces it afterwards (below) |
| `paste` | `folder?` | `{message, ids?}`: what the OS clipboard holds (files, a picture, web addresses), as Ctrl+V; `ids` as in `upload`, of all addresses |

**Afterwards** (`web_drop`, `paste_image`). One thread of the session downloads `src`, then `url`, of each new item (not of a file that was merged into an entry that was there). What it finds replaces the item's file only when it is the same picture (`backend::same_picture`) and has more pixels, or as many and is a PNG where the held one is not (after `paste_image`: as many is enough), and the record still has the file key and address it was added with. The id, folders and time added stay; a name nobody changed becomes the downloaded file's. An animation is never replaced by a still. A still is replaced by an animation (GIF, animated WebP, APNG) with at least as many pixels when it is the same picture as any of its first 1000 frames: a browser's "Copy image" of a GIF copies the frame on screen, so the pasted GIF becomes the GIF and plays in the viewer. A link item takes the page's title (and the page's picture under the same rule). A link page at an X post gives no picture here: X's preview may be reduced or carry a play sign. It is a `library` event and a `blob` event of that id; a failure writes and says nothing and is not tried again. The queue is this session's only: closed before the download, the item stays as it was added.

### Editing

| cmd | request | result |
|---|---|---|
| `edit` | `ids`, `edit`: `{name?, star?, annotation?, url?, add_tags: [], remove_tags: [], add_folders: [], remove_folders: [], move_folder?, trash?}` | `null` — element operations, one commit (the web app's vocabulary). A link (or address-only) item takes only an `http(s)://` `url`: anything else fails the whole edit, as with `patch` |
| `patch` | `item`, `patch`: `{name?, tags?, folders?, annotation?, url?, star?}` (whole tag/folder lists) | `{message}` — legacy IPC v1 command. The desktop UI uses `edit` |
| `batch` | `req`: `{ids, action: trash\|restore\|delete\|add_tags\|remove_tags\|add_folder\|remove_folder\|move_folder, tags, folder}` | `{message}` |
| `folder` | `name`, `parent?` | the new folder's id |
| `update_folder` | `id`, `req`: `{name?, parent?: null\|id (null = top level), color?}` | `{message}` |
| `delete_folder` | `id` | `{message}` (sub-folders move up; pictures stay) |
| `empty_trash` | – | `{message}` |
| `clips_of` | `ids?` (entries), `trash?` (every entry in the trash) | `{count, ids}`: the clips that lose their original when those entries are deleted for good (not the clips going along anyway, and not those whose original has another entry of the same content that stays). The delete confirmation's "클립 n개도 함께 삭제" box; the page then deletes `ids` with the originals |
| `boards_using` | `ids?` (entries), `trash?` (also every entry in the trash) | `{count}`: the boards that would lose a picture when those entries are deleted for good (not the boards going along, not a picture another entry of the same content keeps showing, not a board that cannot be opened here). The delete confirmation's "보드 n개에서 쓰고 있습니다". A mood board gives no file: `copy`, `export` and `open_external` of boards only are `bad_request`, and boards beside other entries are left out of them and of a drag. Web: `DS.boardsUsing` in the page |
| `board_new` | `name`, `folder?`, `items?` (entry ids) | `{id}`: a new mood board in `folder`, the items laid out in rows. `bad_request`: empty name, an item not here, a board among the items; `board_locked`: an item in a locked folder the board is not in; `board_full`: more than 500. Web: `merge.board_new` |
| `board_edit` | `id`, `put?` (`{<element id>: element}`, each replaces the whole element; the stored element's fields such as `t`, `src`, `x`, `y`, `w`, `ar`, `r`, `z`, `crop`, a picture's shown part `[x, y, w, h]` with the picture's width and height each taken as 10,000, before flip and rotation: `w`, `h` ≥ 1 and `x + w`, `y + h` ≤ 10,000; the whole picture `[0, 0, 10000, 10000]` is stored as none, and text and group elements drop it; numbers are integers; no `h`), `del?` (element ids) | `{changed}`: one commit, or none when nothing differs. The same refusals as `board_new`, `not_found` (the board is not here), `board_full` (would make it more than 500 elements, removed ones counted, or 128 KiB). Web: `merge.board_edit` |
| `board_get` | `id` | `{id, v, elements: {<element id>: element}, refs: {<element id>: <entry id>}, hidden?: [<element id>], used, board: {n, bbox, rev}}`: zero, empty and false fields are left out; a picture element without a ref shows nothing here (deleted, or in a locked folder not open). `hidden` (left out when empty) lists those of the second kind: the record is in the library but cannot be opened here, so the screen does not call it deleted. `not_found`, `bad_request` (not a board). Web: `merge.board_get` |
| `board_thumb` | `id`, `refs` (the entry ids the picture was drawn from: `board_get`'s `refs`) | `{data}`: the card picture this computer keeps for the board (base64, the bytes `board_thumb_put` was given), or `{data: null}`: none, drawn from other entries, or one of them cannot be opened here (a lock closed) |
| `board_thumb_put` | `id`, `refs`, `data` (base64, at most 2 MiB) | `{ok}`: kept sealed in `boards/<id>.thumb` of the library folder (this computer only: not the preview pack, not sent to peers, not backed up). `false`: not a board here, or a `refs` entry is not. `bad_request`: no data, too large |
| `original_of` | `id` (a clip) | the item the clip was made from (found by its `src`, then by the content hash, `clip::find_original`), or `null` when it is gone |
| `rename_library` | `name` | `{message}` |
| `tidy` | `id` (a merged entry) | `{message}`: keeps the representative, deletes the other records |

### Locked folders and the library password

Secrets go in, never out: no command returns a password, a key or a key
bundle.

| cmd | request | result |
|---|---|---|
| `lock` | `folder`, `pw` | `{message}`: sets (or, open, changes) the folder password; its items are sealed again with the folder's key |
| `unlock` | `folder`, `pw` | `{message}`; `wrong_password` |
| `relock` | `folder` | `{message, plain_left, plain_foreign}`: forgets the folder's key in this session. The folder's decrypted temp copies are removed first: `plain_left` = copies another app has open (kept, removed when it lets go), `plain_foreign` = files an app saved there (kept) |
| `remove_lock` | `folder` (open) | `{message}` |
| `old_key` | `kid`, `pw` | `{message}`: an old folder password some items still need (`info.needs_key`) |
| `password` | `old`, `new` (≥ 8) | `{message}`: the library password |

### Files out of the library

| cmd | request | result |
|---|---|---|
| `copy` | `ids` | `{message}`: originals (or addresses) on the OS clipboard. A clip (an item with `clip`) has no file of its own: it stands for its original, the whole file, once however many of its clips are in `ids`; the same for `export`, `open_external`, `prepare_drag` and `drag_out` |
| `export` | `ids`, `dir` | `{message}`: originals written to `dir` |
| `open_external` | `id` | `{message}`: opened with the system's default app. An item that is only an address opens in the browser, and only a plain web address does: `http://` or `https://`, no space or control character, at most 2,000 characters, no `%NAME%` naming an environment variable (the shell would put its value in); else `failed` ("Not a web address") and nothing is opened (`url` is a field any device of the library can write) |
| `plain_copies` | – | `{now, idle_ms, n, pending, foreign, copies: [{id, item, name, purpose: "open"\|"copy"\|"drag", created, used, expires, size, pending, foreign, locked, prepared}]}`: the decrypted temp copies that exist (Unix ms). `prepared: true` = a `drag` copy made ahead of a drag (`prepare_drag`, nothing dragged yet) or in a drag that has not ended (`drag_files` .. `drag_done`): it is **not counted** in `n`/`pending` and not shown by the page (a pointer-down on a picture must not tell the person that an original was unpacked), it counts once the drag ended in a drop; every clear still removes it. `expires` = when an unused copy goes (`used` + `idle_ms`; `null` for a `copy` copy and a foreign file); `id` names the ledger line (16 hex characters, stable while the line exists; `plain_copy_keep` takes it), `name` is the item's name in the open library (`""` when it is not there; also for a foreign file: the name of the file another app saved is not sent). **No path**: the person is not shown where copies are |
| `plain_copies_clear` | – | `{deleted, left, foreign}`: remove every copy now. `left` = copies another app has open (kept, tried again every minute), `foreign` = files an app saved there (kept; what to do with them is the person's: `plain_copy_keep`) |
| `plain_copy_keep` | `id`, `action`: `add`\|`export`\|`discard`, `dir?` | `{message}`: what to do with a **foreign** file (one another app saved among the copies; `id` from `plain_copies`, else `not_found`). `add`: into the library, in the first folder of the item the copy was made from, then the file is deleted (`refused` when it was made from another library's item; the folder may be a locked one that is shut: then the usual error); `export`: moved into `dir`, a folder the person picked in the shell's `pick_folder` (the shell checks the grant; a taken name becomes `name (2).ext`); `discard`: deleted. A file another app has open is not touched (`failed`) |
| `open_url` | `url` | `null`: a web address in the default browser (the window never follows links). The same addresses as `open_external` of an address item: `http://` or `https://`, no space or control character, at most 2,000 characters, no `%NAME%` naming an environment variable; else `bad_request` ("Not a web address"). Used by "원본 링크에서 보기" and by the relay repository's link in the sync settings |

There is no `reveal` ("show in folder") command for a library item: it would lead the
person to the decrypted temp copy. `export`, drag out and `copy` get a file out instead,
and an export's result has "show in folder", through the shell's `reveal_path` (§11.4: a folder the person chose).

`copy`, `export` and `open_external` write plaintext files outside
the library on purpose (the user asked for them). `copy` and `open_external`
write to `%TEMP%\gleanash-plain\<instance key>\<open|copy|drag>\<item id>\<name>`
through `src/plaincopies.rs`: written via a new `gl-<random>.part` file, recorded in the
ledger `plain-copies.json` of the app data folder, used again while unchanged.
With `drag_keep_dir` set, a dragged-out file is written directly in that folder instead
(`<dir>\<name>`, or `<dir>\<stem> (2)<ext>` when the name is taken); the ledger still tracks it until the
drop ends. A drop on another app with the setting on keeps it (the table below).
`open` copies get a random file name and the read-only attribute. Every original these commands
write has the Mark of the Web (`Zone.Identifier`, `ZoneId=3`) on Windows, and in `copy`, drag out and
`export` an extension the shell reads by itself (`.lnk`, `.url`, `.library-ms`, ...) gets `.txt`
after it (`demo::safe_file_name`; file names, extensions and addresses are values
any device of the library can write, so names also go through `demo::safe_name`). The dispatcher
removes the copies at these triggers:

| trigger | what goes |
|---|---|
| app start (`Control::owned`) | what the last run left (ledger, half-written, the folders of earlier versions) |
| `prepare_drag` and no `drag_out` within 30 s | the `drag` copies that `prepare_drag` made |
| `drag_out` ends `"none"`, `"inside"` or `"released"` (or fails) | that drag's copies, at once; dropped (`"copy"`): the 15-minute rule, except a drop on an app with `drag_keep_dir` set (next row) |
| `drag_out` ends `"copy"` on another app (not Explorer) with `drag_keep_dir` set | the drag's copies in the keep folder are **kept**: out of the ledger, left on disk, and never removed by the app (not by the timer, window close, `relock`, library close, quit, start or the item's deletion). A drop on the shell (Explorer's folder windows and the desktop) or with the setting off follows the rows above and below |
| `open` and `drag` copies, unused for 15 minutes | a once-a-minute timer (runs only while something waits for it) marks the copies another app has open as "used now" and removes those unused for 15 minutes; it also tries again what was put off. Opening the same copy again starts the 15 minutes again. `copy` (clipboard) copies are not on this timer (their trigger is the next row) |
| the OS clipboard stops holding what `copy` put there: another app changed it, or `copy` ran for something else | the `copy` copies not used since that moment, one minute later (`PlainTiming::clip_ms`, so a paste Explorer is still making can end); a copy made again within that minute stays. The host's hidden window (`win::watch_clipboard`, `AddClipboardFormatListener`) calls `Control::clipboard_updated` on every `WM_CLIPBOARDUPDATE`; the dispatcher compares the clipboard's change counter (`GetClipboardSequenceNumber`) with the one `clip::write` saw right after its last write, and the changes a `copy` job makes itself do not count. Another app having the file open puts it off like any removal. Not on other systems |
| an item trashed, deleted for good, merged away or hidden (`library` update: `deleted`, `removed`, `replaced`) | every copy of the item |
| `relock` (one folder; "relock all" is one `relock` per folder) | the folder's items' copies, at once |
| window closed to the tray (`shell close`, `close_to_tray`) | the `open` and `drag` copies still in the ledger (kept ones are already out of it); **not the `copy` copies** (the clipboard may be pasted from after the window is closed; the clipboard row above and the rows below take them) |
| `close` (close or switch library, also the demo), `wipe`, this device disconnected (`sync.removed_by`) | the library's copies (every purpose) still in the ledger; kept dragged-out files stay |
| `quit`, app exit, Windows session end (`Control::shutdown`) | every copy still in the ledger; kept dragged-out files stay |

A copy another app has open is not removed: it is marked `pending` and tried again at
the next trigger and by the minute timer. Files an app saved beside a copy, or a copy
an app changed, are never deleted (`foreign`). Every change of the list is a
`plain_copies` event. Dragging out of the Tauri window uses the `drag` copies
(`Control::prepare_drag`, `Control::drag_files`, `Control::drag_done`, §11.5). A test run
(`GLEANASH_TEST_CONTROL=1`) may shorten the times: `GLEANASH_TEST_PLAIN_TICK_MS`,
`GLEANASH_TEST_PLAIN_IDLE_MS`, `GLEANASH_TEST_PLAIN_PREPARE_MS`, `GLEANASH_TEST_PLAIN_CLIP_MS`.

Traces in the OS: when copies are deleted
(and at start) `src/recentlinks.rs` deletes the shortcuts in `%APPDATA%\Microsoft\Windows\Recent`
whose target is inside this instance's copy folder or an earlier version's folder
(`gleanash-open`, `gleanash-copy`); other shortcuts, the jump lists and `RecentDocs` are
not touched, and a test profile (`GLEANASH_APPDATA`) never reads that folder. `open_external`
and `open_url` start the default app with `ShellExecuteExW` (verb `open`), not `cmd /C start`,
so a name with `&`, `^` or `%` reaches the shell whole.

### Devices, sync, settings

| cmd | request | result |
|---|---|---|
| `devices` | – | `[{id, name, kind, role, temp, this, member, introduced_by, relay, connected, direct, sync, removed}]` (`temp`: when a temporary device of the web app's public-PC mode connected, ms, else 0) (`relay`: the relay the device's own record says it syncs on, `""` when it has not said, e.g. an old build) (`removed`: a rekey on this device's path disconnected that member; the screen hides those rows, keeps offline members, and groups a member's records into one row) |
| `rename_device` | `name` | `{message}` |
| `set_role` | `role`: `archive`\|`cache` | `null`: this device's role, where the person chooses it (`Options::roles`). Elsewhere, so on the desktop, `unknown_command` |
| `cache_usage` | – | `{thumb, original, onlyHere}`: what this device stores, in bytes of the sealed files; `onlyHere`: the part of `original` no other device is known to have |
| `cache_clear` | `dry?` | `{count, bytes}`: on a `cache`, the originals that an archive holds are deleted here (they come again when they are opened); `dry: true` only says how many. 0 on an archive. `not_ready` while the sync engine does not run: only it knows (docs/ARCHITECTURE.md §8.4) |
| `compare_again` | – | `{message}`: after a divergence, reconnect and compare everything |
| `sync_status` | – | as the `sync` event's `status` (below) |
| `disk_free` | `dir` | `{free}`: the free bytes (available to this user) on the volume that holds `dir`, or of its nearest existing parent folder when `dir` is not made yet; `free` is `null` when the system cannot tell. No library needs to be open: the connect screen asks right after a folder is chosen. Tauri: `dir` must be a chosen path (§11.4) |
| `settings` | – | `{lang, remember_key, keep_running, autostart, relay, web_origin, tunnel_mb, direct, dpapi, relay_move, relay_down_min, relay_down_host, build_relay, pair_build_relay, update_auto, open_copy, drag_keep_dir, drag_keep_default, drag_keep_supported}` (`tunnel_mb` is legacy: the 10 MiB direct-only policy is fixed). `drag_keep_dir`: `null` (off: dragged-out files go to the temp folder and expire as before) or the folder where dragged-out files are kept (`drag_keep_default`: the suggested `%USERPROFILE%\Pictures\Gleanash`, from the system's known Pictures folder `FOLDERID_Pictures`; `null` when it cannot be told; `drag_keep_supported`: `true` on Windows, `false` on macOS, where drag out uses file promises). `relay` is the relay the open library uses: its record's `relay` wins over what is stored on this computer; without a library, the setting. `relay_move`: `null`, or `{moved, total, left: [name]}` while the library is moving to another relay and not every member has confirmed the new one: "devices on the new relay n/m" and the names still missing. `build_relay`: the relay this build's web app uses (the one given at startup, else the built-in one; may be empty). `pair_build_relay` (settable like `direct`, default true): a library on another relay also opens its pairing room on `build_relay`, so a device that only types the code finds it; the pairing link of such a library carries `&r=<relay>&m=<tag>`. `open_copy` (settable like `direct`, default true): when a paper address is fetched and no PDF comes from its page or the address rules, and the paper has a DOI, the desktop asks OpenAlex (`works/doi:<DOI>?select=best_oa_location,locations`) and tries its `best_oa_location.pdf_url`, then `locations[].pdf_url`, within the six PDF candidates of the lookup and skipping addresses already tried; only the DOI (and the computer's IP) is sent, no e-mail or device information. Off: no OpenAlex request. A failure (HTTP error, a response over 1 MiB, a changed format) is skipped silently. `relay_link`: `null`, or `<web_origin>/#r=<relay>&m=<tag>` for the library's relay now, made with the library's current key (`r` always there, also on the build relay). The page draws it as the "Relay QR" and copies it with "Copy link"; a phone that lost its relay scans it, another PC pastes it into its relay field (see `set_settings`). `relay_down_min` / `relay_down_host`: `null`, or whole minutes and the relay's name (`wss://` taken off) while the **main** relay has said no `welcome` for 30 minutes or more (counted from the engine's start when it never connected; the relays only stayed on do not count; it ends with the next `welcome`). The page shows the status line and the "What can I do?" fold-out under the relay field and asks again on `sync` events and every 15 s while the settings are open. The same moment the dispatcher sends one `notice` ("Can't reach the relay for 30 minutes…"), once per outage. `relay_cap`: `null`, or `{code, at}` while the **main** relay's last close was a limit of the room (`code` 4008: 16 connections; 4030: the day's messages or bytes) and no `welcome` has shown it is over (a 4030 ends after 10 s welcomed); `at` is ms since the Unix epoch. The page shows the reason in the same status line (no "What can I do?"), and while it is set the 30-minute rule above does not apply |
| `set_settings` | any of `lang` (`ko`\|`en`\|`ja`\|`zh`), `remember_key`, `keep_running`, `autostart`, `relay`, `web_origin`, `tunnel_mb`, `direct`, `pair_build_relay`, `update_auto`, `open_copy`, `drag_keep_dir` | the settings; `drag_keep_dir`: `null` turns the keep folder off, a string sets it (made when missing; empty, relative or a folder the app cannot write a file in is `bad_request` and nothing is saved; absent leaves it unchanged). Tauri: the folder must be one the person picked in `pick_folder` or `drag_keep_default`, else `not_chosen`; relay/web/direct are checked as in the dialog and restart the engine; `tunnel_mb` is accepted for compatibility but ignored; `keep_running` / `autostart` are stored, the host applies them (tray, Windows' startup entry); `open_copy` is stored for the next paper lookup, with no request on save. **`relay`** may be a **relay link** (`…#r=<relay>&m=<tag>`, or a pairing link `…#j=<code>&r=…&m=…`; a `#` in the text makes it a link): its `m` is checked against the library's key of every generation, then `r` goes on as the address; a link whose `m` fits none, one without `r` or `m`, or any link without an open library is `relay_check` with "This link is not from this library" and saves nothing. The address is then cleaned first (spaces and the trailing `/` removed, host in lower case; `ws://` only for a loopback address, else `bad_request`). An address that differs from the library's is **pre-checked before anything is saved** (`/health` answers as a Gleanash relay; a WebSocket with `Origin: <web_origin>` gets a `welcome`; 10 s at most): a failure is `relay_check` and saves nothing. A passing one is a *move*: the library record gets `relay` and `relay_old` (`[{url, until}]`, the relay left and the deadline, 90 days) in one edit, the cache and the setting the new address, a `notice` event says "Relay changed…", and the engine restarts on it. Other devices follow the record and each tells its person once (`notice`) |
| `pair_needs` | – | `{password, restored}`: `password`: the library's password bundle is behind the current key epoch (after a disconnection), so `pair_offer` needs it; `restored`: a device was disconnected, so the code screen offers the switch for a device it does not know (a PC restored from a backup; PROTOCOL §9.4) |
| `pair_offer` | `password?`, `restored?` (default false: also take the re-pair of a device that is no member known here) | `null` (errors `password_needed`, `wrong_password`); events `pair_code {code, link, seconds}` (the link is what the QR code shows: `<web origin>/#j=<code>`, plus `&r=<relay>&m=<tag>` when the library is not on `build_relay`), then `pair_done {name}` or `pair_failed {error}` |
| `pair_cancel` | – | `null`: the code is withdrawn |

### Membership

| cmd | request | result |
|---|---|---|
| `members` | – | `[{id, name, introduced_by, this, depth}]` |
| `disconnect` | `member`, `cascade?` (default true: also the devices it introduced) | the rekey record id |
| `disconnect_members` | `members: [member id…]` | the rekey record id: exactly these members (this device is dropped from the list) removed with **one** rekey, no cascade added here — the caller names the targets (`removal_targets` of each) and confirms them first. For several devices at once: a cascade the person confirmed, or the temporary devices |
| `removal_targets` | `member`, `cascade?` (default true) | `[member id…]`: who `disconnect` with the same fields would remove (never this device); the confirmation names them first |
| `repair` | `code`, `relay?` | `null`: re-pair this device with another's "기기 추가" code (PROTOCOL §9.4: back after the lingering, or restored from a backup; a disconnected device is refused) |
| `keep_branch` | – | `null`: "not me: keep using this device's copy" |
| `contest_answer` | `at`, `doc` | `null`: the user's answer at a contested epoch (`member_state.contested`): follow the side `doc` of the epoch with id `at` ("" = epoch 0), also the side it is on already. Stored on this device only |
| `member_state` | – | `{me, epoch, removed_by, removed_by_ids, outvoted, waiting, lost_branch, unknown, rekeying, contested, following, held, intents, rekeys, admits, lingers, device}`. `removed_by_ids`: the member ids behind `removed_by` (empty when not removed, or after `keep_branch`); the page offers to disconnect them after "이 기기의 사본으로 계속 쓰기". `lost_branch`: `waiting` because this device's branch lost and the winner does not know it (PROTOCOL §12.7): the page asks to re-pair if nobody admits it. `unknown`: `waiting` because no document names this device (a restored backup after a disconnect): the page asks to re-pair. `contested`: `[{at: {n, id?}, sides: [{doc, member, name, open, this}], on, answered}]`, the contested epochs (PROTOCOL §12.7) this device is stopped at (`on` null: ask the user; it syncs no records there, and `disconnect` and pairing are refused) or went past (`on`: the side it is on; `answered`: the user said so). `open`: that side keeps this device, so it can be chosen. `sides` lists every rekey from that epoch: there are at least two and possibly more, and not all of them need be involved in the removals that cause the contest (PROTOCOL §12.7). Also in `sync_status` and the `peers` event |
| `wipe` | – | `null`: after this device was disconnected, close the library and delete its folder (`refused` otherwise) |

### Erase from this PC (desktop only)

**macOS:** no helper. `erase` closes the library (and deletes its folder when asked), deletes every Keychain item of the app and the plain copies, removes the login item, and **answers; the program does not end** (`After::Nothing`: the page shows its end screen, "move Gleanash to the Trash"). `exe` is ignored and `erase_info.exe` is null. The later `quit` (or closing the window, ⌘Q) ends it: window, then the WebKit website data, then the library's clean close, then the app data folder is deleted (`Shell::finish_erase`).

"Erase Gleanash from this PC" (settings, the red row at the end of "이 컴퓨터"). Unlike `wipe` it works on a device that is still a member:
the person decides, the page asks first (`erase_info`), and the program ends afterwards.

| cmd | request | result |
|---|---|---|
| `erase_info` | – | `{library_dir, library_bytes, library_bytes_complete, library_name, items, originals, open, sole_archive, local_only, app_dir, exe}`. `originals`: the original files the open library's folder holds (`null` with no library open); the confirmation of `wipe` names it. `library_dir` is the open library's folder, else the last one (`null` when there is none, or for the demo); `library_bytes` is a count of at most 2,000,000 directory entries (`library_bytes_complete: false` when it stopped). `sole_archive` and `local_only` come from the sync engine and are `null` when it is not running (nothing is known about the other devices: the page treats that as not safe) |
| `erase` | `library?` (default false), `exe?` (default false) | `{library_deleted, left: [text…], exe}`; the host then ends the program (like `quit`) |

`erase` closes the library cleanly; deletes the library folder when `library` (only a folder that holds `library.json`; failing to
delete it is an error and stops the erase before anything else goes); deletes `%APPDATA%\Gleanash\keys` (the remembered library keys of
every library) and the temp folders `gleanash-open`, `gleanash-copy`, `gleanash-archive` (and `gleanash-plain` outside a test profile);
the shell removes its Run entry (`left` names what could not be removed); then it starts the helper and answers. What a running program
cannot delete is the helper's: `<temp>\gleanash-erase-<pid>\gleanash-erase.exe --erase <pid> [--erase-exe <exe>]` (a copy of the program,
started before the Tauri builder like `--update-watch`) waits for the program to end, deletes `%APPDATA%\Gleanash` (or `GLEANASH_APPDATA`),
`%LOCALAPPDATA%\Gleanash` (the window's profile; none in a test profile), the temp folders again and, with `exe`, the exe with `.new`,
`.new.part`, `.old` and `.bad` next to it (only a path that looks like this program's exe is accepted), then its own folder. Paths it
cannot delete are written to `%TEMP%\gleanash-erase.log`; the file is not there when nothing is left. Test: `web/tests/erase_e2e.mjs`.

### Data safety

| cmd | request | result |
|---|---|---|
| `space` | – | `{full: {drive, what, need, free}\|null, read_only, unsaved, text}`: out of space (`what`: `journal`, `snapshot`, `preview`, `original`, `download`); `read_only`: the library was opened read-only because the drive was full (no sync then); `unsaved`: one change is shown but not saved yet; `text`: the banner ("" when all is well). The same sentence comes once as a `notice` event when it starts, and "공간이 생겨…" when it ends. While full, edits fail with `failed` and the drive in the message |
| `recently_deleted` | – | `[{id, kind: "item"\|"folder", name, locked, at, days_left, preview_here, original_here, mime}]`, newest first: records that died on this device (deleted here, or the delete arrived from another device) within 30 days and are still dead. `locked`: in a locked folder not open here (no name) |
| `restore_deleted` | `ids` | the ids brought back (a new write of each: same id, a new version, out of the trash, sealed with today's key; it syncs as an edit). Locked ones need their folder open (`failed`); ids not kept here are skipped |
| `forget_deleted` | `ids` | how many were removed from this device's list ("지금 지우기"; other devices keep theirs) |
| `backup` | – | `{dest, every: "off"\|"daily"\|"weekly", last: {at, ok, text, copied, checked, bad, kept_deleted, originals_missing}\|null, due, archive_warning, archives_unseen: [{name, days}]}`: `archive_warning` is the sentence when this device (a cache) has not connected for 7 days or more to an archive whose acknowledgements it holds (its originals are kept), else when one device holds every original and it has no backup of the last 7 days (null otherwise); the same comes as a `notice` at most every 30 days. `archives_unseen`: every such archive by name and days. `dest_missing` (macOS only): `true` when the backup folder's bookmark does not resolve (the disk is out); absent otherwise. The scheduled backup then skips without a `notice` and `last` says the folder cannot be found |
| `set_backup` | `dest`, `every`, `password?` | the settings (`bad_request`: a folder inside the library, or one holding another library, or a wrong `password`). `password`: the scrapbook password, to put the backup key under it so the backup folder opens with the password; not kept. Tauri: `dest` must be a chosen path (§11.4) |
| `backup_now` | `password?` | `last` (as above, plus `gen`: the day written `YYYY-MM-DD`, `docs`, `skipped`, `password_needed`: no password has wrapped this generation's backup key yet, so ask the person for the scrapbook password once and call again with `password`; `pinned`: the day (`YYYY-MM-DD`) of the dated copy this backup pinned because a lot changed since it (more than `max(1000, 20 %)` of its documents, or more than 100 originals replaced; "" otherwise), `changed`: the documents that changed since the copy before (0 when not known). A pin made by a backup lasts 90 days; `text` then ends with "지난 백업 뒤 많은 항목이 바뀌었습니다. 그 전 상태(날짜)를 따로 남겨 두었습니다" in the language of the app) once the backup is made and verified; a backup is a dated generation of the library's content, never the room's keys; while no password opens a generation's backup key (`password_needed`) the old format's files (`library.json`, `keys.json`, `keyring.json`, `graves.json`, which the password opens) are kept beside it and updated by every backup, a new folder too, and they go with the first verified backup whose key a password opens. The password is put under the key by `password` here, by a password change, and when the library is opened with the password or made with it; may take minutes the first time. A missing drive or a full one is a `last` with `ok: false` and the reason. A daily / weekly backup also runs by itself while the app runs (tray); one backup at a time (a second call waits for the running one, then copies what is new) |
| `backup_pin` | `day`, `pinned` | `{day, pinned, until}`: pin (`pinned: true`: kept whatever its age, with the replaced originals it needs, until a person releases it, `until` 0) or release (`false`) the dated copy of `day` (`YYYY-MM-DD`, a day `last.gen` named) in the backup folder. Releasing a copy a backup pinned (`until`: the end of its 90 days, ms) ends it at once; the copy then goes by the retention rule (7 days, 4 weeks) at the next backup. `bad_request`: no backup folder, a folder of another scrapbook, a `day` that is no date or has no copy (releasing a day with no copy is fine). Waits for a running backup. The page that lists the dated copies (`backup_generations`) is `web/js/7c-backup.js` |
| `backup_generations` | – | `[{day, docs, pinned, until, at}]`: the dated copies in this scrapbook's backup folder, newest first: `day` (`YYYY-MM-DD`, the local day it stands for), `docs` (the documents it holds), `pinned` (kept whatever its age) and `until` (when a pin ends, ms; 0 = when a person releases it, and for a copy that is not pinned), `at` (when the copy was frozen, ms; 0 when the manifest does not say). `[]` when no folder is chosen or nothing has been backed up there. `failed`: the folder holds another scrapbook's backup. Reads only: it does not wait for a running backup. The backup screen's list of "날짜별 사본" |
| `backup_probe` | `backup`, `password` | What a backup folder holds, opened with the scrapbook password, **with no scrapbook open**: `{lib, name, gens: [{day, docs, pinned, until, at}], legacy, opened, probe}`. `lib`: the library id the backup belongs to ("" for the old format); `gens`: its dated copies, newest first (empty for the old format); `legacy`: the folder is a copy of a library folder of the old format (opened with the library's password; no dated copies); `opened`: the day the password opened (the newest one it opens; "" for the old format), the copy `new_library_from_backup` starts from by default; `probe`: what that copy holds, as `move_to_new_library_probe` (`items`, `folders`, `originals`, `originals_here`, `originals_missing` = items whose original the backup never received, `bytes`, `skipped`, …). Written nowhere. Errors: `wrong_password` (the password opens no key of the folder), `bad_request` (not a backup). The first step of the start screen's "백업으로 새 스크랩북 만들기"; the day is then chosen from `gens`. Tauri: `backup` must be a chosen path (§11.4) |
| `new_library_from_backup` | `backup`, `day?`, `password`, `dir`, `new_password?` | A new library in the empty (or missing) folder `dir` made from a backup folder, then **open**: answers `{name, made: {name, items, folders, originals, originals_missing, previews, skipped, dropped_versions}}`. `password` opens the backup (the scrapbook password; for a backup of the old format, the library's); `day` is the generation (`YYYY-MM-DD`; the newest one that `password` opens by default; ignored for an old-format folder); the new library's password is `new_password`, or `password` again (at least 8 characters). The new library is another one: a new identity (this PC is its root), library id and library key; the documents keep their ids and field stamps; items of locked folders stay locked (the folder's password opens them); originals and previews are copied, an original is taken only if it opens with the file key its document holds (a replaced one: the covered `.old` copy). `originals_missing`: items whose original the backup did not have (their documents are there, the file is not). The old library's devices stay in the old room and cannot enter the new one; add a second device with `pair_offer` as to any library. A library that is open is closed after the new one is made (not before: a failure leaves it open). Nothing is written before the password is right and the folder is empty; a stop (`import_cancel`), a failure or a stop of the program leaves an empty folder or one that is no library (`building.json`, `open` refuses it); events `import` (`phase: "items"`, `done`, `total`). Errors: `wrong_password`; `bad_request` (not a backup, folder not empty or inside the backup, short password). Tauri: `backup` and `dir` must be chosen paths (§11.4) |
| `move_to_new_library` | `dir`, `new_password` | The open library carried into a new library in the empty folder `dir`, then the new one is open (the old one is closed and left as it is): the same as `new_library_from_backup` with the library as the source, for a leaked key or when no member is left to disconnect. `new_password` is required (the app does not keep the password). The new library takes the relay of the old one. Originals only other devices hold are not carried (`made.originals_missing`; let them sync first: `move_to_new_library_probe`); changes made in the old library while this runs are not in the new one. Tauri: `dir` must be a chosen path |
| `move_to_new_library_probe` | – | What `move_to_new_library` would carry: `{name, items, folders, locked_items, originals, originals_here, originals_missing, bytes, skipped}`: `originals_missing` are the originals this device does not have (only other devices hold them) |
| `missing_originals` | – | ids of items whose original is not on this device (the engine is asking for them; after a restore or a rebuild from phones some are on no device: A15) |
| `restore_plan` | `day` (`YYYY-MM-DD`, one of the backup folder's generations), `password?` | what "이 날짜로 되돌리기" would do, written nowhere: `{day, at, revert, revive, newer_kept, originals_missing, locked_skipped, unreadable, blocked?}`. `revert`: records changed since that day, to be written back as the generation had them (all of a record, every field, the field stamps of the generation); `revive`: records alive then and dead now (written again, a put after the delete); `newer_kept`: records alive now that the generation does not have (made since): left as they are; `originals_missing`: records the restore writes whose original opens neither from the library nor from the backup's `<id>.bin`, covered `<id>.<ms>.old` or the library's put-aside `<id>.bin.bad`; `locked_skipped`: records of a locked folder that is not open here (opened and written once it is); `unreadable`: records that cannot be opened. Devices, members and lock settings are never touched. `blocked` (absent when the restore may start): `{reason: "member"\|"following"\|"today", devices: [{id, member, name}], text}`: `member` = a device that wrote the records about to be replaced is still a member of this generation (disconnect it first: its later writes would meet the restore); `following` = a disconnect (a generation change) is still being followed; `today` = today's copy is replaced by the state saved before a restore, so pick an earlier day. The backup folder is the one of `set_backup`; the generation is opened with the backup key this device holds (any key epoch) or with `password` (`password_needed` when neither opens it). `failed`: no folder, no such day, the folder of another scrapbook or of the old format |
| `restore_to` | `day`, `password?` | a long job: answers when done (events `restore`; `import_cancel` stops it between two batches). First the present state is saved as a backup generation of today and that generation is **pinned** (kept whatever its age, 90 days: "되돌리기 전"), so a restore can be undone; if that backup fails nothing is restored. Then the records, 500 at a time, each batch an ordinary commit (in the own-edit log): the document sealed with today's key, put as a new version that replaces every sibling, with the field stamps of the generation (the library's own stamps are never observed by the clock, so a ceiling stamp a stolen device wrote is gone from a restored record). Then the originals of the records whose file key is not the library's now: the bytes that open with the generation's key are put in outside the commit (backup `<id>.bin`, then `.old`, then the library's `<id>.bin.bad`), and the previews (the backup's pack, else drawn again from the original). The answer: `{day, reverted, revived, newer_kept, originals_filled, originals_missing, previews_filled, locked_skipped, unreadable, before (the pinned generation's day), cancelled, text}`. Errors: `blocked` (see `restore_plan`; checked again after the save), `wrong_password`, `password_needed`, `failed`. After the other devices have synced, `restore_plan` again: records another device still wrote since show up as "revert" and the restore can be run again |
| `fill_originals` | `day?`, `password?` | "백업에서 원본 채우기": the originals step alone, for the records whose original is not on this device: from the backup folder's `<id>.bin`, `.old` copies and the library's put-aside copy, only bytes that open with the key the record holds now. For a lost archive PC and a new PC added the ordinary way from a phone. `day`/`password` are checked first when given (a wrong password is told; the originals need neither). `{filled, missing, cancelled, text}`; events `restore` (phase `originals`); a long job like `restore_to` |
| `moov_survey` | – | a diagnostic: counts the library's MP4/QuickTime originals held here by where `moov` sits: `{candidates, not_here, front, back, no_moov, not_mp4, unclear, unreadable, back_ratio, by_size: [{class, front, back, other, back_ratio}], read_bytes, max_read_bytes}`. Reads only top-level box headers (never a whole file); no item id, name or content in the answer. `tools/moov-survey.mjs` runs it |

### Importing from Eagle

The desktop only (the web app has no such commands). `path` is an Eagle
`<name>.library` folder the person picked (Tauri: `shell pick_folder`; it is
checked like `add`'s path, §11.4). The Eagle folder is only read.

| cmd | request | result |
|---|---|---|
| `eagle_probe` | `path` | `{name, app_version, items, images, videos, bookmarks, other, exts: {ext: n}, deleted, starred, tagged, annotated, with_url, in_folders, multi_folder, folders, protected: [folder name…], protected_items, bytes, unreadable, missing, problems: [Eagle item id…], already, not_imported}` without importing. `protected`: folders that had a password in Eagle (the password itself is never read into anything kept or returned); `already`: items an earlier import of this Eagle library brought; `not_imported`: `{smart_folders, saved_filters, tag_groups, quick_access, folder_descriptions, folder_tags, comments, palettes, thumbnails}` (counts). `bad_request`: not an Eagle library |
| `eagle_import` | `path`, `include_deleted?` (false: Eagle's deleted items are skipped; true: they go to the trash), `skip_protected?` (false: folders that had a password come as ordinary folders and are listed; true: they and every item in them are left out) | once it ends: `{total, added, bookmarks, trashed, merged, unchanged, skipped_deleted, skipped_protected, failed, failures: [{id, why}], folders_created, folders_reused, protected: [{id, name}], protected_skipped, cancelled, stopped, seconds, not_imported}`. Blocks for the whole import (seconds per file, §4); events `import`. `failures` lists Eagle item ids only (at most 200; `why`: `entry` a link, a junction or a bad folder name; `metadata`; `original` missing; `file` not added). `stopped`: the reason when the batch ended early (out of space; the library closed); "" otherwise. One import at a time (`failed` otherwise) |
| `eagle_cancel` | – | `true` if an import was running: it stops between two items, commits what it sealed and answers with `cancelled: true`. `close` and `quit` cancel it too. Importing again goes on where it stopped |

### Exporting and importing other formats

The desktop only. Imports and exports together run one at a time (`failed`
otherwise); `import_cancel`, `export_cancel` and `eagle_cancel` are the same
switch. Paths must be chosen (§11.4).

| cmd | request | result |
|---|---|---|
| `export_probe` | `format`: `eagle`\|`folder`\|`archive`\|`archive_plain`, `include_deleted?`, `passwords?: {folder id: password}` | `{items, bytes, folders, trashed, locked_closed, unlocked: [name…], locked: [{id, name}], wrong_password: [id…], missing, clips, boards, multi_folder, multi_extra_bytes}`: what `export_library` would write; `locked` = the locked folders closed here that a password can open now (`eagle`/`folder` only), `wrong_password` = the ids in `passwords` whose password is wrong (checked without opening anything); `clips` and `boards` are left out of `eagle` and `folder` and not in their `items` |
| `export_library` | `format`, `dir` (a folder the person chose), `include_deleted?` (eagle: the trash as Eagle's deleted items), `passwords?: {folder id: password}` (`eagle`/`folder`: closed locked folders opened for this export only and closed again after it), `archive_password` and `archive_password2` (`archive`: the archive's own new password, twice, 8 characters or more; not the scrapbook's) | once it ends: `{format, path, items, files, bytes, skipped_locked, skipped_clips, skipped_boards, skipped_missing, failed, unlocked, wrong_password: [name…], cancelled, stopped, seconds}`. Written under a `.part` name and renamed when complete (the archive: also verified); stopped or failed: nothing is kept and `path` is "". Events `export {phase: "items"\|"verify"\|"done", done, total, bytes}`. `eagle` and `folder` write plaintext (the window warns first); `archive_plain` (`<name> <date> (plain).gleanash`) has no password and is no less plain; `archive` (`<name> <date>.gleanash`) opens only with its own password and neither carries a room key |
| `export_cancel` | – | `true` if a job was running |
| `folder_probe` | `path` | `{name, files, bytes, folders, exts, other, other_files, other_bytes, hidden, links, already}` |
| `folder_import` | `path`, `all_files?` | the shape of `eagle_import`'s result (failures by relative path); events `import`. The folder becomes a top folder with its tree below; hidden and system entries, links and junctions are skipped; only read |
| `archive_head` | `path` | `{kind: "encrypted"\|"plain"\|"legacy", lib, same_library, bytes}`: what kind of archive it is, before any password (`plain`: none is asked for; `legacy`: the first format, the scrapbook's password). Not an archive: `bad_request` |
| `archive_probe` | `path`, `password?` | `{kind, lib, same_library, name, items, trashed, folders, locked: [{id, name}], locked_items, bytes, already}` (only the archive's documents are read). `wrong_password`; a damaged or cut archive `bad_request` |
| `archive_import` | `path`, `password?`, `include_deleted?`, `passwords?: {folder id: password}` | the shape of `eagle_import`'s result plus `locked_closed: [name…]`, `wrong_password: [name…]`; `protected` lists the locked folders that came in as ordinary folders. The items come in as new items, sealed again under this library's keys; events `import` (first `phase: "extract"`) |
| `archive_open` | `path`, `password?`, `dir` (empty or new), `new_password?` | as `new_library_from_backup`: a new scrapbook is made from the archive in `dir` and opened (`{name, made}`); the one that was open is closed. The ids of the items are kept (a plain archive's originals are sealed under new file keys); a new library id, a new device, a new member. `new_password` is the new scrapbook's; without one the archive's `password` (a plain archive has none: `bad_request`). `wrong_password` writes nothing. No library needs to be open |
| `import_cancel` | – | `true` if a job was running |

### The app's own update (docs/DESKTOP_UPDATE.md §4)

The desktop only (`src/update.rs`, `src/update_swap.rs`). The backend fetches the signed manifest now and then, checks it, and
downloads the new exe next to the running one (`<exe>.new`); when the person asks (`update_apply`) it swaps the exe in and restarts, and
a watcher process puts the old exe back if the new one does not come up. It shows nothing by itself (the page does, from this status). A build without the update values (`GLEANASH_RELEASE_SEQ`,
`GLEANASH_UPDATE_URL`, and a key and a host in `packaging/update-keys.json`) answers `state: "off"` and never
asks the network or writes a file.

| cmd | request | result |
|---|---|---|
| `update_status` | – | the status object below |
| `update_check` | – | "Check now", whatever `update_auto` says: the status at once (`state: "checking"` when a check was started; the current state when one already runs, or `off`). The check and a download run in the background and end in `update` events |
| `update_set_auto` | `auto` (bool) | the status. Stores `update_auto` (same as `set_settings {update_auto}`); off: no automatic check and no download, "check now" still works |
| `update_apply` | `force?` (bool, default `false`) | **"Update now"**: swap the downloaded exe in and restart; answers the status at once (`applying`, or `waiting`). Allowed when `state` is `ready`, or `error` with `new` set (a swap that failed: "try again"), or `waiting` (to add `force`). Otherwise `not_ready`. See "Applying" below |
| `update_ack` | – | the status. The page showed the `updated` / `rolled_back` notice of the status: it is cleared (kept until then, also across restarts) |

The status (also the `update` event's `status`):

```json
{"state": "off|idle|checking|downloading|ready|waiting|applying|download_page|up_to_date|error",
 "current": {"version": "0.1.0", "seq": 11},
 "auto": true,
 "last_check": 1796428800, "last_ok": 1796428800,
 "frozen": false,
 "error": null,
 "new": {"version": "0.12.0", "seq": 12, "notes": {"en": "…", "ko": "…"}, "size": 21000000, "urgent": false},
 "progress": {"done": 123456, "total": 21000000},
 "skipped_seq": null,
 "waiting": null,
 "updated": null,
 "rolled_back": null}
```

- `state`: `off` this build cannot update; `idle` nothing checked yet; `checking`; `downloading` (`new` and `progress` set);
  **`ready`**: a downloaded and verified `<exe>.new` waits (`new` set; this is what the band shows, and it stays `ready` while a later check runs
  or fails; only `downloading` replaces it); `download_page`: a newer release exists but cannot be downloaded here (the exe's folder cannot be
  written, or has too little space): `new` is set, the page offers the download page; `up_to_date`; `error`: the last check failed and no file waits
  (`error` is the code), or `update_apply` failed (`error` is `swap_failed` or `hash_mismatch`; with `swap_failed` the file still waits, `new` is set and
  "try again" is `update_apply`). **`waiting`** and **`applying`** are the two states of `update_apply` (`new` set): `waiting`: something the person started
  (an import, an export, a backup or a restore) still runs, so nothing is changed yet; `waiting` is an object `{cancellable: bool}` (below); `applying`: the exe is
  being swapped and the program ends within a few seconds (the page shows "updating…" and expects the connection to go).
- `current`: this exe's version (the desktop crate's) and release number. `last_check`, `last_ok`: Unix seconds, `null` before the first;
  `last_check` is when the last check started (successful or not), `last_ok` when a valid manifest was last read.
- `frozen`: the last valid manifest is older than 180 days (§1-2): the settings line says "update information is old". Never blocks.
- `error`: `null`, or the last check's or apply's failure, kept beside any state: `network` (manifest not fetched), `malformed` (not a manifest, too large, a field),
  `unsupported_format`, `bad_signature`, `key_revoked`, `wrong_platform`, `wrong_channel`, `host_not_allowed`,
  `stale_replay` (an older manifest than one already seen: a smaller `seq`, or the same `seq` issued earlier; refused, and it changes nothing: a waiting file stays),
  `hash_mismatch` (size or SHA-256 of the exe differs, at the download: the partial file is deleted, three in a row rest that release a day; or just before the swap: `.new` is
  deleted and the release can be downloaded again), `download_failed` (the connection broke off or the exe is not there), `io`, `state_io` (`update-state.json` is there but
  could not be read, or what a manifest taught could not be written to it: no manifest is judged and nothing is downloaded until it can; the file is never
  written over while it cannot be read), and, of `update_apply`:
  `swap_failed` (the names could not be changed, or the watcher not started: nothing was changed, the old version goes on).
  A check that finds nothing new is not an error (`up_to_date`).
- `new.notes`: by language code (`ko`, `en`, `ja`, `zh`; `default` for an untagged text): use the current language, then `en`, then `default`.
  `new.urgent`: this exe's `seq` is below the manifest's `min_seq` (§5-4): the band cannot be closed.
- `skipped_seq`: a newer release the check left alone on purpose (it failed to start before, or it rests after repeated bad downloads). `up_to_date` is shown.
- `waiting`: `null`, or `{"cancellable": bool}` while `state` is `waiting`: `true` when some of what runs can be cancelled (an import or export: `update_apply {force: true}` does that);
  `false` when only a backup or restore runs, which cannot be cancelled: the apply goes on waiting even with `force`, and the page should not offer "update now" again.
- `updated`: `null`, or `{"from": "0.1.0", "to": "0.12.0", "notes": {…as `new.notes`}}` once after a swap went well ("updated to 0.12.0"): set by the new exe when its library is open and
  its first screen (or the tray) is there; stays until `update_ack`.
- `rolled_back`: `null`, or `{"version": "0.12.0", "seq": 12, "reason": "timeout|died|restored"}`: the release `version` did not come up and the previous version is running again
  ("went back to the previous version"); `timeout`: no "well" within 90 s, `died`: the new process ended, `restored`: the old exe was found running although the record said "swapped". The release is in
  `failed_seqs` and is not downloaded again. Stays until `update_ack`.

Event `update {status}` (the object above): whenever it changes (a check starts, the download progresses at most every 250 ms, a state ends, the
setting changes). When the window opens, ask `update_status` once.

Schedule (§4-1): the first check 1 to 3 minutes after start, then every 6 hours, and when the window is shown again (`Control::update_window_shown`,
called by the tray and second-start paths) if the last check is older than an hour. Only with `update_auto` on. One `GET` of the manifest and, for a
newer release for this profile (`rollout`), one of the exe; nothing that names the device, the library or the installation is sent.

### Applying (`update_apply`; docs/DESKTOP_UPDATE.md §3 B, §4-4)

1. Asked in state `ready` (or `error` with `new`): if the person's jobs run (an import, an export, `archive_open`, a backup, a restore: the same one-at-a-time
   switch `import_cancel` uses, plus a counter for backup and restore) the state is `waiting` and the apply continues by itself when they end; otherwise `applying`.
   A second `update_apply {force: true}` while `waiting` cancels what can be cancelled (what `import_cancel` cancels; a backup or restore it cannot) and goes on
   when the rest has ended. Scheduled backups and syncing are not "started by the person" and do not make it wait (the close below flushes them).
2. `applying`: (a) `<exe>.new` is hashed again (size and SHA-256 of `staged`); a difference drops it (`hash_mismatch`). (b) `<exe>` is renamed to `<exe>.old`, then `<exe>.new` to `<exe>`
   (a running exe can be renamed); if the second fails the first is undone: nothing changes, state `error`, `error: "swap_failed"`, `new` still set, the old version goes on with its library
   open. (c) `staged` is cleared and `swap` (below) written; `<exe>.old --update-watch <pid> [--background]` is started (if that fails, (b) is undone, `swap_failed`). `--background`:
   the window was hidden. (d) The program then does what every exit does (`Control::shutdown`: stop sync, close the library, mark it cleanly closed, so the device id stays) and ends.
   The library is closed **after** the renames on purpose: a rename that fails must leave the open library as it is.
3. The watcher (`--update-watch`, handled first in `main`, before Tauri, the single-instance check and the profile) waits for that process to end, starts `<exe> --after-update [--background]`
   and waits for phase `healthy` in `update-state.json`. The new program writes it when the library is open (or none was to open, or it needs a password) **and** its first screen was drawn
   (the page's `ready` call) or, started in the tray, the tray exists. Within 90 s (`GLEANASH_UPDATE_WATCH_SECS`, 1 to 3600, shortens it for tests) or the new process ending first: the watcher
   ends the new process, records the failure (`failed_seqs` gets the `seq`, `rolled_back` is set, phase `rolled_back`), renames `<exe>` to `<exe>.bad` and `<exe>.old` back to `<exe>`
   and starts the previous version (with `--background` when it was). Its note is `update-watch.log` in the profile folder (the last watch).
4. The first start after `healthy` (or after `rolled_back`) deletes `.old` and `.bad` and the `swap` record (`update_swap::reconcile`, at `Updater::new`); a stale `.new.part`
   (no write for 10 minutes) goes too. This is also how a watcher that died is cleaned up. The Run entry (`"<exe>" --background`) is never changed by any of this: the path stays.

The swap's `update-state.json` fields (`Swap`, `Updated`, `RolledBack` in `src/update.rs`):

| field | |
|---|---|
| `swap` | `null`, or `{seq, to_version, notes, from_seq, from_version, phase: "swapped"\|"healthy"\|"rolled_back", at, reason?}`: written after the renames and before the watcher starts |
| `updated` | `null`, or `{from, to, notes}`: what the status shows until `update_ack` |
| `rolled_back` | `null`, or `{version, seq, reason}`: likewise |

Process arguments (never typed by a person): `--update-watch <pid> [--background]` (the program run as `<exe>.old`; ends with exit code 0 well, 1 rolled back, 3 rolling back failed) and
`--after-update [--background]` (the new exe, started by the watcher).

Test mode only (`GLEANASH_TEST_CONTROL=1` and `GLEANASH_APPDATA`): `GLEANASH_TEST_SEQ=<n>` stands in for the build's release number and turns the swap on without keys or an address
(nothing is ever fetched); `GLEANASH_TEST_NO_HEALTHY=1` stops the new program's "well" (to see the 90 s run out). `desktop-tauri/tools/update-swap.mjs` drives the whole chain.

Files (all in the running exe's folder, so a rename stays on one drive; `<exe>` is the running exe's file name, `gleanash.exe` in a release):
`<exe>.new.part` while downloading (deleted on any failure, never resumed), `<exe>.new` when complete and checked. Only one `.new` is kept (a newer
`seq` replaces it); `rollout: 0` of the same `seq` deletes it. `update-state.json` (app data folder), written atomically; the crate's `State`
(`format`, `max_seq`, `revoked`, `failed_seqs`, `profile_random`) plus, next to them (`gleanash::update::StateFile`; unknown fields are kept when it is rewritten):

| field | |
|---|---|
| `staged` | `null`, or the downloaded and verified file: `{seq, version, size, sha256, notes, min_seq?, prev_max_seq, downloaded_at}`. `update_apply` hashes `<exe>.new` again against `sha256`/`size` before swapping, and clears `staged` when the names are swapped (or drops it on a mismatch). `prev_max_seq`: `max_seq` before this download; giving the file up unused sets `max_seq` back to it so the release can come again |
| `hash_fails` | `null`, or `{seq, count}`: downloads of that release that failed the size/hash check in a row |
| `rest` | `null`, or `{seq, until}`: not tried again until Unix second `until` |
| `last_check`, `last_ok` | Unix seconds, as in the status |
| `frozen` | bool, as in the status |

`max_seq` is raised only after the file is complete and checked. `failed_seqs` (a release whose start failed, set by the watcher with `State::mark_failed`) stops
automatic downloads of that `seq`. At start a recorded `staged` whose file is missing or of another size is dropped (and `max_seq` given back); one whose `seq` is not above this
exe's own `seq` (the update was applied) is cleared and its `.new` deleted.

`gleanash.exe --check-update <manifest address>` (no window, no profile, no state file): fetches the manifest, checks signature, platform, channel,
age and host, then downloads the exe it names into a hash only (nothing kept) and compares size and SHA-256. Prints one `ok  `/`FAIL` line per check;
exit 0 all passed, 1 something failed, 2 this build has no update keys, 64 no address. The release exe has no console: it writes to the console of the
shell that started it, which a PowerShell prompt does not wait for; pipe it (`gleanash.exe --check-update <url> | Out-Host`) to see all of it.

## 6. Previews and originals as streams

Bytes never go through JSON. The Rust API (the Tauri shell's `gl://`
protocol maps onto it, §11.2):

```rust
let chunk = control.stream(id, Which::Original, Some((start, Some(end_inclusive))))?;
// chunk.bytes(): bytes start..end of chunk.total, chunk.mime, chunk.partial() → 206
let blob = control.blob(id, Which::Preview)?;   // a preview: decrypted in memory; an original: opened, not decrypted
```

- **Decrypted on demand, in memory only.** A file is read from the library
  folder, opened with its item's file key inside Rust; a range of an
  original decrypts only the 64 KiB segments covering it (docs/FILE_FORMAT.md),
  a preview is decrypted whole (one segment). Nothing is written to disk in plaintext (measured:
  custom-protocol answers do not reach WebView2's disk cache).
- **Ranges** follow HTTP: `(start, None)` to the end, `(start, Some(end))`
  inclusive. One answer carries at most `MAX_CHUNK` (2 MiB, 32 segments); the client asks
  for the next piece. A start at or past the end is `range` (416).
- **Bounded memory.** Previews are not cached (decrypting one takes ~0.3 ms).
  Originals are kept **opened, not decrypted**: up to 8 opened files (a file
  handle and the last segment read, 64 KiB, each), so seeking through a 2 GB
  video holds a few segments plus the answers in flight (measured: PERF_NOTES,
  "Segmented files"). A file still in the legacy one-message format is
  decrypted whole when opened and counts its full size against
  `ORIGINAL_CACHE` (512 MB; one larger file is kept alone). One original is
  opened at a time; a changed or removed item, or a file that arrived again,
  drops its opened copy. A segment that does not open fails the request
  (`failed`) and the file is put aside and fetched again (A3); nothing of
  that segment is returned.
- **Not here.** A preview not on this computer is asked from the connected
  devices (event `preview_remote`, later `blob {id}`), and the call answers
  `not_here`. An original not here answers `not_here` with where it is;
  `fetch_original` brings it (events `original_wait`), then stream it.
- **Arriving.** An original not here that is being received can be streamed
  from its front while it arrives: a range answers with the bytes whose
  segments passed their tags (a range that reaches past them is answered short,
  one that starts past them `not_yet`; the whole-file form `not_yet` too).
  Nothing of a segment that did not open is returned, nothing is cached, and
  the part is never put aside or fetched again from here. Once the original is
  in place the same request reads the placed file.
  Over the `gl://` protocol (§11.2) the `not_yet` of a range is not an error
  the page sees: the request is **held** until the bytes are there.

## 7. Events

| ev | fields | when |
|---|---|---|
| `library` | `rev, full, items, removed, replaced, name, folders` | every change (local commits, remote deltas, folder opened or closed, rename) |
| `sync` | `status: {running, relay, role, peers: [{device, name, kind, role, direct, sync}], local_only (count), sole_archive, transfers: [{id, name, original, out, device, done, total}], wanted, parked, error, diverged, syncing, removed_by, outvoted, waiting, lost_branch, unknown, rekeying, originals_missing: {count, bytes, partial, locked, locked_receiving}, only_here, relay_cap, relay_resting}` | the engine's status changed. `only_here`: on a `cache`, what no archive has yet as far as it knows: `{ids, originals, bytes, oldest, edits, addresses, writes, blocked: {n, bytes}, recheck}` (`ids`: the records whose original is only here, `originals` how many, `bytes` of the sealed files, `oldest` when the first was added in ms; `edits`: other items added or changed here, `addresses` those of them whose file is still to be downloaded; `writes`: other changes such as deletes and folders; `blocked`: of `ids`, those too big for the relay with no direct path to an archive now; `recheck`: a device was disconnected and no archive has said again what it holds, so the counts are an upper bound). `null` on an archive, and on a cache until an engine has run. `relay_resting`: `true` while the engine leaves the main relay alone for an hour because that relay said "another running copy holds this device id" more often than the engine rotates for (3 an hour); the settings screen then says "다른 곳에서 이 기기로 연결되어 있어 잠시 이 릴레이를 쓰지 않습니다" (the same text as Gleanash Go). Also in `sync_status`. `relay_cap`: `null`, or `{code: 4008 | 4030, at (ms)}` as in `settings`; the page toasts the reason once per episode. `originals_missing`: the originals not on this device yet (live items whose record is readable here and has a file, but whose file is not stored: the same set as `missing_originals`); `bytes` is the sum of their plaintext sizes from the records, not the sealed size. It is also filled while the engine is not running, and drops as files arrive (every arrival publishes the status). `partial`: how much of `bytes` has already arrived, in downloads still under way (the checked front of each part file, at most the item's size). `locked`: records not readable here (a closed locked folder) whose original file is not stored; an upper bound, since a record that cannot be read may have no original at all (a link, a board), and no size is known. `locked_receiving`: the original of one of those is arriving. Example: `{"count": 1200, "bytes": 8589934592, "partial": 104857600, "locked": 268, "locked_receiving": true}` |
| `notice` | `text` | something to tell once (a folder lifted, password changed elsewhere …) |
| `changed` | `ok, text` | a change the window started finished |
| `blob` | `id` | a preview or original arrived, or a damaged one was dropped: read it again |
| `preview_remote` | `id` | a preview was asked from the connected devices |
| `original_wait` | `id, text`, `partial` (only when true) | an original on its way (progress text). `partial: true`: its front can already be streamed from `/o/<id>` (the download published its total, §6 "Arriving"); the viewer then sets a video's `src` without waiting for the end. Only the `fetch_original` call sets it |
| `progress` | `text` | a long job's progress; `""` = done |
| `pair_code`, `pair_done`, `pair_failed` | see `pair_offer` | |
| `opened` | `name` | owned: a library was opened |
| `closed` | – | the library was closed |
| `update` | `status` (see "The app's own update") | the update status changed |
| `plain_copies` | `n, pending, foreign` | the decrypted temp copies changed (one made, removed, put off or retried; `n` and `pending` leave out copies only made ahead of a drag or in a drag that has not ended, the `prepared` ones of `plain_copies`): `n` copies of the app, `pending` of them kept because another app has the file open (tried again every minute), `foreign` files that another app saved beside them (kept, never deleted by the app) |
| `import` | `phase` (`folders`, `items`, `done`), `done, total` (Eagle item folders), `added, merged, skipped, failed` | an `eagle_import` going on; at most every 150 ms and at each change of phase |
| `restore` | `phase` (`backup`, `records`, `originals`, `previews`, `done`), `done`, `total` | a `restore_to` or `fill_originals` going on; at most every 150 ms and at each change of phase |

## 8. Security notes

The webview is untrusted relative to keys:

- **No key material leaves.** Items lose `fk` before they are serialized
  (`file: true` says there is one); folders carry `locked`/`open`, not their
  lock parameters; no command returns the library key, a folder key, a key
  bundle, the remembered DPAPI blob, a device identity or a password.
  `control_tests.rs` checks that the file key appears in no answer.
- **Secrets only go in:** `open`, `create`, `join`, `password` (library
  password), `lock`, `unlock`, `old_key` (folder passwords). They are used and
  dropped; none is stored by the dispatcher.
- **Plaintext stays in memory** (§6), except for the three commands the user
  asks to write files (`copy`, `export`, `open_external`).
- **Paths from the client** (`add`, `upload`, `export`, `open`, `create`,
  `join`, `disk_free`, `eagle_probe`, `eagle_import`, `set_backup`, `backup_probe`, `new_library_from_backup`, `move_to_new_library`) are used as given: the shell must only pass paths the user chose
  (file dialog, drop), never a path the page made up. Item ids that name
  folders on disk are checked (`gleanash_store::valid_id`).
- The stdin transport is only active with `GLEANASH_TEST_CONTROL=1` *and* a
  separate profile (`GLEANASH_APPDATA`); a normal installation never reads
  its standard input.

## 9. Checklist: every job of the window → command

Desktop actions and the corresponding dispatcher commands.

| `backend::Job` | command |
|---|---|
| `Library`, `Rev` | `refresh` (and the `library` events) |
| `Thumb(id)` | stream `Which::Preview` (`not_here` → `preview_remote` / `blob`) |
| `Original(id)` | `fetch_original` + stream `Which::Original` |
| `Patch(id, patch)` | `patch` (element form: `edit`) |
| `Batch(req, msg)` | `batch` (element form: `edit`) |
| `CreateFolder(name, parent)` | `folder` |
| `UpdateFolder(id, req)` | `update_folder` |
| `DeleteFolder(id)` | `delete_folder` |
| `EmptyTrash` | `empty_trash` |
| `RenameLibrary(name)` | `rename_library` |
| `Upload(paths, folder)` | `upload` (one file: `add`) |
| `ImportUrl(url, folder)` | `import_url` (address only: `address`) |
| `Copy(items)` | `copy` |
| `PasteImage(w, h, rgba, source, folder)` | `paste_image` (from the OS clipboard: `paste`) |
| `WebDrop {files, url, src, folder}` | `web_drop` |
| `Export(items, dir)` | `export` |
| `OpenOriginal(item)` | `open_external` |
| `LockFolder(id, pw)` | `lock` |
| `UnlockFolder(id, pw)` | `unlock` |
| `Relock(id)` | `relock` |
| `RemoveLock(id)` | `remove_lock` |
| `OpenOldKey(kid, pw)` | `old_key` |
| `ChangePassword(old, new)` | `password` |
| `RenameDevice(name)` | `rename_device` |
| `CompareAgain` | `compare_again` |
| `Tidy(id)` | `tidy` |

And what the window does without a job:

| window action | command |
|---|---|
| open / create / join a library, close it, quit | `open`, `create`, `join`, `close`, `quit` |
| Ctrl+V, drop files | `paste`, `upload` |
| "기기 추가" (code, QR, countdown) | `pair_offer`, `pair_cancel`, events `pair_*` |
| device list (names, roles, connection, who added whom) | `devices`, `rename_device` |
| sync settings dialog, "open automatically on this Windows account", language, tray switches | `settings`, `set_settings` |
| sync line, tray status, transfers | `sync_status`, event `sync` |
| disconnect, reconnect, "not me", wipe this device's data | `disconnect`, `repair`, `keep_branch`, `contest_answer`, `wipe`, `members`, `member_state` |
| 이 PC에서 Gleanash 지우기 (settings) | `erase_info`, `erase` |
| sidebar counts, filter menus, tag page, inspector totals | `counts`, `list` |
| old-password notice, unreadable records, hidden count | `info` |
| inspector of one item (where the original is, files here) | `item`, `blob_info` |

## 10. Versioning

`VERSION` is 1. Adding a command, an optional field or an event is
compatible; changing a field's meaning or removing one is a new version.
Clients send `v`; a dispatcher refuses another version with `version`.

## 11. The Tauri shell: transport, protocol, window

`desktop-tauri/` (Cargo binary `gleanash-desktop`, packaged as `gleanash.exe`):
an owned dispatcher (`sync: true, dpapi: true`, the app's profile) behind a
WebView2 window. Everything below is what the web UI's adapter calls; `desktop-tauri/dev/dev.js` is a working client of all of it.

### 11.1 Commands and events (the page's whole API)

With `withGlobalTauri` the page has `window.__TAURI__`:

```js
// One envelope (§2) as UTF-8 bytes in, the answer as an ArrayBuffer out.
const buf = await __TAURI__.core.invoke("gl", new TextEncoder().encode(JSON.stringify({v: 1, id: 7, cmd: "list", offset: 0, limit: 1000})));
const answer = JSON.parse(new TextDecoder().decode(buf));   // {v, id, ok, result | code, error}

__TAURI__.event.listen("gl:event", (e) => e.payload);       // §7 events, {v: 1, ev: "library", …}
__TAURI__.event.listen("gl:shell", (e) => e.payload);       // {kind: "drag", on, paths, web} | {kind: "drop", paths, files, x, y} | {kind: "drop", web: {token, count, names, url, src}, x, y} | {kind: "window", maximized, minimized, focused, on_top, board, click_through, opacity}
await __TAURI__.core.invoke("shell", {op: "toggle_maximize", args: null});
```

| invoke | |
|---|---|
| `gl` | the envelope as raw bytes (a JSON object is accepted too) → the answer as raw bytes. **The path to use.** Runs on a blocking thread, never the UI thread |
| `gl_json` | `{req: envelope}` → the answer object through Tauri's JSON path (same speed, kept for comparison) |
| `shell` | `{op, args}`, below |

The dispatcher's commands are §5 unchanged, with three differences: `quit`
answers and then the program exits cleanly; `settings` answers `autostart` as
the Windows `Gleanash` Run entry. `set_settings {autostart}` updates it.

| `shell` op | args | |
|---|---|---|
| `info` | – | `{proto: "http://gl.localhost", app, version, page, windows_made, invoke: "gl", events}` |
| `ready` | – | the page drew its first frame (call after two `requestAnimationFrame`s; timing mark) |
| `minimize`, `toggle_maximize`, `close` | – | caption buttons; `close` = to the tray (or quit, §11.3). `close` answers `{plain_left}`: the `open` and `drag` decrypted temp copies are removed when the window closes to the tray, the `copy` ones stay for the clipboard, `plain_left` = those another app has open (`null`: the app quits instead) |
| `drag` | – | call on `mousedown` in the caption area (the system move loop: Aero Snap to edges and corners); on `e.detail === 2` call `toggle_maximize` instead |
| `on_top` | `{on}` | always on top; returns the window state. The library and the mood board each remember their own (`on_top`, `board_on_top` in `desktop-beta.json`; which one is set depends on board mode) |
| `window` | – | `{maximized, minimized, focused, on_top, board, click_through, opacity}` |
| `board_mode` | `{on}` | the page opened or closed a mood board: the window takes that mode's "always on top"; leaving ends click-through. Never saved: a new window, `ready` of a page loaded again and the next start are outside it. Returns the window state |
| `click_through` | `{on}` | the window ignores the pointer (`set_ignore_cursor_events`). `on: true` only in board mode (else an error). While on, the tray's "클릭 통과 끄기" is enabled and the tray icon shows even with the background switch off. Returns the window state; a change also sends the `window` shell event |
| `opacity` | `{value}` | the window drawn with that opacity, 0.2–1 (clamped; Win32 layered alpha). Below 1 only in board mode (else an error); leaving board mode makes it 1. Returns the window state |
| `cancel` | `{tags: []}` | answer queued and held protocol requests with these `?c=` tags at once (204, §11.2); the ranges those playbacks fetched ahead into memory are dropped too |
| `prepare_drag` | `{ids}` | decrypt the originals to the temp folder (on `pointerdown`); the copies this makes are removed after 30 s when no `drag_out` follows. **macOS: nothing is decrypted** (file promises, `desktop-tauri/src/macdrag.rs`): it answers how many files the drag will hand over |
| `drag_watch` | `{ids, now?}` | `now: true` (the grid past 8 px, the viewer's picture, the inspector's preview): run the drag out of `ids` now, unless one runs. Without `now` (the board, whose drag moves elements inside the window): the shell watches the real pointer (`GetCursorPos` against the window's rectangle, the primary button on the hardware, every 15 ms) and runs it when the pointer leaves the window with the button down; the watch ends when the button is released, and a later `drag_watch` replaces it. Events: `gl:shell {kind: "drag_out", state: "started"}` as the system drag begins (the page ends its own drag), `{kind: "own_drag", x, y}` while it is over the window (the window's own drop target's `DragOver`, `win::drop_target`; physical pixels; `x: null` when it left), then `{kind: "drag_out", state: "end", result \| error, n, x?, y?, target, kept}` with `drag_out`'s result; `"inside"` carries where it was dropped, in CSS pixels. `target`: `"shell"` (Explorer's folder windows and the desktop) or `"app"` (any other program that may keep referencing the file) for a Windows drop on another program, `null` otherwise (inside, cancelled, error, macOS). `kept`: how many files were kept in the keep folder (0 unless `target` is `"app"` and `drag_keep_dir` is set). The page shows its notice when `target == "app" && kept == 0` |
| `drag_trace` | `{line}` | a line of the page's own for the drag trace (`GLEANASH_DRAG_TRACE=1`); at most 120 characters, no names |
| `drag_out` | `{ids}` | start the OS drag of those files (once the pointer left the window with the button down) → `"copy"` / `"inside"` (dropped on this window itself, or a window of its own: not an export) / `"none"` / `"released"` (the primary button was already up when the files were ready: the OS drag is not started, since it would drop at once wherever the pointer is); `"inside"`, `"none"`, `"released"` (or an error) removes that drag's copies at once, `"copy"` leaves them to the 15-minute rule (a drop on another app with `drag_keep_dir` set keeps them: out of the ledger, left on disk). A link item goes as an internet shortcut `<name>.url` holding its address alone (only a web address the shell may get, as the export's). **macOS**: an `NSDraggingSession` of `NSFilePromiseProvider`s: the receiver chooses the folder and the app writes the plain original there under its name (no `drag` copy; a name that is taken gets `name 2.ext`); a link is a `<name>.webloc` promise that also carries `public.url`; the picture under the pointer is each item's preview (three piled, the system adds the count); dropped on this window itself it is `"inside"` (the page's own drop, with where); the events (`started`, `own_drag`, `end`) are the same as on Windows |
| `pick_folder`, `pick_files` | `{title, filter?}` | native dialog; the chosen paths are granted (§11.4) and returned. `filter` (`pick_files`): `{name, exts: ["gleanash"]}` |
| `reveal_path` | `{path}` | Explorer shows `path` (an export's result) selected; only a granted path or inside one |
| `stats` | – | protocol requests served / cancelled / queued, original cache bytes |
| `quit` | – | exit cleanly |
| `web_drop` | `{token, folder?}` | add the browser's picture the window got as `{kind: "drop", web: {token, …}}` (§11.5): the shell takes the bytes it kept under `token` (once, within 60 s) and calls the dispatcher's `web_drop` command of §5 "Adding" with them (`Control::web_drop(files, url, src, folder)`; the same name, two things: this one is the page's `shell` op that names a token, that one is the dispatcher's command that carries the bytes and is not on the page's path). Answers an envelope's shape like a `gl` call: `{ok: true, result: {message, ids?}}` or `{ok: false, code, error}`; `not_found` when the token is unknown, used or older than 60 s. Runs on a blocking thread (seconds per file; with no bytes, a download) |
| `open_url` | `{url}` | the default browser opens `url`; `https://` addresses only (the update's download page, docs/DESKTOP_UPDATE.md §4-3). A test run only records it as a `open_url` mark |
| `mark`, `marks`, `test_drop`, `test_drag`, `test_web_drop`, `test_drop_targets`, `test_grant`, `test_drag_drop`, `test_tray_notice`, `test_balloon_click`, `test_tray_menu`, `test_hwnd`, `mem`, `time_call` | | measurements and tests (all but `mark`/`marks`: test mode only). `test_balloon_click`: the message Windows sends when a tray notification is clicked (the tray notice "new version" opens the window) → `{hwnd, posted}`; the control channel (stdin) takes the same command for a run without a window. `test_drag {on, paths, web?}`: what files dragged over the window send the page; `test_web_drop {name, bytes_b64, url?, src?, x?, y?}`: a browser's picture dropped on the window without the OS drag: it makes the same `{kind: "drop", web: {…}}` event and token as a real drop (the bytes are kept in the shell) and answers that `web` object, so a test goes on with `web_drop {token}`; no `bytes_b64` (an empty string) is a drop of an address alone; `test_drop_targets` (Windows): how many windows of the webview carry the shell's drop target (`{kind: "drop"}` of a real drag needs one at least; also the `drop_targets` mark at window start); `test_drag_drop {ids, dir?}` (macOS: the drag's file promises are put on a private pasteboard and asked for their files into `dir`, a new temp folder when none: `{dir, files: [{path, types, url}…]}`; Windows: the `drag` copies of `ids` counted as dropped, `null`); `test_grant {paths}`: those paths as if picked in a dialog (the Eagle import's end-to-end check); `test_tray_notice`: the tray notice once more → `{hwnd, shown}`; `test_space {dir, bytes}`: the store's virtual disk (`gleanash_store::space::limit`): at most `bytes` more written under `dir`, `bytes: null` lifts it (the out-of-space and read-only screens' end-to-end check); `test_tray_menu {id}`: that item of the tray menu as if chosen (`""`: none) → `{click_off_enabled}`; `test_hwnd`: the window's handle, for Win32 reads from outside (`tools/e2e-board.mjs`) |

### 11.2 The `gl://` protocol

On Windows the page reaches it as `http://gl.localhost/…` (`gl://localhost/…`
elsewhere). Every answer: `Cache-Control: no-store`, `X-Content-Type-Options:
nosniff`, `Access-Control-Allow-Origin: http://tauri.localhost`, a sandboxing
CSP. Errors carry `X-Hm-Code` and the §2 error JSON.

| request | answer |
|---|---|
| `GET /p/<id>` | the decrypted preview (`image/jpeg` / `image/png`); 404 `not_here`: the preview was asked from other devices, read again on the `blob` event |
| `GET /o/<id>` | the decrypted original with the item's MIME type; `Range: bytes=a-b`, `a-` or `-n` → 206 + `Content-Range` (at most `MAX_CHUNK`, 2 MiB, per answer, decrypted from the covering segments only; the media stack asks for the next piece); past the end → 416 `bytes */total`; 404 `not_here` → `fetch_original` first. One difference from the file: the 4 type bytes of an MV-HEVC `lhvC` box read `free`; for an arriving original, an answer that overlaps its `moov` waits until the whole `moov` reads |
| `HEAD` either | the headers only |
| `GET /o/<id>` of an original still arriving (§6 "Arriving") | a range inside the verified front: 206 with what is there (short when it reaches past the front; `Content-Range` names the real end). A range that starts past the front, and the first request of a file whose header is not verified yet, is **held** (below); for the first kind the range is also asked for from the peers ahead of the download and kept in memory (per `?c=` tag, at most 32 MiB), so the end of a file (`moov`) is answered before the whole file is here. No `Range`: treated as `bytes=0-`, so the first `MAX_CHUNK` waits and is answered 206. Once the original is placed the same URL answers from the placed file |
| held request | the request leaves its worker (the 4 workers keep serving previews) and waits in a list of at most `MAX_PENDING` (32). When the download publishes a change (more verified bytes, a new generation, the original placed) it is queued again and answered as above; it is also tried again every 2 s whatever was published. `?c=<tag>` cancel, a destroyed webview and a stopped pool answer it **204** `X-Hm-Code: cancelled`. Nothing is sent while held |
| `503` `X-Hm-Code: not_yet` + `Retry-After: 1` | a range that cannot be held: the 33rd held request, or nothing publishes to wait on. Body: the §2 error JSON with `generation` |
| `409` `X-Hm-Code: part_changed` | the partial file was discarded or restarted (another sender, a failed whole-file check) and the original is not in place: this URL's bytes are gone. Body: the error JSON with the new `generation`. Asking again opens the new download (or the placed file) |
| `POST /ipc` | the envelope as the body (send `Content-Type: text/plain`: no preflight) → the answer; the same as `invoke("gl")`. Only with `Origin: http://tauri.localhost`: any other origin, or none, gets 403 `forbidden` and the envelope is not read: without a preflight CORS would not stop another site's frame from sending commands |

Use the URL directly in `<img src>` / `<video src>` (do not fetch originals
into Blobs: range requests and memory). Append `?c=<tag>` to requests the
page may abandon (a grid cell scrolled away) and send the tags with `shell
{op: "cancel"}`: WebView2 tells a custom-scheme handler nothing when a
request is dropped, so the page says it. Queued requests are served newest
first by 4 workers; when the webview is destroyed everything still queued or
held is answered without work (a held request, for an original still arriving,
does not keep a worker). One full scroll through 50,000 items served 29,627
previews and cancelled 6,256 before they were decrypted.

Memory: the dispatcher's opened originals (§6: a segment each) plus at most 4
answers in flight (≤ 2 MiB each when ranged; a whole original for an `<img>`
without a range, decrypted segment by segment into the answer).
No plaintext on disk: after a full scroll through 50,000 previews, and after
originals, a video and ranges, the WebView2 profile holds no byte of the
plaintext marker the test files carry (`tools/e2e.mjs`).

### 11.3 Window and lifecycle

Frameless window (`decorations: false`, system shadow and rounded corners,
resize borders); the page draws the caption buttons (46×32, top right) and
calls `shell` ops. Aero Snap by dragging, double-click to maximize and
Win+arrows work; the snap-layout flyout over a maximize button does not (it
needs the system's `HTMAXBUTTON` hit test, which a page-drawn button inside
the webview cannot answer). Tried with real mouse input
(`tools/mouse-check.mjs`): (1) a layered, almost transparent child window of
the shell over the page's maximize button answering `HTMAXBUTTON` (it needs
the manifest's `supportedOS` list, which `desktop-tauri/windows-app-manifest.xml` has): the
pointer and the click reach it (the page draws the hover from `gl:shell
{kind: "caption", hover}`), but Windows shows no flyout; (2) the same child
answering `HTTRANSPARENT` with the app window subclassed to answer
`HTMAXBUTTON`: the hit test falls through to the webview, not the app window —
hover and click are lost. Not robust: off by default, (1) stays as an
experiment behind `GLEANASH_SNAP_SINK=1` (`win::snap_overlay`). What might
still work: WebView2's non-client region support (`app-region` CSS) once the
WebView2 SDK and Tauri expose it, or the visual-hosting (composition) mode
where the app window gets the input itself.

| | |
|---|---|
| close (× / Alt+F4) with a library open and `keep_running` | the window **and its webview are destroyed**; dispatcher, sync, tray stay. WebView2's processes end within 0.3–8 s; the shell ends any still there after 10 s |
| close without a library, or `keep_running` off | quit |
| tray "열기", a click on the tray icon, a second start | the window again (size, place, maximized restored; ~0.5 s to the window, ~0.6 s to first paint) |
| `--background` | tray only (start with Windows); a second start with `--background` does nothing |
| `--demo` | the demo library (`demo`) instead of the last one |
| the first close to the tray (per profile) | a Windows notification from the tray icon, the tray hint ("Gleanash가 계속 실행 중입니다 …"). Tauri's tray has no balloon: the shell calls `Shell_NotifyIconW(NIM_MODIFY, NIF_INFO)` itself on the icon Tauri made (its window from `tray-icon`'s `window_handle`, its id that crate's counter, tried from 1 — Windows refuses a wrong id). No plugin, nothing the page can call. Remembered in `desktop-beta.json` (`tray_hint_shown`) |
| `--quit` (second start), tray "끝내기", `quit`, the session ending (`WM_ENDSESSION` to the shell's own hidden window), the run loop ending | `Control::shutdown`: the library closed and marked clean (the next open keeps the device id). A kill gives the documented recovery: a new device id, nothing lost |

On an explicit Windows quit, the event-loop thread releases Tauri's native
resources after the library closes. The tray-only process can then end even
when the runtime does not emit a final exit event.

### 11.4 What the page may do

The page is untrusted relative to keys: no key, password or bundle leaves
(§8), and Tauri exposes only `gl`, `gl_json`, `shell` and event listening
(`desktop-tauri/capabilities/main.json`; no fs/shell/http/dialog plugin).
Pages are embedded only, under the CSP `default-src 'none'; script-src 'self'
'wasm-unsafe-eval' blob:; style-src 'self' 'unsafe-inline'; img-src and media-src
'self' http://gl.localhost blob: (img also data:); connect-src 'self' ipc +
http://gl.localhost; worker-src 'self' blob:; object-src 'none'; frame-src 'self'
https://www.youtube-nocookie.com https://player.bilibili.com
https://player.vimeo.com https://platform.twitter.com` (`'self'` and `blob:` for the PDF
frame, web/README.md "PDF"; the sites are the embedded players of link items).
On macOS `script-src` names `tauri://localhost` too (`tauri.macos.conf.json`): WebKit does not
match `'self'` to that scheme in a sandboxed frame, and the PDF frame's own script would be refused.
The window navigates only within
`http://tauri.localhost` (macOS: `tauri://localhost`; scheme, host and port exactly; Tauri 2.13 trusts a
page by scheme and domain alone, whatever its port). That rule is about the top frame; a frame is bound by
`frame-src` and its `sandbox`. WebView2 asks it about the top frame only; WKWebView asks about frames and new
windows too, so on macOS and iOS the shell passes on the top frame's alone (`shell/src/webkit.rs`). No new window is ever opened: the address of a
request for one (only a player makes one) goes to the default browser if it is
`https://` and passes the check of `open_url`; a test run records it as an
`open_url` mark. The players are other sites' frames and get no command.
WebView2 runs Tauri's initialization scripts in **every** frame, so such a
frame does have `__TAURI__`, but a command invoked from it is not answered
(the capability is `local` only), and `POST /ipc` takes the app's `Origin`
only. For the same reason `freezePrototype` is off in `tauri.conf.json` (a
frozen `Object.prototype` broke the YouTube and X players); an initialization
script freezes it in the top frame, the app's page, alone (`app.rs`
`FREEZE_PROTOTYPE`). `desktop-tauri/tools/e2e-embed.mjs` checks all of this
on the real sites. On macOS a YouTube link has no player: YouTube refuses one whose page
sends no Referer, and a page of `tauri://localhost` sends none; its link opens in the browser. Paths: `add`, `upload`,
`export`, `open`, `create`, `join`, `disk_free`, `eagle_probe`, `eagle_import`, `set_backup` (`dest`), `backup_probe` (`backup`), `new_library_from_backup` (`backup` and `dir`), `move_to_new_library` (`dir`), `export_library` (`dir`), `folder_probe`, `folder_import`, `archive_head`, `archive_probe`, `archive_import` (`path`), `archive_open` (`path` and `dir`) only accept paths the person chose —
dropped on the window, picked in a `shell` dialog, named on the command line
(`--library`), or (`open`) the last library — and what is inside them;
otherwise `not_chosen`. `set_settings`'s `drag_keep_dir` takes a folder chosen in `pick_folder` or `drag_keep_default`. Remote debugging only in test mode
(`GLEANASH_TEST_CONTROL=1` and a separate profile). WKWebView has no debugging port: a debug build on macOS answers two more
stdin commands in test mode, `test_eval {js}` (→ `{value}`: the script's value in the page as JSON; `null` for a promise or an
exception) and `test_shot {path}` (the page, frames included, as a TIFF file); `desktop-tauri/tools/mac-app.mjs` drives the app with them.

### 11.5 Files in and out

- **The window's own drop target** (`desktop-tauri/src/win/drop_target.rs`). The window is made with Tauri's drop handler off (`disable_drag_drop_handler()`; the window is made in `app.rs`, `tauri.conf.json` has `"windows": []`, so its `dragDropEnabled` has no window to sit on): wry's handler takes `CF_HDROP` only and refuses what a browser drags, a virtual file (`FileGroupDescriptorW` + `FileContents`) with an address and html. The shell does what wry's `DragDropController` does: `SetAllowExternalDrop(false)`, then `RevokeDragDrop` + `RegisterDragDrop` of its own `IDropTarget` on every child window of the webview's container, the targets hold the handler only weakly, and they are revoked on the container's `WM_DESTROY` (before its children go). The data object is read for: file paths (`CF_HDROP`, else the shell item array), virtual files (`FileContents` of each `FileGroupDescriptorW` entry as `HGLOBAL` or `IStream`; one over 256 MB is left out, 1 GB for all of them together; a browser's `.url` shortcut file is no picture and is skipped), the address (`UniformResourceLocatorW`, `http(s)` only) and the picture's own address (the first `<img src>` of `HTML Format`, `clip::img_src`). Taken (cursor: copy): paths; or a virtual file, an address or a picture address. Not taken: a drag that started in the app's own window (an address or `SourceURL` of `gl://`, `http://gl.localhost`, `http://tauri.localhost`, or a `blob:` of them, so the window's own pictures do not come back in as a browser's), text alone. Firefox leaves the picture as a file in the temp folder and names where it came from: one picture file with an address is a web drop whose bytes are read from that file; a document or several files stay a file drop.
- **On macOS** (`desktop-tauri/src/mac_drop.rs`) the same events come from `NSDraggingDestination` methods that replace the four of wry's `WryWebView` (the window is made with `disable_drag_drop_handler()` there too, so WebKit takes what the shell leaves: a drag from this process, selected text). Files (`public.file-url`), file promises (Safari, Chrome), addresses and HTML make the same `drag`/`drop` events and the same token as on Windows; `x`, `y` are physical pixels (points × `backingScaleFactor`) from the top left of the webview. In the sandbox `paths` are copies in the container's `tmp/gleanash-drop/` (the dropped file is readable during the drop only). There is no `own_drag` on macOS. Test mode: `test_drag`, `test_drop`, `test_web_drop` as on Windows, `test_drop_targets` (1 when the target is on), and for the real webview's methods the stdin commands `test_mac_drag_web|files|text|own` (debug builds).
- **Drop** from Explorer: `gl:shell {kind: "drop", paths, files, x, y}` (`files`:
  folders expanded to their files, hidden ones skipped); the page sends
  `upload {paths: files, folder?}` (the paths are granted). `x`, `y`: physical pixels in the webview.
- **Drop** from a browser: `gl:shell {kind: "drop", web: {token, count, names, url, src}, x, y}` (no `paths`, no `files`). `token`: the bytes wait in the shell for 60 seconds (`Shell.web_drops`; never sent to the page); `count`, `names`: the files that came (0 with an address alone, or when every file was over the limit), `url`: the link the picture was in (or the dragged link), `src`: the picture's own address, both `http(s)` or `null`. The page sends the shell op `web_drop {token, folder?}` (§11.1), which adds them (a picture at once, the original looked for afterwards). At a board the drop point is `x`, `y` as for files. The page takes it (`web/js/7-desktop.js` `onShellEvent`, `8d-board-add.js` `boardShellDrag`, `DS.webDrop(token, folder)` in `1g-tauri.js`): on the grid as a file drop (`deskAddHere()`: the trash refuses, a closed locked folder asks for its password first; refused or cancelled, `web_drop` is not called and the token just expires, as it does when the password takes longer than its 60 seconds), the answer's `message` is the toast and a failure its error; at a mood board the answer's `ids` go where it was dropped (`x`, `y` over the device pixel ratio), an address alone (`count` 0) counts as one. The hint shows for `web: true` too (no `paths` is not "ours"). A drag that began in a link item's playing video frame of this window reaches the shell as a browser's drag (it cannot tell): the page ignores a drop whose `url` or `src` is that video (`ownEmbedDrop`: the frame carries `data-canon`, `data-vid`; the canonical address or the id in the address, e.g. a `ytimg.com/vi/<id>/` picture).
- **Dragged over the window**: `gl:shell {kind: "drag", on: true, paths, web}` when a drag the window takes enters it (`web: true`: a browser's picture or link, `paths` is `[]` or Firefox's temp file), `{kind: "drag", on: false}` when it leaves without a drop (a drop sends `drop`). Nothing granted: the page shows its drop hint ("라이브러리에 추가" / "'○○' 폴더에 추가"), and none for its own drag out coming back (a path under `gleanash-plain\<instance>\drag` or `\copy`, or under `drag_keep_dir` while our own drag runs: a file dragged from the keep folder by hand in Explorer is a normal add; the shell's own-drag check in `webdrop::classify_with` keeps a file of the keep folder from being read as a browser's picture). `Over` (every mouse move) is forwarded only during our own drag out, as `own_drag` (§ `drag_watch`).
- **The drop log**: every drop writes one line to `drop.log` in the app data folder (it becomes `drop.log.1` past 64 KB): the names of the formats the data object listed with their sizes in bytes (`-`: not read: a bitmap, a stream), the size of each virtual file read (`FileContents[0]=…`), and what the shell made of them, no bytes, file names or addresses: `2026-12-09T13:05:41.220 drop formats=[FileGroupDescriptorW=596, UniformResourceLocatorW=60, HTML Format=380, CF_UNICODETEXT=60, FileContents[0]=48213] web files=1 bytes=48213 skipped=0 url=y src=y` (`paths n=2` for Explorer files, `ignored` when nothing usable came). It stands in for measuring each browser by hand; a test run also records it as a `drop_log` mark.
- **Paste**: `paste` (the dispatcher reads the OS clipboard itself).
- **Drag out**: `prepare_drag` on pointer down, `drag_out` once the pointer
  moved: the decrypted originals go to `%TEMP%\gleanash-plain\<instance>\drag\<id>\<name>`,
  or with `drag_keep_dir` set to `<dir>\<name>` (`plaincopies`, §5 "Files out") and the system drag starts with
  the shell's own data object for those files (`SHDoDragDrop`) and the shell's own drop source:
  the drag goes on while the primary button is down in the drag loop's key state or on the hardware
  (`GetAsyncKeyState`), since the press went to WebView2's window in another process.
  The page does not call `drag_out` itself: the grid (past 8 px), the viewer's
  picture and the inspector's preview send `drag_watch {now: true}`, so the system drag starts inside
  the window (the sidebar's folders and the trash take it there: `own_drag`, then `"inside"` with where);
  the board sends `drag_watch` and the shell starts it when the real pointer leaves the window. `GLEANASH_DRAG_TRACE=1` appends each step (times, counts,
  button states, results; no names or paths) to `%TEMP%\gleanash-drag-trace.log`. Its drag
  picture is set first with `IDragSourceHelper::InitializeFromBitmap`: the item's preview
  (`gleanash::dragimage`), else the generic icon of the file type, so the shell does not
  make one from the decrypted copy (that would leave a thumbnail in Explorer's cache). An OS drag carries only files on disk here; an in-memory
  alternative (an `IDataObject` with delayed `CFSTR_FILECONTENTS`) would avoid
  the temp file but is not built. On a Windows `"copy"` drop the shell asks the
  cursor's window (`WindowFromPoint` -> root window -> process -> executable name):
  `explorer.exe` is the shell (it copies the file), any other program is an app
  (it may keep referencing the file); failure to tell counts as an app. With
  `drag_keep_dir` set, a file dropped on an app is kept (see §5 "Files out").
- **Open with the default app**: `open_external`. (There is no "show in folder" for a library item; an export's result uses the shell's `reveal_path`.)

### 11.6 Measured (50,000 items; more in desktop-tauri/README.md)

| list transfer, release build | raw `gl` | `gl_json` | `POST /ipc` |
|---|---|---|---|
| one page of 1,000 (339 KB) | 11.5–12.9 ms | 11.1–11.8 ms | 10.7–11.5 ms |
| 50,000 in 50 pages, one after another | 512–541 ms | 546–549 ms | 529–541 ms |
| 50,000 in 50 pages, all asked at once | 205 ms | 205–208 ms | 202–216 ms |

The three transports are within noise of each other; the Rust side of a page
(selection, items to JSON) is 3–6 ms of the ~12. `gl` is the path: raw bytes go straight
into the dispatcher without Tauri's argument handling, and, unlike `POST
/ipc`, it is under the capability file.

**Paging contract**: ask pages of ≤ 1,000 with the same `query`; every
answer carries `rev` and `total`; to load everything ask all pages at once
(0.2 s for 50,000, against 0.36–0.38 s for one 16 MB answer);
after a `library` event with `full` ask again; otherwise apply `items`,
`removed`, `replaced` and ask again the pages that may have changed (§5).

## 12. The Tauri shell for iPhone and iPad

`mobile-tauri/` (crate `gleanash-mobile`; README there): an owned dispatcher
(`sync: true, dpapi: true, roles: true`) behind a WKWebView. What §11 says holds
here too, with the same `gl`, `gl:event` and `gl://localhost/…`, the page at
`tauri://localhost` and the Mac app's CSP, except for this:

- **The page names no path.** This device has one scrapbook in the app's own folder.
  The shell puts its folder into `open`, `create`, `join` and `disk_free`, and
  `status` has `exists` (there is a scrapbook here). `forget` is a command of
  this shell: take the scrapbook off this device.
- **Fewer commands**: those in `COMMANDS` (`mobile-tauri/src/lib.rs`); any other
  one is `unknown_command`. `set_settings` drops what is a desktop program's
  (`SETTINGS`).
- **`upload` takes `files`**, tokens of files the shell holds, instead of `paths`
  (`not_chosen`: no such token). The files are deleted when it has answered.

| invoke | |
|---|---|
| `gl` | as in §11.1 |
| `stage` | raw bytes, the next piece of a file the page adds; headers `gl-token` and `gl-at` (where the piece starts) |
| `shell` | `{op, args}`, below |

| `shell` op | args | |
|---|---|---|
| `info` | – | `{proto, app: "gleanash-mobile", version, test, shares}`; `shares`: the app was signed with its App Group, so other apps can share to it |
| `ready` | – | the page shows the scrapbook and listens: what was shared is added from now on |
| `cancel` | `{tags: []}` | as in §11.1 |
| `stage_begin` | `{name}` | a token for a file of that name; its bytes follow with `stage` |
| `stage_drop` | `{token}` | the file is not wanted any more |
| `pick` | – | the system's photo picker → `{pick, names}` once it is closed (`names: []`: nothing was picked) |
| `picked` | `{pick, at}` | fetch number `at` of what was picked, as it is in the photo library → `{token}` for `upload`. Once for each |
| `share` | `{ids}` | the originals in the system's share sheet → `{shared}` once it is closed; the decrypted copies are deleted then |

`gl:shell` has one kind, `{kind: "inbox", ids, left, errors}`: what was shared to the
app is in the scrapbook (`ids`: the entries; `left`: how many things could not be
added, `errors`: why; they are tried again when the app comes to the front). With
five things or more `{kind: "inbox", adding: n}` comes first.
