# Scale and performance notes

The store, desktop session, sync and web app sections below were measured on
one machine, a laptop (Intel Core Ultra 7 258V, 8 cores, 32 GB, Windows 11,
NVMe), every device, the relay and the browser on it. The machine was busy
with other work (builds, an end-to-end test with the desktop exe). Single
runs; differences under ~10 % are noise.

Harnesses (each documented at its top):

| | command |
|---|---|
| store | `cargo run --release -p gleanash-store --example bench -- 50000 3000` |
| desktop session | `cargo test --release --lib -p gleanash session_bench -- --ignored --nocapture --test-threads=1` (`BENCH_ITEMS`, `BENCH_FOLDERS`) |
| date-taken back-fill | `cargo test --release --lib -p gleanash taken_backfill_bench -- --ignored --nocapture --test-threads=1` (`BENCH_TAKEN_ITEMS`) |
| sync (native, local relay) | `SYNC_BENCH=1 cargo test -p gleanash-sync --features native --release --test bench -- --nocapture` (`SYNC_BENCH_ITEMS`, `SYNC_BENCH_PORT`) |
| web (headless Edge) | `node web/tests/scale_bench.mjs [edge.exe] --items 5000` (`--pictures`, `--port`) |

## Desktop store (50,000 items + 200 folders, sealed records ~450-600 B)

| | |
|---|---|
| snapshot (25.3 MB) written | 71 ms |
| longest wait of a commit from another thread during that snapshot | 9.8 ms |
| open from the snapshot | 0.18 s |
| memory after open (peak during open) | 75.1 MB (79.1 MB) |
| open with 1.7 MB of journal to replay (peak) | 0.20 s (79.2 MB) |
| commit + flush, delta for 100 edits, listing | 0.8 ms, 1.1 ms, 15 ms |

## Desktop session (50,000 items + 200 folders, real keys and formats)

| | |
|---|---|
| open in a fresh process: store / + unlock and first merge / + first window update | 0.21 / 0.68 / 0.83 s |
| memory after open (peak) | 261.0 MB (268.0 MB) |
| whole-library merge, core only (`merge::view` / `Merger` from scratch) | 291 / 393 ms |
| `Merger` with nothing changed: every record checked / 2 named records | 27 ms / 0.01 ms |
| one-item edit → window model updated (median, max) | 0.9 ms, 2.3 ms |
| store lock held meanwhile (longest wait of another thread) | 0.9 ms |
| remote delta of 1 record → window updated | 28 ms ¹ |
| remote delta of 100 records → window updated | 29 ms ¹ |
| remote delta of 5,000 records → window updated | 147 ms ² |
| store lock wait during those (1 / 100 / 5,000) | 1.0 / 1.2 / 56 ms ² |
| rename a folder → merged | 4 ms |
| new device: apply the 50,202-record delta, then merge it | 0.27 s, 0.56 s |
| window thread: take an update (1 / 100 / 5,000 items; full 50,000) | 0.03 / 0.2 / 6 ms; 4 ms |
| window thread: list re-sorted by name after an update (`rebuild_list`) | 9-11 ms ³ |

¹ 25 ms of it is the session watcher's deliberate wait for the rest of a
burst. ² Mostly the store applying (and journaling) the 5,000 records under its
lock (45 ms) and decrypting them. ³ Measured on the same 50,000 window items
in the bench (sorted with `sort_by_cached_key`); the app itself cannot run
headless. Sorting by date added: 2 ms.

### Date-taken back-fill (50,000 items with sealed originals)

`taken_backfill_bench` (release build, one run on the desktop PC): each item is
an old record with a real sealed original (a small EXIF JPEG, `taken` 0, unique
content hash), read through the sealed opener in 64 KiB ranges and written back
in batches of 200 with real store commits.

| | |
|---|---|
| 50,000 records written (250 batches of 200) | 77.3 s (1.5 ms/item, 647 records/s) |
| with the background pause (twice each batch, at least 200 ms) | about 232 s |
| setup: seal 50,000 small originals and commit the records | 228 s |

## Sync between native nodes over the local relay (50,200 records)

