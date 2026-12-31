# Gleanash architecture

This document describes how Gleanash is built and why. The wire protocol is
`docs/PROTOCOL.md`. Where a document differs from the code,
the code is right and this document follows the code.

There are three goals:
1. **Nobody but your own devices sees your pictures.** Everything is encrypted on the device before it is written or sent (end-to-end encryption). The relay that connects devices carries ciphertext it cannot read and stores nothing.
2. **Every device holds the library and works on its own**, offline included. There is no server and no device that orders writes; the router server of earlier versions was removed.
3. **Devices that are online at the same time converge**, receiving only what changed, with proof that their copies are identical.

---

## 1. Overview

```
 ┌───────────────────────────────┐                                ┌───────────────────────────────┐
 │ Gleanash: native app (§8.5)   │                                │ Gleanash Go: cache (PWA)      │
 │  session.rs ─ merge (core)    │      relay (Cloudflare)        │  1b-session.js ─ core.wasm    │
 │  store/: journal + snapshot,  │   ┌────────────────────────┐   │  1a-store.js: IndexedDB       │
 │    thumbs.pack, files/        │   │ Worker + one Durable   │   │    journal + snapshot, OPFS   │
 │  sync/: sync state machine    │◀─▶│ Object per room        │◀─▶│  sync machine (core.wasm)     │
 │  net/: WSS + WebRTC (str0m)   │WSS│ forwards sealed frames │WSS│  net.js: WSS + RTCPeerConn.   │
 │  keys in memory (+ DPAPI)     │   │ stores, reads nothing  │   │  keys: non-extractable        │
 └───────────────┬───────────────┘   └────────────────────────┘   └───────────────┬───────────────┘
                 └────────── direct WebRTC DataChannel (LAN, NAT traversal) ───────┘
                             no direct path: the frames stay on the relay tunnel
```

- **Two kinds of peers.** Gleanash is the native app (Rust and Tauri: on Windows and the Mac, and on the iPhone and iPad). Gleanash Go is the web app (static files on Cloudflare Pages, installable as a PWA). Both run the same Rust core: natively in Gleanash, as `core.wasm` in the browser. The platform decides the role: on a computer Gleanash is always an `archive`, on an iPhone or iPad the person chooses, and Gleanash Go is always a `cache` (§8.5).
- **The relay** (`relay/`) is a Cloudflare Worker with one Durable Object per room. Devices of a library meet in the library's room, authenticate each other end to end, and either open a direct WebRTC DataChannel or keep using the relay as a tunnel.
- **Two devices sync only while both are running and online.** The desktop app therefore stays in the notification area by default and can start with Windows; the web app syncs while it is open, and the iPhone app for a moment longer (§9.3).
- No async runtime anywhere in Rust: plain threads, blocking sockets, sans-I/O state machines.

### Design rules

1. **Keys stay on the devices.** The relay and the network see only ciphertext, pseudonymous ids and sizes. The disk holds only sealed records and sealed files (what remains readable without a key is listed in §3).
2. **Every device is a full replica of the records.** Writes are local and immediate; nothing waits for the network.
3. **Merge, never refuse.** Concurrent edits become sibling versions; every device merges them the same way when it shows them, field by field (§5). Nothing is re-sealed automatically except in one self-limiting case.
4. **Nothing leaves a device before it is on its disk** (the durability gate, §4.6). A crash can only lose what nobody else has seen.
5. **A dot names one content forever.** Device ids change whenever a store may have been copied or rolled back (§4.7).
6. **Prove consistency.** Equal version vectors must mean equal checksums; otherwise a full reconcile, and if that does not help, a loud error, never silent divergence.
7. **One core, two platforms.** The causal store, the merge and the sync state machine are one Rust code base (`core/`, `sync/`); the browser runs it as WASM.
8. **Short locks.** File I/O and fsync happen outside the store lock.

---

## 2. Source layout

