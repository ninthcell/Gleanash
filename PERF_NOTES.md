# P5 scale and performance notes (for the docs)

Measured on one machine, a laptop (Intel Core Ultra 7 258V, 8 cores, 32 GB,
Windows 11, NVMe), every device, the relay and the browser on it. The machine
was busy with other work (builds, an end-to-end test with the desktop
exe); the "before" and "after" columns were run back to back under the same
conditions: "before" is the code without the changes below, with only the
measurement hooks added (bench files, message byte counters, `HCore.memoryBytes`,
the `records_only` option of syncpeer), "after" is this working tree. Single
runs; differences under ~10 % are noise.

Harnesses (each documented at its top):

| | command |
|---|---|
| store | `cargo run --release -p gleanash-store --example bench -- 50000 3000` |
| desktop session | `cargo test --release --lib -p gleanash session_bench -- --ignored --nocapture --test-threads=1` (`BENCH_ITEMS`, `BENCH_FOLDERS`) |
| sync (native, local relay) | `SYNC_BENCH=1 cargo test -p gleanash-sync --features native --release --test bench -- --nocapture` (`SYNC_BENCH_ITEMS`, `SYNC_BENCH_PORT`) |
| web (headless Edge) | `node web/tests/scale_bench.mjs [edge.exe] --items 5000` (`--pictures`, `--port`) |

## Desktop store (50,000 items + 200 folders, sealed records ~450-600 B)

| | before | after |
|---|---|---|
| snapshot (25.3 MB) written | 96 ms | 71 ms |
| longest wait of a commit from another thread during that snapshot | 22.2 ms | 9.8 ms |
| open from the snapshot | 0.28 s | 0.18 s |
| memory after open (peak during open) | 69.8 MB (137.5 MB) | 75.1 MB (79.1 MB) |
| open with 1.7 MB of journal to replay (peak) | 0.32 s (141.5 MB) | 0.20 s (79.2 MB) |
| commit + flush, delta for 100 edits, listing | 0.8 ms, 1.1 ms, 15 ms | unchanged |

## Desktop session (50,000 items + 200 folders, real keys and formats)

| | before | after |
|---|---|---|
| open in a fresh process: store / + unlock and first merge / + first window update | 0.34 / 0.79 / 1.21 s | 0.21 / 0.68 / 0.83 s |
| memory after open (peak) | 264.5 MB (353.8 MB) | 261.0 MB (268.0 MB) |
| whole-library merge, core only (`merge::view` / `Merger` from scratch) | 300 ms | 291 / 393 ms |
| `Merger` with nothing changed: every record checked / 2 named records | – | 27 ms / 0.01 ms |
| one-item edit → window model updated (median, max) | 379 ms, 403 ms | 0.9 ms, 2.3 ms |
| store lock held meanwhile (longest wait of another thread) | 243 ms | 0.9 ms |
| remote delta of 1 record → window updated | 388 ms | 28 ms ¹ |
| remote delta of 100 records → window updated | 394 ms | 29 ms ¹ |
| remote delta of 5,000 records → window updated | 441 ms | 147 ms ² |
| store lock wait during those (1 / 100 / 5,000) | 245 / 244 / 253 ms | 1.0 / 1.2 / 56 ms ² |
| rename a folder → merged | 372 ms | 4 ms |
| new device: apply the 50,202-record delta, then merge it | 0.27 s, 0.44 s | 0.27 s, 0.56 s |
| window thread: take an update (1 / 100 / 5,000 items; full 50,000) | 0.03 / 0.2 / 6 ms; 4 ms | same |
| window thread: list re-sorted by name after an update (`rebuild_list`) | 68-70 ms | 9-11 ms ³ |

¹ 25 ms of it is the session watcher's deliberate wait for the rest of a
burst. ² Mostly the store applying (and journaling) the 5,000 records under its
lock (45 ms) and decrypting them. ³ Measured on the same 50,000 window items
in the bench (comparator lower-casing per comparison vs `sort_by_cached_key`);
the app itself cannot run headless. Sorting by date added: 2 ms.

## Sync between native nodes over the local relay (50,200 records)