| | |
|---|---|
| first sync to a new device (receiver in its own process) | 0.73 s |
| receiver working set peak during it | 146 MB |
| sender working set (~81 MB before the sync) up to | 153 MB |
| message bytes for it | 30.1 MB |
| steady state, one edit (median, max), both directions | 10.7 ms, 78 ms ⁴ |
| 4 devices, 2 writers, 3,000 random changes (80 % edits, 10 % new, 10 % deletes): converged after the last write | 0.02 s |
| … message bytes on the wire (all devices), delta messages, gaps, full reconciles | 8.8 MB, 194, 0, 0 |
| long-absent device (horizon passed) at full size: converged after start / after hello | 0.76 s / 0.23 s |
| … bytes, full reconciles | 4.6 MB listing + wants, 1 |
| store lock wait seen by a reader in steady state | 13-17 ms ⁵ |

⁴ Single slow sample (relay / scheduling). ⁵ The engine's
whole-library passes after a change (at most once a second): `missing_blobs`
per kind (9.5 ms for both kinds here, where *every* item lacks its files, the
worst case; it copies only the missing ids, under the store lock then the
blob lock as everywhere else) and the local-only pass (1.2 ms).

## Web app, headless Edge (records + 300 pictures with previews from a native peer)

The browser joins a library held by `sync/examples/syncpeer.rs` (the desktop's
store and engine; told the items have no files to back-fill), N item records
plus 300 pictures with previews. Timings taken in the page.

| | 5,300 | 50,300 |
|---|---|---|
| join + first sync (equal vectors and checksums) | 0.6 s | 2.9 s |
| … every item merged and on screen | 0.7 s | 4.6 s |
| `refreshLib()` with nothing changed (merge + draw) | 2 ms | 15-18 ms |
| one-item edit in the browser (seal, commit, merge, draw) | 5 ms | 21-22 ms |
| one edit on the peer → shown in the browser | 23 ms | 35 ms |
| page time for those 6 peer edits: merge (`merge.changes`) | 1 ms | 1 ms |
| … grid `refresh()` (list + layout of every item) | 13 ms | 94 ms |
| open from IndexedDB (reload until the grid shows) | 0.3 s | 3.5 / 7.9 s ⁶ |
| core.wasm memory after the first sync / after reopening | 28.8 / 28.1 MB | 253 / 247 MB |
| JS heap after the first sync | 8 MB | 33 MB |
| scroll 25 screens: layout of visible cards per scroll event | 0.8 ms | 1.2 ms ⁷ |
| previews on screen after 3 s (fetched on demand) | 34/34 | 34/34 |

⁶ Two runs: 3.5 s when the store had compacted after the first sync, 7.9 s
when the reload still replayed the 30 MB first-sync journal unit. ⁷ Measured
with the cards counted: 1.2 ms per scroll event. 50,000
items work in the browser: no long tasks during the edits, but WASM memory
stays at its ~250 MB high-water mark (the first sync's staging and the
snapshot restore at open are the peaks; WASM memory never shrinks).

## What these numbers rest on

- **Incremental merge (`merge::Merger`, `core/src/merge.rs`).** Each live
  record's merge is kept by its version set. An update takes the ids that
  `commit`, `apply_delta` and `apply_full` report (or checks every record
  cheaply when given none), decrypts and parses only records whose versions
  changed, and places only those items; it places every item again (from the
  kept documents, no decryption) when folders or vaults change what items
  depend on, or when the open keys change. It reports what moved (`Changes`:
  items, tree, meta). `merge::view` is the full rebuild. The desktop session
  (`src/session.rs`) keeps a `Merger` and gives the window only the items that
  moved; the web library (`wasm/src/lib.rs`) does the same through
  `merge.changes`.
- **Web grid.** Cards near the screen are found by binary search over two
  monotone arrays (prefix max of bottom edges, suffix min of top edges).
- **Store snapshot (`core/src/store.rs`, `store/src/lib.rs`).** Records are
  `Arc`-shared inside the replica, so a snapshot takes the record pointers
  under the store lock and is serialized outside it; an open moves the parsed
  snapshot's records into the replica (`Replica::restore_owned`).
- **Record transfer.** A complete delta is applied by value
  (`Replica::apply_delta_owned`): the journal unit is encoded first, then the
  versions move into the replica instead of being copied.

## Decided not to change

- **Bounded (streamed) record transfer.** Atomic apply needs the whole
  delta before anything changes, and the journal writes it as one unit. A
  spill-to-disk staging on native and IndexedDB on web, or sender-side chunk
  generation with back-pressure, would change the protocol state machine and
  the journal format, and is not provable with today's simulations. Measured
  instead: at 50k a first sync costs the receiver ~+70 MB over its resting
  size and the sender ~+70 MB for well under a second; JSON on the wire is
  30 MB (0.6 KB per record). On the web the high-water mark matters more
  (WASM memory does not shrink): see the 50k row above.
