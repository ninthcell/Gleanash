# AGENTS.md — orientation for coding agents (and people)

Read this first. Read the long documents only for the part you are changing (the table below says which one).

**Maintainers:** if this checkout has a `private/` folder (in a worktree, run `node tools/private-link.mjs` once to link
it), read `private/AGENTS.md` next: it adds the maintainers' machines, tools and workflow, and it wins where the two differ.

## The product in five lines

Gleanash is an end-to-end encrypted image library with no server. Every device holds a full replica of the (sealed)
records and syncs peer to peer through a small relay (Cloudflare Worker) that sees only ciphertext. There are two apps,
and the platform decides each one's role:
- **Gleanash**, the native app (Windows, macOS, iPhone and iPad; Android is planned), can create a library. On a computer
  it is always an `archive`: it keeps every original. On an iPhone or iPad the person chooses `archive` or `cache`.
- **Gleanash Go**, the web app (PWA: phone, Mac, any browser), is always a `cache`: it keeps the records, the previews it
  shows and the originals it has opened. It only connects to an existing library and cannot create one (only a
  `--dev-create` test build can).

Only the iPhone app has a screen to pick a role. All run the same Rust core, natively in Gleanash and as `core.wasm` in the
browser, and the same web UI: the native apps in Tauri (WebView2, WKWebView).

## Repository map