| | before | after |
|---|---|---|
| first sync to a new device (receiver in its own process) | 0.81 s | 0.73 s |
| receiver working set peak during it | 198 MB | 146 MB |
| sender working set (was ~81 MB before) up to | 161 MB | 153 MB |
| message bytes for it | 30.1 MB | 30.1 MB |
| steady state, one edit (median, max), both directions | 10.6 ms, 27 ms | 10.7 ms, 78 ms ⁴ |
| 4 devices, 2 writers, 3,000 random changes (80 % edits, 10 % new, 10 % deletes): converged after the last write | 0.01 s | 0.02 s |
| … message bytes on the wire (all devices), delta messages, gaps, full reconciles | 9.7 MB, 203, 0, 0 | 8.8 MB, 194, 0, 0 |
| long-absent device (horizon passed) at full size: converged after start / after hello | 0.82 s / 0.23 s | 0.76 s / 0.23 s |
| … bytes, full reconciles | 4.6 MB listing + wants, 1 | same |
| store lock wait seen by a reader in steady state | 12-15 ms | 13-17 ms ⁵ |

⁴ Single slow sample (relay / scheduling); medians equal. ⁵ The engine's
whole-library passes after a change (at most once a second): `missing_blobs`
per kind (9.5 ms for both kinds here, where *every* item lacks its files, the
worst case; it now copies only the missing ids, under the store lock then the
blob lock as everywhere else) and the local-only pass (1.2 ms).

## Web app, headless Edge (records + 300 pictures with previews from a native peer)

The browser joins a library held by `sync/examples/syncpeer.rs` (the desktop's
store and engine; told the items have no files to back-fill), N item records
plus 300 pictures with previews. Timings taken in the page.

| | 5,300 before | 5,300 after | 50,300 before | 50,300 after |
|---|---|---|---|---|
| join + first sync (equal vectors and checksums) | 0.5 s | 0.6 s | 3.3 s | 2.9 s |
| … every item merged and on screen | 0.5 s | 0.7 s | 5.4 s | 4.6 s |
| `refreshLib()` with nothing changed (merge + draw) | 59 ms | 2 ms | 554 ms | 15-18 ms |
| one-item edit in the browser (seal, commit, merge, draw) | 57 ms | 5 ms | 1,186 ms (max 3.5 s) | 21-22 ms |
| one edit on the peer → shown in the browser | 72 ms | 23 ms | 1,073 ms (max 2.6 s) | 35 ms |
| page time for those 6 peer edits: merge | `merge.view` 288 ms | `merge.changes` 1 ms | `merge.view` 6,018 ms | `merge.changes` 1 ms |
| … grid `refresh()` (list + layout of every item) | 11 ms | 13 ms | 290 ms | 94 ms |
| open from IndexedDB (reload until the grid shows) | 0.2 s | 0.3 s | 9.2 s | 3.5 / 7.9 s ⁶ |
| core.wasm memory after the first sync / after reopening | 25.8 / 26.1 MB | 28.8 / 28.1 MB | 247 / 230 MB | 253 / 247 MB |
| JS heap after the first sync | 9 MB | 8 MB | 32 MB | 33 MB |
| scroll 25 screens: layout of visible cards per scroll event | 0.9 ms | 0.8 ms | 1.6 ms | 1.2 ms ⁷ |
| previews on screen after 3 s (fetched on demand) | 34/34 | 34/34 | 34/34 | 34/34 |

⁶ Two runs: 3.5 s when the store had compacted after the first sync, 7.9 s
when the reload still replayed the 30 MB first-sync journal unit. ⁷ One
earlier 50k run measured 78 ms per scroll event (a pause elsewhere in the page
during the measurement); the rerun with the cards counted gave 1.2 ms. 50,000
items work in the browser: no long tasks during the edits, but WASM memory
stays at its ~250 MB high-water mark (the first sync's staging and the
snapshot restore at open are the peaks; WASM memory never shrinks).


## What changed, and why it is safe

1. **Incremental merge in `core` (`merge::Merger`, `core/src/merge.rs`).** Each
   live record's merge is kept by its version set (`(dot, key id)` list; a dot
   always names the same bytes, so the same set merges the same way). An
   update takes the ids that `commit`, `apply_delta` and `apply_full` already
   report (or checks every record cheaply when given none), decrypts and
   parses only records whose versions changed, and places only those items;
   it places every item again (from the kept documents, no decryption) when
   folders or vaults change what items depend on (which folders exist, their
   parents and locks, which vaults exist; a rename does not) or when the open
   keys change (documents opened with keys no longer open are dropped then).
   It reports what moved (`Changes`: items, tree, meta). Items are kept once:
   the shown `ItemView` is the base, a separate copy is kept only for items
   not shown. `merge::view` stays as the full rebuild and is the oracle:
   `core/tests/sim.rs` keeps a `Merger` per simulated device, updates it with
   exactly the ids the replica reported after every step for the acting
   device and every 50 steps for all of them (and with all keys / none at
   the end), and fails unless it equals `merge::view` and its change report
   names every item, tree and meta difference. A deliberately broken merger
   (skipping the re-placement after a folder change) fails at seed 1 step 86.