- **Per-change whole-library passes in the sync engine** (back-fill rescan,
  local-only set): ≤ ~10 ms at 50k, at most once a second, worst case when no
  files are held. Making them incremental needs changed ids in `Input::Changed`
  and the machine's state; left as is.
- **Desktop window list rebuild** (`App::rebuild_list`) still filters and sorts
  all items on every update (2 ms by date, 9-11 ms by name).
- **Web `refresh()`** still rebuilds the list and the grid layout of all
  items on every change (≈ 16 ms per change at 50k, see table); only the
  visible cards are in the page.

## Unfinished / to know

- At 50k items the web app works, but its WASM memory stays at its high-water
  mark (see table), and its replica, the plaintexts JavaScript handed over
  (kept for edits) and the kept merge are all in that memory.
- The desktop's first merge of a whole library takes ~100 ms longer than a
  full `merge::view` (393 against 291 ms: it keeps what it merged); everything
  after it is incremental.

## Segmented files (docs/FILE_FORMAT.md)

Rust on a desktop PC (AMD Ryzen 7 7800X3D, 16 threads, 31 GB, Windows 11; release,
`cargo run --release -p gleanash-fileseal --example bench -- 512`, 512 MiB, one thread;
the disk columns read a file the OS has just cached):

| segment | seal MB/s | open (in memory) MB/s | verify from disk MB/s | 64 KiB random read | overhead |
|---|---|---|---|---|---|
| 4 KiB | 1306 | 1320 | 695 | 0.115 ms | 0.391 % |
| 16 KiB | 1184 | 1229 | 1003 | 0.128 ms | 0.098 % |
| **64 KiB (chosen)** | 1251 | 1227 | 1324 | 0.166 ms | 0.024 % |
| 256 KiB | 1152 | 1256 | 1261 | 0.302 ms | 0.006 % |
| 1 MiB | 1191 | 1395 | 1328 | 1.019 ms | 0.002 % |

Web Crypto in headless Edge on the laptop (`web/tests/seg_flow.mjs` step 0; 64 MiB in
memory, segments of a block issued in parallel; the machine was busy with other browser tests at the same
time, so ±30 % between runs):

| segment | seal MB/s | open MB/s | 64 KiB random read |
|---|---|---|---|
| 4 KiB | 520–556 | 513–577 | 0.15–0.19 ms |
| 16 KiB | 629–876 | 631–991 | 0.12–0.20 ms |
| **64 KiB** | 546–1198 | 947–1118 | 0.15–0.24 ms |
| 256 KiB | 583–1657 | 966–1743 | 0.20–0.41 ms |
| 1 MiB | 621–959 | 769–1009 | 1.1–1.4 ms |
| whole file, one call (legacy) | 685–737 | 959–1000 | 67–70 ms (the whole 64 MiB) |

64 KiB: within a few percent of the best throughput in Rust, ~1 GB/s opening in Web Crypto
(far above disk and network speeds), a seek decrypts 16× less than with 1 MiB, a resumed
download keeps all but < 64 KiB, and the overhead is 0.024 %.

Large files in the browser (laptop, headless Edge, under load as above):

| | |
|---|---|
| 500 MB file added (sealed from the `File` into OPFS, SHA-256 in the same pass, JS incremental) | 59–122 MB/s (4.3–8.9 s) |
| verified streaming from OPFS | 355–473 MB/s |
| 64 KiB random range from OPFS | 1.3–1.7 ms |
| renderer memory: peak during seal / verify; after a GC | +400–600 MB of uncollected garbage (4 MiB blocks); +88 MB held after a collection |
| 121 MB video, first frame through the service worker | 0.09–0.18 s |
| same, seek to 90 s | 0.10–0.13 s |
| renderer memory growth while playing (streamed) | 0–18 MB |

Rust, 2 GiB, bounded memory (`fileseal/tests/big.rs`, counting allocator, the desktop PC, release): sealed to disk with its SHA-256 at 178 MB/s (the byte-by-byte generator and the disk write included), verified at 641 MB/s, 64 KiB random reads 0.51 ms, streamed out; the peak heap grew by 192 KiB sealing, 64 KiB verifying, 192 KiB reading ranges, 64 KiB copying out.