| Path | What |
|---|---|
| `core/` | `gleanash-core`: pure logic, native + wasm32. Causal store (`store.rs`: dots, vectors, deltas, tombs, checksum, durability gate, epoch guard), merge (`merge.rs`), dedupe, membership (`member/`), wire messages |
| `store/` | `gleanash-store`: the desktop's on-disk store of one library folder (journal, snapshot, preview pack, originals, device marker) |
| `sync/` | `gleanash-sync`: the sans-I/O sync state machine (`machine.rs`) and the desktop driver (`native.rs`, feature `native`) |
| `net/` | `gleanash-net`: peer transport (relay client, handshake, sessions, WebRTC direct path, pairing) |
| `pqc/` | `gleanash-pqc`: format v4 primitives (`docs/PQC_DESIGN.md`): HPKE (RFC 9180) with ML-KEM-1024, pure ML-DSA-87 signatures, the handshake (HPKE psk mode) and the recipient wrap (HPKE base mode); NIST vectors and `tests/vectors_v4.json`, recomputed in Go by `tools/pqc-xcheck` |
| `ident/` | `gleanash-ident`: device identities (ML-DSA-87 signing key + ML-KEM-1024 recipient key), key-epoch crypto, pinned by `tests/vectors.json` together with the browser |
| `update/` | `gleanash-update`: the desktop update's signed manifest and its verification; trusted public keys in `packaging/update-keys.json` (`docs/DESKTOP_UPDATE.md`) |
| `fileseal/` | `gleanash-fileseal`: the sealed file format of originals and previews (`docs/FILE_FORMAT.md`) |
| `wasm/` | `gleanash-wasm`: core + sync for the browser over a C ABI (JSON in/out) |
| `shared/` | plain (decrypted) types of the desktop window model |
| `src/` | crate `gleanash`: the desktop backend library (session, worker, sync, pairing, the command dispatcher `control.rs`, the app's own update) |
| `shell/` | `gleanash-shell`: what the Tauri shells share: the `gl://` protocol (previews, originals with ranges, the envelope over `POST /ipc`) and its worker pool, the page's origin and navigation rule |
| `desktop-tauri/` | `gleanash-desktop`: the Tauri 2 desktop app over the dispatcher (`README.md`; contract in `docs/DESKTOP_IPC.md`) |
| `mobile-tauri/` | `gleanash-mobile`: the app for iPhone and iPad over the dispatcher, its Xcode project and its share extension in Swift (`README.md`; contract in `docs/DESKTOP_IPC.md` §12) |
| `web/` | Gleanash Go, the PWA: `js/` (numbered files joined by `build.mjs`), `tests/` (Node and headless-Edge tests; list in `web/README.md`) |
| `relay/` | the relay Worker and its tests (`npm install` once, for wrangler) |
| `verify/` | Lean 4 and ProVerif models and proofs of the sync layers and the handshake (`README.md` in Korean, `notes/`, `OBLIGATIONS.md`) |
| `i18n/strings.json` | every UI string (ko, en, ja, zh), shared by desktop and web |
| `packaging/` | the release builds (`build-release.ps1`, `build-mac.sh`, `build-ios.sh`) and their quick checks |
| `tools/` | `sweep` (the whole verification run; set up for the maintainers' build machine through `rx`), `licenses.mjs` (the open-source notice), `release-sign/` (the update signing tool), `pqc-xcheck/`, `demo-pack/` |

## Documents: what each is for

| Document | Read it when |
|---|---|
| `docs/ARCHITECTURE.md` | you change how anything works: encryption, store, merge rules, local stores, sync, threads, durability table (§10), limits |
| `docs/PROTOCOL.md` | you touch bytes on the wire (relay, handshake, sync messages) |
| `docs/FILE_FORMAT.md` | you touch the sealed files (originals, previews) |
| `docs/DESKTOP_IPC.md` | you touch `src/control.rs`, the Tauri shell or the page contract |
| `docs/PQC_DESIGN.md` (ko), `docs/PQC_IMPLEMENTATION.md`, `docs/PQC_SOURCES.md` (ko) | the post-quantum cryptography of format v4 |
| `docs/DESKTOP_UPDATE.md` (ko) | the desktop app's automatic update: hosting, the signed manifest and update keys, swapping the exe |
| `docs/PROVEN_PROPERTIES.md` (ko), `docs/whitepaper/` | what the proofs promise, in plain words |
| `docs/VERIFY_FINDINGS.md` (ko) | before touching sync/store/membership code: findings from the proofs, their fixes and status |
| `verify/README.md` (ko) | proof work, or a refinement test fails |
| `web/README.md`, `desktop-tauri/README.md`, `mobile-tauri/README.md`, `relay/README.md` | building and testing those parts |
| `PERF_NOTES.md` | scale and performance measurements |

## Invariants: never break these

Each line points to where it is argued or proved.
1. **A dot names one content forever.** The store model's assumption (U1).
   - Device ids rotate whenever a store may have been copied, rolled back or not closed cleanly (clean-marker rule).
   - ARCHITECTURE §4.7; `verify/SyncModel/Identity.lean` `store_assumption_holds`; VERIFY_FINDINGS A9.
2. **Nothing leaves a device before it is durable.** The durability gate.
   - Acks and hellos advertise only fsynced dots.
   - A commit returns only after its journal write; the web journals before any action of the same call.
   - ARCHITECTURE §4.6, §10; VERIFY_FINDINGS A1.
3. **Merge, never refuse; no automatic re-seal** except the one self-limiting case: `Access::Reseal`, towards the required key.
   - Two devices tidying the same conflict would make siblings forever.
   - ARCHITECTURE §1 rule 3, §5.3; `Vault.lean`; VERIFY_FINDINGS C1–C4.
4. **Every user commit is logged** in the own-edit log, in the same transaction or journal unit as the commit.
   - A follow replays it; "an entry iff its commit survived" is tested after every crash.
   - ARCHITECTURE §6.3; `Follow.lean` `replay_keeps`; `web/tests/store_crash.mjs`.
5. **Membership / epoch guard.** A replica accepts a version only through the epoch guard:
   - tomb tags are screened at epoch 0 too;
   - closed-epoch writes are accepted only with the base;
   - a removed device's later writes appear nowhere.
   - `Epochs.lean` `r2_guard`, `never_screened`; VERIFY_FINDINGS G1–G3.
6. **File eviction.** A cache evicts an original only when `may_evict(id, fk)` says another device holds an intact copy under the record's file key:
   - acknowledgements carry the file key;
   - they are withdrawn when a device stops being an archive or a member;
   - files of dead records are deleted only after 30 days dead, and the store flushes first.
   - ARCHITECTURE §8.4–8.5; `BlobsKey.lean` `keyed_evict_safe`; VERIFY_FINDINGS A2–A6, A10–A14, F.
7. **Equal vectors must mean equal checksums.** Otherwise a full reconcile; repair is a union and never drops versions. ARCHITECTURE §4.5, §8.2; A7.
8. **Desktop and web formats are byte-identical.** `web/tests/parity.mjs`, `wasm/tests/parity.rs`, the shared vectors in `net/` and `ident/`.

When a change touches one of these, say so in the commit message and the pull request.

## Build and test

- Toolchains: Rust 1.100.1, Node 26.12.1, Lean from `verify/lean-toolchain` (through elan).
- **Fresh checkout:** run `node web/build.mjs` once. Without `web/dist`, every cargo run rebuilds `gleanash-desktop` (its build script watches `../web/dist`).
- `cargo test --workspace` (the desktop's live sync tests need `npm install` in `relay/` once).
- **Single suites:** `web/README.md` (Tests), `verify/README.md` (실행), `desktop-tauri/README.md`, `mobile-tauri/README.md`, `relay/README.md`.
  - Long Rust model/simulation suites run in the `simcheck` profile (release optimisation with `overflow-checks` and `debug-assertions`); short unit suites stay in debug.
  - Sim sizes: `SIM_SEEDS`, `MSIM_SEEDS`, `MSYNC_SEEDS`, `MODEL_SEEDS`, …
- **Ports.** Browser and relay tests take `--port` (relay; wrangler's inspector uses port+1000). Cargo relay tests read `GLEANASH_TEST_RELAY_PORT` (also +1) and `LIVE_PORT`. When other test runs may be going on, pick a free block above 20000. Headless Edge takes a random CDP port in 9500–9899.
- `tools/sweep` runs every suite; it is set up for the maintainers' build machine (`tools/rx`), and the maintainers run it on pull requests.

## Rules

- Commit with explicit paths (`git commit -- <paths>`); never `git add -A` or `git add .`. `.claude/` and `verify/.lake` stay untracked.
- **Never touch a real profile.** Use `GLEANASH_APPDATA=<temp dir>` for anything that starts the desktop app; the autostart tests write only `GleanashTest-<pid>`.
- Kill every process you start: browsers, `wrangler`/`workerd`, test exes. Tests drive programs through CDP and the control channel, never through keyboard or mouse input.
- Language: code comments, commit messages and pull requests (title and description) in English. Documents are in English or Korean (the table above marks the Korean ones `(ko)`, as are `verify/README.md` and `verify/notes/`); keep each document in its language.
- Comments and documents describe how things are; they point only to documents in this repository.
- **Do not edit `verify/SyncModel/*.lean` unless the change is about the proof.** Refinement tests in `core/`, `store/` and `sync/` tie the code to those models. If one fails, fix the code or report it; do not weaken the test.
- **"Bug is present" tests get flipped when fixed.** Some tests assert a known bug (they are named after it; VERIFY_FINDINGS lists them). When you fix the bug, rename the test and assert the fixed behaviour.
- New UI strings go into `i18n/strings.json` in all four languages; `cargo test -p gleanash --lib i18n::` checks completeness.
- On screen the user's collection is a **scrapbook**: ko 스크랩북, en scrapbook, ja スクラップブック, zh 剪贴簿. Never "라이브러리 / library" in a UI string (only Eagle's own library keeps that name); code, identifiers and docs may still say library. `i18n::tests::the_collection_is_a_scrapbook` checks it.
- Do not change `verify/lake-manifest.json`.
- A bug or gap found by proofs or tests, and its fix status, goes into `docs/VERIFY_FINDINGS.md`.