2. **Desktop session (`src/session.rs`).** The plaintext cache by dot is gone;
   the session keeps a `Merger` behind its own lock (order: store lock, then
   merger lock). Refresh marks the ids of its own commits and drains a store
   event subscription (`Committed` / `Applied` ids), so whoever changed the
   store before a refresh, the change is merged. Under the store lock only the
   changed records are decrypted. The window gets only the items that moved
   (and the sync engine's blob index is updated for those only); name,
   folders and info are recomputed (small); the bundle check and the
   address-fill scan run only when meta or items changed. Edits decrypt their
   few records again (µs) instead of keeping every plaintext. Whole-view
   clones on unlock / relock are gone. Proven by the session tests (two
   devices, siblings, locks, old passwords, re-seal, address fill, password
   change) and the desktop live sync test.
3. **Web (`wasm/src/lib.rs`, `web/js/1b-session.js`).** The WASM library keeps
   a `Merger` and the ids touched by commits, deltas and full reconciles
   (`Lib::touch`, also from the sync host); new call `merge.changes` returns
   only what moved, the tree / vaults / meta / devices only when they
   changed; `refreshLib` updates `S.lib` in place (whole library only the
   first time per library handle). `open.pending` checks only records changed
   since they were last found opened (all again when the keys change or after
   `open.forget`), `open.provide` looks dots up by index instead of building
   an index of every version per call, plaintexts of dead versions are pruned
   in an amortised pass, the sync host's `has_kind` uses the kept merge
   instead of decrypting every item per rescan. Grid: cards near the screen
   are found by binary search over two monotone arrays (prefix max of bottom
   edges, suffix min of top edges) instead of walking all items per scroll
   event. `web/tests/core_unit.mjs` checks `merge.changes` against
   `merge.view` (first call, one edit, a deletion, `all`); the web flow tests
   below pass.
4. **Store lock and memory (`core/src/store.rs`, `store/src/lib.rs`).**
   Records are `Arc`-shared inside the replica and replaced (never edited in
   place while shared: pruning uses copy-on-write), so a snapshot takes the
   record pointers under the lock (`snapshot_shared`) and is serialized
   outside it, to exactly the same JSON (unit test). `Replica::restore_owned`
   moves the parsed snapshot's records in (open peak 137 → 79 MB); the
   digest check uses the sum built while loading instead of hashing every
   version a second time. Compaction, the journal and crash handling are
   unchanged; every crash test in `store/` passes unchanged.
5. **Record transfer.** Deltas and listings are split into messages by
   moving the records (`delta_messages_owned`; sizes counted without building
   strings), and the receiver applies a complete delta by value
   (`Replica::apply_delta_owned`, `Store::apply_delta_owned`, a defaulted
   `Host::apply_delta_owned` used by the engine; the WASM host overrides it
   too): the journal unit is encoded first (same bytes, same unit, under the
   same lock), then the versions move into the replica instead of being
   copied. Receiver peak at a 50k first sync 198 → 146 MB. The core
   simulation applies every delta both ways and fails unless replica, report
   and errors are identical; a new store crash test cuts the journal at every
   byte of an owned apply (all or nothing).

## Decided not to change

- **Bounded (streamed) record transfer.** Atomic apply (§2.3-1) needs the whole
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
  all items on every update (2 ms by date, 9-11 ms by name now).
- **Web `refresh()`** still rebuilds the list and the grid layout of all
  items on every change (≈ 16 ms per change at 50k, see table); only the
  visible cards are in the page.

## Unfinished / to know

- At 50k items the web app works, but its WASM memory stays at its high-water
  mark (see table), and its replica, the plaintexts JavaScript handed over
  (kept for edits) and the kept merge are all in that memory.
- The desktop's first merge of a whole library is ~100 ms slower than the old
  full merge (it keeps what it merged); everything after it is incremental.

## Tests run after the changes (all pass)

`cargo test --workspace` (desktop live sync over a local relay included);
`SIM_SEEDS=200 cargo test -p gleanash-core --release --test sim` (now also
checks the incremental view and the by-value delta apply at every step);
`SIM_SEEDS=200 cargo test -p gleanash-sync --release --test sim`;
`node web/tests/{core_unit,parity,qr_unit,net_unit}.mjs`,
`sync_sim.mjs --seeds 200`, `store_crash.mjs`, `pwa_flow.mjs`,
`sync_flow.mjs`, `install_gate.mjs` with headless Edge. New tests:
`store::tests::power_cut_while_journaling_an_owned_remote_delta_is_all_or_nothing`,
`core::store::tests::shared_snapshot_writes_the_same_bytes_and_stays_put`,
`merge.changes` checks in `web/tests/core_unit.mjs`.

## Segmented files (docs/FILE_FORMAT.md)

Rust on renderpc (release, `cargo run --release -p gleanash-fileseal --example bench -- 512`,
512 MiB, one thread; the disk columns read a file the OS has just cached):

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
| renderer memory: peak during seal / verify; after a GC | +400–600 MB of uncollected garbage (4 MiB blocks); +88 MB held after a collection (before: the whole file and its sealed copy, ≥ 1 GB, held) |
| 121 MB video, first frame: through the service worker / decrypted whole (before) | 0.09–0.18 s / 0.39–0.43 s |
| same, seek to 90 s | 0.10–0.13 s / 0.10–0.11 s |
| renderer memory growth while playing: stream / whole | 0–18 MB / 11–122 MB |

Rust, 2 GiB, bounded memory (`fileseal/tests/big.rs`, counting allocator, renderpc release): sealed to disk with its SHA-256 at 178 MB/s (the byte-by-byte generator and the disk write included), verified at 641 MB/s, 64 KiB random reads 0.51 ms, streamed out; the peak heap grew by 192 KiB sealing, 64 KiB verifying, 192 KiB reading ranges, 64 KiB copying out.

Resume across a killed receiver (`sync/tests/live.rs` scenario 4, 12 × 4 MB segmented originals): killed at 19.0 MB received, 5.1 MB kept in 2 part records, all at segment boundaries; the restart finished receiving 32.7 MB (51.7 MB for 50.3 MB of data).

The Tauri shell, 1.5 GB 1080p MP4 (120 s), `desktop-tauri/tools/bigvideo.mjs` on the laptop,
before = the release build of p2p before this change (whole-file decryption into the 512 MB
LRU), after = this branch:

| | before | after |
|---|---|---|
| first frame | 2.12 s | 0.22 s |
| ten seeks | 79–119 ms | 69–135 ms |
| private memory: shell process, peak over idle | +2,864 MB (1.4 GB still held after playing) | +20 MB |
| private memory: process tree (shell + WebView2), peak over idle | +2.9 GB (3.07 GB peak) | +288 MB (WebView2 media buffers) |

## First frame of a video that is still arriving

Measured on renderpc (AMD Ryzen 7 7800X3D, 16 threads, 31 GB, Windows 11), release builds. **The machine was busy with other
builds and tests the whole time** (the CPU was 32–97 % busy at the start of each run, the loopback rate swung between
40 and 100 MB/s), so the absolute times are not clean; "before" and "after" were run back to back, alternating, and the
structure (which kind of file gains, by how much) is stable across runs. Few trials (native 3 / 2, web 3 / 2): the ranges are
the min–max of all trials.

**Files.** `tools/ff-video.mjs`: a real 8 s H.264/AAC clip from ffmpeg, with the media data box padded with pseudo-random bytes to
100 MB / 1000 MB, `moov` first (`-movflags +faststart`) or last. The sample tables are not changed, so the files play like the
clip and need, like a long recording, only their first few MB (plus `moov`) for the first frame. The `moov` of these is 10 KB,
smaller than a real recording's (100 KB–2 MB); that changes the first-frame times by well under a millisecond at these rates.

**Native (desktop path), `sync/tests/first_frame.rs`.** Real sync engine, real store, a local relay and a real direct WebRTC path
(as `live.rs`). Device a (archive) holds the video; device b (cache) is asked for it by a user request, and the clock starts
at that request. The segment check on arrival and the whole-file verification at the end are the real ones. There is no
player: the harness reads the plaintext ranges a player needs for its first frame and notes when the last of them could be read:
moov first = `[0, end of moov + 2 MiB)`; moov last = the head (64 KiB), the `moov` box at the end, the first 2 MiB of media data.
"After" reads each range from the verified front of the download (`Store::part_reader`) as soon as it can, "before" waits for the
placed file (the code before this change, same harness with the part-reader block cut out).

| first frame (s) | `moov` | before | after |
|---|---|---|---|
| 100 MB | first | 1.0–1.7 | **0.06–0.09** |
| 100 MB | last | 1.0–1.6 | 1.1–1.9 (no gain: the end is read when the file is complete) |
| 1 GB | first | 15.5–16.2 | **0.04–0.07** |
| 1 GB | last | 12.7–12.8 | 10.4–11.8 (no gain beyond noise) |

The whole download took 1.0–2.5 s (100 MB) and 10–16 s (1 GB), 40–100 MB/s, in every case; early playback does not slow it
visibly (the "after" downloads ran at the same rates as the "before" ones, within the load noise). With the real rate of a
Wi-Fi link (not measured; ARCHITECTURE "Transport spike": 22–68 MB/s same-device) the moov-last first frame stays equal to
the download time: ≈ 5 s per 100 MB at 20 MB/s, ≈ 50 s per GB.

**Web, `web/tests/first_frame.mjs`.** Headless Edge, the deployed app and its service worker, the viewer opening the video and
a real `<video>` in it; first frame = the first decoded picture. There is no peer: as in `seg_flow.mjs` 4d the viewer's fetch is
a stand-in that writes the sealed bytes into the partial file (`Blobs.appendPart`, 1 MiB pieces) at a fixed **50 MB/s** and ends with the
engine's whole-file check and the move into OPFS. "Before" is the same script on the code before this change (the viewer waits for the whole file). So the
rate is chosen, not measured; what is measured is the web side's own work and the requests Edge really makes.

| first frame (s) | `moov` | before | after | pieces written at / file stored at (after) |
|---|---|---|---|---|
| 100 MB | first | 2.80–3.05 | **0.016–0.043** | 2.0 s / 2.7–2.9 s |
| 100 MB | last | 2.93–3.03 | 2.11–2.15 | 2.0 s / 2.8–3.1 s |
| 1 GB | first | 28.4–28.5 | **0.028–0.049** | 20.0 s / 29.7–30.7 s |
| 1 GB | last | 30.2–40.1 | 20.1–20.2 | 20.0 s / 26.5–31.2 s |

Edge does ask for the end of a moov-last file first, and that range is answered as soon as the last piece is in, so the first
frame comes when the last byte arrives: about 0.8 s (100 MB) to 10 s (1 GB) before "stored", because the whole-file check and the
copy from IndexedDB into OPFS (0.8 s per 100 MB, 7–10 s per GB) are not waited for any more. That is the only gain of a
moov-last file, on the web; on the desktop the placed file appears right after the check, which is fast (≈ 640 MB/s) and shows as noise above.

**`moov` position in a real library: not measured.** `tools/moov-survey.mjs` (the `moov_survey` control command,
`src/moov.rs`) counts them; the libraries on the measuring machine are
people's real, password-protected libraries and were not opened. Run it on a copy of your library:
`GL_PASSWORD=… node tools/moov-survey.mjs --library <copy of the library folder> [--exe <gleanash-desktop.exe>]`.

### B' web: the end of the file asked for as a range

Measured on renderpc, the same machine, harness and files as the web table above (`tools/ff-video.mjs`, `moov` last, a 10–23 KB
`moov`), with `web/tests/first_frame.mjs --range`. The machine was busy with other builds and tests the whole time (CPU 100 % at the start), so
read the absolute numbers with that in mind; the A and B runs were alternated.

**What is real and what is not.** The page's range path runs for real: the player's requests, the service worker, the range buffer in memory,
the per-segment authentication by the file reader, the reply, the release when the file is stored. The engine is stood in for: `RANGE.send`
(the call that reaches the engine's `want_range`) is answered from the sealed bytes after one round trip (`--rtt 10` ms), 64 KiB at a
time at the link's rate (50 MB/s), and what a range uses of that one link is time the download loses (`extra`), so the link is shared, not doubled.
The real engine, `blob_range`, the direct path and the shared data channel are not in this measurement; the one real-engine run is below.

| first frame (s) | `moov` | A (no ranges) | B' (this change) | the front at the first frame | range asked / sent twice |
|---|---|---|---|---|---|
| 100 MB | last | 2.13–2.15 (2 rounds × 2) | **0.056–0.087** | 3.1–4.2 MB | 1 range, 0.06 MB |
| 1 GB | last | 20.1 (and 43.4 in a run with the machine saturated) | **0.035–0.098** | 2.1–5.2 MB | 1 range, 0.05 MB |
| 100 MB | first (control) | – | 0.033–0.047 | 2.1 MB | 0 ranges (nothing is near enough to ask for) |

The first frame of a `moov`-last file no longer waits for the end of the download: the tail (the one 64 KiB segment that holds `moov` here;
a real recording's `moov`, 100 KB – 2 MB, is 2–31 segments, still one range) comes in a round trip, and the first picture needs the first
few MB of the front as for a `moov`-first file. The download itself is not changed: 2.0 s (100 MB) and 20.0 s (1 GB) of writing, the
file stored 0.7–1.2 s / 6.4–6.8 s later, as without ranges. **Bytes sent twice** (a range, and again by the download): the moov range itself,
0.05–0.06 MB per playback here (≤ 32 MiB by the limit; the buffer is dropped when the file is stored).

**One real-engine run** (`web/tests/sync_flow.mjs` 3c: a headless Edge tab and the desktop-side `syncpeer` over a real direct WebRTC path,
a 100 MB original arriving at ~7 MB/s because the machine was saturated): the last segment of the file, read through the service worker
while the download was at 8.7 of 105 MB, was answered by `want_range` in **0.91 s**, authenticated, equal to the plaintext; 65,552 B asked, received,
and counted as sent twice. That is the full round trip through the engine on a busy machine with the main download running on the same
data channel: the stand-in's 10 ms is the lower bound, a real link's number is not measured (no phone/Wi-Fi run).

### B' desktop: the end of the file asked for as a range

Measured on renderpc, release build, the same harness as the native table above (`sync/tests/first_frame.rs`: real engine, real
store, real segment checks, a local relay and a real direct WebRTC path; the clock starts at the user request), the same files
(`tools/ff-video.mjs`, 100 MB and 1000 MB, `moov` last, a 10 KB `moov`), 3 trials each. "A" = `FF_MODE=after` (the verified front is read
while the file arrives, no ranges: the code before this change); "B'" = `FF_MODE=bprime` (the same plus the range path:
`range_window` → `range_claim` → `Node::want_range` → `RangeData` into the `PartPub` memory buffer → read through the segment opener).
A and B' were run one after the other. The machine was busy with other test runs, so the absolute
times are noisy; the transfer ran at 33–75 MB/s. The harness has no player, so the ranges are the ones a player needs for its first frame
(head 64 KiB, `moov`, first 2 MiB of media data); it asks for ranges the way `Session::ask_part_range` does (including `RANGE_NEAR`).
What is not in it: the HTTP layer and the held-request wake (50 ms tick; unit-tested in `desktop-tauri/tests/ipc.rs`, so add up to
about 50 ms on a real player) and a real `<video>`.

| first frame (s) | `moov` | A (no ranges) | B' (this change) | windows asked | bytes sent twice |
|---|---|---|---|---|---|
| 100 MB | last | 2.07, 3.01, 2.37 | **0.17–0.29** (0.19, 0.29, 0.17) | 1 | 0.06 MB |
| 1 GB | last | 17.7, 15.3, 13.3 | **0.13–0.17** (0.13, 0.17, 0.14) | 1 | 0.05 MB |
| 100 MB | first (control) | 0.06–0.09 (see the native table above) | 0.056–0.072 | 0 (nothing is far enough from the front to ask for) | 0 |

(The moov-last A numbers are higher than the 1.1–1.9 s / 10.4–11.8 s of the native table above because this machine was busier and the transfer rate lower:
the first frame of a moov-last file is the download time.) With ranges the first frame no longer depends on the size of the file: it is
the front (the head and the first 2 MiB of media, a few ms at these rates) plus one round trip for the `moov` window (one 64 KiB segment here; a
real recording's `moov` of 100 KB – 2 MB is 2–31 segments, still one window; a larger one takes one more round trip per 2 MiB). The download
is not slowed visibly (1 GB: 13.9–16.6 s with B' against 13.3–17.7 s without; the window is 0.05 MB). **Bytes sent twice** (the window,
and again by the download) are one window per playback: 0.05–0.06 MB here, at most 32 MiB by the limit, dropped when the viewer closes or the file is placed.
Against the web's numbers above (100 MB 2.13 s → 0.06–0.09 s, 1 GB 20.1 s → 0.04–0.10 s, with a stand-in for the engine): the desktop's are with the real
engine and direct path, 0.13–0.29 s.

## A stream of `blob_have` acknowledgements

Measured on renderpc, release build. "Native" is `sync/tests/blob_have_cost.rs`
(`cargo test -p gleanash-sync --release --test blob_have_cost -- --ignored --nocapture`).
"wasm" is the same scenario code built for wasm32-unknown-unknown and run in Node,
the way the web app runs `core.wasm`.
The machine was busy (CPU 70–100 %), so small numbers are noise.
Single runs. "Before" is the code without the changes below; "after" is with them.

Scenarios:

- **cache (Gleanash Go):** it holds `n` originals. One or two archives acknowledge every one of them (verified), interleaved, each at `rate` per second.
- **archive (Gleanash):** a phone offers `n` originals that it holds. The first 2000 come back checked at `rate` per second and are acknowledged. The state already holds a second desktop's acknowledgement of every id.

"Busy" is the time inside `handle()` over the stream plus 5 s (archive: 35 s) after it. The JSON of a save is built there; writing it (fsync, IndexedDB) is not counted.

| scenario | before: busy, longest call, saves (MB) | after: busy, longest call, saves (MB) |
|---|---|---|
| cache, 1 archive, n=50k, 50/s (1000 s), wasm | 179.6 s, 3300 ms, 496 (1818 MB) | 3.7 s, 25 ms, 131 (260 MB) |
| cache, 2 archives, n=50k, 50/s (1000 s), wasm | 216.9 s, 3823 ms, 498 (3259 MB) | 10.4 s, 23 ms, 88 (290 MB) |
| cache, 1 archive, n=50k, 200/s (250 s), wasm | 53.9 s, 3127 ms, 125 (461 MB) | 3.2 s, 29 ms, 34 (71 MB) |
| cache, 2 archives, n=50k, 1000/s (50 s), wasm | 21.7 s, 290 ms, 25 (170 MB) | 11.7 s, 48 ms, 5 (16 MB) |
| cache, 1 archive, n=50k, 50/s, native | 120.3 s, 412 ms, 496 (1818 MB) | 2.9 s, 33 ms, 131 (260 MB) |
| cache, 2 archives, n=10k, 50/s, wasm | 9.5 s, 94 ms, 100 (133 MB) | 1.9 s, 4 ms, 53 (50 MB) |
| archive, n=50k, 2000 acks at 50/s, native | 33.9 s, 295 ms, **2000 (14659 MB)** | 0.07 s, 24 ms, 2 (15 MB) |
| archive, n=50k, 2000 acks at 1000/s, native | 28.4 s, 78 ms, 2000 (14659 MB) | 0.05 s, 24 ms, 1 (7 MB) |
| archive, n=10k, 2000 acks at 200/s, native | 3.8 s, 43 ms, 2000 (2979 MB) | 0.02 s, 4 ms, 2 (3 MB) |

What it cost before:

- **Cache:** while acknowledgements kept coming, the full local-only recount (O(n)) ran every second and the whole state (~7.3 MB at 50k with one archive, ~13 MB with two) was saved every 2 s.
  - Over a 1000 s stream that is 1000 recounts and ~500 saves: in wasm 18–23 % of a core and up to 3.3 GB of JSON written to IndexedDB.
  - The longest single call was over 3 s (in wasm a recount plus a save, with the memory growth).
- **Archive (found here):** every new pin (`vouched`) saved the whole state at once, before its acknowledgement left.
  - That is one full save, plus fsync and rename on the desktop, per acknowledged original.
  - 2000 acknowledgements in a library of 50k wrote 14.7 GB of JSON, ~15 ms of serialising each. The cost grows with the size of the library times the number of acknowledgements.

What changed (`sync/src/machine.rs`; ARCHITECTURE §8.6):

1. **A received acknowledgement makes the next recount look only at that id** (`lo_acked`, `recount_acked`).
   - The id leaves local-only when its record is covered by `safe_v` (not in `local_records`) and the original is now acknowledged for its key, as the full recount decides.
   - Any other reason (records changed, `safe_v`, withdrawals, …) still makes the recount a full one.
2. **Saves for changes that a crash may lose safely wait longer for a large state** (`save_later`): about 1 s per 256 KB of the last save, at least `save_ms` (2 s), at most 30 s.
   - These changes are an acknowledgement received and a new pin.
   - A lost acknowledgement only keeps a copy longer. It is local-only again until the next offer is acknowledged; the Lean model already allows `forget` of unsaved acks at any time.
   - Everything else (`save_soon`) still saves within 2 s and pulls a waiting save forward.
3. **New pins are saved together once the state is large** (last save 64 KB or more; below that a pin is saved at once and acknowledged at once, as before).
   - An acknowledgement of a pin not saved yet waits in `vouch_q` and leaves right after the save that holds the pin, in the same call's actions. "Pin saved before the acknowledgement leaves" (A6) holds.
   - A waiting acknowledgement is dropped when the copy is found bad (`DropBlob`) or gone, and a newer one to the same peer replaces it.
   - The host still checks at send time that the copy is held (D11).

The remaining cost:

- **Cache:** per message, ~55–100 µs in wasm (the "timers off" floor, not changed here).
- **Cache:** with a large state, a save every ~30 s. At 50k that is ~260 MB over a 1000 s stream (about 256 KB/s) instead of 1.8 GB.
- **Archive:** one save per ~30 s of acknowledgements. Its acknowledgements now arrive in batches, up to 30 s late; a cache only learns later that it may evict.
- **Archive, the trade-off:** an acknowledgement that waits speaks for a check up to 30 s old. Damage at rest within that time is not seen until the next check.
  - `sync/tests/sim.rs` (seed 1) caught this while batching applied to every state size. Now it applies only above 64 KB, which the sims do not reach.
  - The other way to get rid of it is to save pins on their own (a small append-only file or store next to the state), which needs new host actions on both platforms. It was not done here.

Tests:

- `sync/tests/blob_have_cost.rs` (not ignored):
  - `archive_pins_saved_before_acks`: every verified acknowledgement is sent only after a save whose `vouched` holds it, checked on every call; 300 pins share fewer than 10 saves.
  - `cache_acks_leave_local_only`: the per-id recount empties local-only as the full one does.
  - `bad_copy_ack_never_leaves`: a copy found bad while its acknowledgement waits is never acknowledged.
  - `small_state_pins_saved_at_once`: under 64 KB, one save and one acknowledgement per pin, at once.

## The per-message cost of `blob_have`

Same benchmarks as the `blob_have` stream above (renderpc, release, n=50k, cache engine). The machine was busy, so the small numbers are noise. Single runs.

What it was: a CPU profile of the wasm build under Node (`node --cpu-prof`, the bench built without `strip`) put **93 %** of the time inside `handle()` into `Peer::who()`. That is the member id of the peer's chain, computed again on every call: base64 decode of a 2592-byte ML-DSA-87 key (61 %) and SHA-384 (23 %).

- `timers()` calls `saw_archive` for every peer on every call, and that calls `who()`. So each connected archive cost ~20–40 µs on **every** `handle()` call, ticks included, not only on `blob_have`.
- The `BlobHave` handler calls it once more.
- That is why two archives cost about twice as much per message as one: 3 `who()` per message against 2. The second acknowledgement of an id was not the cause.

What changed (`sync/src/machine.rs`): `Peer` keeps `who` and recomputes it only when its device or the last card of its chain changes (`set_device`, `set_chain`). Debug builds check on every use that the kept value equals a fresh one.

Per message, timers off ("timers off" ÷ messages):

| | before | after |
|---|---|---|
| wasm, 1 archive | 46 µs | 1.2–2.4 µs |
| wasm, 2 archives | 85–89 µs | 1.4–2.7 µs |
| native, 1 archive | ~35 µs | 1.0–1.6 µs |
| native, 2 archives | 50–60 µs | 1.8 µs |

The whole stream, timers on (the stream section's "after" → with this change):

| scenario | busy before | busy after |
|---|---|---|
| cache, 1 archive, 50/s (1000 s), wasm | 3.7 s | 0.37 s |
| cache, 2 archives, 50/s (1000 s), wasm | 10.4 s | 0.46 s |
| cache, 1 archive, 200/s (250 s), wasm | 3.2 s | 0.17 s |
| cache, 1 archive, 50/s, native | 2.9 s | 0.27 s |

What is left: most of the remaining busy time is building the state JSON for a save (7–13 MB about every 30 s). The rest is the `acks` map insert, `offer` and a one-off local-only recount. All of it is under 0.1 % of one core.

**The archive-side change** (ARCHITECTURE §8.6) replaces point 3 of the `blob_have` stream section above:

- The `vouch_q` wait and the 64 KB threshold are gone. An archive's verified acknowledgement now leaves in the call of its check, at every state size.
- Its pins are saved lazily (`save_later`). Only the mark `archived` is saved at once, before the first acknowledgement ever. When the device becomes a cache, it pins every live original it holds.
- The tests above were replaced:
  - `archive_acks_do_not_wait`, `archive_mark_saved_once`, `bad_copy_not_acknowledged`;
  - `crash_before_pins_saved_then_cache`, `set_role_cache_pins_everything_held`, `old_state_keeps_pins_and_saves_mark`, `demotion_waits_for_the_file_index`, `acks_wait_for_their_device_id_to_be_saved`.
- Bench on renderpc, release, 2000 checks, the machine busy (CPU 70–90 %, busy times are noise):

  | archive scenario | saves (MB) | longest call |
  |---|---|---|
  | n=10k, 50/s | 9 (13.4 MB) | 25 ms |
  | n=10k, 1000/s | 2 (3.0 MB) | 4 ms |
  | n=50k, 50/s | 3 (22.0 MB) | 20 ms |
  | n=50k, 1000/s | 2 (14.7 MB) | 34 ms |

  - The extra save against the stream section's numbers is the mark.
  - The number of saves follows the size-scaled debounce as before.
  - The cache rows did not change.