Resume across a killed receiver (`sync/tests/live.rs` scenario 4, 12 × 4 MB segmented originals): killed at 19.0 MB received, 5.1 MB kept in 2 part records, all at segment boundaries; the restart finished receiving 32.7 MB (51.7 MB for 50.3 MB of data).

The Tauri shell, 1.5 GB 1080p MP4 (120 s), `desktop-tauri/tools/bigvideo.mjs` on the laptop, release build:

| | |
|---|---|
| first frame | 0.22 s |
| ten seeks | 69–135 ms |
| private memory: shell process, peak over idle | +20 MB |
| private memory: process tree (shell + WebView2), peak over idle | +288 MB (WebView2 media buffers) |

## First frame of a video that is still arriving

Measured on the desktop PC (AMD Ryzen 7 7800X3D, 16 threads, 31 GB, Windows 11), release builds. **The machine was busy with other
builds and tests the whole time** (the CPU was 32–97 % busy at the start of each run, the loopback rate swung between
40 and 100 MB/s), so the absolute times are not clean. Few trials (2–3 per case): the ranges are the min–max of all trials.

**Files.** `tools/ff-video.mjs`: a real 8 s H.264/AAC clip from ffmpeg, with the media data box padded with pseudo-random bytes to
100 MB / 1000 MB, `moov` first (`-movflags +faststart`) or last. The sample tables are not changed, so the files play like the
clip and need, like a long recording, only their first few MB (plus `moov`) for the first frame. The `moov` of these is 10 KB,
smaller than a real recording's (100 KB–2 MB); that changes the first-frame times by well under a millisecond at these rates.

**Native (desktop path), `sync/tests/first_frame.rs`.** Real sync engine, real store, a local relay and a real direct WebRTC path
(as `live.rs`). Device a (archive) holds the video; device b (cache) is asked for it by a user request, and the clock starts
at that request. The segment check on arrival and the whole-file verification at the end are the real ones. There is no
player: the harness reads the plaintext ranges a player needs for its first frame and notes when the last of them could be read:
moov first = `[0, end of moov + 2 MiB)`; moov last = the head (64 KiB), the `moov` box at the end, the first 2 MiB of media data.
Each range is read from the verified front of the download (`Store::part_reader`) as soon as it can be; the end of a `moov`-last
file is asked for as a range (see "Desktop: the end of a `moov`-last file asked for as a range" below).

| file | `moov` | first frame (s) |
|---|---|---|
| 100 MB | first | **0.06–0.09** |
| 1 GB | first | **0.04–0.07** |

The whole download took 1.0–2.5 s (100 MB) and 10–16 s (1 GB), 40–100 MB/s, in every case; early playback does not slow it
visibly (within the load noise).

**Web, `web/tests/first_frame.mjs`.** Headless Edge, the deployed app and its service worker, the viewer opening the video and
a real `<video>` in it; first frame = the first decoded picture. There is no peer: as in `seg_flow.mjs` 4d the viewer's fetch is
a stand-in that writes the sealed bytes into the partial file (`Blobs.appendPart`, 1 MiB pieces) at a fixed **50 MB/s** and ends with the
engine's whole-file check and the move into OPFS. So the rate is chosen, not measured; what is measured is the web side's own work and the
requests Edge really makes.

| file | `moov` | first frame (s) | pieces written at / file stored at |
|---|---|---|---|
| 100 MB | first | **0.016–0.043** | 2.0 s / 2.7–2.9 s |
| 1 GB | first | **0.028–0.049** | 20.0 s / 29.7–30.7 s |

The first frame does not wait for the whole-file check and the copy from IndexedDB into OPFS (0.8 s per 100 MB, 7–10 s per GB).
Edge asks for the end of a `moov`-last file first; that end is asked for as a range (next section).

**`moov` position in a real library: not measured.** `tools/moov-survey.mjs` (the `moov_survey` control command,
`src/moov.rs`) counts them; the libraries on the measuring machine are
people's real, password-protected libraries and were not opened. Run it on a copy of your library:
`GL_PASSWORD=… node tools/moov-survey.mjs --library <copy of the library folder> [--exe <gleanash-desktop.exe>]`.

### Web: the end of a `moov`-last file asked for as a range