| Path | What it does |
|---|---|
| `core/` (`gleanash-core`) | Pure logic, no I/O, builds for native and `wasm32`. `store.rs`: the **causal store** (`Replica`: dots, version vectors, record join, deltas, full reconcile, tomb horizon, checksum, durability gate, device-id rotation). `merge.rs`: plaintext formats with per-field clocks and the deterministic **merge** of siblings, folder tree, locked folders, `view`. `hlc.rs`: hybrid logical clock. `vclock.rs`: `Dot`, `VClock`. `wire.rs`: peer protocol messages `Msg` and the chunking of deltas and listings. `lib.rs`: the order-independent `Digest`. |
| `store/` (`gleanash-store`) | The desktop's on-disk store of one library folder: journal, snapshot, preview pack, sharded originals, device marker (`lib.rs`, `disk.rs`, `pack.rs`). Crash tests in `src/tests.rs`, `src/pack_tests.rs`, `tests/kill.rs`; scale test `examples/bench.rs`. |
| `net/` (`gleanash-net`) | Peer transport (docs/PROTOCOL.md): key derivation (`keys.rs`), relay WebSocket client (`relay.rs`), 3-message handshake (`handshake.rs`), session frames and the reliable stream (`session.rs`, `frame.rs`), WebRTC direct path with `str0m` (`rtc.rs`), the engine thread (`engine.rs`), pairing (`pairing.rs`). Vectors `tests/vectors.rs`, cross-implementation suite `tests/interop.mjs` with `examples/netpeer.rs`. |
| `sync/` (`gleanash-sync`) | The **sync engine**: `machine.rs` is a sans-I/O state machine (hello, delta, ack, full reconcile and its repair, forwarding, rotation, blobs and their checks, tunnel policy, local-only, `fetch_url`); `lib.rs` its `Host` trait, inputs, actions and status, and `where_original` (the one rule of "원본은 ○○에 있음"); `native.rs` (feature `native`) the desktop driver thread over a `Store` and a `Net`, with a thread for file checks. Tests `tests/sim.rs` (simulation, also with damaged files and damaged replicas), `tests/hostile.rs` (a broken or hostile authenticated peer), `tests/live.rs` (real store and transport over a local relay); `examples/syncpeer.rs` is the desktop-side peer of the web tests. |
| `wasm/` (`gleanash-wasm`) | `core` and `sync` for the browser: a plain C ABI (`gl_alloc` / `gl_call` / `gl_free`, JSON in and out, no wasm-bindgen). `lib.rs`: replica, clock, merge and edit calls, decryption hand-off (`open.pending` / `open.provide`); `sync.rs`: `sync.*` (the machine with the in-memory replica as host; blob bytes as raw memory). Tests `src/tests.rs`, `src/sync/tests.rs`, `tests/parity.rs`. |
| `fileseal/` (`gleanash-fileseal`) | The sealed file format of originals and previews (`docs/FILE_FORMAT.md`): streaming seal (with the plaintext's SHA-256), ranged open, streaming and prefix verification, the legacy format read only. Vectors shared with the web app `tests/vectors.json`, negative cases `src/tests.rs`, bounded memory `tests/big.rs`. |
| `shared/` (`gleanash-shared`) | Plain (decrypted) types of the desktop window model: `Item`, `Folder`, `Library`, edit requests. |
| `src/lib.rs` | The native backend library (crate `gleanash`) used by the two Tauri shells. |
| `src/config.rs`, `src/open.rs`, `src/listing.rs` | Settings (`%APPDATA%\Gleanash\config.json`); the open / create / join flows; the grid's views, filters, order and counts (computed once per change). |
| `src/control.rs` | The command surface (docs/DESKTOP_IPC.md, v1): typed requests, responses and events, paged list, decrypted previews and originals as ranged streams (memory only). The dispatcher runs the desktop library. Tests are in `control_tests.rs`. |
| `src/session.rs` | The open library: owns the `Store`, holds the keys, merges sealed siblings into the window model incrementally (`merge::Merger`: only records reported changed by commits and applied deltas are decrypted and merged again), turns every user action into one commit, the automatic re-seal, adoption of a changed password bundle, address-only items. |
| `src/sync.rs` | Live sync of the open library: starts the `native::Node`, per-library settings (`LibSync`), status for the window and tray, previews and originals on demand, blob verification and re-fetch, `fetch_url` served for peers, the pairing bundle. |
| `src/crypto.rs` | Desktop encryption (§3), byte-identical with the web app. |
| `src/pairing.rs` | Adding a device (code, QR of the web link, joining). |
| `src/dpapi.rs` | App data folder; "open automatically on this Windows account": the data key protected with Windows DPAPI. |
| `src/backend.rs` | Worker threads between the window and the session (replies to a caller's sink; pictures as plain RGBA `Image`); previews made on this computer. |
| `src/names.rs` | The names of files and folders that come in, composed (NFC) as a person types them: macOS hands them over with the letters taken apart. A search, and an import that looks for the folder of a name, compare composed text, for the names stored apart before; the web app does the same (`composedName`, `web/js/1-core.js`). |
| `src/clip.rs`, `fetch.rs`, `demo.rs`, `i18n.rs` | Clipboard, downloading web addresses, the built-in demo library, translations (`i18n/strings.json`). |
| `src/session_files.rs` | Files streaming: opening a held file for ranged reads, streaming it out (export, open, drag), large imports sealed while read, the sync engine's whole-file and per-segment checks. Tests `session_files_tests.rs`. |
| `src/session_cache.rs` | The originals a native `cache` holds (§8.4): how much room they take, and letting go of those an archive has. |
| `src/session_dedupe.rs` | Equal content on the desktop: which record's blob to read for a merged entry, 정리, the hash and palette-share back-fill jobs, groups kept together on lock changes. |
| `src/session_tests.rs`, `src/sync_tests.rs`, `src/session_dedupe_tests.rs` | Sessions without a window; live sync between real sessions over a local relay. |
| `desktop-tauri/src/control_stdin.rs` | Test-only transport of the command surface (JSON lines on stdin/stdout, only with `GLEANASH_TEST_CONTROL=1` and a separate profile `GLEANASH_APPDATA`): lets `web/tests/desktop_e2e.mjs` drive the real program through the same session calls as the window. |
| `packaging/build-release.ps1` | Release build: desktop exe with the relay and web app origin baked in (`GLEANASH_RELAY`, `GLEANASH_WEB_ORIGIN` at compile time) into `dist/windows/`, `web/dist` for Pages, quick checks, cross-check with `relay/wrangler.toml` `ALLOWED_ORIGINS`. |
| `packaging/build-mac.sh` | The same for the Mac App Store: the universal app with the same two addresses (`--relay`, `--web-origin`), signed when the certificates are there, and its `.pkg`; it stops at what the store would refuse. |
| `packaging/build-ios.sh` | The app for iPhone and iPad with the same two addresses, for the devices of a development team or for the simulator. |
| `web/js/0-core.js` | `HCore`: loader of `core.wasm`. |
| `web/js/0-crypto.js` | `HCrypto`: Web Crypto, byte-compatible with `src/crypto.rs`. |
| `web/js/0-qr.js`, `0-i18n.js` | QR codes (pairing link), translations. |
| `web/js/net.js` | `HNet`: the transport of `net/` in JavaScript (same protocol, same vectors). |
| `web/js/1a-store.js` | `HStore`: IndexedDB journal + snapshot, files in OPFS (or IndexedDB), multi-tab (Web Locks, BroadcastChannel). |
| `web/js/1b-session.js` | The open library in the browser: decryption hand-off, merged view, edits as commits, folder passwords, devices, password change. |
| `web/js/1c-sync.js` | `HSync.Engine`: the sync driver around the WASM machine; no DOM, also runs under Node. |
| `web/js/1d-syncapp.js` | Live sync in the page: the leader tab runs the engine over `HNet`, other tabs follow; previews on demand, originals on open, address-only items, local-only count, device role. |
| `web/js/4a-stream.js` | Originals as streams for the viewer: the page answers the service worker's range requests from the covering segments. |
| `web/js/4b-range.js` | Range previews for a video still arriving (`want_range`): the in-memory range buffer of a stream (≤ 32 MiB per playback), read through the file reader's per-segment check; never written to the store. |
| `web/js/1f-source.js`, `1g-tauri.js` | The **data source** (§2.1): the one interface the screens read and act through; `HWasmSource` (this page's library, the PWA) and `HTauriSource` (the native shells' command surface); `1f-appsource.js` adds what the phone's screens ask of it in the iPhone app. |
| `web/js/1-core.js`, `2-main.js` … `6-boot.js`, `7-desktop.js` | Screens: shell, the list model `LM` and the grid, sheets and the info component, viewer, upload, clipboard, Safari install gate (`5c-install.js`), devices (`5d-devices.js`), sync UI (`5e-sync.js`), create / join (`6-boot.js`); the desktop layout (`7-desktop.js`); what only the iPhone app shows (`5k-app.js`). |
| `desktop-tauri/` (`gleanash-desktop`) | The desktop shell on Tauri 2 + WebView2 (§2.2): the dispatcher behind the web UI, `gl://` media, window, tray, files in and out. |
| `mobile-tauri/` (`gleanash-mobile`) | The shell for iPhone and iPad (§2.3): the dispatcher behind the web UI's phone layout, the photo picker, and a share extension in Swift. |
| `shell/` (`gleanash-shell`) | What the two shells share: the `gl://` protocol with its worker pool, the page's origin, and where the page may navigate. |
| `web/build.mjs`, `web/wasm.mjs`, `web/sw.js` | Static build for Pages (see `web/README.md`), `core.wasm` build, service worker: a new version waits for the Update tap while the app is open (it also takes over when every window has been closed, `web/tests/sw_activation.mjs`). |
| `web/tests/*.mjs` | Browser and Node tests (§10). |
| `relay/src/index.js`, `relay/wrangler.toml` | The relay Worker and its `Room` Durable Object; tests in `relay/test/`. |

### 2.1 The web UI's data source (one UI, two platforms)

The phone (PWA) and the desktop (Tauri shell) run the same screens
(`web/js/1-core.js` … `7-desktop.js`). They never reach into a library's
internals: everything they show comes from one object, `DS`, as plain data
and change events, and everything they do is a call on it
(`web/js/1f-source.js` documents the surface).

```
 screens (grid, sheets, inspector, viewer, devices, start)          one code
        │  snapshots: name() folders() counts() get(id) sync() devices() member() …
        │  pages:     list(query, offset, limit) → {rev, total, items}
        │  events:    library {full, items, removed, replaced} · sync · member · notice · progress · blob
        │  actions:   edit(ids, element operations) · folders · passwords · pairing · disconnect · files out
        ▼
   DS ──┬── HWasmSource (1f-source.js): this page's library — 1b-session.js on core.wasm,
        │     HStore (IndexedDB/OPFS), HSync/HNet, 1e-member.js; lists paged from memory
        └── HTauriSource (1g-tauri.js): the desktop dispatcher over invoke("gl") and
              "gl:event"/"gl:shell"; media from http://gl.localhost/p|o/<id>; no key material
```

- **Items** have the shared `Item`'s fields (`shared/src/lib.rs`) plus `file`,
  `pending`, `vault`, `siblings` (the command surface's form, docs/DESKTOP_IPC.md §5).
- **Lists** come in pages of at most 1,000 with a `rev`; the screens' list model
  (`LM` in `1-core.js`) asks every page at once, applies a `library` event in
  place at once (an edit shows without waiting) and asks the pages again
  shortly after (membership and order). The phone answers pages from memory
  synchronously, so its behaviour is what it was; the desktop's come from the
  dispatcher's cached selection (`listing::select`).
- **Edits** are element operations on both sides — `{name, star, annotation,
  url, add_tags, remove_tags, add_folders, remove_folders, move_folder, trash}`
  (`session::ItemEdit`, the WASM `merge.edit_items` patch) — never whole lists,
  so a change made elsewhere meanwhile is not overwritten.
- **Platform differences** are capabilities (`DS.caps`): the phone adds `File`
  objects (picker, share, paste, drop) and saves/shares through the browser;
  the desktop adds paths the person chose (the shell's dialogs and drops), and
  has open with the default app, export, drag out, the shell's
  settings (start with Windows, keep running) and the window's own buttons.
- What the phone's pages still use directly: the browser platform pieces of
  its own source (picking and reading `File`s, the share sheet, the clipboard
  image, the install gate). Its session code tells the screens about changes
  through the source's events (`synced()` → `HWasmSource.changed`, notices) —
  and, as before, calls `renderSyncIndicator`, `renderSyncSheet`,
  `onMemberChanged` and `setLocalOnlyCount` by name when the sync engine's
  status or the membership changes (the screens' handlers of the `sync` and
  `member` events). The old global helpers (`itemById`, `editItems`, `S.lib` …)
  stay as the phone's own internals and the browser tests' handles.
- **The iPhone app** runs the phone's screens on the native backend:
  `HTauriSource` with `phoneAppSource` (`1f-appsource.js`) laid over it. It has
  one scrapbook whose place is never named, the role as a choice
  (`caps.roles`), and files that go to the shell in pieces: the page has
  `File`s, the dispatcher adds paths.
- Tests: `web/tests/tauri_adapter.mjs` runs `HTauriSource` and `LM` under Node
  against request/answer pairs and events recorded from the real dispatcher
  (`src/control_tests.rs` `records_a_session_for_the_web_adapter`); the phone's
  browser tests run `HWasmSource`; `desktop-tauri/tools/e2e-ui.mjs` runs the
  desktop layout in the real shell over CDP.

### 2.2 The desktop shell (`desktop-tauri/`)

A frameless WebView2 window whose page is the web app (embedded in the
executable; `--page dev` shows the diagnostic page instead). Rust owns the
library: the dispatcher (`src/control.rs`) opens, syncs and closes
it; the page sends envelopes (`invoke("gl")`) and receives events; decrypted
previews and originals are served from memory on `http://gl.localhost`
(ranges, cancellation tags). The shell adds path grants (the page can only
name files the person dropped or picked), the tray and closing to it (the
webview is destroyed, Rust keeps syncing), a second start bringing the window
back, start with Windows (the `Gleanash` Run value) and drag out (`SHDoDragDrop`).
Contract: docs/DESKTOP_IPC.md §11.
and OPEN_QUESTIONS.md "데스크톱".

### 2.3 The shell for iPhone and iPad (`mobile-tauri/`)

The same dispatcher and the same embedded page, in its phone layout, in a
WKWebView. Xcode builds the app and asks cargo for the Rust part. What is
different from the desktop shell:

- **One scrapbook, in the app's own folder.** The page never names a folder: the
  shell adds it, and passes on only the commands a phone has (`COMMANDS`,
  `mobile-tauri/src/lib.rs`).
- **Receiving shares.** The share extension is a process of its own with little
  memory. It copies what it was given, with the folder, tags and note the person
  picked, into the folder that it and the app have in common (an App Group), and
  ends. It has no key and never opens the scrapbook. The app adds what waits there
  when the scrapbook opens, when it comes to the front, and at once when it is
  running. A share cut short in the middle is not taken; an import cut short is
  taken up again and adds nothing twice (`mobile-tauri/src/inbox.rs`). For the
  extension the app writes down the names of the folders and tags, without those
  of locked folders.
- **Photos and videos come as they are** (`ios/Common/Given.swift`): Photos offers
  a JPEG it makes before the HEIC itself, and gives a small H.264 copy to whoever
  asks for the file of a HEVC video. The extension and the app's photo picker take
  the photo and the video of the library.
- **Front and background:** §9.3.

Desktop crypto crates: `aes-gcm`, `pbkdf2`, `hkdf`, `sha2`; format v4 (`pqc/`, docs/PQC_DESIGN.md): `ml-kem`, `ml-dsa` (HPKE, RFC 9180, written out in `pqc/src/hpke.rs`); transport: `hmac`, `tungstenite` (wss through native-tls = SChannel), `str0m` 0.26 (`wincrypto` on Windows, `aws-lc-rs` elsewhere). The web app uses the browser's Web Crypto (HMAC, HKDF, PBKDF2, AES-GCM, SHA-2) and `RTCPeerConnection`; ML-KEM, ML-DSA and HPKE come from the same Rust crate in `core.wasm`.

---

## 3. End-to-end encryption

### Keys

```
library password ──PBKDF2-HMAC-SHA384 (random 16-byte salt, 600,000 rounds)──▶ MK
MK ──HKDF-SHA384 (empty salt) "gleanash kek"──▶ KEK
DK  = 32 random bytes, made once when the library is created
wrapped_dk = seal(KEK, "gleanash:dk", DK)
key bundle = {salt, iter, wrapped_dk}
```

- `seal(key, aad, data)` = 12-byte random nonce ‖ AES-256-GCM(key, nonce, data, aad). The password is checked by opening `wrapped_dk` (GCM authentication); there is no verifier.
- The key bundle is kept in the desktop library folder (`keys.json`, with `.bak`), in the browser's IndexedDB, and **in the synced library record** (`library`, field `keys`, §4.1). Changing the password writes a new bundle around the same DK; other devices adopt a bundle newer than their local copy (`adopt_bundle` / `adoptBundle`). Nothing is re-encrypted. Whoever kept an old bundle and knows the old password can still unwrap DK.
- **Forgotten password = lost library.** There is no recovery.

### Records

Every version of a record is `base64(seal(key, "gleanash:<word>:<id>", JSON))`:

| Record kind | `<word>` | Key | Plaintext |
|---|---|---|---|
| `i` item | `item` | DK, or the key of the folder password it is sealed under (`k` names it) | name, star, annotation, `cite` (a paper's metadata: title, authors, issued, container, identifiers, abstract and source `src`; its own stamp `_h.cite`, §5), url, trash time, file group (`ext, mime, size, width, height, palette, palette_w, added, fk, has_thumb, ch, taken, taken_off`, `clip` on a clip of a video, and `link`, `title` on a link item, and `board` on a mood board), `_h` stamps, `_tags`, `_folders`, and a board's elements `_board` (§5) |
| `f` folder | `folder` | DK | name, parent, colour, created, `lock` (current vault record), `_h` |
| `v` vault | `vault` | DK | one folder password as set: `{folder, salt, iter, check, created}` |
| `n` meta (id `library`) | `meta` | DK | `name`, `keys` (the key bundle), `relay` (the relay the library follows; it wins over every device's stored copy), `relay_old` (`[{url, until}]`, the relays it left within the last 90 days, at most 4), `_h` |
| `d` device (id = device id) | `device` | DK | `name`, `kind` (`desktop` / `ios` / `web`), `role` (`archive` / `cache`), `created`, `relay` (the relay this device last completed a first sync on), `_h` |

The AAD binds a version to its record id and kind, so a version cannot be moved to another record or kind without failing GCM.

### Folder passwords (vault records)

```
folder key = PBKDF2-HMAC-SHA384(folder password, random 16-byte salt, 600,000)
check      = base64(seal(folder key, "gleanash:lock:<kid>", "ok"))      kid = vault record id
```

- Setting or changing a folder password writes a new, **write-once** vault record (the core refuses to replace or delete kind `v`) and points the folder's `lock` at it, in the same commit as re-sealing the folder's items under the new key. Each item version names its key in `k`.
- An item belongs to the nearest locked folder (itself or an ancestor) of its folders, folder ids tried in sorted order (`Tree::vault_of`).
- Because vault records are never deleted, a version sealed by a device that had not yet seen an unlock, a deletion of the folder or a password change can always be opened later with the old password and re-sealed (§5.3).
- Opened folder keys stay in memory for the session only.

### Files

- Each item has a random 32-byte file key `fk`, kept inside its sealed record. Original and preview are **segmented files** (`docs/FILE_FORMAT.md`, `fileseal/`): a 33-byte header (magic, version, segment size, random salt and nonce prefix) and 64 KiB plaintext segments, each AES-256-GCM under a per-file key `HKDF-SHA384(fk, salt, "gleanash:seg2:16:gleanash:original:<id>")` (`…:thumb:<id>` for the preview) with the nonce `prefix ‖ segment number ‖ last-segment flag` (the STREAM construction). A range is read by decrypting only the segments covering it; a whole file is checked in one segment of memory; a cut, reordered, extended or spliced file does not open. Files of the older one-message format, `seal(fk, aad, bytes)`, are still read (no magic: told apart by the first 9 bytes) and never written; nothing is re-sealed: **the container format travels with the bytes**, and every device stores, serves and checks whatever container it received.
- Files are written sealed before the record that names them is committed. On the wire they are not encrypted again but every chunk is authenticated with the session key (`docs/PROTOCOL.md` §4).
- **A preview is made from the picture itself.** A picture's is decoded at add time (640 px, JPEG, or PNG when it has alpha) by the device that adds it — the page (`makePreview`, `web/js/5-upload.js`) or the desktop (`backend::make_preview`). A video's is a frame of it. On the desktop it is the thumbnail the system makes of the file on disk, taken as the file is added from a path (a drop, the add dialog, a folder or Eagle import): `src/shellthumb.rs` asks the shell for it (`IShellItemImageFactory`, first from Windows' own cache, then by extraction, one at a time on a thread of its own, 20 s at most; on macOS `AVAssetImageGenerator` makes it, the frame one second in, within the same limits), `Session::attach_video_frame` seals it as the item's preview in the item's own commit, and no window or WebView is involved. On the phone it is a frame the web UI takes as the file is added (the same commit, so its real shape is there at once). Whatever has none (a video the shell makes no picture of, a web address, a video added without one) gets one lazily for a card on screen (`web/js/5h-video.js`: one at a time, only for an original held on this device, streamed by range and never decrypted whole, stored with `set_preview` on the desktop). A picture the adding device could not decode goes the same way: the desktop's decoder (the `image` crate) reads JPEG, PNG, GIF, WebP and BMP only, and for anything else it asks the system (`src/wic.rs`: the whole picture in its own size, turned by its orientation, with an alpha channel only when some of it is transparent; one request at a time on a thread of its own with a 20 s limit). On Windows that is WIC (the bytes in a memory stream, the first frame, its EXIF / `System.Photo.Orientation` orientation), which reads TIFF and ICO and whatever other codecs the PC has (AVIF with the AV1 Video Extension, HEIC/HEIF with the HEIF Image Extensions, JXL where Windows has it). On macOS it is ImageIO (the main picture, of an ICO the largest, drawn in sRGB), which has HEIC/HEIF, AVIF, TIFF and ICO with the system and JXL since macOS 14; it is asked for listed types only, because it reads PDF and SVG too, whose previews are the page's work. Without such a codec the picture has no preview until a page that shows it decodes the original held on its own device (64 MiB at most, read whole) and stores one. An SVG is never decoded by a desktop decoder: the page draws it through an `<img>` at a `blob:` URL (script and outside resources blocked, never put in the DOM, the canvas not tainted) and stores the 640 px PNG with its alpha and its size (width and height when given, else the `viewBox`, else 300 × 150); the web app makes one as it is added (`svgPreviewFrom`, `web/js/5-upload.js`), and the desktop's SVGs go through the lazy page queue. The desktop's WebView2 does not try HEIC, HEIF or TIFF (Chromium decodes none of them); the web app and the Mac app do (Safari and WKWebView decode them). Only the file group carries `has_thumb`, `width`, `height`, `palette`, `palette_w`; the preview's bytes are in no format check and may differ per device — each is sealed under the record's own `fk` and opens there or not at all.
- **A file is checked before anything relies on it.** When a file from a peer is complete, the host makes it durable and opens it with the item's current `fk` (every segment authenticates in order with the final flag on the last, streaming: the only content check there is) before putting it in place: a file that does not open (damaged on the way to disk or at the sender, or two devices that filled the same address-only item at once) is not kept and is fetched again, from another holder first. A device that cannot tell (the item is in a locked folder it has not opened, or its record has not arrived) keeps the file as "stored, unverified" and checks it again when it can (§8.4). The rule lives in the sync machine; the desktop (`src/sync.rs`, the verifier given to `native::Node`) and the web app (`syncCheckSrc` in `1d-syncapp.js`) only answer "good", "bad" or "unknown". The desktop also re-checks the files of items re-sealed under another key (`check_blobs`), and the web app drops and asks again once per session when a stored file does not decrypt on display.

### Room, PSK and pairing keys (summary of PROTOCOL.md §2–§3)

```
room   = hex(HKDF-SHA384("gleanash v4 room salt", DK, "gleanash v4 room")[0..16])   what the relay sees
PSK    = HKDF-SHA384("gleanash v4 peer salt", DK, "gleanash v4 peer"), 48 bytes        authenticates the handshake
peer id in the room = base64url(HMAC-SHA384(PSK, "gleanash devtag:" ‖ device id)[0..12])
session keys = an ephemeral ML-KEM-1024 exchange through the HPKE psk-mode key schedule, psk = HMAC(PSK, transcript) (INIT / RESP / FIN), forward secret
pairing: K = PBKDF2-HMAC-SHA384(code, "gleanash pair v4", 200,000); pair room and PSK from K
```

The browser derives room and PSK once while the raw DK exists and keeps the PSK as a non-extractable HMAC key.

### Key storage on the devices

- **Desktop:** the password is asked at open, unless "open automatically on this Windows account" is on (the default on Windows): then DK is protected with DPAPI for the current Windows user in `%APPDATA%\Gleanash\keys\<path hash>.bin` (with the library id), so a start with Windows (`--background`) opens the library without a prompt. Trade-off, stated in the UI: any program running as that Windows user can open the library. Off: the password is asked at every start, and a background start waits locked in the tray.
- **Mac, iPhone and iPad:** the same, with DK in the Keychain instead (`src/keychain.rs`): for this device only, never in iCloud, readable once the device was unlocked after it started.
- **Web:** DK is imported as a non-extractable AES-GCM `CryptoKey` and stored in IndexedDB together with the room, the PSK (non-extractable) and the transport instance id. The raw key bytes exist only for a moment (create, unwrap after pairing, password change) and are wiped. The app opens without the password afterwards. Web Crypto needs a secure context (HTTPS).

### What stays readable without the key

| Who | Sees |
|---|---|
| The relay | room id, peer pseudonyms, instance ids, IP addresses, connect times, frame sizes and timing |
| Someone with the library folder or the browser storage, without the password | record ids and kinds, dots (device ids and counters), vectors, which items are sealed under which vault record (`k`), number of sibling versions, ciphertext sizes (about the file sizes), file modification times |
| A device with DK | everything except items of locked folders it has not opened, including the **history inside a record**: removed tags and folder memberships stay in `_tags` / `_folders` with their stamps, and every stamp carries a time (ms) and a device id |

---

## 4. Data model and the causal store (`core/src/store.rs`)

### 4.1 Records, versions, dots

```
dot      = (device id, n)          every device numbers its writes 1, 2, 3 … without gaps; wire form ["dev", n]
vector V = { device id → n }       "every dot of that device up to n is held, or known to be dead"
Version  = { dot, v: sealed text, k?: vault record id }
Record   = { id, kind, vers: [Version], tombs: [dot] }
Replica  = { lib, device, counter, V, H (tomb horizon), records, digest }
```

- A **local write** (`Op::Put`) takes a new dot and replaces every current version of the record (its tombs too). A **delete** (`Op::Delete`) takes a new dot as a tomb and removes the versions; deleting a record with no live version issues no dot. One commit = one or more ops, one dot each.
- A version never changes: the same dot is the same bytes everywhere. A dot index (`by_dot`) maps every held dot to its record.
- Ids of items, folders and vault records are made by the apps (`new_id`: 14 lowercase letters and digits). A device record is named by its replica id (`<base>0<n>_<fp>` from the first key epoch on, `store::epoch_device_id`), so the view accepts ids of 1–64 ASCII letters, digits or `_` (§5.5). Files use the narrower rule of 4–40 lowercase letters and digits (§8.4).
- Record kinds are opaque to the store, with one exception: kind `v` (vault) is write-once, and a version's `k` must name a live vault record (`UnknownKey` otherwise).

### 4.2 Join

For my record `R` under my vector `Vr` and the peer's complete record `S` under `Vs`:

```
versions = (R ∩ S) ∪ (R not seen by Vs) ∪ (S not seen by Vr)
tombs    = R.tombs ∪ (S.tombs not seen by Vr)
```

Commutative, associative, idempotent. A version the peer has seen and does not hold was replaced or deleted there and goes; a version it has not seen is a concurrent edit and stays (a sibling). Consequence: **a delete that meets a concurrent edit loses** (the edit stays). Vectors, not tombs, remember what is dead, so a device that was off for months cannot resurrect what was deleted.

### 4.3 Deltas

`delta_for(peer V)` returns every record holding a dot the peer's vector does not cover, each with its complete version set, plus `for` (the vector it was made for) and `vs` (my vector). It is a range scan of the dot index per device from `peer[dev] + 1`, so its cost depends on the changes, not on the library size.

`apply_delta` refuses a delta whose `for` is not covered by my vector (`Gap`: something in between was lost; the sync layer says hello again), checks every incoming record first (same kind, every dot covered by `vs`, **no dot with different content**: `Collision`), stages the joins, then applies them all and sets `V := V ⊔ Vs` at once. Nothing is half-applied.

### 4.4 Tombs, horizon and the full reconcile

- At most 100,000 tombs are kept (`DEFAULT_TOMB_CAP`); the oldest by arrival are dropped and the horizon `H` is raised over them.
- A peer whose vector does not cover my `H` might miss a deletion in a delta: `delta_for` answers `NeedFull`. The full reconcile sends a **listing** (`id → dots of versions and tombs`, no payloads); the receiver asks only for the versions it has not seen (`full_wants`), the sender serves them (`fetch`), and `apply_full` joins every record exactly, joining records the listing does not name with an empty set, then `V ⊔= Vs` and `H ⊔= Hs`.

### 4.5 Checksum

The digest is the lane-wise sum (mod 2³², two independent 32-bit lanes over UTF-16 code units) of the hash of `kind + compact JSON {id, dot, v, k?, e?, ef?}` over **every live version** (`version_hash`; `e`, `ef` are the version's epoch label, omitted in epoch 0, so epoch-0 digests are as before); tombs are not part of it (devices drop them at different times). It is order-independent and updated in O(1) per version. A snapshot is restored only if the recomputed digest equals the stored one. Rule: **equal vectors must have equal digests** (§8.3). AES-GCM catches tampering separately.

### 4.6 Durability gate

A store that makes writes durable later than it applies them turns the gate on (`set_gated`) and reports what reached the disk (`mark_durable`). While own dots exist beyond that mark, nothing that could reveal them leaves the replica: `delta_for`, `listing`, `fetch` and `rotate` answer `NotDurable`, the advertised vector (`hello_vector`) shows the own entry only up to the mark, and the digest is not advertised. The desktop store also tracks the whole vector at its last fsync (`track_durable_vector`, `mark_durable_v`): then `hello_vector` shows **every** device's dots only as far as they are on disk, and the digest is advertised only when nothing applied is unsynced (VERIFY_FINDINGS A1: an archive's ack could otherwise make a cache count as safe what a power cut takes back). The browser journals what it applied before any action of the same call goes out, so there applied = durable. A power cut can therefore only lose dots nobody has seen, and the device keeps its id. Both stores run gated: the desktop marks after fsync and the device marker (§6.1), the browser after the IndexedDB transaction completed (§6.2). The sync machine asks for a flush (`Flush` action) when it meets `NotDurable` and continues on `Durable`.

### 4.7 Device ids (the most dangerous failure)

Two different contents under one dot can never be repaired. Hence:

1. A device id is made with the local store and lives and dies with it. A wiped browser store (Safari's 7-day deletion, reinstall) becomes a new device.
2. **Hello check:** a peer whose vector shows more of my device id than my counter means this store was rolled back or copied: rotate at once. A delta that shows it (`Applied::rotate`) blocks local writes (`NeedRotation`) until the store rotated.
3. **Desktop marker** (`store/src/disk.rs`): outside the library folder, in `%APPDATA%\Gleanash\devices\<fnv64(path, library id)>.json`: `{path, lib, device, counter, clean}` = "the store at this path ran as this device and may have shown dots up to this counter", and `clean`: its last session ended with a clean close (`Store::close`, `Drop`, or `Store::shut` at the app's exit: everything flushed, nothing written after; `Identity.lean` `cleanRule`, VERIFY_FINDINGS A9). On open the id is kept **only** with a clean marker of the same id whose counter is not above the replica's; the open that keeps it clears `clean` at once (durably, before anything is written). Otherwise (no marker: copied to another path or computer; another id; a higher counter: an older copy restored; or not closed cleanly: killed, crashed, power cut) the store continues under a new id; the rotation is journaled and fsynced immediately. The flush writes the marker (not clean) after the journal fsync and before the durable mark is raised, so it is never behind what peers may have seen. Why not keep the id after a kill: the folder may have been copied with an unfsynced tail that the original then lost; the original would write those dots again with other contents (`copy_elsewhere_breaks_u1`, `restore_breaks_u1`). Cost: one vector entry (about 30 bytes in every replica, hello and ack) per unclean stop; a key epoch starts the vector afresh. A marker from before the field reads as not clean (one rotation after the update). **macOS:** the marker also holds `host`, a hash of the Mac's `IOPlatformUUID` and the library id; the id is kept only if it equals the value read now (a user folder migrated to another Mac shows another value). A missing marker value or an unreadable one counts as different. Windows writes and checks no such value. **iOS** tells an app no hardware id: there `host` is made of two random values kept on the device, a Keychain item for this device only and a file in `Library/Caches` (`src/hostid.rs`). A backup put back on another phone, a transfer to a new one and an old backup put back on the same phone lack at least one of them. The app also leaves its data out of the phone's backup. **Put down but still open** (`Store::rest`, the iPhone app off the screen, §9.3): everything is flushed and the marker written clean, while the store stays open and keeps the folder's lock. The first change after that takes `clean` back, durably, before a byte of the change is written. In the model that is a close, and an open that keeps the id at the first change (`openKeep`): nothing was written in between.
4. **Same id twice in the room:** the relay refuses the later connection of an id that is live from another instance (`dup`, close 4001); that device rotates and reconnects. In an older epoch's room it only takes a random relay id (PROTOCOL §1.5).
5. The browser keeps no marker: its storage cannot be copied as a folder can. It rotates on (2) and (4).
6. Rotating requires every own dot to be durable first. Versions written under the old id stay as they are; the old id's later dots held by peers come back like anyone else's.

The residual risk is in §12.

### 4.8 Clock

Field merges use a hybrid logical clock: 11 hex digits of wall-clock ms, 4 hex digits of a counter, then the device id (`"0192f3a4b5c0003dev1"`), compared as strings. A stamp is always made larger than the largest stamp in the record it edits, so a device whose clock runs behind still orders its edits after what it saw; ties fall to the device id.

---

## 5. Merge rules (`core/src/merge.rs`)

Merging happens on the decrypted siblings when the library is shown; the result is a valid plaintext, and the next user edit of that record seals it as one new version that replaces all siblings. The merge is a pure function of the sibling set: every device shows the same thing.

### 5.1 Items

| Field | Rule |
|---|---|
| `name`, `star`, `annotation`, `cite`, `url`, `deleted` (in the trash since ms, 0 = not) | the sibling with the larger stamp in `_h` wins, per field (`cite` as a whole: `_h.cite`; empty fields are left out of the JSON) |
| `cite` limits and formats (`core/src/cite.rs`) | `Cite::tidy` on write and `Cite::shown` on the view: control characters removed, whitespace one line, title 500, name parts 200, abstract 3,000, other strings 300 characters, authors 100 (`more` counts the rest), `type` known or `article`, `issued` `YYYY`/`YYYY-MM`/`YYYY-MM-DD`, `doi` lower-case `10.…`, `pdf` `http(s)` without credentials, `src` one of `doi`/`page`/`arxiv`/`pdf` |
| tags (`_tags`), folder membership (`_folders`) | per element `[add stamp, remove stamp]`; present iff add ≥ remove (a tie keeps it); elements merge independently |
| `_board` (a mood board's elements) | per element id the version with the larger stamp, as a whole, removals (tombstones) included; equal stamps by content |
| unknown fields (written by a newer app; `ItemDoc::rest`, `Element::rest`) | kept as they are and written back after the known ones whenever this app rewrites the record. An unknown item field with a stamp of its own name in `_h` merges as its own field (larger stamp); one without belongs to the file group. An unknown field of a board element stays with the element: in its merge (after the known fields, a version with unknown fields beats the same version without: an older app's rewrite that dropped them), in `board_get`, in the summary's `rev`, and when this app moves the element (same kind, a picture of the same item); a put never takes them from its input. A board element's `crop` (a picture's shown part) is compared after the other known fields together with the unknown ones as one JSON object with its keys sorted, empty smallest: the order an older app that kept `crop` in `rest` uses. An app that adds a field must order it the same way (`board::Element`'s `Ord`) |
| file group (`ext, mime, size, width, height, palette, palette_w, added, fk, has_thumb, ch, taken, taken_off`, `clip`, `link`, `title`, `board`) | one stamp `_h.file`: set at creation, and once more when a desktop fills an address-only item, a device back-fills the content hash, or a link item gets a new preview; a desktop back-filling `palette_w` writes it stamped just after the stamp it read (that stamp with `!<device>` appended: not an edit); equal or missing stamps fall to the smallest dot |
| `palette`, `palette_w` | `palette`: up to 6 main colours `[r,g,b]` of the picture, most common first (a record holds at most 8). `palette_w`: the share of the picture of each, percent, as long as `palette` and summing to 100. Left out when not known (items added by an app without the field; an app without the field drops it when it writes the item again); readers take another length as not there and weigh the colours by rank. Part of the file group |
| `ch` (content hash) | standard base64 of SHA-256 of the original's plaintext bytes (a comparison value for merging duplicates, not key material, so it is SHA-256 while keys use SHA-384), inside the sealed document; part of the file group (so it always describes the file fields stored with it), "" = not known yet |
| `taken`, `taken_off` | The date a picture or video was taken, from the file's own metadata (`core/src/taken.rs`, a sans-I/O explorer over a 64 KiB prefix and ranged reads): EXIF `DateTimeOriginal` → `DateTimeDigitized` (JPEG APP1, TIFF, PNG `eXIf`, WebP `EXIF`, HEIF/AVIF Exif item), or QuickTime/MP4 `moov/meta` `com.apple.quicktime.creationdate` → `moov/mvhd` creation time converted with the adding device's local UTC offset. `taken`: the wall clock where it was taken, written as if it were UTC, milliseconds; 0 = not known (left out). `taken_off`: the UTC offset in minutes east of UTC when known (`taken − taken_off·60000` is the real instant); absent when not known. Both are part of the file group (like `ch`), set at add time or back-filled; a merged entry shows the representative record's values |
| record deleted ↔ concurrent edit | the edit stays (§4.2); the item reappears as edited; its files survive because dead records' files are deleted only after 30 days |
| several records edited in one commit | merged record by record; no atomicity across records |

### 5.2 Folders, library, devices

| What | Rule |
|---|---|
| folder `name`, `color`, `parent`, `lock` | larger stamp per field; `created` from the smallest dot |
| parent that does not exist | the folder is shown at the top; items' references to missing folders are ignored |
| cycle (A under B, B under A) | the folder in the cycle whose `parent` stamp is largest goes to the top (ties by id); the user is told once |
| library record, device records (kind `n`, `d`, any other kind) | `MetaDoc`: each field by its own stamp; fields where siblings disagree are reported (concurrent password changes show a notice) |
| vault records | written once; the smallest dot decides if there were ever two |

### 5.3 Locked folders

- A device without a folder key replicates and forwards the sealed versions unchanged.
- **The lock wins:** an item is hidden if any sibling is sealed with a key not opened here and that key is a folder's current password, or if **any** locked folder above it is not opened (VERIFY_FINDINGS C2, C3: an item in two locked folders, or in a locked folder inside another, needs every key). "Above" follows the folders' **stored** parent links, each folder visited once (`Tree::above`), not the shown tree: the cycle rule lifts a folder on screen only and never takes it out of a lock (C1). Sealing stays under one key (`Tree::key_of`: the nearest locked folder, the item's folders in id order).
- A sibling sealed with a vault key that is no longer current anywhere (changed, removed, folder deleted) is not broken: the item is listed as needing the old password (`View::needs_key`); entering it opens the version, and the item is re-sealed with its current key.
- **The one automatic write:** when every sibling is readable and some sibling is sealed with another key than the one its folder now requires (`Access::Reseal`), the device seals the merged document under the required key and puts it. It goes towards a lock whenever the required key is a folder password; back to DK only when no folder has any of the siblings' keys as its password any more (a user removed or changed those locks, C1). An item moved out of a locked folder while another device sealed it there stays sealed with that key, shown to whoever has it open, until a user edits it. The result satisfies the condition, so it cannot fire again. Every other merge waits for a user edit (sealing uses random nonces, so two devices "tidying" the same conflict would make new siblings forever).
- A record that does not open although its key is open, or that names an unknown vault, is counted as broken, never shown as empty.

### 5.4 Equal content shown as one (`core/src/dedupe.rs`)

The store keeps every record; the view groups the **shown** items (in `View::items`, per record) by (lock scope `ItemView::scope`: every locked folder above the item, `ch`) and shows each group of two or more as one entry (`View::groups` by representative id, `View::rep_of` member → representative; `View::entries()` is what the user sees). Items without `ch`, hidden, needing an old password or broken are alone. Merging writes nothing.

| What | Rule |
|---|---|
| representative | the smallest member record id; it names the entry in the window, selections and blob requests |
| `name`, `star`, `annotation`, `url` | larger stamp across the members' merged documents, ties to the smaller record id |
| `cite` | the representative's (with its `_h.cite` stamp) |
| tags, folders | per element across members, as siblings (both sides' tags and folders show) |
| file group | the representative's (each record keeps its own file key and blobs) |
| trash | in the trash iff every member is, or was out of it only before the latest **covering** trash of a member: a trash written after the record's hash was known (`_h.deleted > _h.file`, `ch` set), i.e. a trash of the entry. A trash older than the hash (one of two old duplicates thrown away) covers only its record. So merging alone never moves an entry into the trash, and a copy added or restored after the trash brings it back |
| lock scope | the entry's `scope` (and its sealing folder `vault`) are the group's, never derived from the merged folder set |
| edits | `dedupe::plan_edit`: the edit is applied once to the merged document (its stamps beat everything this device sees) and every member is written with the result, keeping its own file group and its own trash state unless the edit changed them; one commit |
| folder lock changes | a group whose members would end up under different keys is written as one (`Session::reseal_groups`; the same in wasm `merge.edit_folders`), so it moves into or out of the locked folder whole |
| add of a known file | `Merger::find(scope, ch)`: no new record; `dedupe::apply_add` adds the add's folders, tags and address and restores from the trash |
| 정리 (tidy) | `dedupe::plan_tidy`: the merged result written to the member the app chose to keep (trash state set to what the entry showed), the other records deleted, one commit; files go after the usual 30 days. The app keeps a member whose original is on this device (the representative if it is; for a clip or a link item, one whose preview is here, else the first) and refuses when no member's original is here (`Session::tidy`, web `tidyEntry`): the copy of the file that surely exists is the one kept |
| back-fill | a device hashes originals it holds for shown records without `ch` (desktop: background thread, 500 per commit, paused 2× the batch time, at most ~⅓ of a core, window shown or not; web: idle batches after a refresh) and writes `set_ch` only if the record still has no hash and the same file key |

The incremental `Merger` keeps a content index (`dedupe::Grouper`: key → shown records, record → key, key → representative; member documents are decrypted again when their group is regrouped, not kept) and regroups only the keys of records that moved or were decoded again; `Changes::entries` (ids whose entry may have changed) and `Changes::replaced` ("X is now shown as Y") drive the window. The full `merge::view` stays the oracle (core/tests/sim.rs compares them, and the reports, at every step).

Window and page: entries carry `members`; the desktop's `Update::replaced` and the page's `merge.changes` `replaced` move the selection, the large view and the inspector to the new id (any member id still edits the whole entry, so a stale id is harmless). The info panel / item sheet shows "같은 사진 n개가 합쳐져 있습니다 · 정리" (정리 asks first). An add that finds its file says "이미 라이브러리에 있어 합쳤습니다". Opening, exporting or sharing an original, and previews, use whichever member's blob is held here before asking peers; blob checks, transfers and the local-only badge stay per record (the badge shows if any member is local-only).

### 5.5 What a peer wrote and what is shown

A member of the library can seal any string into a record, and the record id travels outside the seal. The store merges and forwards all of it unchanged (merge, never refuse; refusing one record would stop the whole delta, and the replicas could never be equal again). The merged view, the one way both apps read the library (`view`, `Merger`, `Tree::build`), checks what it hands on, so the desktop and the web follow the same rules. The stored documents are not rewritten.

| Value | Shown if | Otherwise |
|---|---|---|
| record id (item, folder, vault, library, device) | 1–64 ASCII letters, digits or `_` (`safe_id`) | the record is not in the view |
| `ext` | 1–10 ASCII letters or digits (`safe_ext`) | empty |
| `mime` | `[a-z0-9.+-]+/[a-z0-9.+-]+` (`safe_mime`) | empty |
| clip source `clip.src` | as a record id | empty (the original is then looked for by content hash) |
| folder `color` | `#rrggbb` (`safe_color`) | empty |
| item `cite` | filtered by `Cite::shown`: lengths and formats as `Cite::tidy` (title 500, name parts 200, abstract 3,000, others 300; at most 100 authors and `more`; control characters removed; invalid `issued`/`doi`/`pdf` empty; unknown `type` is `article`) | each field as `Cite::shown` leaves it (empty fields left out of the JSON) |

The page escapes ids when it builds markup and checks the colour again (`web/tests/html_escape.mjs`).

---

## 6. Local stores

### 6.1 Desktop (`store/`)

```
<library folder>/
  keys.json          {salt, iter, wrapped_dk} (+ .bak; keys.json.new while a password
                     change is between its commit and this file: the prompt says so, D2)
  lock               held (OS file lock) by the one process that has the folder open (D8)
  library.json       snapshot {format: 1, seq, rep: core Snapshot} (+ .bak)
  journal.jsonl      units since the snapshot
  thumbs.pack/.idx   sealed previews back to back; index "id offset length kind fnv32" or "id -"
  boards/<id>.thumb  a mood board's card picture drawn on this computer (sealed; not synced, not backed up)
  files/ab/<id>.bin  sealed originals, sharded by the first two id letters
  files/ab/<id>.bin.bad, <id>.thumb.bad   held copies that stopped opening with the item's
                     key, kept until a replacement is stored (A3)
  graves.json        when the files of dead records were first seen dead
  frozen/<epoch>.json  replicas left behind in key epochs, read only (PROTOCOL §12.7 "Frozen replicas";
                     the web keeps the same bytes in IndexedDB meta "frozen:<epoch>")
  tmp/               up-* uploads in progress, in-<kind>-<id>.part resumable downloads
                     and in-<kind>-<id>.len, the length known to be on disk
%APPDATA%\Gleanash\
  config.json                     settings
  devices\<hash>.json             device markers (§4.7)
  sync\<path hash>.json           LibSync: `instance` (transport instance id); `relay` (a cache: the
                                  library record's `relay` wins and is copied here, D1); `relay_noticed`
                                  and `moved_noticed` (marks that keep each move to one notice);
                                  `mine` (the relay this device last wrote itself); `prev` (relays left after
                                  a tie, each with its deadline)
  sync\<path hash>-state.json     the sync engine's SyncState (§8.6)
  keys\<path hash>.bin            DPAPI-protected DK, if enabled
```

On the Mac, the iPhone and the iPad the app's own folder is `Library/Application Support/Gleanash` in its container (the key is in the Keychain). The iPhone app's library is `scrapbook/` in there.

- **Journal:** one unit per local commit, applied remote delta, full reconcile, repair (`restore`: versions lost here taken back at equal vectors, §8.2), key-epoch move or device-id rotation, written with one `write` as two lines: `{"seq":n,"u":{…}}` and the commit marker `{"c":n}`. Replay applies a unit only when its marker is complete and runs the **same core call** again (`local` must continue the counter exactly); the core is deterministic, so vector and horizon come back exactly. At open the journal is read up to its first break (a line that is not a body followed by its commit) and cut there: a torn tail, and also a garbled one with whole units after the damage (VERIFY_FINDINGS D7; before, that refused to open).
- **One process per folder:** `Store::open` takes an OS lock on `lock` in the folder (released when the process ends, also when killed); a second opener (another window, app profile, or computer on a share) gets `InUse` with a clear message (D8). Within one process an opener waits up to 10 s for a store being let go.
- **Commit:** apply in memory, append the unit inside the store lock, return. The background writer (`store-writer`) fsyncs every **0.4 s** on a duplicated handle outside the lock, then writes the device marker, then raises the durable mark. `flush_now` does the same at once (about 1 ms) when peers wait.
- **Compaction:** when the journal outgrows max(8 MiB, snapshot size): snapshot written to a temp file, fsynced, the old one kept as `.bak`, renamed; then a new journal holding only later units is written and renamed over the old one. At every instant snapshot + journal give the whole state.
- **Sweep and grace (A10, A14):** the sweep flushes first and judges "dead" with nothing unsynced, holding the store lock until the files are gone; a record that comes back loses its grave at once (the 30 days start again from the next sweep that sees it dead); the pack drops no preview at open. **After an open nothing is deleted until the replica caught up:** the grace counts from when a delete was first seen *here*, so a device that was off for longer than the grace would otherwise delete, seconds after it starts, the files of an item another device brought back meanwhile, before the sync brings that edit. The background sweep (and the web's housekeeping) only keep the graves up to date until the sync engine's status says `caught_up` (a connected peer finished its hello and listing and this replica durably has everything it showed: `Store::caught_up`, web `Store.caughtUp`) or an hour has passed (`Options::sweep_hold`, web `SWEEP_HOLD_MS`; a library alone on this device still gets its space back). A device that stays offline for weeks and then meets the only device that revived an item is not covered by this. A download's reset length record is fsynced (D6).
- **Files:** originals are streamed to `tmp/`, fsynced and renamed into their shard; previews are appended to the pack, whose entries carry an FNV-32 checked on every read. Files are written before the commit that refers to them. Downloads from peers go to `tmp/in-…part` and are fsynced, checked (§3) and moved into place, or appended to the pack, when complete. **Resuming is safe after a power cut:** at least every 1 MiB (and when a download is put down) the part is fsynced and only then its length recorded in `in-…len` (`<len> <check>`); opening a part cuts it back to the recorded length, so a tail a power cut left damaged or half-written is never built on, and a missing or torn record means starting over (`store::tests::power_cut_during_a_download_resumes_only_from_durable_bytes`). A download of a large original that a direct path was carrying is not dropped when the path falls back to the relay tunnel (which may not carry it): its part stays, as when the connection drops, and it resumes from there once a direct path is back. **Only verified segments are progress:** when the item's key is known as a download starts, the sync host checks its segments as they arrive (`fileseal::PrefixVerifier`) and the recorded length never goes past the last whole segment that opened (0 or 33 + j·(64 KiB + 16)); a resumed part is checked again and cut back to its verified prefix (`power_cut_at_every_byte_resumes_only_from_verified_segments`, `sync/tests/live.rs` scenario 4). The final check is still the whole file as it is on disk. Imports larger than 64 MiB are sealed while they are read, the content hash computed in the same pass (`Session::add_path`); exports, "open in another program" and drag-out stream the plaintext into their file a segment at a time. "Open in another program", copy and drag-out write that file as a temporary copy under `%TEMP%\gleanash-plain\<instance>` (`src/plaincopies.rs`): the app deletes it when it is no longer needed (15 minutes unused, the clipboard changing, re-locking, closing; the full list of triggers: docs/DESKTOP_IPC.md) and shows the person how many exist; an export to a folder the person chose is never deleted. When the keep folder setting is on, a file dragged out there and dropped on another app (not Explorer) is kept like an export: it leaves the copy ledger and the app never deletes it. Files of dead records are deleted 30 days after they were first seen dead (sweep every 10 minutes), so a concurrent edit that revives an item still finds them; after an open, only once the replica caught up or after an hour (above). Abandoned `tmp/` files go after 7 days.
- Serving a file never lists a directory: originals are indexed once at open (the shard folders are listed then), previews are a hash-map lookup plus one positional read. Only the 10-minute sweep lists `tmp/`.

### 6.2 Browser (`web/js/1a-store.js`)

```
IndexedDB "gleanash-p2p"
  meta       lib {lib, created, format}; keys {bundle, dk, room, psk, inst, epochs, path, links, ring0} (CryptoKeys);
             member (identity, chain, documents, intents, follow, lingers: §6.3); relay (a cache of the library
             record's `relay`); relay_prev (the relay to fall back to after a move, while the new one has not
             answered: 30 s, then retried every 10 min); relay_retry (when to try the new one again);
             relay_noticed and relay_failtold (`<relay>|<stamp>`: the move and the fall-back have each been announced once);
             relay_qr (`<relay>|<stamp>`: the record state a relay from a QR or link stands over, so an old
             address arriving in a merge cannot pull the page back); peer_seen (when a device was last met; it drives the
             7-day notice); settings; sync (SyncState)
  snap       "s" {seq, text, gen, epoch, cuts, fps, log}: core Snapshot covering journal units ≤ seq, the replica's key
             epoch, cuts and path fingerprints (set after every open), the own-edit log (compacted), a generation (new on a fresh replica)
  journal    autoIncrement seq → {t:"local", dev, n, ops, log?} | {t:"delta", d} | {t:"full", l, f} | {t:"restore", l, f}
             | {t:"rotate", dev} | {t:"epoch", e, cuts, fps, dev}
  blobs      {k:"<id>/<kind>", size, where: "opfs" | "idb" | "part", total, got, used, dead}
  chunks     [k, offset] → bytes (files when OPFS cannot write; partial downloads)
  localonly  item id → {at}: originals added here that no archive device has confirmed, put in the
             same transaction as the commit that adds the item (A4), kept when the item is deleted
             (A5: another device's edit may bring it back) until housekeeping removes its files
OPFS "gleanash-<library id>/<id>.<kind>"
```

- **Commit:** the core applies the ops and issues the dots in memory; the unit is written in **one readwrite transaction with `durability: "strict"`**; only after it completes is the durable mark raised. The dot counter is not stored separately: it is whatever replaying the units gives, so a commit and its dots persist together or not at all. A failed transaction reloads the replica from disk.
- **Open:** snapshot + replay of the later units (the same core calls, a local unit must continue the counter), digest checked. **Compaction** every 300 units: snapshot written and covered units deleted in one transaction.
- **Edits are prepared outside the replica** (Web Crypto is asynchronous): a commit names the dots it is based on (`expect`), and the core refuses it with `Changed` if the record moved meanwhile; the edit is rebuilt (up to 5 times).
- **Files:** written to OPFS with `createWritable` (a swap file replaced on close) as they are sealed, a segment at a time (`Blobs.putSealed`; a picture is hashed in memory, a file over 64 MiB is hashed while sealed with an incremental SHA-256), or as chunks in IndexedDB where OPFS cannot write. Reads are ranged (`Blobs.source`: `File.slice` on OPFS): a video plays through the service worker, which answers `/__orig/<token>` Range requests by asking the page for the bytes; the page decrypts only the covering segments (`web/js/4a-stream.js`, `web/sw.js`; the worker holds no keys). Without a controlling service worker the viewer decrypts the whole file as before. Downloads from peers are appended chunk by chunk, each chunk together with the new `got` in one strict transaction (resumable after a reload at `got`); when the engine starts, partial downloads whose pieces do not add up to `got` start over (`Blobs.checkParts`). A complete download is checked (§3) streaming over its pieces and copied piece by piece to OPFS, or dropped if it does not open. Previews are kept within 500 MiB and opened originals within 1 GiB (LRU, defaults in `settings`, lowered to 15 % / 25 % of the browser's free quota when that is less: `Store.budgets`); out of space, the leader evicts at once whatever the budgets say, and an original is asked for only when `2 × its size + 64 MB` fits, while a file that does not fit stops only file requests, not records; **an original is evicted only on a `cache` device and only if the engine's `may_evict` allows it** (an archive acknowledged it for the key this record names; never a local-only one) (A2). A held file that stops opening is quarantined (`q:<id>/<kind>` entries), not deleted, until a replacement is stored (A3). Files of dead items are deleted after 30 days.
- **Several tabs:** every write runs under the Web Lock `gleanash-store` after catching up with units other tabs journaled (each tab's replica is the journal's state before it writes, so no dot is issued twice) and is announced on the BroadcastChannel `gleanash-store`. One tab holds the Web Lock `gleanash-leader` while it lives: it does housekeeping and runs the sync engine (§9.2).
- **A browser without Web Locks** (none of the current ones) gets one tab only, because two tabs there could issue the same dot: the first tab owns the store; a later tab asks "anyone here?" on a BroadcastChannel and through `storage` events, the owner answers from its event handlers (so a background tab answers too), and the later tab shows "이 라이브러리는 다른 탭에서 이미 열려 있습니다…" without opening the store (`HStore.claimTab`; tabs opening at the same moment compare their claims and the earlier one wins). Tested in `web/tests/store_crash.mjs` with `navigator.locks` deleted. Known limit (VERIFY_FINDINGS D9): this rule relies on the owner's answer arriving within 700 ms (`CLAIM_MS`); a tab so starved that it cannot answer in time lets a second tab open the store, which could then issue the same dot (`Tabs.lean` `catchup_needed`). Every current browser has Web Locks, which this rule only stands in for.

### 6.3 Browser: membership and key epochs (disconnecting devices, `web/js/1e-member.js`)

The web side of the desktop's `src/member.rs`, in the same order of operations; the core
(`member.*`, `rekey.*`, `admit.*`, `keychain.*`, `carry.*` in core.wasm) decides and builds every
signed text and AAD, the page does the Web Crypto (`0-crypto.js`) and the storage.

- **Identity** (format v4, docs/PQC_DESIGN.md): an ML-DSA-87 signing key and an ML-KEM-1024
  recipient key, in `meta.member.ident` as their seeds (32 ‖ 64 bytes) sealed under a
  non-extractable AES-GCM key; the seeds cross into `core.wasm` only as bytes for one call. A
  new library's id is bound to the creator's signing key (`member.bound_lib`, `s…`); a library of an
  earlier format is refused when opened. The member record (kind `m`, write-once) and the device record's `member` / `msig` are
  (re)written at every open.
- **Key ring**: `keys.epochs[n]` = {dk (AES CryptoKey), room, psk (HMAC CryptoKey)} for each epoch of
  the path, `keys.path`, `keys.links` (forward links), `keys.ring0` (DK₀ sealed under a local
  non-extractable AES key, for admissions). Versions are opened with the key of their `e`; writes are
  sealed with the current key. Raw key bytes exist only inside one call and are wiped: issuing (the new
  key: wraps, link, room secrets), following (my unwrapped key: link, room secrets), admitting (the ring
  DK₀‖…‖DK_E, rebuilt from ring0 and the links, wrapped to the new device), joining and changing the
  password (the ring from the password bundle and the links). Non-extractable keys keep key bytes out of
  storage; they do not hide the ring from code running in the page (the links open with them).
- **Own-edit log**: `replica.commit` takes per-op plaintexts (`plains`: what it writes, what it was
  built on when that is not the record's own merged document, or an intent) and returns the
  `carry::edits_of` entries, journaled in the commit's own unit (on disk iff the commit is) and compacted
  into the snapshot. Every commit of the app goes through `writeOps` → this path: a merged entry's edit
  is diffed against the entry's write without the user's change (`merge.edit_items` gives `before`),
  re-seals log nothing, a tidy logs its intent, the hash back-fill and replays log their fields (the `palette_w` back-fill logs nothing).
- **Issuing** (`memberDisconnect` → `issueNow`): the rekey, the key ring, the membership state and an
  epoch unit (new epoch, its path's fingerprints and a new id `<base>0<n>_<fp>`, PROTOCOL §12.7) in **one** IndexedDB transaction
  (`HStore.setEpoch`); then the forward link as the first commit, the own log replayed, the engines
  restarted in the new room with the old one lingering.
- **Following** (`Note::Membership` follow → `memberFollow`): keys from my wrap or an admission, then
  a fresh replica under an id of the new epoch (files and local-only marks kept), the emptied journal,
  the key ring and the follow state in **one** transaction (`HStore.resetReplica`); the main engine gets
  the cut (`base_cut`), `base_ready` replays the compacted log (`carry.replay`, pending entries retried
  after later syncs: a record not here yet, a locked folder's key not open, or a record deleted after
  the cut, which an edit concurrent with that delete may still bring back: VERIFY_FINDINGS Q5), then the old device entry moves to the new id and removal intents left are issued
  again. Whichever tab leads next resumes from the stored state (§9.2).
- **Epoch labels** (VERIFY_FINDINGS G4, PROTOCOL §12.7): versions carry `e` and the epoch's fingerprint
  `ef`, replica ids `<base>0<n>_<fp>`; the guard (core) takes only labels of the replica's own path, so a
  replica left on a sibling branch (same number, another rekey) is refused after a move. The fingerprints
  of the path (`rekey.cuts` → `fps`, `member.path_fps`) go with every epoch change (issue, follow, join).
  A store from before them (epoch ≥ 1, `snap.fps` empty) is upgraded once at open (`upgradeLabels` in
  `1e-member.js`, desktop `member::upgrade_labels`): an epoch unit with its own epoch and the key ring
  path's fingerprints relabels its versions and continues under a labelled id.
- **Engines**: one per room: the main one in the device's epoch, and a lingering one (`sync.new
  {linger}`, a `NullHost`: documents only) for each of the last 3 older epochs for 180 days, each with
  its own relay connection without direct paths, only while the app is open (up to 4 WebSockets per
  library). Documents that arrive are verified in Web Crypto and handed to every engine with what
  verified; `admit_wanted` signs an `Admit` (needs ring0).
- **Pairing**: the joiner sends its public keys in `pair_hello` and stores the certificate chain, the
  documents, the path and the forward links it seals from the keys it opened; the offerer
  (`memberPairOffer`) certifies the new device for its epoch and sends the documents and the path (no
  links), and writes no member record: the new device writes its own once it has the library key. After
  a disconnection the offerer asks for the library password first and adds the ring under it (`pairOpts`,
  PROTOCOL §9.4). A re-pair (`memberRepair`) proves it holds a library key, gets an admission and the
  documents, keeps the store and follows; once a device was disconnected, one the offerer does not know
  as a member is taken only by a code shown with the unknown-device switch. A restored backup that hears of
  such a rekey before it re-pairs is `unknown` to the documents, not removed (PROTOCOL §12.7).
- **Screens** (`5f-tabs.js`): per device in the Devices tab who added it and Disconnect (the dialog with its
  three statements and the cascade checkbox), the progress "Changing keys · receiving again", the
  removed screen (wipe / keep my copy / re-pair by code, which a member refuses for a disconnected device), waiting, and after a disconnect the shortcuts to
  change the library and folder passwords.

---

## 7. Transport and pairing (summary; details in `docs/PROTOCOL.md`)

### 7.1 Relay (`relay/src/index.js`)

- `GET /v1/room/<32 hex>?id=<peer id>&inst=<instance>` upgrades to a WebSocket; **one Durable Object per room** (WebSocket Hibernation: idle rooms cost nothing; `ping` is answered by the runtime without waking the object). `GET /health` for checks.
- It announces presence (`welcome`, `join`, `leave`) and forwards binary frames `u8 n ‖ to-id ‖ payload`, rewriting the header with the sender's admitted id. It stores nothing (SQLite-backed class only because the free plan requires it; nothing is written) and logs nothing (`[observability] enabled = false`).
- Limits (`wrangler.toml [vars]`): 16 connections per room, 256 KiB per message including the header, 300 messages/s per connection (burst 600), 8 GiB and 200,000 incoming messages per room per UTC day (20 messages bill as one Workers request, so the message cap bounds a room's cost; `ping` is not counted). The daily caps and rate buckets live in memory and reset when the room hibernates (a soft cap).
- **`ALLOWED_ORIGINS`**: browsers (which always send `Origin`) may connect only from the listed web app origins; the desktop app sends no `Origin` and is always allowed. This keeps other web sites from using the relay through visitors' browsers; it is not authentication.
- Same id twice: same `inst` replaces the old socket (a reconnect); a silent (> 60 s) socket of another instance is replaced; a live one makes the newcomer refused (`dup`).
- **Which relay a device uses**: the library record's `relay` first, then the device's stored copy (`LibSync` / `meta.relay`), then the build default. The record is what the devices agree on; the stored copy is only a cache. The sync engine does not know which relay a session crosses (`sync/` is unchanged). A desktop may stay on an old relay too (`relay_old`, up to 90 days; `docs/PROTOCOL.md` §13); Go stays on one relay; when the new relay sends no `welcome` within 30 s of a move, Go goes back to the old address once and retries the new one every 10 min (§3.4, §3.9.3).

### 7.2 Sessions and paths

- **Handshake:** three plaintext frames (INIT, RESP, FIN); INIT is MACed with the PSK over a transcript that includes the room and both relay ids; an ephemeral ML-KEM-1024 exchange through the HPKE psk-mode key schedule (psk: an HMAC of the PSK over the transcript) gives direction-specific AES-256-GCM keys; key confirmation in both directions. The device id and kind are learnt only from the encrypted `open` message.
- **Session frames:** DATA (application messages and control, fragmented to ≤ 64 KiB, joined up to 64 MiB), BLOB (file chunks ≤ 64 KiB, not re-encrypted but authenticated by a GMAC over session, position, stream, offset and bytes), ACK. One reliable, ordered, exactly-once stream per direction with an 8 MiB credit window (the relay has no backpressure). On the tunnel, small frames are batched into one relay message.
- **Direct path:** after both `open`s the peer with the smaller id offers a WebRTC DataChannel; SDP and ICE candidates travel inside the session, so DTLS fingerprints are authenticated. STUN `stun.cloudflare.com:3478`, no TURN (the relay is the fallback). The desktop uses `str0m`, the browser `RTCPeerConnection`. Path changes (up or down, stalls) resend unacknowledged frames on the new path; the receiver's dedup makes that lossless and duplicate-free.
- Between `PeerUp` and `PeerDown` messages and chunks are delivered exactly once and in order per class; a message may overtake chunks queued before it, but no chunk overtakes an earlier message. After `PeerDown` everything in flight is lost and the sync layer starts again with hello.

### 7.3 Pairing (adding a device)

1. The existing device makes a 12-symbol code (Crockford base32, 60 bits, shown `XXXX-XXXX-XXXX`, valid 10 minutes, one use) and shows it with a **QR code of the web link** `<web origin>/#j=<code>` (the part after `#` is never sent to the web host).
2. Both stretch the code (PBKDF2-HMAC-SHA384, 200,000 rounds) into a pairing room and PSK and run the normal handshake there.
3. The existing device sends `{lib, relay, salt, iter, wrapped_dk}`; DK is still wrapped by the library password. The new device asks for the password, unwraps DK, creates its store with a new device id and joins the library room. Code (proximity) and password (authority) are both needed.
4. **Fails fast on a bad code:** a wrong, expired or used code leads to an empty room; when the relay reports it empty for 4 s, the new device gives up (`NoOffer`) instead of waiting. A room with someone who never answers gives up after 60 s. Five failed authentications in the right room withdraw the offer.
5. The new device **adopts the library's relay** from the bundle and stores it per library: desktop `LibSync.relay`, browser `meta.relay`. A later build's default relay therefore does not move an existing library. The desktop's built-in relay is set at build time (`GLEANASH_RELAY`); empty means offline until one is entered in the sync settings. A web app joining a library pairs through the relay it was built with (also the only one its Content-Security-Policy allows).

---

## 8. The sync machine (`sync/src/machine.rs`)

`Machine` is a sans-I/O state machine shared by both platforms. The host feeds it inputs with the current time (`PeerUp/Down`, `Path`, `Message`, `Blob`, `Duplicate`, `Changed`, `Durable`, `Tick`, completions of file reads and writes, user wants, `fetch_url`, `SetRole`) and carries out the actions it returns (`Send`, `SendBlob`, `ReadBlob`, `WriteBlob`, `FinishBlob`, `AbortBlob`, `Flush`, `Reconnect`, `Fetch`, `SaveState`, `Note`). Storage is reached synchronously through the `Host` trait: the desktop's `native::StoreHost` over the `Store`; in the browser the WASM replica (gated) plus a blob index JavaScript keeps current, and the units the machine applied come back to JavaScript to be journaled before any action of the same call goes out.

### 8.1 Hello, deltas, acks

- On `PeerUp` both sides send `hello {lib, device, v, h, digest, role, proto}` with the durable vector and, if exposable, the checksum. A peer of another library is ignored. A hello whose `v[my id]` exceeds my counter rotates the device id (§4.7) and reconnects.
- Deltas go out against my **belief** of the peer's vector: the last vector it showed (hello, ack, the `vs` of its deltas) joined with everything I sent since. They are pipelined, not stop-and-wait: the session is ordered and exactly-once, so the `for` precondition holds unless an apply failed, and then the receiver says hello again (at most every 2 s per peer).
- A delta is split into `delta` pieces of about 192 KiB of record JSON and a `delta_end {for, vs, chunks}`; the receiver applies only a complete set (missing or repeated pieces: hello again).
- After applying, once that is durable (the machine asks for a flush and waits for `Durable`), the receiver sends `ack {v, digest}` to **every** connected peer (A1, F1). `safe_v` (what archives hold) learns from archives' hellos and acks, and from their deltas' `vs` only their own entry (their own dots leave only when durable).
- **Forwarding:** a local commit goes to every ready peer at once; after applying a peer's delta, every peer gets a delta after 100–300 ms of jitter. An ack or delta arriving meanwhile raises the belief, and the forward comes out empty and is skipped; since acks go to everyone, a change made on one of n devices crosses n−1 links as payload (measured in §11). With three or more devices the same version may still arrive twice when an ack is slower than the jitter; the join makes that harmless.
- **Catch-up (F2):** a large first delta (≥ 2,000 records) goes out at once only on a direct path; the receiver holds the others with `ack.hold` while it takes one, and drops a second one that still comes (hello again afterwards). See PROTOCOL §12.2.

### 8.2 Full reconcile

- If my `delta_for` answers `NeedFull`, I send my **listing** (`full` pieces + `full_end {vs, hs, chunks}`) instead, unasked; deltas to that peer wait until its ack covers the listing's vector.
- The receiver asks for the versions it lacks in `full_want` messages (≤ 4,000 dots each); the sender answers each with `full_data` pieces (the last one `last: true`), or `full_gone` if it no longer has some, after which the receiver starts over with `full_req`. When every `full_want` is answered, the receiver applies the whole reconcile as one unit and acks.
- `full_req` asks the peer for its listing (sent after a mismatch, §8.3, and after `full_gone` or missing versions).
- A delta, listing or reconcile without progress for 60 s is dropped and the exchange restarts with hello.

### 8.3 Proof of consistency

- When a hello or ack shows the same vector as mine with a different checksum, I ask for the peer's listing (`full_req`): every time it happens, unless a repair with that peer is under way, the first at once and each further one after a back-off (2 s doubling to 10 min per peer).
- `full_end` carries the sender's checksum taken with the listing. When I end a full reconcile with the listing's vector but another checksum, either I lack versions the listing names that my vector covers (lost here; the join would treat them as deleted): then I fetch them and take them back (`Replica::lost_wants`, `restore_lost`, journal unit `restore`), a union that drops nothing on either side (VERIFY_FINDINGS A7; an `again` listing received from an older peer is taken as a union too); or I hold exactly the listing's versions: then the same versions have different contents somewhere, and the machine reports `Diverged` (logged, shown in the window and the web app's sync sheet, and it stays so: no more repairs with that peer) until "compare again" restarts the engine.
- Covered by `sync/tests/sim.rs`: `second_mismatch_in_a_session_is_repaired_too`, `simulation_with_damage` (replicas damaged at random: every mismatch repaired, up to 15 repairs in one session, no false `Diverged`), `digest_mismatch_is_loud`.

### 8.4 Files (previews and originals)

- **Who fetches what:** an `archive` device back-fills every original and every preview it lacks (rescan at most every second after changes). A `cache` (Gleanash Go, an iPhone by choice) fetches previews only for what is on screen (batched, at most 24 outstanding) and originals when opened; `backfill_previews`, which would make a cache fetch every preview, is off on every platform. Items that have no file (address-only items, no preview) are left out.
- **Requests:** `blob_want {id, kind, offset, user}`, offset = bytes of an unfinished download known to be on disk. Per peer at most 4 user requests and 2 back-fill requests in flight; user requests first. A holder is chosen preferring a direct path, then a peer that offered the file, then an archive. No connected holder: the request is parked with backoff (30 s doubling to 1 h); a user request reports "unavailable" (or "waiting for a direct connection" when the policy, not the holders, is the reason), and the window says where the original is ("The original is on … · offline"): one rule on both platforms, `gleanash_sync::where_original` (the web app calls it in core.wasm as `sync.where_original`): the archive devices that are not connected now; if there are none, every other device that is not connected now; never this device and never a connected one.
- **Ids and sizes from peers:** files are requested and served only for ids of 4–40 lowercase letters and digits; other ids in `blob_want`, `blob_offer` or `fetch_url` are answered as missing or refused, so a peer cannot make a device touch a file name it chose. One `blob_offer` is taken up to 2,000 ids.
- **Serving:** the sender answers `blob_start {id, kind, stream, offset, total}` and then sends the bytes as transport BLOB chunks of 64 KiB on that stream (at most 4 streams and 2 file reads at a time per peer, user streams first), or `blob_none {reason}`: `missing`, `tunnel` (policy, ask again on a direct path), `busy`. A chunk the transport does not take (window full) goes back to the machine and is offered again later, in order.
- **Receiving:** chunks must continue exactly at the expected offset and stay within the announced size (otherwise abort and ask again; empty chunks are ignored; a file announced larger than 4 GiB, or a preview larger than 64 MiB, is refused). When all bytes are in, the host makes the file durable, checks it with the item's key (§3, streaming; on the desktop the segments were also checked as they arrived, which bounds the resume point) and puts it in place unless it does not open; then `blob_have {id, kind, verified}` goes to every peer for an original (any of them may be waiting to drop its copy) and to the sender for a preview. `verified` only for a copy that opened here; a copy this device cannot check is acknowledged as "stored, unverified", which lets nobody drop a copy, and is checked again whenever more can be opened (`Recheck`, after every re-merge on both platforms). The acknowledgement is sent only while the copy is still in the blob index when the send action runs: a cache that evicted the file after checking it (on an archive's acknowledgement) does not vouch for it (D11). A stream without progress for 60 s is asked again.
- **Who may drop an original:** a `cache` device (Gleanash Go, an iPhone by choice; never a computer) drops (evicts) an original only after an archive acknowledged its own copy as verified for the file key the record names now (`may_evict(id, fk)`; the shortcut "received from an archive and opened here" was removed with A11: the archive need not keep the copy it sent under that key). An archive answering `blob_offer` for a file it holds checks that copy again first (it may have been damaged at rest; `VerifyBlob` on its own thread on the desktop): verified → acknowledged, unknown → unverified, does not open → deleted and fetched again from the offering device. **And only while that archive was seen alive recently** (OBLIGATIONS N2): a session with it now or within the last 7 days by this device's own wall clock (`Config::archive_seen_ms`, `SyncState.seen`: local, durable, never synced; a sighting dated after the clock now does not count), or two archives (by member id) acknowledged it for the key. A cache cannot tell a dead archive from an absent one; without this it kept evicting on a dead archive's earlier word until the person disconnected it. The window still allows eviction in the first 7 days after the archive's last session; the user is told about an archive unseen for 7 days (`Status::archives_unseen`). `sync/tests/sim.rs` and `web/tests/sync_sim.mjs` damage files on arrival and at rest and check that every verified acknowledgment is sent for an intact copy and that no device evicts an original while no other device holds an intact copy.
- **When a native cache drops originals** (`src/session_cache.rs`; the browser's rules are in §6.2): once those that may go take more than 1 GiB, the ones not opened for the longest time go, down to nine tenths of that, but none that was used in the last 10 minutes; with no room on the disk, all that may go; and when the person says so (`cache_clear`). The question (`Machine::may_evict_at`, with the file key of the record as the store has it now) and the delete are one step on the engine's own thread, only while the engine's role is `cache`, and not while a better file is being put in the place of an added one (the archives' word is about the old one). Previews are not dropped.
- **`blob_offer {ids}`** (≤ 2,000 ids per message): a device tells each archive peer which originals are only here; the archive answers `blob_have` for those it holds and fetches the others first. This is how a phone's new pictures reach the desktop.
- **`who_has {ids}` / `held_by {acks, v, epoch}`** (`hello.heard`): a device with local-only originals asks each peer that is not an archive which archives acknowledged them; the peer answers with the acknowledgements (`acks` ∪ `heard.acks`) and archive vector (`safe_v` ∪ `heard.v`) it knows. The asker keeps them in `SyncState.heard`, **separate from `acks` and `safe_v`** and for display only: `may_evict`, `offer` and `vouched` read only `acks`, so invariant 6 is unchanged and the original stays, and is offered, until the archive itself acknowledges it. Filtered on arrival by the asker's own view: only asked ids, `who` a member of its epoch and an archive in its device records (`Host::archive_whos`), the answer's `epoch` its own; `heard.v` is forgotten with the epoch (like `safe_v`) and `heard.acks` go when the archive stops being a member or an archive or the item dies.
- **Tunnel policy (decision 4), as implemented** (`serve_ok` on the sender, `ask_ok` on the requester):

  | File | Direct path | Relay tunnel |
  |---|---|---|
  | preview | yes | yes, while its sealed stream is ≤ 10 MiB (`BLOB_CAP`) |
  | original the user opened, sealed stream ≤ 10 MiB | yes | yes |
  | original that is local-only on a `cache` sender, ≤ 10 MiB | yes | yes (the sender pushes it; the requester may ask a cache that offered it) |
  | any original with plaintext ≥ 10 MiB, or any sealed stream > 10 MiB | yes | **no: waits for a direct path** |
  | any other original (archive ↔ archive back-fill) | yes | no: waits for a direct path |

  `user` is a priority, not an override. An archive does not push through the tunnel (`tunnel_push_from_archive`, off). Both ends enforce the rule: the requester does not ask a tunnel peer for a direct-only original and refuses an over-cap `blob_start`; the holder checks the sealed length again and stops a forbidden stream with `blob_none tunnel`, including when the path changes. The relay independently drops any BLOB frame (also inside BATCH) whose plaintext header says `offset + payload > BLOB_CAP` and closes the sender with 4031; it learns no item id, MIME or plaintext size. When a direct path falls back to the tunnel with over-cap unacknowledged BLOB frames, the transport resets the session instead of retransmitting them, and sync resumes after the re-handshake. The viewer shows "waiting for a direct connection" with no relay override. **Pausing originals:** a web device's switch "원본 보내기 잠시 멈춤" (cellular data) sets `Config::hold_originals`: the engine offers no original and answers every request for one with `blob_none tunnel` on any path (the requester waits as for a direct path); previews and records still go. Turning it off restarts the engine, whose new sessions offer the originals again. While originals added there are waiting and an archive is connected, Gleanash Go keeps the screen on (Screen Wake Lock) and says "모두 넘어갔습니다. 닫아도 됩니다." when the last one has gone. **Over 4 GiB:** an original whose sealed file is over `MAX_ORIGINAL` (4 GiB) is refused by every receiver, so it stays where it was added: Go asks before adding one, the desktop says so after the add, and the info sheet gives this reason next to "이 기기에만 있음".

### 8.5 Roles and "only on this device"

- Each device announces its role in hello, from its own device record. **The platform decides who may choose it.**
  - *A computer* (Windows, Mac) is always an `archive`: it keeps every original. No screen picks a role, and the command `set_role` is refused.
  - *An iPhone or iPad* is what the person chooses (`control::Options::roles`). A scrapbook made there starts as an `archive`, since somebody has to keep the originals. A device that joins is asked, `cache` being the default, and the device list changes it later. The choice is kept in `LibSync::role` too: a follow starts with an empty replica, and the device must not be recorded with another role in between.
  - *Gleanash Go* is always a `cache`: `ensureDevice` writes `cache` and `syncMyRole()` returns `cache`.
- `Input::SetRole`, `withdraw` and `may_evict` (invariant 6) work for any role, and the models and proofs (A6, A12) cover a device that changes role. An archive that becomes a cache keeps every original it held then (§8.6), so that frees no room at once.
- Only Gleanash can create a library, so a library has an archive from its first device on. One made in a `--dev-create` test build of the web app, or one whose every archive was disconnected or became a cache, has none. The device list then says "This library has no archive", and every original stays only on the device that added it.
- **What is shown includes hearsay.** `Status.local_only`, `local_records` and `local_writes` (and so the badges, the "only on this device" view, the count and the logout and disconnect warnings, which read the same numbers) are computed from `safe_v` ∪ `heard.v` and `acks` ∪ `heard.acks`. The machine's own sets (offers, what is served over the tunnel, `Status.local_only_blocked`'s candidates) stay on `safe_v` and `acks` alone; `local_only_blocked` counts only items still shown. `may_evict` is unchanged.
- The machine counts an item as **local-only** until an archive has it: some version of its record is not covered by the join of the vectors archive peers have shown (`safe_v`), or this device holds its original and no archive has acknowledged it with a verified `blob_have` for the key its record names (A11; the browser can tell the key, the desktop host cannot read records and counts any key). Acknowledged originals may be evicted by a cache. An original in a locked folder that no archive has opened stays local-only on the device that has it.
- **Local writes** (`Status::local_writes`, A13): every dot this device wrote, under its current id and every earlier one (`SyncState::mine`), that no archive has shown it has: deletes and non-item records (folders, devices, the library record) included. Zero means losing this device loses nothing.
- **An archive (every computer, an iPhone by choice):** per-item badges appear only when the library has another `archive` to compare with. When it is the only archive, one line says so instead of badging everything. After a join it also shows how much is still missing as the "downloading originals" band (`sync_status.originals_missing {count, bytes, …}`: originals the records name that are not on this disk yet; records in closed locked folders are only counted). Before the join it shows the free space of the chosen folder (`disk_free`; `docs/DESKTOP_IPC.md`).
- **A native cache:** `sync_status.only_here` names the originals that no archive has acknowledged and that did not come from another device (`SyncState::fetched` tells: the browser keeps its own mark, below), with their bytes, and counts the other changes made here that no archive has. The list shows them (`view: "onlyhere"`), and logging out warns of them. Until the engine has run once it is absent, and logging out says that it is not known yet.
- **Web (Gleanash Go):** the count shown is the originals added on this device that no archive confirmed yet (IndexedDB `localonly`, cleared when the engine reports the acknowledgment) plus the engine's local-only items that have a current version written by this device (or its previous id): pictures, address-only items, unsent edits, also those in locked folders not opened here (A8); and the engine's other local writes (deletes, folders, names). What came from another device is not counted. The logout warning names all of these.

### 8.6 The rest

- **Which addresses a desktop downloads** (`src/fetch.rs`): another device chooses them (`fetch_url`, address-only items), so only public internet addresses are connected to. The check sits in the HTTP client's name resolver, so it covers every redirect hop and the page's preview image, and the connection goes to the address that was checked; no HTTP proxy is used. The same rule holds for an address typed or pasted on that desktop.
- **`fetch_url`**: the web app cannot download other sites' images (CORS); it saves an address-only item and asks a connected desktop (preferring a direct path) with `fetch_url {req, url, id}`; the desktop downloads, writes the files, commits the record (a picture item, or a link item for a video page or an X post without tags) and answers `fetch_url_done {req, error?}` (2 at a time, 32 queued). Failures are retried after 5 minutes.
- **Persistent state** (`SyncState`, saved at most every 2 s): `safe_v`, the acknowledgments (`acks`: item → who → file-key identity; the older key-less `acked` set is read and dropped), this device's ids (`mine`), the originals it vouched for as an archive (`vouched`) and the mark that it may have vouched (`archived`, saved before its first acknowledgment leaves), the originals held here whose check could not tell (`unverified`, checked again on every `Recheck`, also after a restart), and, where the host asks for it (`Config::note_fetched`, the native app), which originals came from which member (`fetched`: for display only, neither an offer nor `may_evict` reads it), so local-only status, eviction and pending upgrades survive restarts. An archive also checks a held copy again whenever it is offered.
  - The state is saved whole, so a save costs its size (about 150 B per acknowledged original and archive: ~7 MB for 50,000 originals and one archive). Two changes only add what a crash may lose safely, and their save waits longer for a large state: about 1 s per 256 KB of the last save, at least 2 s, at most 30 s. They are an acknowledgment received (lost, the copy is only kept longer: local-only again until the next offer is acknowledged) and a new pin (lost, a demotion pins it anyway, below). Every other change (a withdrawal, a forgotten acknowledgment, `safe_v`, `unverified`) brings the save to the usual 2 s.
  - Pins without waiting: a pin only matters once its device stops being an archive (an archive never drops originals through `may_evict`). So an archive's verified acknowledgment leaves at once, in the call of its check, and its pin is saved lazily; only the mark `archived` is saved at once, before the first such acknowledgment ever, and the state is saved again before the first acknowledgment under a new device id (after a rotation), so the id is in `mine` before anything goes out under it (a device never takes hearsay about its own ids). When the device is a cache while the mark is set (`SetRole`, or at the start of the engine: the role changed while it was down, or a crash came before the demotion's save), every original held here is pinned (`Host::held_originals`: the store's file list, also files whose record is dead or was lost in a crash) and the mark cleared, in one immediate save; the pins are in memory first, so `may_evict` is false for them at once. While the host's file index is still loading (the web page before its first full `sync.blobs`), the demotion waits and `may_evict` is false for everything. The pins after a demotion cover every pin that saving each pin before its acknowledgment would have kept: what was vouched and is still held is pinned, what is gone has nothing to drop. A demoted device keeps every original it held then, not only those it acknowledged.
  - A received acknowledgment makes the next local-only recount look only at that id (it leaves the set when its record is covered and the original is now acknowledged for its key, as the full recount would decide). Any other reason for a recount makes it a full one, which also forgets the acknowledgments of dead records.
- **Hostile but authenticated peers** (`sync/tests/hostile.rs`): delta and listing pieces are assembled up to 1 GiB (`wire::MAX_ASSEMBLED`), then dropped; `full_want` is answered only up to 4,000 dots per message and 4,096 waiting messages per peer; answers nobody asked for, or more than asked, are dropped; `fetch_url` needs a valid id and an address under 8 KiB. The transport ignores relay-announced ids beyond 256 peers (`net/src/engine.rs` `MAX_PEERS`). What an authenticated device can still do is listed in §12.
- **Configuration:**

  | | desktop | iPhone, iPad | web |
  |---|---|---|---|
  | role | fixed `archive` (device record) | the person's choice (device record, `LibSync`) | fixed `cache` (device record) |
  | tunnel limit for originals | fixed: plaintext 10 MiB / sealed `BLOB_CAP` 10 MiB, no user override | same | same; old `tunnelLimit` ignored |
  | back-fill previews | yes | as an archive | no (never an archive; `backfill_previews` is `role === "archive"`) |
  | can fetch web addresses | yes | yes | no |
  | create a library | yes | yes | no (only a `--dev-create` test build) |
  | direct paths | setting, default on | on | on |

---

## 9. Threads and locks

### 9.1 Desktop

```
main (Tauri window and tray event loop)
 ├─ gl-events: forwards dispatcher events to the page and updates the tray
 ├─ gl:// protocol workers: media reads and protocol IPC
 ├─ session-watch: Event::Applied / Rotated from the store → one re-merge per burst; on Rotated
 │    the clock's device id and this device's entry (`ensure_device`), except while an issue or a
 │    follow runs: those do both themselves, after the new keys, and the follow moves the entry
 │    from its old id once the base is in (`move_device_entry`, as the web's `moveDevice`; G9)
 ├─ store-writer: fsync every 0.4 s → marker → durable mark; compaction; sweep every 10 min
 ├─ gleanash-sync (native.rs): the Machine; drains transport events, ticks every 20 ms,
 │    reads and writes files synchronously, flushes on demand, never blocks on the network
 ├─ sync-events: engine notes → window; verifies arrived files with the item's key
 ├─ gleanash-net (engine), gleanash-net-relay (WebSocket), gleanash-net-udp (once a direct path is tried)
 └─ short-lived: gleanash-fetch (one per fetch_url), gleanash-pair-offer, preview batching
```

| Lock | Protects | Held for |
|---|---|---|
| store `st` (mutex) | replica, journal handle, pending bytes, marker state | an in-memory apply plus one journal `write`; exposing reads |
| store `writer` (mutex) | one flush / compaction / sweep at a time | taken before `st`, never inside it; the fsync runs on a duplicated handle with `st` released |
| preview pack (mutex) | append position, index | one append / one lookup |
| `originals`, `graves`, `watchers` | file index, dead-file times, event subscribers | a set operation |
| session `merger` | the kept merged view (one entry per record, by version set) | an incremental update; taken after the store lock, never before it |
| session `keys` (RwLock), `dirty`, `shown`, `clock` | keys, ids changed since the last refresh, what the window shows | a copy or a lookup |
| session `refreshing` | one re-merge at a time | the re-merge |
| `LiveState.node`, `status` | the engine handle, the published status | a call into the engine's channel |
| transport `budgets`, `room`, `events` (net), engine `status` (sync) | send budgets per peer, the room list, the event queue; the published status | a lookup or an update |

The window never waits: commits run on worker threads (an exposing call may fsync), and the engine applies remote changes to the store itself; the session only re-merges after `Event::Applied`, so nothing is applied twice. `Store::commit_with` builds an edit from the replica and commits it under one lock, so a remote delta cannot slip in between. Poisoned mutexes in the store, the session, the sync driver and the transport are recovered (`unwrap_or_else(|e| e.into_inner())`) instead of taking the app down.

### 9.2 Web: the leader tab

- Exactly one tab per browser profile holds the Web Lock `gleanash-leader`; it runs housekeeping (compaction, deferred deletion, LRU eviction) and the sync engine with its relay connection. The other tabs show the leader's status and send it their wants (previews, originals, "compare again") on the BroadcastChannel `gleanash-sync`. All tabs share one device id and one instance id, so when the leader closes, the next tab takes the lock, starts its engine, and the relay hands the room slot over; peers see a restarted session.
- `HSync.Engine` (`1c-sync.js`) feeds one input at a time and carries out its actions strictly in order, awaiting file reads and writes and feeding their completions back before the next outside input. Transport handlers return its promise, so a busy engine holds the peer back (receive backpressure). Inputs that may change the replica (`hello`, `delta_end`, `full_end`, `full_data`, `duplicate`) run inside the store's write lock, and their journal units are written (one transaction each) before any action of the same call. A failed journal write reloads the replica and restarts the engine from the saved state.
- The app syncs only while open; it reconnects at once when it comes online or visible again, and closes its connection on `pagehide`.
- A tab that becomes leader first catches up with the journal and reads the key ring and the membership state again, then starts the engines: a follow left by a closed leader resumes there (its cut, or the replay). Other tabs read the ring again when the leader moved epochs and re-open what they had opened.

### 9.3 The iPhone app: front and background

The threads and locks are the desktop's (§9.1), without a tray. iOS stops an app a moment after it left the screen, and may end it later without telling it.

- **Off the screen** (`Shell::rest`, `mobile-tauri/src/lib.rs`): the app asks iOS for time and goes on syncing as long as another device is being brought up to date, a file is on its way or shares are being taken in: until nothing of that happened for 1.5 s, at most 20 s. Then it closes its connections and puts the store down (`Store::rest`, §4.7), and gives the time back. From then on iOS may end it at any moment; the next start keeps the device id.
- **On the screen again** (`Shell::wake`): back to the relay, and what was shared meanwhile is added. A rest that still waits stops.
- **A suspended app must not hold a file lock in a shared folder:** iOS ends it for that. So the library, whose `lock` is held while it is open, lies in the app's own folder and never in the App Group.
- Nothing is synced or fetched while the app is closed. An iPhone that is an archive has to be opened to take new originals.

---

## 10. Durability and crash guarantees

| Event | What happens | Proved by |
|---|---|---|
| Desktop process killed or crashes | **No local commit is lost**: each is in the journal (one `write`) before `commit` returns. The store continues under a new device id (not closed cleanly, A9); every dot that was durable under the old one is kept. | `store::tests::process_killed_right_after_a_commit_loses_nothing`; `store/tests/kill.rs` `killed_after_confirmed_commits` (a real child process killed mid-burst, blobs included, frequent compactions) |
| Desktop power failure | At most the last 0.4 s of local commits is lost (less while peers are connected: they trigger a flush). The state is exactly the one after the last complete unit, never half of one (a garbled tail is cut like a torn one). Nothing a peer may have seen is lost (acks and hellos show only fsynced dots, A1); the store continues under a new id (A9). | `power_cut_at_every_byte_of_the_journal`; `durable_mark_never_ahead_of_what_survives_a_cut`; `crash_between_journal_fsync_and_marker_write` |
| Power failure while journaling a remote delta | All or nothing, vector included. | `power_cut_while_journaling_a_remote_delta_is_all_or_nothing` |
| Crash during compaction | Restart at the exact final state from every intermediate step. | `crash_at_every_step_of_compaction` |
| Damaged preview pack or index | A preview comes back exactly as written or not at all; new previews still work. | `pack_tests::power_cut_anywhere_in_the_pack_or_index` |
| Files | Written before their record; an interrupted download resumes at its offset; files of dead records are deleted only after 30 days. | `blobs_offsets_resume_missing_and_deferred_deletion`; `sync/tests/live.rs` scenario 4 (receiver killed mid-transfer and restarted) |
| iPhone app ended by iOS while it is off the screen | Put down before (§9.3): nothing is lost and the device id stays. Ended before that, it is a killed process as above. | `store::tests::a_resting_store_keeps_its_id_until_something_changes`, `a_store_put_down_among_changes_is_marked_clean_only_when_whole`; `store/tests/identity_model.rs` (rests and power cuts at random) |
| iPhone app or its share extension ended in the middle of a share | A share is taken only when it is whole; each thing is committed before its file goes, and one that is added again is merged with itself. | `mobile-tauri/src/inbox.rs` tests |
| Library folder copied or an older copy restored | The copy continues under a new device id; the original keeps its id. | `device_marker_rotates_copies_and_restores_only`; `sync/tests/live.rs` scenario 6; `src/sync_tests.rs` `live_sync` |
| Browser tab crashed or browser process killed | Every acknowledged commit is there with the same dot; the state is exactly before or after the commit in flight; no dot is issued twice. A failed journal write leaves the state as before. | `web/tests/store_crash.mjs` |
| Web, public-PC mode ("this device is not remembered"): tab closed, reloaded, crashed or discarded | Keys, identity, records and files were in memory only and are gone with the page. The memory store is never opened again, so its device id ends with it and no dot is issued twice (U1); a commit counts as durable when the memory transaction completes, and U2 still holds (OBLIGATIONS H9). **Changes no archive has acknowledged are lost**: the header counts them and "end" asks first. | `web/tests/store_memory.mjs`, `web/tests/public_pc.mjs` |
| Anything a sync exchange applies | Journaled before any ack, forward or hello shows it; a crash loses only dots nobody saw. | `sync/tests/sim.rs` `simulation`; `core/tests/sim.rs` `simulation`; `web/tests/sync_sim.mjs` (journal and file writes completed in random order or lost) |
| An address-only item filled on one desktop by its automatic fill and by a peer's `fetch_url` at the same time | One of them downloads and writes the files (`claim_fill`), so the files always match the committed file key; the other waits for it. | `web/tests/desktop_e2e.mjs` step 6 |
| A delta piece lost in transit | The incomplete delta is thrown away; hello again. | `wire::tests::delta_chunks_roundtrip_and_loss_is_detected` |
| Equal vectors, different checksums | A full reconcile every time (bounded by a back-off); the side that lost versions takes them back (a union: nothing is dropped anywhere, A7); a loud, lasting `Diverged` only when both hold the same versions with different checksums. | `sync/tests/sim.rs` `second_mismatch_in_a_session_is_repaired_too`, `simulation_with_damage`, `digest_mismatch_is_loud` |
| A file damaged on its way to disk, at the sender, or at rest | Checked with the item's key before it is kept or acknowledged; a damaged copy is dropped and fetched again; a copy this device cannot check is acknowledged only as unverified; no device evicts an original unless another device has an intact copy (at the time it acknowledged). | `sync/tests/sim.rs` `simulation`, `web/tests/sync_sim.mjs` |
| Power cut during a download | It resumes at the length recorded after the last fsync; the damaged tail is cut off. In the browser each piece and its offset are one transaction, and parts that do not add up start over. | `store::tests::power_cut_during_a_download_resumes_only_from_durable_bytes`; with segment checks, every byte: `power_cut_at_every_byte_resumes_only_from_verified_segments`; `sync/tests/live.rs` scenario 4 (process killed, resumed from verified segments); `web/tests/store_crash.mjs` (browser killed mid-download) |
| Two tabs in a browser without Web Locks | The second tab is refused and opens nothing. | `web/tests/store_crash.mjs` |
| A broken or hostile peer (with the library key) | Ids with path characters never reach a file name, oversized files and transfers are refused, queues stay bounded. | `sync/tests/hostile.rs`; `wire::tests::oversized_transfers_are_dropped_and_new_fields_default`; `demo::tests::file_names_from_item_names_are_safe` |
| A restored copy writes before it meets the peer that saw its later dots | Detected as a `Collision` when both reach one replica, not silently merged (the desktop marker prevents the case in practice). | `core/tests/sim.rs` `restored_copy_writing_before_hello_collides` |

The simulations also check, after every run synced to quiescence: equal vectors, checksums and merged views on all devices; the live versions are exactly the covered writes minus those a covered write replaced (nothing lost, nothing resurrected); every archive holds every live item's original and preview; local-only sets are empty; no original was lost; the tunnel policy held for every chunk; queues stayed bounded.

Run them: `cargo test -p gleanash-core -p gleanash-store -p gleanash-net -p gleanash-wasm -p gleanash-sync`, `cargo test -p gleanash` (sessions; live sync needs `npm install` in `relay/`), `cargo test -p gleanash-sync --features native --release --test live`, and the Node / browser tests listed in `web/README.md` (among them `web/tests/desktop_e2e.mjs`: the real desktop program against the real built web app).

---

## 11. Measured

Every number of the desktop, sync and web rows, with its harness, is in `PERF_NOTES.md`. All on one Windows machine, single runs.

**At scale** (`PERF_NOTES.md`; Core Ultra 7 258V, 32 GB, NVMe, release builds; 50,000 items + 200 folders unless noted):

| | Result |
|---|---|
| Desktop store: open from the snapshot (peak memory) | 0.18 s (79 MB) |
| Desktop store: snapshot written; longest commit wait meanwhile | 71 ms; 9.8 ms |
| Desktop session: open in a fresh process to the first window update; memory | 0.83 s; 261 MB |
| Desktop session: one-item edit → window model updated (median) | 0.9 ms |
| Desktop session: remote delta of 1 / 100 / 5,000 records → window updated | 28 / 29 / 147 ms (25 ms of it is the watcher's burst wait) |
| Sync, native nodes over the local relay: first sync of 50,200 records to a new device | 0.73 s, 30.1 MB of messages, receiver peak 146 MB |
| Sync: one edit, steady state (median) | 10.7 ms |
| Sync: 4 devices, 2 writers, 3,000 random changes | converged 0.02 s after the last write; 8.8 MB on the wire, no gaps or full reconciles |
| Sync: long-absent device (horizon passed) | converged 0.76 s after start, one full reconcile, 4.6 MB |
| Web (headless Edge), 50,300 items: join + first sync / all on screen | 2.9 s / 4.6 s |
| Web, 50,300 items: one-item edit (seal, commit, merge, draw); a peer's edit shown | 21–22 ms; 35 ms |
| Web, 50,300 items: reopen from IndexedDB | 3.5 s (7.9 s while the first sync's 30 MB journal unit is still to replay) |
| Web, 50,300 items: core.wasm memory | about 250 MB high-water mark (WASM memory never shrinks) |
| Web, 5,300 items: join + first sync; one edit; reopen | 0.6 s; 5 ms; 0.3 s |
| Desktop exe ↔ built web app (`web/tests/desktop_e2e.mjs`, debug desktop build, few items) | pairing + first sync about 1 s; desktop picture in the browser 0.44 s; browser picture acknowledged by the desktop 1.7 s; address item filled by the desktop 0.44 s; `--background` restart back in sync 0.8 s |
| Segmented files (`PERF_NOTES.md` "Segmented files"; 64 KiB segments) | Rust seal / open about 1.2 GB/s, a 64 KiB random read 0.17 ms; Web Crypto open about 1 GB/s; a 1.5 GB video in the Tauri shell: first frame 0.22 s, the shell process +20 MB while seeking; a 121 MB video on the web through the service worker: first frame 0.09–0.18 s (0.39–0.43 s decrypted whole) |

**Core simulation**: 3–5 devices, 500 seeds × 3,000 steps and 40 seeds × 12,000 steps, identical results native and WASM.

**Transport prototype** (all peers on one Windows machine, relay = local `wrangler dev`; not production numbers):

| | Result |
|---|---|
| Direct DataChannel came up | 15 of 15 attempts (Rust ↔ Rust, Rust ↔ Chrome both ways, Chrome ↔ Chrome) |
| Pairing → DataChannel open, median | Rust ↔ Rust 109 ms; Rust ↔ Chrome 1.3–1.4 s (Chrome's own ICE start); Chrome ↔ Chrome 2.5 s |
| DataChannel, 64 KB messages, median | Rust → Rust 55–68 MB/s; Chrome → Rust 33–38 MB/s; Rust → Chrome 22–27 MB/s (the weak direction); Chrome → Chrome 48–49 MB/s |
| Maximum message on DataChannels (Chrome and str0m) | 262,144 bytes, which is why chunks are 64 KiB |
| Relay cost, 1 GB tunnelled | about 0.3 % (256 KB messages) to 0.9 % (64 KB) of the free plan's daily requests |

Not measured yet: real Wi-Fi and LTE, iPhone, Android and macOS Safari, an installed iOS PWA, the deployed Cloudflare relay, NAT traversal across two networks.

---

## 12. Trade-offs and known limits

| Choice or limit | Why | Cost |
|---|---|---|
| No server | nothing to run or trust; every device works offline | **two devices sync only while both are online at the same time**; a picture added on a phone and closed before any other device was online exists only on the phone (shown as local-only, never evicted) |
| Rendezvous through the relay | browsers cannot be reached directly; one small Worker | without internet, devices on the same Wi-Fi do not find each other; the relay operator sees room ids, IPs and traffic sizes |
| Multi-master with sibling versions | no refused edits, no lost edits | merges are per record: a batch edit is not atomic across records; a deleted item comes back if another device edited it concurrently |
| HLC field stamps | edits order sensibly on skewed clocks | a device whose clock runs far **ahead** wins every field contest and drags the others' clocks forward |
| History inside records | add-remove sets and per-field stamps merge without coordination | removed tags and folder memberships, stamps (ms) and device ids stay inside the sealed plaintext, readable by every device with the key |
| Device ids rotate on rollback or copy | a dot must never name two contents | a store restored together with its app data folder (whole-disk image, VM snapshot), or a browser profile restored from a backup, keeps its id; if it writes before meeting the peer that saw its later dots, the same dot gets two contents. The core detects it (`Collision`) and refuses those deltas, but cannot merge them. |
| One data key for life | simple; pairing hands out the wrapped key | **no device revocation**: a device that ever had DK keeps it (and can find the room); changing the password does not change DK (decision 6, v1) |
| Whole-record transfer | a delta or listing is applied atomically | a first sync or full reconcile holds the whole delta (about the snapshot size, 25 MB at 50,000 items) plus the fetched versions in memory, on the phone too (files are not: they are checked and moved into OPFS a piece at a time) |
| Tunnel policy (decision 4) | keep bulk transfers on direct paths | archive back-fill of large originals waits for a direct path; between browsers without a direct path only previews, opened originals and small local-only originals move |
| fsync every 0.4 s on the desktop | flash wear and speed | a power cut can lose up to 0.4 s of local commits nobody saw |
| Additive 64-bit checksum | O(1) per change | probabilistic (a random collision about 1 in 2⁶⁴); AES-GCM catches tampering separately |
| DPAPI auto-open (default on) | the desktop starts with Windows and syncs without a prompt | any program running as that Windows user can open the library |
| The iPhone app works only while it is on the screen | iOS stops an app a moment after it left | what is shared to it waits until it is opened, and an iPhone that is an archive takes new originals only then |
| Multi-tab safety needs Web Locks | one writer at a time, one dot sequence | in a browser without Web Locks only one tab can have the library open (a second one is refused) |
| Files are checked with the item's key | AES-GCM over every segment of the file (FILE_FORMAT.md) is the only content check | a device that cannot open an item (a locked folder it has not opened) cannot vouch for its file: an original in such a folder stays "only on this device" on a phone until an archive has opened the folder once. A copy that was intact when an archive acknowledged it and is damaged on that disk later is not noticed until it is read (no background scrubbing) |
| Devices with the key are trusted | there is no device revocation (above) | an authenticated device that lies (a false verified acknowledgment, a forged rollback hint making others rotate, huge but well-formed records) can make others drop copies or waste space; the limits above only keep it from crashing them or exhausting memory and disk |
| Equal content merged in the view only (§5.4) | the store and convergence stay as proved; nothing is rewritten automatically | every copy keeps its record, its blobs and its sealed history until the user runs 정리; a merged entry is written to every record on each edit (n puts); a copy added on a device that never saw the entry's edits shows the older values only until it syncs |
| Web app code from Cloudflare Pages | static hosting, nothing of ours to run | a compromised Pages deployment could ship code that reads keys; a new version replaces the running one only on the Update tap, but starts by itself the next time the app is opened after every window was closed (`web/tests/sw_activation.mjs`); the build fingerprint is shown |

Unverified on real devices: everything in §11's last line, iOS storage limits and durability, the WASM module's size and speed on phones, multi-device rooms under real network loss, and long-running hibernation behaviour of the relay.