Measured on the same desktop PC, harness and files as the web table above (`tools/ff-video.mjs`, a 10–23 KB `moov`), with
`web/tests/first_frame.mjs --range`. The machine was busy with other builds and tests the whole time (CPU 100 % at the start), so
read the absolute numbers with that in mind.

**What is real and what is not.** The page's range path runs for real: the player's requests, the service worker, the range buffer in memory,
the per-segment authentication by the file reader, the reply, the release when the file is stored. The engine is stood in for: `RANGE.send`
(the call that reaches the engine's `want_range`) is answered from the sealed bytes after one round trip (`--rtt 10` ms), 64 KiB at a
time at the link's rate (50 MB/s), and what a range uses of that one link is time the download loses (`extra`), so the link is shared, not doubled.
The real engine, `blob_range`, the direct path and the shared data channel are not in this measurement; the one real-engine run is below.

| file | `moov` | first frame (s) | the front at the first frame | range asked / sent twice |
|---|---|---|---|---|
| 100 MB | last | **0.056–0.087** | 3.1–4.2 MB | 1 range, 0.06 MB |
| 1 GB | last | **0.035–0.098** | 2.1–5.2 MB | 1 range, 0.05 MB |
| 100 MB | first (control) | 0.033–0.047 | 2.1 MB | 0 ranges (nothing is near enough to ask for) |

The first frame of a `moov`-last file does not wait for the end of the download: the tail (the one 64 KiB segment that holds `moov` here;
a real recording's `moov`, 100 KB – 2 MB, is 2–31 segments, still one range) comes in a round trip, and the first picture needs the first
few MB of the front as for a `moov`-first file. The download itself: 2.0 s (100 MB) and 20.0 s (1 GB) of writing, the
file stored 0.7–1.2 s / 6.4–6.8 s later. **Bytes sent twice** (a range, and again by the download): the moov range itself,
0.05–0.06 MB per playback here (≤ 32 MiB by the limit; the buffer is dropped when the file is stored).

**One real-engine run** (`web/tests/sync_flow.mjs` 3c: a headless Edge tab and the desktop-side `syncpeer` over a real direct WebRTC path,
a 100 MB original arriving at ~7 MB/s because the machine was saturated): the last segment of the file, read through the service worker
while the download was at 8.7 of 105 MB, was answered by `want_range` in **0.91 s**, authenticated, equal to the plaintext; 65,552 B asked, received,
and counted as sent twice. That is the full round trip through the engine on a busy machine with the main download running on the same
data channel: the stand-in's 10 ms is the lower bound, a real link's number is not measured (no phone/Wi-Fi run).

### Desktop: the end of a `moov`-last file asked for as a range

Measured on the desktop PC, release build, the same harness as the native table above (`sync/tests/first_frame.rs`: real engine, real
store, real segment checks, a local relay and a real direct WebRTC path; the clock starts at the user request), the same files
(`tools/ff-video.mjs`, 100 MB and 1000 MB, a 10 KB `moov`), 3 trials each, with `FF_MODE=bprime` (the range path:
`range_window` → `range_claim` → `Node::want_range` → `RangeData` into the `PartPub` memory buffer → read through the segment opener).
The machine was busy with other test runs, so the absolute
times are noisy; the transfer ran at 33–75 MB/s. The harness has no player, so the ranges are the ones a player needs for its first frame
(head 64 KiB, `moov`, first 2 MiB of media data); it asks for ranges the way `Session::ask_part_range` does (including `RANGE_NEAR`).
What is not in it: the HTTP layer and the held-request wake (50 ms tick; unit-tested in `desktop-tauri/tests/ipc.rs`, so add up to
about 50 ms on a real player) and a real `<video>`.

| file | `moov` | first frame (s) | windows asked | bytes sent twice |
|---|---|---|---|---|
| 100 MB | last | **0.17–0.29** (0.19, 0.29, 0.17) | 1 | 0.06 MB |
| 1 GB | last | **0.13–0.17** (0.13, 0.17, 0.14) | 1 | 0.05 MB |
| 100 MB | first (control) | 0.056–0.072 | 0 (nothing is far enough from the front to ask for) | 0 |

The first frame does not depend on the size of the file: it is
the front (the head and the first 2 MiB of media, a few ms at these rates) plus one round trip for the `moov` window (one 64 KiB segment here; a
real recording's `moov` of 100 KB – 2 MB is 2–31 segments, still one window; a larger one takes one more round trip per 2 MiB). The 1 GB download
took 13.9–16.6 s. **Bytes sent twice** (the window,
and again by the download) are one window per playback: 0.05–0.06 MB here, at most 32 MiB by the limit, dropped when the viewer closes or the file is placed.
The web's numbers above are with a stand-in for the engine; these are with the real engine and direct path.

## A stream of `blob_have` acknowledgements

Measured on the desktop PC, release build. "Native" is `sync/tests/blob_have_cost.rs`
(`cargo test -p gleanash-sync --release --test blob_have_cost -- --ignored --nocapture`).
"wasm" is the same scenario code built for wasm32-unknown-unknown and run in Node,
the way the web app runs `core.wasm`.
The machine was busy (CPU 70–100 %), so small numbers are noise.
Single runs.

Scenarios:

- **cache (Gleanash Go):** it holds `n` originals. One or two archives acknowledge every one of them (verified), interleaved, each at `rate` per second.
- **archive (Gleanash):** a phone offers `n` originals that it holds. The first 2000 come back checked at `rate` per second and are acknowledged. The state already holds a second desktop's acknowledgement of every id.

"Busy" is the time inside `handle()` over the stream plus 5 s (archive: 35 s) after it. The JSON of a save is built there; writing it (fsync, IndexedDB) is not counted.

How the engine handles them (`sync/src/machine.rs`; ARCHITECTURE §8.6):

1. **A received acknowledgement makes the next recount look only at that id** (`lo_acked`, `recount_acked`). Any other reason (records changed, `safe_v`, withdrawals, …) makes the recount a full one.
2. **Saves for changes that a crash may lose safely wait longer for a large state** (`save_later`): about 1 s per 256 KB of the last save, at least `save_ms` (2 s), at most 30 s. These changes are an acknowledgement received and a new pin. Everything else (`save_soon`) saves within 2 s and pulls a waiting save forward.
3. **An archive's verified acknowledgement leaves in the call of its check.** Its pins are saved lazily (`save_later`). Only the mark `archived` is saved at once, before the first acknowledgement ever. When the device becomes a cache, it pins every live original it holds.
4. **`Peer` keeps the member id of the peer's chain** (`who`) and recomputes it only when its device or the last card of its chain changes (`set_device`, `set_chain`).

Cache:

| cache scenario | busy | longest call ¹ | saves (MB) |
|---|---|---|---|
| 1 archive, n=50k, 50/s (1000 s), wasm | 0.37 s | 25 ms | 131 (260 MB) |
| 2 archives, n=50k, 50/s (1000 s), wasm | 0.46 s | 23 ms | 88 (290 MB) |
| 1 archive, n=50k, 200/s (250 s), wasm | 0.17 s | 29 ms | 34 (71 MB) |
| 2 archives, n=50k, 1000/s (50 s), wasm | 11.7 s ¹ | 48 ms | 5 (16 MB) |
| 1 archive, n=50k, 50/s, native | 0.27 s | 33 ms | 131 (260 MB) |
| 2 archives, n=10k, 50/s, wasm | 1.9 s ¹ | 4 ms | 53 (50 MB) |

¹ Measured while `who` was still computed on every `handle()` call (~20–40 µs per connected archive per call); not measured again since.

With a large state a cache saves about every 30 s: at 50k that is ~260 MB over a 1000 s stream (about 256 KB/s).

Archive, 2000 checks (CPU 70–90 %, busy times are noise):

| archive scenario | saves (MB) | longest call |
|---|---|---|
| n=10k, 50/s | 9 (13.4 MB) | 25 ms |
| n=10k, 1000/s | 2 (3.0 MB) | 4 ms |
| n=50k, 50/s | 3 (22.0 MB) | 20 ms |
| n=50k, 1000/s | 2 (14.7 MB) | 34 ms |

One of the saves is the mark `archived`; the number of the others follows the size-scaled debounce.

### Cost per message

Cache engine, n=50k, timers off ("timers off" ÷ messages):

| | per message |
|---|---|
| wasm, 1 archive | 1.2–2.4 µs |
| wasm, 2 archives | 1.4–2.7 µs |
| native, 1 archive | 1.0–1.6 µs |
| native, 2 archives | 1.8 µs |

Most of the remaining busy time is building the state JSON for a save (7–13 MB about every 30 s). The rest is the `acks` map insert, `offer` and a one-off local-only recount. All of it is under 0.1 % of one core.
