// The verification sweep as one command, in three tiers.
//
//   node tools/sweep.mjs fast|full|affected [--jobs N] [--only a,b] [--skip a,b] [--list]
//                                  [--out DIR] [--port-base N] [--browser EXE] [--no-build]
//                                  [--base REF] [--changed a,b] [--check-map]    (affected)
//                                  [--no-cache] [--cache-dir DIR]                (fast, affected)
//   macOS: `node tools/sweep.mjs affected` too. The Rust suites become one `mac:rust` (tools/sweep-mac-rust.mjs), `mac:app` drives
//   the app itself (desktop-tauri/tools/e2e-mac.mjs), `mac:ios` the iPhone app in a simulator (mobile-tauri/tools/e2e-ios.mjs),
//   `web:desktop_e2e` syncs the Mac app with Gleanash Go. The suites that need Windows are skipped and counted, the browser is Chrome
//   (or SWEEP_BROWSER). Windows is as before.
//   tools/sweep fast          (Git Bash)      tools\sweep.ps1 fast   (PowerShell)
//   tools/rx --get target/sweep tools/sweep fast        (on renderpc)
//   tools/rx --get target/sweep "tools/sweep affected --base $(git merge-base HEAD origin/main)"
//
// affected: only the fast suites the changed files can break (the table is tools/sweep-map.mjs),
// at fast's seed counts and limits. Changed files = the work tree against `git merge-base HEAD <base>`
// (--base, default origin/main), committed or not; --changed lists them by hand. A shared format, an
// invariant, a build or tool file or a path the table does not know runs all of fast, and one line says why.
// --list shows the files, the suites and the reason for each. `--list --base REV --head REV` is the machine form for Paseo's
// merge batch: the range merge-base(base, head)..head, one suite name per line, a first line FULL when a changed
// file touches an invariant (sweep-map.mjs `full`), nothing run. Under rx there is no origin/main: pass
// --base the sha the caller got from `git merge-base HEAD origin/main` (second example above).
//
// cache (tools/sweep-cache.mjs): fast and affected do not run a suite again that passed on the same inputs
// (its files by git hash, its arguments and environment, rustc, node, Edge), on this or another work tree of the machine.
// Such a suite shows as `cached` with the name and time of the pass; only a first-try pass is kept (not a failure, a flaky
// pass or a timeout); the builds only cover what is left. --no-cache neither reads nor writes. full never uses it.
//
// fast: the gate an agent runs before reporting (about 3 to 5 minutes on renderpc
// with warm caches, builds 20 s; the tests alone are about 3 minutes, the floor being
// the weighted test seconds / jobs). full: everything, at the seed counts used for sign-off,
// with the long archive tests and the power cut at every byte that fast samples.
// Long simulations and model tests run once in the `simcheck` profile (release
// optimisation, overflow checks and debug assertions), not again in debug.
//
// How it runs: first the builds, one after another (each is a line of its
// own in the result, so build time is visible), with the test binaries'
// paths taken from cargo's JSON; then the suites, in parallel up to --jobs
// "threads" (each suite has a weight), longest first by the last run's
// times. Rust test binaries are run directly (not through `cargo test`, which
// holds the build-directory lock for its whole run and would serialize
// everything). Every suite gets its own temp dir, its own throwaway
// GLEANASH_APPDATA and its own block of 20 ports (RX_PORT_BASE or
// --port-base, default 31000), a timeout, and its log. A suite on the
// FLAKY list is tried once more if it fails; a pass on the second try is
// reported as "flaky", never as a plain pass. On Windows a suite also waits
// to start while the machine's free memory is short (SWEEP_MIN_FREE_GB,
// default 6; the rule is at the suite loop), so sweeps that run side by
// side do not starve each other.
//
// Output: DIR (default target/sweep): sweep-result.json (suite, status,
// seconds, retried, log), logs/<suite>.log, summary.txt (≤ 20 lines, also
// printed), sccache.txt (the compiler cache's hits/misses per build step, where
// sccache is installed). Exit code 1 if anything failed.
import { spawn, spawnSync, execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { select, needsFull, checkCrates, usesWasm, CRATES } from "./sweep-map.mjs";
import { rxRoot } from "./rx-root.mjs";
import { SHARDS, family } from "./sweep-shards.mjs";
import { KEEP_DAYS, cacheDir, worktreeFiles, filesDigest, makeKeyer, openStore, edgeVersion } from "./sweep-cache.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const argv = process.argv.slice(2);
const tier = argv[0];
const opt = (name, dflt) => { const i = argv.indexOf(`--${name}`); return i >= 0 ? argv[i + 1] : dflt; };
const flag = (name) => argv.includes(`--${name}`);
if (!["fast", "full", "affected"].includes(tier)) {
  console.log(fs.readFileSync(fileURLToPath(import.meta.url), "utf8").split("\n").slice(0, 36).map((l) => l.replace(/^\/\/ ?/, "")).join("\n"));
  process.exit(tier ? 64 : 0);
}
const JOBS = +opt("jobs", process.env.RX_JOBS || Math.max(2, Math.min(os.availableParallelism(), 16)));
const OUT = path.resolve(ROOT, opt("out", path.join("target", "sweep")));
const PORT_BASE = +opt("port-base", process.env.RX_PORT_BASE || 31000);
const WIN = process.platform === "win32";
const DARWIN = process.platform === "darwin";
// The browser of the `web:` suites (headless, over CDP). Windows: Edge. macOS: Chrome, else Edge;
// where neither is installed the path stays Chrome's and the `web:` suites are skipped (DARWIN_NO_BROWSER below). SWEEP_BROWSER or
// --browser wins everywhere (web/tests/cdp.mjs reads SWEEP_BROWSER too, for the tests that fall back to its own default).
const MAC_BROWSERS = ["/Applications/Google Chrome.app/Contents/MacOS/Google Chrome", "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge"];
const EDGE = opt("browser", process.env.SWEEP_BROWSER || (DARWIN ? MAC_BROWSERS.find((p) => fs.existsSync(p)) || MAC_BROWSERS[0] : "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe"));
const DARWIN_NO_BROWSER = DARWIN && !fs.existsSync(EDGE);
const ONLY = opt("only", "") ? opt("only").split(",") : null;
const SKIP = opt("skip", "") ? opt("skip").split(",") : [];
const PROVERIF = process.env.GLEANASH_PROVERIF || `${rxRoot()}/tools/proverif/proverif2.05/proverif.exe`;
const PQC_XCHECK = process.env.GLEANASH_PQC_XCHECK || `${rxRoot()}/tools/pqc-xcheck`;

// ---------------------------------------------------------------- the list
// Suites that failed spuriously in this project's history (one retry each). The list lives in
// paseo/merge-batch.json (`flaky`, with the evidence in `flakyWhy`), which Paseo's merge batch reads too:
// one list, two readers. Keep it short and justified. A missing or broken file stops the sweep: an empty list would
// turn every flaky failure into a plain failure without a word.
const FLAKY = (() => {
  const file = path.join(ROOT, ".paseo", "merge-batch.json");
  let j;
  try { j = JSON.parse(fs.readFileSync(file, "utf8")); } catch (e) { console.error(`sweep: cannot read ${file}: ${e.message}`); process.exit(2); }
  if (!Array.isArray(j.flaky) || j.flaky.some((n) => typeof n !== "string")) { console.error(`sweep: ${file}: "flaky" must be an array of suite names`); process.exit(2); }
  return Object.fromEntries(j.flaky.map((n) => [n, (j.flakyWhy && j.flakyWhy[n]) || "listed in .paseo/merge-batch.json"]));
})();

// "rel:" suites run in the `simcheck` profile (Cargo.toml): optimised, with overflow checks and
// debug assertions on, so a simulation needs no second run in debug.
const rel = (pkgTest, env = {}, extra = {}) => ({ kind: "rust", profile: "simcheck", target: pkgTest, env, ...extra });
const dbg = (pkgTest, env = {}, extra = {}) => ({ kind: "rust", profile: "debug", target: pkgTest, env, ...extra });
const nodeT = (script, args = [], extra = {}) => ({ kind: "cmd", argv: [process.execPath, script, ...args], ...extra });
// windowsOnly: the suite needs Windows (the desktop .exe, WebView2, a Windows window, PowerShell tools). On macOS the sweep skips it and
// counts it in "맥에서 건너뜀 n개"; on Windows the tag changes nothing.
const win = (spec) => ({ ...spec, windowsOnly: true });
const browserT = (script, args = [], extra = {}) => nodeT(script, [EDGE, ...args], { weight: 2, res: { browser: 1 }, ...extra });

// Model / refinement tests (verify/README.md "실행"): release, default sizes.
const MODEL = {
  "rel:core/model_refinement": rel("core/model_refinement"),
  "rel:core/merge_model": rel("core/merge_model"),
  "rel:core/user_props": rel("core/user_props"),
  "rel:core/vault_model": rel("core/vault_model"),
  "rel:core/member_model": rel("core/member_model"),
  "rel:core/dedupe_model": rel("core/dedupe_model"),
  "rel:store/identity_model": rel("store/identity_model"),
  "rel:store/library_folder": rel("store/library_folder"),
  "rel:sync/model_engine": rel("sync/model_engine"),
  "rel:sync/model_blobs": rel("sync/model_blobs"),
};

function tierSuites(t) {
  const fast = t === "fast";
  const S = {
    ...MODEL,
    // Simulations: a few seeds in fast, sign-off counts in full.
    "rel:core/sim": rel("core/sim", { SIM_SEEDS: fast ? "20" : "200" }, { timeout: 40 }),
    "rel:core/membership": rel("core/membership", { MSIM_SEEDS: fast ? "20" : "300" }, { timeout: 60 }),
    "rel:sync/sim": rel("sync/sim", { SIM_SEEDS: fast ? "20" : "200" }, { timeout: 40 }),
    "rel:sync/member": rel("sync/member", { MSYNC_SEEDS: fast ? "20" : "300" }, { timeout: 60 }),
    // Node, no browser.
    "node:core_unit": nodeT("web/tests/core_unit.mjs"),
    // The date-taken explorer in core.wasm and the page's File.slice loop over core/tests/fixtures/taken_vectors.json.
    "node:taken_probe": nodeT("web/tests/taken_probe.mjs"),
    "node:member_unit": nodeT("web/tests/member_unit.mjs"),
    "node:qr_unit": nodeT("web/tests/qr_unit.mjs"),
    // The MV-HEVC mask of a video's bytes (web/js/4d-lhvc.js), also of one still arriving.
    "node:lhvc_unit": nodeT("web/tests/lhvc_unit.mjs"),
    // WebUrl and embedLink over the table shared with rs:core/lib (embedlink).
    "node:embed_links": nodeT("web/tests/embed_links.mjs"),
    "node:net_unit": nodeT("web/tests/net_unit.mjs"),
    // `main-full.mjs failing`: what main fails, as Paseo's merge batch reads it.
    "node:main_full": nodeT("tools/main-full.test.mjs"),
    // web/third-party-licenses.json matches the shipped crates (cargo metadata) and every licence is allowed.
    "node:licenses": nodeT("tools/licenses.mjs", ["--check"]),
    // The relay reconnect waits of web/js/net.js (4008 doubling, jitter, 4030, 4031, visible again).
    "node:net_reconnect": nodeT("web/tests/net_reconnect.mjs"),
    "node:pqc_member_unit": nodeT("web/tests/pqc_member_unit.mjs"),
    "node:core_binding": nodeT("web/tests/core_binding.mjs"),
    "node:device_list": nodeT("web/tests/device_list.mjs"),
    "node:device_name": nodeT("web/tests/device_name.mjs"),
    "node:tauri_adapter": nodeT("web/tests/tauri_adapter.mjs"),
    "node:contrast": nodeT("web/tests/contrast.mjs"),
    // The OS status bar colour (theme-color) equals the page's top edge (light, dark, viewer).
    "node:theme_color": nodeT("web/tests/theme_color.mjs"),
    // Synced ids and folder colours go into the page's markup escaped or checked.
    "node:html_escape": nodeT("web/tests/html_escape.mjs"),
    // Who may POST to the service worker's share target, and what its `/__orig/` answers look like.
    "node:sw_unit": nodeT("web/tests/sw_unit.mjs"),
    "node:parity": nodeT("web/tests/parity.mjs", [], { res: { parity: 1 } }),
    // The sealed file format in Web Crypto against fileseal/tests/vectors.json (docs/FILE_FORMAT.md).
    "node:fileseal": nodeT("web/tests/fileseal.mjs"),
    // The mood board's align, arrange and group as pure functions (web/js/8b-board-layout.js).
    "node:board_layout": nodeT("web/tests/board_layout.mjs"),
    "node:sync_sim": nodeT("web/tests/sync_sim.mjs", fast ? ["--seeds", "20", "--member-seeds", "5"] : ["--seeds", "200", "--member-seeds", "30"], { timeout: 40 }),
    // Regression: seed 28 evicted an original after verifying it and before
    // the queued verified `blob_have` went out (see VERIFY_FINDINGS D11).
    "node:sync_sim:evicted_ack": nodeT("web/tests/sync_sim.mjs", ["--seed0", "28", "--seeds", "1", "--steps", "2000", "--salt", "2", "--member-seeds", "0"], { timeout: 5 }),
    // i18n completeness (packaging/build-release.ps1 runs the library's i18n tests).
    "rs:app/i18n": dbg("app/lib", {}, { args: ["i18n::"] }),
    // Every format round-trips; wrong password, damaged and cut archives, stopped exports.
    // listing::select's filters, among them the colour filter's fixed vectors (shared with node:tauri_adapter).
    "rs:app/listing": dbg("app/lib", {}, { args: ["listing::"] }),
    "rs:app/export": dbg("app/lib", {}, { args: ["export::"], weight: 2 }),
    // docs/DESKTOP_UPDATE.md §4: the update check and download against a local HTTP server, test keys and a moved clock; the `update_*` commands and the `update` event; `--check-update`.
    "rs:app/update": dbg("app/lib", {}, { args: ["update::"] }),
    // §3 B: the swap of the exe's names, the watcher's rollback and the start-up clean-up, on files in a temporary folder.
    "rs:app/update_swap": dbg("app/lib", {}, { args: ["update_swap::"] }),
    // Browser flows (headless Edge).
    "web:pwa_flow": browserT("web/tests/pwa_flow.mjs", ["--port", "@relay"], { res: { browser: 1, parity: 1 }, timeout: 15 }),
    "web:member_flow": win(browserT("web/tests/member_flow.mjs", ["--port", "@relay"], { timeout: 20 })),
    // A left epoch's replica frozen in IndexedDB, served, thawed on a return, deleted once closed off.
    "web:frozen_flow": browserT("web/tests/frozen_flow.mjs"),
    // The text-selection policy (web/style.css §2): one place, and what computes.
    "web:selection": browserT("web/tests/selection.mjs"),
    // The page does not zoom; the picture viewer does (web/js/0-zoom.js).
    "web:zoom_lock": browserT("web/tests/zoom_lock.mjs"),
    // The phone drawer: over the page behind a scrim on every platform, and the ways it opens and closes.
    "web:drawer": browserT("web/tests/drawer_flow.mjs"),
    // A long press on a drawer row opens the desktop sidebar's menu for it as a sheet.
    "web:drawer_menu": browserT("web/tests/drawer_menu.mjs"),
    // The phone's bottom sheets share one swipe model (stops, fixed px/flick
    // thresholds, scroll first, rotation).
    "web:sheet_swipe": browserT("web/tests/sheet_swipe.mjs"),
    // A phone upright and on both sides, and an iPad's small window: on every screen nothing lies under the camera, the bars of
    // the system or something else of the page; a board shown whole and a zoomed picture after a turn; typing on a phone's side.
    "web:phone_turn": browserT("web/tests/phone_turn.mjs"),
    // The phone's add button (bottom right) and its sheet: files, paste, web address; paste is not in "more" any more.
    "web:add_button": browserT("web/tests/add_button.mjs"),
    "web:locked_add": browserT("web/tests/locked_add.mjs"),
    // The phone toolbar: search, filter, sort, more; the filter and sort sheets.
    "web:phone_filter_sort": browserT("web/tests/phone_filter_sort.mjs"),
    // An item's address is a link only when it is a plain web address (info sheet, viewer card).
    "web:link_urls": browserT("web/tests/link_urls.mjs"),
    // Another site's POST /share, the question before a share is saved, `/__orig/` headers and navigation, an old relay link, saved names.
    "web:share_orig": browserT("web/tests/share_orig.mjs"),
    // Link items on screen and who gets "원본 링크에서 보기", Go and the desktop's page.
    "web:link_items": browserT("web/tests/link_items.mjs"),
    // A picture dragged in without its file is fetched from its site (CORS), else the address alone; a second origin serves the pictures.
    "web:picture_drop": browserT("web/tests/picture_drop.mjs"),
    // The embedded players (no request before ▶, the iframe, X's height, offline) and both frame-src policies; no network.
    "web:embed_viewer": browserT("web/tests/embed_viewer.mjs"),
    // The colour filter's picker (hue ring, SV triangle, hex, accuracy slider) in the phone's sheet and the desktop popover.
    "web:color_filter_ui": browserT("web/tests/color_filter_ui.mjs"),
    // The phone's back button: one step per screen (selection, search, a view,
    // a sheet, the viewer, the first screen) and never out of the app first.
    "web:back": browserT("web/tests/back.mjs"),
    // A long press in a scrolled grid of many pictures keeps the pictures on screen (the grid drawn anew restores its scroll place and its cards).
    "web:longpress_scroll": browserT("web/tests/longpress_scroll.mjs"),
    // A change of the list on screen (a sync) keeps the grid and its cards: no flash, they travel to their places; resize, view changes and reduced motion do not animate.
    "web:grid_sync": browserT("web/tests/grid_sync.mjs"),
    // The viewer's video player bar (web/js/4c-player.js): the app's own controls instead of the browser's, play / scrub / mute, hiding, a video still arriving, the desktop's Space (needs ffmpeg for the test clip).
    "web:player_bar": browserT("web/tests/player_bar.mjs"),
    // "＋클립": a clip made from the AB loop's range, the viewer going to it and back to the original, a clip of a clip, the same span twice, the original gone (needs ffmpeg).
    "web:clip_flow": browserT("web/tests/clip_flow.mjs"),
    // Audio in the viewer: mp3 / wav / ogg play with the same bar, AB loop, keys and "＋클립" as a video; no preview; the grid card; a type the browser cannot play; the original gone (needs ffmpeg).
    "web:audio_flow": browserT("web/tests/audio_flow.mjs"),
    "web:library_clip": browserT("web/tests/library_clip.mjs"),
    "web:desk_clip": browserT("web/tests/desk_clip.mjs"),
    // A browser's picture dropped on the desktop window (the hint, web_drop {token, folder}, the trash and locked-folder refusals, our own player).
    "web:desk_webdrop": browserT("web/tests/desk_webdrop.mjs"),
    // The mood board screen, viewing: a board of 300 pictures opened, zoomed, panned and fitted at a phone's width with mouse and touch, originals
    // on zoom (and from a peer, one at a time), deleted / trashed / locked cells, opening an item, and the desktop's screens.
    "web:board_view": browserT("web/tests/board_view.mjs"),
    // Editing the board: select, move, size, turn, flip, layers, remove, undo and the batched commits with mouse, keys and touch; two browsers
    // through a local relay merge per element; the desktop's screens.
    "web:board_edit": browserT("web/tests/board_edit.mjs", ["--port", "@relay"], { timeout: 10 }),
    // Align, arrange and group on the board screen: each key is one commit and one undo; groups selected and moved whole; the phone's and the desktop's menus.
    "web:board_group": browserT("web/tests/board_group.mjs"),
    // Mood board thumbnails: a card drawn here, kept sealed on this device, drawn again after an edit here or of another session (and not for the same rev), grey cells for a closed lock.
    "web:board_thumb": browserT("web/tests/board_thumb.mjs"),
    // Text (typed through an input method), grey and the canvas lock; two browsers sync the text and the grey; a phone's width and the desktop's screens.
    "web:board_text": browserT("web/tests/board_text.mjs", ["--port", "@relay"], { timeout: 10 }),
    // Cropping pictures on the board: C + drag, the crop mode's handles (Shift, Shift+Alt, Esc), V and Shift+V inside the frame,
    // the phone's menu, handles, pinch, done and back; a second session syncs the crop.
    "web:board_crop": browserT("web/tests/board_crop.mjs", ["--port", "@relay"], { timeout: 10 }),
    // The board's desktop window features against a fake shell (board mode, the bar that hides, Ctrl+T, the WebView's keys, Alt+drag).
    "web:board_window": browserT("web/tests/board_window.mjs"),
    // Putting pictures on a board: a new board, "보드에 추가…", the library drawer (mouse and finger), dropped / pasted / picked files, locked folders, the 500 limit; the desktop's screens.
    "web:board_add": browserT("web/tests/board_add.mjs", [], { timeout: 10 }),
    // Boards and the rest of the library: the delete confirmation's "보드 n개", no file of a board, a board's pictures dragged out of the window (fake shell).
    "web:board_library": browserT("web/tests/board_library.mjs"),
    // The layer stack, desktop and phone mode: depth z-indexes, inert below the top, an outside click
    // closes the top only, Tab stays in it, Esc one at a time, swallow layers, closeLayer in the middle, the depth limit.
    "web:modal_stack": browserT("web/tests/modal_stack.mjs"),
    // Gleanash Go's first and connect screens; a deploy build cannot create a library, a --dev-create build can.
    "web:welcome_flow": browserT("web/tests/welcome_flow.mjs"),
    // The Android direct-connection card (web/js/5h-lanhelp.js): permission states, once per phone, the steps.
    "web:lan_help": browserT("web/tests/lan_help.mjs"),
    // Around 연결 끊기: the only archive, a disconnected archive keeping its copy, devices without the new key, the recheck words.
    "web:disconnect_safety": browserT("web/tests/disconnect_safety.mjs"),
    // The web app's folder import: the tree, names, dates, again adds nothing.
    "web:folder_import": browserT("web/tests/folder_import_flow.mjs", ["--port", "@relay"]),
    // Adding a photo in the web app: its EXIF date taken is stored, also when the picked File's slice() fails and its size is unknown.
    "web:taken_add": browserT("web/tests/taken_add.mjs", ["--port", "@relay"]),
    // The CSP is `connect-src 'self' wss: https:`: the page reaches a wss:// relay that is not the build relay; ws://, http:// stay blocked.
    "web:csp_relay": browserT("web/tests/csp_relay.mjs", ["--port", "@relay"]),
    // The desktop start screens (no role card, the whole-library notice, free space) and the "originals are coming" band.
    "web:desk_start": browserT("web/tests/desk_start.mjs"),
    // The desktop dialogs' margins: rounded boxes are 8 px or more apart, a capsule control has 8 px of room in its row (the phone's rhythm).
    "web:desk_margins": browserT("web/tests/desk_margins.mjs"),
    // Which points of the desktop window move it: the toolbar and the sidebar's top strip, not the buttons or the lists.
    "web:desk_drag": browserT("web/tests/desk_drag.mjs"),
    // The desktop sidebar's tag menu: rename and delete a tag over every entry that carries it, a merge asks first.
    "web:desk_tag_menu": browserT("web/tests/desk_tag_menu.mjs"),
    // The store's "memory" mode (public PC): the memory database next to IndexedDB, no storage touched, the store checks of store_crash on it.
    "web:store_memory": browserT("web/tests/store_memory.mjs"),
    // The public-PC session: connect without a trace on disk, one tab, reload and logout end it, "temporary" on the other device.
    "web:public_pc": browserT("web/tests/public_pc.mjs", ["--port", "@relay"]),
    // The Go demo session: /?demo opens a scrapbook in memory with no relay and nothing on disk; a connected scrapbook stays as it was.
    "web:go_demo": browserT("web/tests/go_demo.mjs", ["--port", "@relay"]),
    // The desktop sidebar list keeps its scroll position when it is drawn again (a counts event).
    "web:desk_side_scroll": browserT("web/tests/desk_side_scroll.mjs"),
    // docs/DESKTOP_UPDATE.md §4-3..4-6: the desktop's update band, menu row, settings group and notes in the page (fake `window.__TAURI__`): ready / waiting / applying / swap_failed / download_page / updated / rolled_back / off.
    "web:desk_update": browserT("web/tests/desk_update.mjs"),
    // The open-source notice sheet on both layouts (web/js/5c-install.js openLicenses).
    "web:licenses": browserT("web/tests/licenses.mjs"),
    // The "풀어 둔 원본" line, toast and sheet in the page (fake `window.__TAURI__`); Gleanash Go has none.
    "web:desk_plain": browserT("web/tests/desk_plain.mjs"),
    // "이 PC에서 Gleanash 지우기" in the desktop page (fake `window.__TAURI__`): the boxes, the risk and the typed name, what `erase` is sent with, an error in the sheet.
    "web:desk_erase": browserT("web/tests/desk_erase.mjs"),
  };
  if (fast) {
    Object.assign(S, {
      "rs:core/digest_parity": dbg("core/digest_parity"),
      "rs:wasm/parity": dbg("wasm/parity"),
      "rs:store/kill": dbg("store/kill"),
      "rs:sync/hostile": dbg("sync/hostile"),
      "rs:core/lib": dbg("core/lib"),
      "rs:pqc/lib": dbg("pqc/lib"),
      "rs:ident/lib": dbg("ident/lib"),
      "rs:update/lib": dbg("update/lib"),
      "rs:update/update": dbg("update/update"),
      "rs:update/vectors": dbg("update/vectors"),
      "rs:release-sign/cli": dbg("release-sign/cli"),
      "rs:shell/lib": dbg("shell/lib"),
      "rs:mobile/lib": dbg("mobile/lib"),
      // store unit tests, in release here (full runs them in debug). The power-cut test cuts the
      // journal at every byte by default (the cost of fast was mostly this one test); here only at
      // every line end ±1 and every 64th byte (GLEANASH_CUT_STEP, store/src/tests.rs). full: every byte.
      "rel:store/lib": rel("store/lib", { GLEANASH_CUT_STEP: "64" }, { weight: 4 }),
      "rs:sync/lib": dbg("sync/lib"),
      "rs:fileseal/lib": dbg("fileseal/lib"),
      "rs:fileseal/vectors": dbg("fileseal/vectors"),
      "web:edit_buffer": browserT("web/tests/edit_buffer.mjs"),
    });
    // The two long archive tests (each opens archives again and again, PBKDF2 600k rounds per
    // open) run in full only; fast has a short flip-and-cut test in their place (src/export_tests.rs).
    S["rs:app/export"].args = ["export::", "--skip", "damaged_or_cut_archives_are_refused", "--skip", "archive_into_another_library_reseals_and_dedupes"];
    // member_flow had a 4-minute limit here against a first try that hung on the relay "Failed to fetch"; that was fixed
    // (core.wasm's fetch is retried), and the limit then only cut runs that were still going: on a loaded renderpc the suite takes
    // 240-410 s with every check passing. It has the 8 minutes of the others.
    // Short limits: a suite that passes takes at most about 3 minutes on renderpc (the slowest:
    // the four simulations, the browser flows), and a change that makes the engine loop (a mutation
    // once did) must fail the gate in minutes, not after the sims' full-tier hour. 8 minutes at most.
    for (const s of Object.values(S)) s.timeout = Math.min(s.timeout || 8, 8);
    return S;
  }
  // full: the membership simulation's 300 seeds in SHARDS processes (tools/sweep-shards.mjs): as one process it took
  // 850-1270 s of the main runs by itself.
  for (const [fam, { n, env }] of Object.entries(SHARDS)) {
    const whole = S[fam];
    delete S[fam];
    for (let i = 1; i <= n; i++) S[`${fam}#${i}`] = { ...whole, env: { ...whole.env, [env]: `${i}/${n}` }, timeout: 30 };
  }
  // full: every test binary of the workspace in debug (as `cargo test --workspace`;
  // the sims there at their defaults), except the long simulations and model
  // tests that run in simcheck above (not twice), the simcheck sims at sign-off
  // seeds, every browser flow, interop at 50 MB, relay, wasm, clippy, Lean.
  Object.assign(S, {
    "rs:*": { kind: "rust-all", profile: "debug" },
    "rel:store/identity_model:unclean": rel("store/identity_model", { IDENTITY_UNCLEAN: "1" }),
    "web:store_crash": browserT("web/tests/store_crash.mjs", [], { res: { browser: 3 }, timeout: 30 }),
    // (5 to 6 minutes alone; 19 to 21 beside a second full sweep, when every durable write waits for the drive)
    "web:sync_flow": browserT("web/tests/sync_flow.mjs", ["--port", "@relay"], { timeout: 40 }),
    // Gleanash Go follows the library record's relay, falls back and tells once (§3.9.3); builds syncpeer (release) like sync_flow.
    "web:relay_follow": browserT("web/tests/relay_follow.mjs", ["--port", "@relay"], { timeout: 15 }),
    // A relay the Go page lost because the official one died is brought back by the relay QR and by a link; the 7-day notice (U6). Ports @relay and @relay+1 (+2 stays closed).
    "web:relay_rescue": browserT("web/tests/relay_rescue.mjs", ["--port", "@relay"], { timeout: 15 }),
    // The desktop screens of the relay move (status line, fold-out, toast, pre-check reasons, n/m, relay QR and link) in headless Edge; DOM checks, no window.
    "web:relay_shots": browserT("web/tests/relay_shots.mjs", ["--port", "@relay", "--out", "@tmp/relay-shots"], { timeout: 10 }),
    // The reason shown for the relay's 4008 / 4030 closes, real close codes from a local relay (web phone and desktop screens); ports @relay and @relay+1.
    "web:relay_cap_shots": browserT("web/tests/relay_cap_shots.mjs", ["--port", "@relay", "--out", "@tmp/relay-cap-shots"], { timeout: 10 }),
    // U8: scenarios 1 and 3 to 6 with two real desktops, two Go pages and three relays; 2 is inside 5; 7 is relay_qr_e2e step 7. Ports @relay..+2.
    "web:relay_migration_e2e": win(browserT("web/tests/relay_migration_e2e.mjs", ["--port", "@relay"], { timeout: 30 })),
    "web:desktop_e2e": win(browserT("web/tests/desktop_e2e.mjs", ["--port", "@relay"], { timeout: 20 })),
    // The real desktop erases itself: `erase_info`, `erase` with and without the library folder and the exe, the `--erase` helper deleting app data and the exe after the program ended. Own profile and temp folder; no browser, no window.
    "web:erase_e2e": win(nodeT("web/tests/erase_e2e.mjs", [], { timeout: 10 })),
    // A library on a personal relay: the link carries `r`/`m`, Go pairs there, a typed code finds the build relay's room, one device per two rooms, a wrong tag, the settings switch. Two relays: ports @relay and @relay+1.
    "web:relay_qr_e2e": win(browserT("web/tests/relay_qr_e2e.mjs", ["--port", "@relay"], { timeout: 20 })),
    "web:dedupe_flow": browserT("web/tests/dedupe_flow.mjs"),
    // Segmented files: 500 MB in the browser, video through the service worker (needs ffmpeg for the video part).
    "web:seg_flow": browserT("web/tests/seg_flow.mjs", ["--port", "@relay", "--mb", "500"], { timeout: 15 }),
    // Video previews (needs ffmpeg for the test videos): a frame as the file is added, and lazily for a card on screen.
    "web:video_thumb": browserT("web/tests/video_thumb.mjs", [], { timeout: 15 }),
    // A zoo of video formats (~60 clips by ffmpeg): which ones get a preview, which are known gaps (headless: HEVC too; AVI, ...).
    "web:video_zoo": browserT("web/tests/video_zoo.mjs", [], { timeout: 10 }),
    // The same zoo in a windowed Edge with the GPU (a small window in the top-left corner): the HEVC rows and the synthetic MV-HEVC file must give a frame.
    "gui:video_zoo_gpu": win(browserT("web/tests/video_zoo.mjs", ["--gpu"], { gui: true, timeout: 10 })),
    // Seal / verify / ranges / export of a 2 GiB file in bounded memory (counting allocator).
    "rel:fileseal/big:2g": rel("fileseal/big", { GL_BIG_BYTES: "2147483648" }, { weight: 2, timeout: 20 }),
    "web:edit_buffer": browserT("web/tests/edit_buffer.mjs"),
    "web:ime_tag": browserT("web/tests/ime_tag.mjs"),
    "web:install_gate": browserT("web/tests/install_gate.mjs"),
    // A downloaded build waits for the Update tap, and starts by itself once every window was closed (the docs say so).
    "web:sw_activation": browserT("web/tests/sw_activation.mjs"),
    // Recently deleted, quota, one archive, new phone; backup → restore end to end.
    "web:safety_flow": browserT("web/tests/safety_flow.mjs", ["--port", "@relay"], { timeout: 10 }),
    // persisted()/persist() replaced; WebKit's false is "unknown"; the storage line; persist() at the first add; the Apple-device notice once.
    "web:persist_flow": browserT("web/tests/persist_flow.mjs", ["--port", "@relay"], { timeout: 10 }),
    // the steps for originals only on this device: the band's chip, the device list's notice, the sheet once a day, the note after an add.
    "web:only_here_flow": browserT("web/tests/only_here_flow.mjs", ["--port", "@relay"], { timeout: 10 }),
    // B never meets the archive, C passes on its word: B's sign, view, counts and logout warning go, its original and `localonly` stay until the archive itself says so. Builds syncpeer (release) like sync_flow.
    "web:only_here_hearsay": browserT("web/tests/only_here_hearsay.mjs", ["--port", "@relay"], { timeout: 15 }),
    "web:restore_e2e": win(browserT("web/tests/restore_e2e.mjs", ["--port", "@relay"], { timeout: 20 })),
    "net:interop": nodeT("net/tests/interop.mjs", ["--browser", EDGE, "--mb", "50", "--port", "@relay"], { weight: 4, res: { browser: 2 }, timeout: 40 }),
    "relay:test": nodeT("relay/test/relay.test.mjs", ["--port", "@relay"], { timeout: 10 }),
    "build:web": nodeT("web/build.mjs", ["--relay=ws://127.0.0.1:8851", "--out=@tmp/dist"], { weight: 4 }),
    // Clippy is not clean at -D warnings (about 120 warnings on Rust 1.100.1, mostly
    // unnecessary_map_or and type_complexity): errors fail the
    // suite, warnings stay in its log. Own target dir: it must not hold the
    // build lock that parity.mjs / pwa_flow need.
    "lint:clippy": { kind: "cmd", argv: ["cargo", "clippy", "--workspace", "--all-targets"], weight: 8, env: { CARGO_TARGET_DIR: path.join(ROOT, "target", "clippy") }, timeout: 30 },
    // tools/sweep-lean.mjs: `lake build` with as many threads as the free memory allows (a `lean` that imports much of
    // Mathlib commits 4.5 GB and more), Mathlib's compiled files from its cache in a new work tree. alone: even so a build
    // takes much of what is free for as long as it runs, and the suites beside it failed to allocate; with nothing to
    // compile it takes seconds.
    "lean:build": nodeT("tools/sweep-lean.mjs", [], { weight: 8, timeout: 60, alone: true }),
    "lean:no-sorry": { kind: "fn", fn: leanGrep, weight: 1, after: "lean:build" },
    // Segments is imported by SyncModel.lean now, so lean:build builds it too; this suite only names it (cheap once built).
    "lean:segments": nodeT("tools/sweep-lean.mjs", ["SyncModel.Segments"], { weight: 2, timeout: 20, after: "lean:build", alone: true }),
    "gui:tauri_e2e": win(nodeT("desktop-tauri/tools/e2e.mjs", [], { weight: 2, gui: true, timeout: 15 })),
    // The "풀어 둔 원본" screen in the real shell (a copy, the line, the sheet, a file an app saved: discard / add / export, the sheet at the next start).
    "gui:plain_e2e": win(nodeT("desktop-tauri/tools/e2e-plain.mjs", [], { weight: 2, gui: true, timeout: 15 })),
    // A browser's picture dropped on the window (`test_web_drop`): an item at once, the hint, the trash refuses, an address alone, a mood board's drop point.
    "gui:webdrop_e2e": win(nodeT("desktop-tauri/tools/e2e-webdrop.mjs", [], { weight: 2, gui: true, timeout: 15 })),
    // The board's window in the real shell: "always on top", click-through (styles, hit test, tray item, every way out).
    "gui:board_window": win(nodeT("desktop-tauri/tools/e2e-board.mjs", [], { weight: 2, gui: true, timeout: 15 })),
    // Synthetic MV-HEVC files in the real shell play in the viewer from gl:// (the lhvC box hidden), and do not as the bytes on disk. Needs a GPU that decodes HEVC.
    "gui:mvhevc_e2e": win(nodeT("desktop-tauri/tools/e2e-mvhevc.mjs", [], { weight: 2, gui: true, timeout: 10 })),
    // docs/DESKTOP_UPDATE.md §3 B, §4-4, §4-5: the whole swap with real processes (the debug desktop build, in the tray: no window, no input):
    // swap and "well", the new exe dying or never saying it is well, a rename that fails, a running import. Own profile, own Run value `GleanashTest-<pid>`.
    "desk:update_swap": win(nodeT("desktop-tauri/tools/update-swap.mjs", ["--only=well,dies,timeout,locked,job"], { weight: 3, timeout: 15 })),
    // The same swap with a window (the page's band, "updating…" with no start screen, the new window's "updated" band with the notes) and the tray notice
    // (once per release, kept across starts; a click on it opens the window). The windows open unfocused in the bottom-right corner (CDP only).
    "gui:update_window": win(nodeT("desktop-tauri/tools/update-swap.mjs", ["--only=window,notice"], { weight: 3, gui: true, timeout: 15 })),
    // ProVerif P1–P6 (verify/notes/protocol-pv.md): every result must match the table in run.ps1.
    // Skipped where ProVerif is not installed (renderpc has it; GLEANASH_PROVERIF overrides the path).
    "verify:proverif": win({ kind: "cmd", argv: ["pwsh", "-NoProfile", "-File", "verify/proverif/run.ps1", "-ProVerif", PROVERIF, "-LogDir", path.join(OUT, "proverif")], weight: 1, timeout: 10, needs: PROVERIF }),
    // Format v4 vectors recomputed by Go 1.27.4 (tools/pqc-xcheck/README.md), offline
    // against the copy installed once in PQC_XCHECK; skipped where its Go is not there.
    "verify:pqc-xcheck": win({ kind: "cmd", argv: ["pwsh", "-NoProfile", "-File", "tools/pqc-xcheck/run.ps1", "-Cache", PQC_XCHECK, "-Offline"], weight: 1, timeout: 5, needs: path.join(PQC_XCHECK, "go1.27.4", "go", "bin", "go.exe") }),
  });
  return S;
}

// The suites of a tier on this platform. Windows (renderpc) gets the table above as it is. macOS:
// the Rust suites (`rs:`, `rel:`) are replaced by one `mac:rust`, the workspace's tests as they run on a Mac (tools/sweep-mac-rust.mjs); the
// rest stays, and what needs Windows is skipped by its `windowsOnly` tag (the `if (DARWIN)` block in the main part).
function suites(t) {
  const S = tierSuites(t);
  if (!DARWIN) return S;
  for (const n of Object.keys(S)) if (/^(rs|rel):/.test(n)) delete S[n];
  // Builds first (`build:mac-rust`, no limit but its own), so its 40 minutes are for the tests; the fast tier's 8-minute cap is not for it.
  S["mac:rust"] = { kind: "cmd", argv: [process.execPath, "tools/sweep-mac-rust.mjs"], weight: 6, timeout: 40 };
  // The app in its real WKWebView, its window off the screen: previews, viewers, the PDF frame, the board, what the window lets through.
  S["mac:app"] = nodeT("desktop-tauri/tools/e2e-mac.mjs", [], { weight: 2, timeout: 10 });
  // The iPhone app in a simulator of its own: sharing to it, its photo picker, links. Xcode builds it first (no cap of the fast tier).
  S["mac:ios"] = { ...nodeT("mobile-tauri/tools/e2e-ios.mjs", [], { weight: 4, timeout: 40 }), needs: iosSimulator() };
  // The app and Gleanash Go over a local relay (on Windows a suite of the full tier): the only one here that syncs the app itself.
  S["web:desktop_e2e"] = browserT("web/tests/desktop_e2e.mjs", ["--port", "@relay"], { timeout: 20 });
  return S;
}

/** The newest iOS simulator of this Mac, as the folder it is in; without one, what is missing (no such file: the suite is skipped and says so). */
function iosSimulator() {
  try {
    const { runtimes } = JSON.parse(execFileSync("xcrun", ["simctl", "list", "-j", "runtimes", "available"], { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] }));
    return runtimes.filter((r) => r.name.startsWith("iOS")).at(-1).bundlePath;
  } catch (_) { return "an iOS simulator (xcodebuild -downloadPlatform iOS)"; }
}

// Builds, in this order, before any suite (only those the chosen suites need).
function builds(chosen) {
  const names = Object.keys(chosen);
  const need = (re) => names.some((n) => re.test(n));
  const B = [];
  if (!names.length) return B;
  if (need(/^web:|^net:|^relay:|^rs:\*|^rs:app/) && !fs.existsSync(path.join(ROOT, "relay", "node_modules", "wrangler")))
    // npm is a .cmd on Windows: through cmd.exe (Node 26 warns about shell: true with arguments, DEP0190).
    B.push(["build:relay-npm", { kind: "cmd", argv: WIN ? ["cmd.exe", "/d", "/s", "/c", "npm ci --no-audit --no-fund"] : ["npm", "ci", "--no-audit", "--no-fund"], cwd: "relay" }]);
  // desktop-tauri/build.rs has rerun-if-changed=../web/dist: while that folder is
  // missing, every cargo run rebuilds gleanash-desktop (1.5 min in release).
  // The gui suites run the release shell, which carries web/dist as it is: a dist left
  // from an older checkout (a worktree that is used again, like main-full) ran the shell
  // with an old screen (`DS.plainCopies is not a function`). So for them it is
  // built every time; web/build.mjs writes only changed files, so cargo rebuilds only then. The same for mac:app and mac:ios.
  const guiShell = need(/^gui:(tauri_e2e|plain_e2e|webdrop_e2e|board_window|mvhevc_e2e)/) && haveDesktop();
  if (guiShell || need(/^mac:(app|ios)/) || (need(/^rs:|^mac:rust|^web:member_flow/) && !fs.existsSync(path.join(ROOT, "web", "dist", "index.html")))) B.push(["build:web-dist", { kind: "cmd", argv: [process.execPath, "web/build.mjs"] }]);
  if (need(/^rs:/)) B.push(["build:rust-debug", { kind: "cargo-build", profile: "debug" }]);
  // mac:rust: the workspace's test binaries, in debug, so that tools/sweep-mac-rust.mjs finds them built (a first build on a Mac takes a while).
  if (need(/^mac:rust/)) B.push(["build:mac-rust", { kind: "cmd", argv: ["cargo", "test", "--workspace", "--no-run"], timeout: 60 }]);
  if (need(/^rel:/)) B.push(["build:rust-simcheck", { kind: "cargo-build", profile: "simcheck" }]);
  if (names.some(usesWasm)) B.push(["build:wasm", { kind: "cmd", argv: [process.execPath, "--input-type=module", "-e", "import('./web/wasm.mjs').then((m) => m.buildWasm())"] }]);
  if (need(/^web:(desktop_e2e|erase_e2e|relay_qr_e2e|relay_migration_e2e|member_flow|restore_e2e)|^desk:|^gui:update_window|^mac:app/)) B.push(["build:desktop-debug", { kind: "cmd", argv: ["cargo", "build", "-p", "gleanash-desktop"] }]);
  if (need(/^web:(sync_flow|scale|relay_rescue|only_here_hearsay)/)) B.push(["build:syncpeer", { kind: "cmd", argv: ["cargo", "build", "-p", "gleanash-sync", "--features", "native", "--release", "--example", "syncpeer"] }]);
  if (need(/^net:|^web:pwa_flow/)) B.push(["build:netpeer", { kind: "cmd", argv: ["cargo", "build", "-p", "gleanash-net", "--release", "--example", "netpeer"] }]);
  if (guiShell) B.push(["build:tauri-release", { kind: "cmd", argv: ["cargo", "build", "--release", "-p", "gleanash-desktop", "--features", "test-hooks"] }]);
  if (need(/^rs:\*/)) B.push(["rs:doctests", { kind: "cmd", argv: ["cargo", "test", "--workspace", "--doc"] }]);
  return B;
}

// verify/README.md: no sorry, no axiom, no native_decide in the proofs.
function leanGrep() {
  const bad = [];
  const walk = (d) => { for (const e of fs.readdirSync(d, { withFileTypes: true })) { const p = path.join(d, e.name); if (e.isDirectory()) walk(p); else if (p.endsWith(".lean")) fs.readFileSync(p, "utf8").split("\n").forEach((l, i) => { const code = l.replace(/--.*$/, ""); if (/\bsorry\b|^\s*axiom\b|\bnative_decide\b/.test(code)) bad.push(`${path.relative(ROOT, p)}:${i + 1}: ${l.trim()}`); }); } };
  walk(path.join(ROOT, "verify", "SyncModel"));
  const top = path.join(ROOT, "verify", "SyncModel.lean");
  if (fs.existsSync(top) && /\bsorry\b|^\s*axiom\b|native_decide/m.test(fs.readFileSync(top, "utf8"))) bad.push("verify/SyncModel.lean");
  const buildLog = path.join(OUT, "logs", "lean_build.log");
  if (fs.existsSync(buildLog) && /declaration uses 'sorry'/.test(fs.readFileSync(buildLog, "utf8"))) bad.push("lake build: declaration uses 'sorry'");
  return { ok: bad.length === 0, text: bad.length ? bad.join("\n") : "no sorry / axiom / native_decide in verify/" };
}

// ---------------------------------------------------------------- running
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
function killTree(pid) {
  try { if (WIN) execFileSync("taskkill", ["/T", "/F", "/PID", String(pid)], { stdio: "ignore" }); else process.kill(-pid, "SIGKILL"); } catch (_) { /* gone */ }
}
const fileName = (name) => name.replace(/[^A-Za-z0-9._-]+/g, "_");

let portSlot = 0;
function runProc(name, spec, attempt) {
  const log = path.join(OUT, "logs", fileName(name) + (attempt ? `.retry${attempt}` : "") + ".log");
  const tmp = path.join(OUT, "tmp", fileName(name) + (attempt ? `.${attempt}` : ""));
  fs.rmSync(tmp, { recursive: true, force: true });
  fs.mkdirSync(path.join(tmp, "appdata"), { recursive: true });
  const base = PORT_BASE + 20 * (portSlot++ % 45);
  const sub = (a) => a.replace("@relay", String(base)).replace("@tmp", tmp);
  const env = {
    ...process.env, TEMP: tmp, TMP: tmp, TMPDIR: tmp, GLEANASH_APPDATA: path.join(tmp, "appdata"),
    GLEANASH_TEST_RELAY_PORT: String(base + 2), LIVE_PORT: String(base + 4), SYNC_BENCH_PORT: String(base + 6),
    RUST_TEST_THREADS: String(Math.max(1, spec.weight || 1)), CARGO_TERM_COLOR: "never", ...(DARWIN ? { SWEEP_BROWSER: EDGE } : {}), ...(spec.env || {}),
  };
  const argvR = spec.argv.map(sub);
  const cwd = spec.cwdAbs || path.join(ROOT, spec.cwd || ".");
  const out = fs.openSync(log, "w");
  fs.writeSync(out, `$ ${argvR.join(" ")}\n# cwd ${cwd}\n# env ${JSON.stringify(spec.env || {})} ports ${base}..${base + 19}\n`);
  const t0 = Date.now();
  return new Promise((resolve) => {
    let child;
    try { child = spawn(argvR[0], argvR.slice(1), { cwd, env, stdio: ["ignore", out, out], shell: !!spec.shell, windowsHide: true, detached: !WIN }); }
    catch (e) { fs.writeSync(out, String(e)); fs.closeSync(out); return resolve({ ok: false, seconds: 0, log, why: String(e) }); }
    const limit = (spec.timeout || 15) * 60000;
    let timedOut = false;
    const timer = setTimeout(() => { timedOut = true; fs.writeSync(out, `\n# sweep: timeout after ${spec.timeout || 15} min\n`); killTree(child.pid); }, limit);
    child.on("error", (e) => { fs.writeSync(out, `\n# sweep: ${e}\n`); });
    child.on("close", (code) => {
      clearTimeout(timer);
      killTree(child.pid); // whatever of its tree is left (browsers, relays)
      const seconds = (Date.now() - t0) / 1000;
      fs.writeSync(out, `\n# sweep: exit ${code} after ${seconds.toFixed(1)} s\n`);
      fs.closeSync(out);
      resolve({ ok: code === 0 && !timedOut, seconds, log, why: timedOut ? "timeout" : `exit ${code}` });
    });
  });
}

async function runSpec(name, spec, attempt = 0) {
  if (spec.kind === "fn") {
    const t0 = Date.now(); const log = path.join(OUT, "logs", fileName(name) + ".log");
    let r; try { r = spec.fn(); } catch (e) { r = { ok: false, text: String(e) }; }
    fs.writeFileSync(log, r.text + "\n");
    return { ok: r.ok, seconds: (Date.now() - t0) / 1000, log, why: r.ok ? "" : r.text.split("\n")[0] };
  }
  return runProc(name, spec, attempt);
}

// Test binaries from cargo's JSON: "pkg/target" -> { exe, cwd }.
const EXES = { debug: {}, simcheck: {} };
// package_id: "path+file:///…/core#gleanash-core@0.1.0" (or "…/name#0.1.0").
const pkgName = (id) => { const h = id.split("#")[1] || ""; return h.includes("@") ? h.split("@")[0] : decodeURIComponent(id.split("#")[0].split("/").pop()); };
const short = (pkg) => (pkg === "gleanash" ? "app" : pkg.replace(/^gleanash-/, ""));
async function cargoBuild(name, profile) {
  const log = path.join(OUT, "logs", fileName(name) + ".log");
  // simcheck: only the packages the "rel:" suites live in (core, store, sync, fileseal):
  // the whole workspace adds the desktop crates.
  let scope = profile === "simcheck" ? ["-p", "gleanash-core", "-p", "gleanash-store", "-p", "gleanash-sync", "-p", "gleanash-fileseal", "--profile", "simcheck"] : ["--workspace"];
  if (tier === "affected") {
    // Only the packages of the chosen suites. The debug build stays the whole workspace when sync, wasm or the app is
    // chosen: they are the ones whose features (sync's `native`) the other crates of the workspace switch on.
    const crates = [...new Set(Object.values(chosen).filter((s) => s.kind === "rust" && s.profile === profile).map((s) => s.target.split("/")[0]))];
    const feature = crates.some((c) => ["sync", "wasm", "app"].includes(c));
    if (crates.length && (profile === "simcheck" || !feature)) scope = [...crates.flatMap((c) => ["-p", CRATES[c].pkg]), ...(profile === "simcheck" ? ["--profile", "simcheck"] : [])];
  }
  const args = ["test", ...scope, "--no-run", "--message-format=json-render-diagnostics"];
  const t0 = Date.now();
  const r = spawnSync("cargo", args, { cwd: ROOT, encoding: "utf8", maxBuffer: 1 << 28, env: { ...process.env, CARGO_TERM_COLOR: "never" } });
  const lines = (r.stdout || "").split("\n");
  for (const l of lines) {
    if (!l.startsWith("{")) continue;
    let m; try { m = JSON.parse(l); } catch (_) { continue; }
    if (m.reason !== "compiler-artifact" || !m.profile?.test || !m.executable) continue;
    const pkg = short(pkgName(m.package_id));
    const kind = m.target.kind[0];
    const key = `${pkg}/${kind === "test" ? m.target.name : kind === "bin" ? "bin:" + m.target.name : "lib"}`;
    EXES[profile][key] = { exe: m.executable, cwd: path.dirname(m.manifest_path) };
  }
  fs.writeFileSync(log, `$ cargo ${args.join(" ")}\n${r.stderr || ""}\n# test binaries:\n${Object.keys(EXES[profile]).join("\n")}\n`);
  return { ok: r.status === 0, seconds: (Date.now() - t0) / 1000, log, why: r.status === 0 ? "" : "cargo build failed" };
}

function expandRust(S) {
  const out = {};
  // Test binaries that run as a "rel:" suite (simcheck: the same checks as debug, the
  // sign-off seeds) are not run a second time in debug.
  const checked = new Set(Object.values(S).filter((s) => s.kind === "rust" && s.profile === "simcheck").map((s) => s.target));
  for (const [name, spec] of Object.entries(S)) {
    if (spec.kind === "rust-all") {
      for (const [key, e] of Object.entries(EXES[spec.profile])) {
        const n = `rs:${key}`;
        if (S[n] || out[n] || checked.has(key)) continue;
        out[n] = { kind: "cmd", argv: [e.exe], cwdAbs: e.cwd, weight: /\/lib$/.test(key) ? 4 : 2, timeout: 30, env: {} };
      }
      continue;
    }
    if (spec.kind !== "rust") { out[name] = spec; continue; }
    const e = EXES[spec.profile][spec.target];
    if (!e) { out[name] = { kind: "fn", fn: () => ({ ok: false, text: `no ${spec.profile} test binary ${spec.target} (build failed?)` }) }; continue; }
    out[name] = { kind: "cmd", argv: [e.exe, ...(spec.args || [])], cwdAbs: e.cwd, weight: spec.weight || (/\/lib$/.test(spec.target) ? 4 : 1), timeout: spec.timeout || 20, env: spec.env };
  }
  return out;
}

// GUI suites need an interactive desktop: not in an ssh session (session 0).
// tools/rx started on renderpc itself runs in the desktop session and has one.
function haveDesktop() {
  if (DARWIN) return true; // a Mac in a login session always has a window server (the Windows-only suites are skipped by their tag)
  if (!WIN) return !!process.env.DISPLAY;
  try {
    const sid = execFileSync("powershell", ["-NoProfile", "-Command", "(Get-Process -Id $PID).SessionId"], { encoding: "utf8" }).trim();
    return sid !== "0";
  } catch (_) { return false; }
}

// ---------------------------------------------------------------- main
const toolchain = (() => { const v = (c, a) => { try { return execFileSync(c, a, { encoding: "utf8" }).trim(); } catch (_) { return "?"; } }; return { rustc: v("rustc", ["--version"]), node: process.version }; })();
// ---------------------------------------------------------------- affected: which fast suites
// The files changed on this work tree: against the merge base with --base (default origin/main), committed or not,
// plus files git has not seen yet. --changed a,b lists them by hand. Under rx the snapshot has no origin/main: the caller
// gives --base the sha it found; without a usable base everything runs (the safe side).
function changedFiles() {
  const given = opt("changed", "");
  if (given) return { base: "--changed", files: given.split(",").map((s) => s.trim().replace(/\\/g, "/")).filter(Boolean) };
  const base = opt("base", "origin/main");
  // --head REV: the committed range merge-base(base, REV)..REV, nothing of the work tree.
  const head = opt("head", "");
  const git = (a) => spawnSync("git", ["-c", "core.quotepath=off", ...a], { cwd: ROOT, encoding: "utf8", maxBuffer: 1 << 28 });
  const mb = git(["merge-base", head || "HEAD", base]);
  if (mb.status !== 0) return { base, error: `base ${base} is not visible here (git merge-base ${head || "HEAD"} ${base} failed); pass --base <sha>` };
  const sha = mb.stdout.trim();
  if (head) {
    const d = git(["diff", "--name-only", "--no-renames", sha, head]);
    if (d.status !== 0) return { base, error: `git could not list the changes (${(d.stderr || "").trim().split("\n")[0]})` };
    return { base, mergeBase: sha, files: [...new Set(d.stdout.split("\n").map((f) => f.trim()).filter(Boolean))].sort() };
  }
  const d = git(["diff", "--name-only", "--no-renames", sha]);
  const u = git(["ls-files", "--others", "--exclude-standard"]);
  if (d.status !== 0 || u.status !== 0) return { base, error: `git could not list the changes (${(d.stderr || u.stderr || "").trim().split("\n")[0]})` };
  const files = [...new Set([...d.stdout.split("\n"), ...u.stdout.split("\n")].map((f) => f.trim()).filter((f) => f && !f.startsWith(".claude/")))].sort();
  return { base, mergeBase: sha, files };
}

let chosen = suites(tier === "affected" ? "fast" : tier);
// What `affected` decided: kept for the result file and the summary.
let selection = null;
// --only names the suites itself (a rerun of what failed): `affected` then takes them from all of fast, not from the ones the
// changed files pick, so a suite that failed on another diff is not dropped.
if (tier === "affected" && !ONLY) {
  const fastSuites = chosen;
  if (flag("check-map")) {
    const bad = [];
    const meta = spawnSync("cargo", ["metadata", "--format-version", "1", "--no-deps", "--offline"], { cwd: ROOT, encoding: "utf8", maxBuffer: 1 << 28 });
    if (meta.status !== 0) bad.push("cargo metadata failed: " + (meta.stderr || "").split("\n")[0]); else bad.push(...checkCrates(JSON.parse(meta.stdout)));
    // Every fast suite has inputs; a script named there exists.
    const r = select([], fastSuites);
    for (const n of r.unmapped) bad.push(`fast suite ${n} has no entry in tools/sweep-map.mjs`);
    for (const [n, s] of Object.entries(fastSuites)) if (s.kind === "cmd" && s.argv[1] && /^[a-z-]+\//.test(s.argv[1]) && !fs.existsSync(path.join(ROOT, s.argv[1]))) bad.push(`${n}: ${s.argv[1]} does not exist`);
    console.log(bad.length ? `sweep-map: ${bad.length} problems\n` + bad.map((b) => "  " + b).join("\n") : `sweep-map: the crate graph matches cargo metadata, ${Object.keys(fastSuites).length} fast suites have entries`);
    process.exit(bad.length ? 1 : 0);
  }
  const ch = changedFiles();
  const sel = ch.error ? null : select(ch.files, fastSuites);
  // --list --head: the machine form for Paseo's merge batch (.paseo/merge-batch.json `suitesFor`). stdout: an optional first
  // line FULL (a changed file touches an invariant: the batch needs `full`), then one fast suite name per line, the suites the
  // changed files can break (all of fast when the change escalates). Reasons go to stderr. Nothing is built or run.
  // Exit 2 when the range cannot be read: the caller runs everything.
  if (opt("head", "")) {
    if (!flag("list")) { console.error("sweep: --head only goes with --list"); process.exit(64); }
    if (ch.error) { console.error(`sweep: ${ch.error}`); process.exit(2); }
    const full = needsFull(ch.files);
    if (full) { console.log("FULL"); console.error(`FULL: ${full}`); }
    const names = sel.escalate ? Object.keys(fastSuites) : [...sel.picked.keys()];
    if (sel.escalate) console.error(`all of fast: ${sel.escalate}`);
    for (const n of names) console.log(n);
    process.exit(0);
  }
  const reason = ch.error || sel.escalate;
  selection = { base: ch.base, mergeBase: ch.mergeBase, files: ch.files || [], escalated: !!reason, reason: reason || undefined, total: Object.keys(fastSuites).length };
  if (!reason) {
    selection.picked = Object.fromEntries([...sel.picked].map(([n, w]) => [n, w.map((x) => `${x.file} (${x.why})`)]));
    selection.ignored = sel.ignored.map((x) => `${x.file} (${x.why})`);
    chosen = Object.fromEntries(Object.entries(fastSuites).filter(([n]) => sel.picked.has(n)));
  }
  selection.line = reason
    ? `affected: all of fast (${Object.keys(fastSuites).length} suites) because ${reason}`
    : `affected: ${Object.keys(chosen).length} of ${selection.total} fast suites for ${selection.files.length} changed files against ${ch.base === "--changed" ? "the list of --changed" : ch.base}${ch.mergeBase ? " @" + ch.mergeBase.slice(0, 9) : ""}` +
      (Object.keys(chosen).length ? "" : " (nothing a fast suite covers)");
  selection.detail = [];
  if (flag("list")) {
    if (!ch.error) selection.detail.push(`changed files (${selection.files.length}), base ${ch.base}${ch.mergeBase ? " = " + ch.mergeBase : ""}:`, ...selection.files.map((f) => "  " + f));
    if (reason) selection.detail.push(`escalated to fast: ${reason}`);
    else {
      selection.detail.push(`selected ${Object.keys(chosen).length} of ${selection.total} fast suites:`);
      for (const [n, w] of sel.picked) selection.detail.push(`  ${n.padEnd(30)} ${w.length > 1 ? `${w.length} files, e.g. ` : ""}${w[0].file}  <- ${w[0].why}`);
      const out = Object.keys(fastSuites).filter((n) => !sel.picked.has(n));
      selection.detail.push(`not selected (${out.length}): ${out.join(" ") || "-"}`);
      if (sel.ignored.length) selection.detail.push(`no fast suite runs these (${sel.ignored.length}): ` + sel.ignored.map((x) => `${x.file} (${x.why})`).join("; "));
    }
  }
  console.log(selection.line);
}
// An `rs:` name that is not in the table is a debug test binary (rs:app/lib, ...): the table holds them as `rs:*`, expanded after
// the build (expandRust), so `rs:*` stays when --only names one, and the names are filtered again after the expansion.
const onlyHas = (n, o) => n === o || n.startsWith(o) || (o === "rs:*" && n.startsWith("rs:"));
const matchOnly = (n) => !ONLY || ONLY.some((o) => onlyHas(n, o));
if (ONLY) chosen = Object.fromEntries(Object.entries(chosen).filter(([n]) => matchOnly(n) || (n === "rs:*" && ONLY.some((o) => o.startsWith("rs:")))));
chosen = Object.fromEntries(Object.entries(chosen).filter(([n]) => !SKIP.some((o) => n === o || n.startsWith(o))));
// A name in --only that no suite answers to must not end as a pass of nothing: exit 2. The `rs:` ones wait for the expansion.
const onlyUnmatched = (names) => (ONLY || []).filter((o) => !names.some((n) => onlyHas(n, o)));
if (ONLY) {
  const bad = onlyUnmatched(Object.keys(suites(tier === "affected" ? "fast" : tier))).filter((o) => !(o.startsWith("rs:") && tier === "full"));
  if (bad.length) { console.error(`sweep: --only ${bad.join(",")} matches no suite of ${tier}`); process.exit(2); }
}
if (flag("list")) {
  if (selection) { for (const l of selection.detail) console.log(l); console.log(); }
  for (const [n, s] of Object.entries(chosen)) console.log(n.padEnd(34), s.argv ? s.argv.join(" ") : s.target || s.kind, s.env ? JSON.stringify(s.env) : "");
  console.log(`\nretried once if they fail (flaky, from .paseo/merge-batch.json): ${Object.keys(FLAKY).join(", ") || "-"}`);
  process.exit(0);
}

// Expected seconds per suite, for the order of the suites (below). The shared record times-<tier>.json in the cache folder
// (every work tree of the machine; affected counts as fast) holds the last 3 times of each suite; a `--only` retry adds to it
// instead of replacing it (main-full's retry used to leave the next full run one suite's times and 60 s for the rest).
// Where the record has nothing, this folder's last result of the same tier.
const readJson = (f) => { try { return JSON.parse(fs.readFileSync(f, "utf8")); } catch (_) { return null; } };
const timesTier = (t) => (t === "affected" ? "fast" : t);
const TIMES = path.join(cacheDir(ROOT, opt("cache-dir", "")), `times-${timesTier(tier)}.json`);
const previous = Object.fromEntries(Object.entries(readJson(TIMES)?.suites || {}).filter(([, a]) => Array.isArray(a) && a.length).map(([n, a]) => [n, a.reduce((x, y) => x + y, 0) / a.length]));
{
  const r = readJson(path.join(OUT, "sweep-result.json"));
  if (r && timesTier(r.tier) === timesTier(tier) && Array.isArray(r.suites)) for (const s of r.suites) if (s.phase === "test" && s.status !== "skipped") previous[s.suite] ??= s.cached ? s.cached.seconds : s.seconds;
}
fs.rmSync(path.join(OUT, "logs"), { recursive: true, force: true });
fs.rmSync(path.join(OUT, "tmp"), { recursive: true, force: true });
fs.mkdirSync(path.join(OUT, "logs"), { recursive: true });

const results = [];
const T0 = Date.now();
const record = (suite, phase, r, retried = false, status, extra) => {
  const rel = path.relative(ROOT, r.log);
  const s = { suite, phase, status: status || (r.ok ? "pass" : "fail"), seconds: +r.seconds.toFixed(1), retried, log: (rel.startsWith("..") || path.isAbsolute(rel) ? r.log : rel).replace(/\\/g, "/"), why: r.ok ? undefined : r.why, ...extra };
  results.push(s);
  console.log(`${s.status.padEnd(7)} ${String(s.seconds).padStart(7)} s  ${suite}${s.why ? "  (" + s.why + ")" : ""}${s.note ? "  (" + s.note + ")" : ""}`);
};
console.log(`sweep ${tier}: ${Object.keys(chosen).length} suites, ${JOBS} jobs, ports from ${PORT_BASE}, ${toolchain.rustc}, node ${toolchain.node}`);

// sccache's counters (one server shared by every run on the machine, so a
// delta also holds what other runs compiled meanwhile). null where there is no sccache.
const SCCACHE = [process.env.SCCACHE_PATH, path.join(os.homedir(), ".cargo", "bin", WIN ? "sccache.exe" : "sccache"), "sccache"].find((p) => p && (p === "sccache" || fs.existsSync(p)));
function sccacheStats() {
  if (!SCCACHE) return null;
  const r = spawnSync(SCCACHE, ["--show-stats", "--stats-format", "json"], { encoding: "utf8", timeout: 20000, windowsHide: true });
  if (r.status !== 0) return null;
  try {
    const s = JSON.parse(r.stdout).stats;
    const sum = (o) => Object.values(o?.counts || {}).reduce((a, n) => a + n, 0);
    return { requests: s.compile_requests, hits: sum(s.cache_hits), misses: sum(s.cache_misses), notCacheable: s.requests_not_cacheable, errors: sum(s.cache_errors) + s.cache_write_errors + s.cache_read_errors };
  } catch (_) { return null; }
}
const sccacheDelta = (a, b) => (a && b ? Object.fromEntries(Object.keys(a).map((k) => [k, b[k] - a[k]])) : null);
const sccacheRows = [];   // { step, seconds, requests, hits, misses, ... } per build step
let sccacheFirst = null, sccacheLast = null;

// macOS: what needs Windows, and the browser suites on a Mac with no Chrome or Edge, are not run. Each is a `skipped` line (before the
// cache and the builds, so nothing is built for them); the summary counts them. Windows and Linux skip nothing here.
if (DARWIN) {
  for (const [n, s] of Object.entries(chosen)) {
    const mac = s.windowsOnly || s.gui;
    if (!mac && !(DARWIN_NO_BROWSER && s.res && s.res.browser)) continue;
    delete chosen[n];
    record(n, "test", { ok: true, seconds: 0, log: path.join(OUT, "logs", "none") }, false, "skipped", { skip: mac ? "mac" : "browser" });
    results.at(-1).why = mac ? "Windows only (desktop .exe, WebView2 or a Windows window)" : `no browser: ${EDGE} is not there (install Chrome or set SWEEP_BROWSER)`;
  }
}

// 0. cache: a suite that passed on these inputs is not run again; the builds below then cover only the rest.
// Keys are made from the tree as it is now; a suite is stored when it passes at its first try.
const cacheKeys = {};            // suite -> key
const cacheNotes = [];           // one line per suite for cache.txt
let store = null, filesAtStart = null;
const cacheWritten = [];         // entry files this run wrote
if (tier !== "full" && !flag("no-cache")) {
  const wf = worktreeFiles(ROOT);
  if (wf.error) console.log(`cache: off (${wf.error})`);
  else {
    filesAtStart = filesDigest(wf.files);
    store = openStore(cacheDir(ROOT, opt("cache-dir", "")));
    let edge;
    const norm = (a) => String(a).split(process.execPath).join("<node>").split(EDGE).join("<edge>").replace(/\\/g, "/").split(ROOT.replace(/\\/g, "/")).join("<root>");
    const keyer = makeKeyer({
      files: wf.files, fastSuites: suites("fast"), norm,
      tools: (spec) => ({ rustc: toolchain.rustc, node: toolchain.node, platform: DARWIN ? `darwin ${os.release()}` : process.platform, edge: spec.argv && spec.argv.includes(EDGE) ? (edge ??= edgeVersion(EDGE)) : undefined }),
    });
    const who = process.env.RX_NAME || path.basename(ROOT);
    store.who = who;
    for (const [name, spec] of Object.entries(chosen)) {
      const key = keyer.key(name, spec);
      if (!key) { cacheNotes.push(`${name.padEnd(30)} no key (no entry in tools/sweep-map.mjs)`); continue; }
      cacheKeys[name] = key;
      const hit = store.get(name, key);
      if (!hit) { cacheNotes.push(`${name.padEnd(30)} miss  ${key.slice(0, 12)}  (${keyer.ownFiles(name)} own files)`); continue; }
      delete chosen[name];
      const at = hit.passedAt.slice(0, 16).replace("T", " ") + "Z";
      record(name, "test", { ok: true, seconds: 0, log: hit.logAbs || hit.file }, false, "cached", { key: key.slice(0, 12), cached: { name: hit.name, at: hit.passedAt, seconds: hit.seconds, tier: hit.tier, log: hit.logAbs || undefined }, note: `passed on ${hit.name} at ${at}, ${hit.seconds} s` });
      cacheNotes.push(`${name.padEnd(30)} hit   ${key.slice(0, 12)}  passed on ${hit.name} at ${at} (${hit.seconds} s)`);
    }
    const hits = results.filter((r) => r.status === "cached").length;
    console.log(`cache ${store.dir}: ${hits} of ${hits + Object.keys(chosen).length} suites reused, ${Object.keys(chosen).length} to run${keyer.unknown.length ? `; ${keyer.unknown.length} files outside the table count for every suite (e.g. ${keyer.unknown[0]})` : ""}`);
  }
}

// 1. builds, in order
if (!flag("no-build")) {
  sccacheFirst = sccacheLast = sccacheStats();
  for (const [name, spec] of builds(chosen)) {
    const r = spec.kind === "cargo-build" ? await cargoBuild(name, spec.profile) : await runSpec(name, spec);
    record(name, "build", r);
    const now = sccacheStats(), d = sccacheDelta(sccacheLast, now);
    if (d && d.requests > 0) sccacheRows.push({ step: name, seconds: +r.seconds.toFixed(1), ...d });
    if (now) sccacheLast = now;
  }
} else {
  // Still need the binaries' paths: ask cargo (nothing is rebuilt if fresh).
  if (Object.keys(chosen).some((n) => n.startsWith("rs:"))) await cargoBuild("build:rust-debug", "debug");
  if (Object.keys(chosen).some((n) => n.startsWith("rel:"))) await cargoBuild("build:rust-simcheck", "simcheck");
}

// 2. suites, in parallel
const desktop = haveDesktop();
const expanded = expandRust(chosen);
if (ONLY) {
  for (const n of Object.keys(expanded)) if (!matchOnly(n)) delete expanded[n];
  const table = Object.keys(suites(tier === "affected" ? "fast" : tier));
  const bad = onlyUnmatched([...table, ...Object.keys(expanded)]);
  if (bad.length) { console.error(`sweep: --only ${bad.join(",")} matches no suite of ${tier}`); process.exit(2); }
}
let todo = Object.entries(expanded).filter(([n, s]) => {
  if (s.gui && !desktop) { record(n, "test", { ok: true, seconds: 0, log: path.join(OUT, "logs", "none") }, false, "skipped"); results.at(-1).why = "needs an interactive desktop (ssh session 0)"; return false; }
  if (s.needs && !fs.existsSync(s.needs)) { record(n, "test", { ok: true, seconds: 0, log: path.join(OUT, "logs", "none") }, false, "skipped"); results.at(-1).why = `needs ${s.needs}`; return false; }
  return true;
});
const CAP = { browser: 3, parity: 1 };
// The order: the biggest share of the scarcer of the two limits first, i.e. expected seconds times the larger of
// weight / JOBS and browsers / CAP.browser. A suite that holds 4 of 8 jobs or 2 of 3 browsers (net:interop) and waits
// behind the short ones that fit sooner ran last: replaying earlier main full runs
// with the times of the run before as the guess, this ended the test phase 5-11 % sooner than longest-seconds-first at 8 jobs.
// A shard with no time of its own expects its family's time / n. With no times at all the list order stays.
const expect = (n) => previous[n] ?? (family(n) !== n && previous[family(n)] !== undefined ? previous[family(n)] / SHARDS[family(n)].n : undefined);
const share = (s) => Math.max(Math.min(s.weight || 1, JOBS) / JOBS, ((s.res && s.res.browser) || 0) / CAP.browser);
if (todo.some(([n]) => expect(n) !== undefined)) todo.sort((a, b) => (expect(b[0]) ?? 60) * share(b[1]) - (expect(a[0]) ?? 60) * share(a[1]));
// A suite marked `alone` runs with no other suite of this sweep beside it. Those go first, one after another, before the
// rest starts; one that could not (its `after` was not done) waits until nothing else runs.
todo.sort((a, b) => (b[1].alone ? 1 : 0) - (a[1].alone ? 1 : 0));
let aloneRunning = 0;
const used = { cpu: 0 };
const fits = (s) => {
  if (used.cpu > 0 && used.cpu + Math.min(s.weight || 1, JOBS) > JOBS) return false;
  for (const [k, n] of Object.entries(s.res || {})) if ((used[k] || 0) + n > CAP[k]) return false;
  return true;
};
const take = (s, sign) => { used.cpu += sign * Math.min(s.weight || 1, JOBS); for (const [k, n] of Object.entries(s.res || {})) used[k] = (used[k] || 0) + sign * n; };
const running = new Set(), runningNames = new Set();
// Free memory is a limit too. Several sweeps share one machine, and each only counts its own jobs: two `full` runs at once
// took the machine's free memory to 0, and suites that pass alone failed (a page that did not answer for a minute, a
// service worker that never took the page, a 30 s wait that ran out). Two numbers count on Windows, and "free" is the
// smaller: the RAM still free (below it the machine swaps and everything slows down) and the commit charge still free
// (RAM + page file not promised to a process yet; at 0 allocations fail: "memory allocation of N bytes failed" ends
// a Rust suite, Lean says "failed to allocate", a browser closes). So:
//  - with less than MIN_FREE_GB free, no suite starts while another of this sweep runs (one at a time always goes on);
//  - with less than twice that, one suite starts per look (every 2 s): what has just started has not taken its memory yet.
// The lowest of each seen, what ran then and how long starts were held back go into the summary and the result.
// On by default on Windows only: there os.freemem() is what programs can still get, elsewhere it leaves out what the
// system would give back. SWEEP_MIN_FREE_GB sets it (0: off).
const MIN_FREE_GB = Math.max(0, +(process.env.SWEEP_MIN_FREE_GB ?? (WIN ? 6 : 0)) || 0);
const MEM_LOOK_MS = 2000;
// The commit charge is not in node's `os`: one PowerShell process prints it (kilobytes, with the free RAM) while the suites
// run. Without it (not Windows, the guard off, no answer for 10 s) only the RAM counts.
const memProbe = (() => {
  let last = null, child = null;
  if (WIN && MIN_FREE_GB > 0) {
    const loop = "while ($true) { $o = Get-CimInstance Win32_OperatingSystem; [Console]::Out.WriteLine(\"$($o.FreePhysicalMemory) $($o.FreeVirtualMemory)\"); Start-Sleep -Milliseconds 1500 }";
    try {
      child = spawn("powershell", ["-NoProfile", "-NonInteractive", "-Command", loop], { stdio: ["ignore", "pipe", "ignore"], windowsHide: true });
      child.on("error", () => { child = null; });
      let buf = "";
      child.stdout.on("data", (d) => {
        buf += d;
        const ls = buf.split(/\r?\n/);
        buf = ls.pop();
        for (const l of ls) { const m = /^(\d+) (\d+)$/.exec(l.trim()); if (m) last = { commit: m[2] / 2 ** 20, at: Date.now() }; }
      });
    } catch (_) { child = null; }
  }
  return {
    read() { const ram = os.freemem() / 2 ** 30, commit = last && Date.now() - last.at < 10000 ? last.commit : Infinity; return { ram, commit, free: Math.min(ram, commit) }; },
    stop() { if (child) killTree(child.pid); child = null; },
  };
})();
const mem = { low: Infinity, lowRam: Infinity, lowCommit: Infinity, lowAt: 0, lowWith: [], heldMs: 0, heldSince: 0, holds: 0 };
const lookMem = () => {
  const m = memProbe.read();
  mem.lowRam = Math.min(mem.lowRam, m.ram); mem.lowCommit = Math.min(mem.lowCommit, m.commit);
  if (m.free < mem.low) { mem.low = m.free; mem.lowAt = Date.now(); mem.lowWith = [...runningNames]; }
  return m;
};
const gb = (x) => (Number.isFinite(x) ? x.toFixed(1) : "?");
const memWatch = setInterval(lookMem, MEM_LOOK_MS);
await new Promise((done) => {
  let memTimer = null;
  const pump = () => {
    const m = lookMem(), free = m.free;
    const tight = MIN_FREE_GB > 0 && free < MIN_FREE_GB, ramp = MIN_FREE_GB > 0 && free < 2 * MIN_FREE_GB;
    let started = 0, held = false, wait = false;
    for (let i = 0; i < todo.length; i++) {
      const [name, spec] = todo[i];
      if (spec.after && todo.some(([n]) => n === spec.after) ) continue;
      if (spec.after && [...runningNames].includes(spec.after)) continue;
      if (aloneRunning) break;
      if (spec.alone && runningNames.size > 0) continue;
      if (!fits(spec)) continue;
      if (tight && runningNames.size > 0) { held = wait = true; break; }
      if (ramp && started > 0) { wait = true; break; }
      started++;
      todo.splice(i--, 1);
      take(spec, +1);
      if (spec.alone) aloneRunning++;
      runningNames.add(name);
      const p = (async () => {
        let r = await runSpec(name, spec);
        let retried = false, status;
        if (!r.ok && FLAKY[name]) {
          console.log(`retry           ${name}  (${r.why}; known flaky: ${FLAKY[name]})`);
          const first = r;
          r = await runSpec(name, spec, 1);
          retried = true;
          if (r.ok) { status = "flaky"; r.seconds += first.seconds; r.why = `failed once (${first.why}), passed on retry; first log ${path.relative(ROOT, first.log)}`; r.ok = false; }
        }
        record(name, "test", r, retried, status, cacheKeys[name] ? { key: cacheKeys[name].slice(0, 12) } : undefined);
        // Kept for the next run: only a pass at the first try (a flaky pass is not a pass; a failure or a timeout is not either).
        if (store && cacheKeys[name] && r.ok && !retried) {
          const f = store.put(name, cacheKeys[name], { name: store.who, host: os.hostname(), tier, seconds: +r.seconds.toFixed(1), rustc: toolchain.rustc, node: toolchain.node }, r.log);
          if (f) cacheWritten.push(f);
        }
        take(spec, -1);
        if (spec.alone) aloneRunning--;
        runningNames.delete(name);
        running.delete(p);
        pump();
      })();
      running.add(p);
    }
    if (held && !mem.heldSince) {
      mem.heldSince = Date.now(); mem.holds++;
      console.log(`memory          ${gb(free)} GB free (RAM ${gb(m.ram)}, commit ${gb(m.commit)}) < ${MIN_FREE_GB} GB: no suite starts until there is more (${todo.length} to go; running: ${[...runningNames].join(", ")})`);
    } else if (!tight && mem.heldSince) {
      mem.heldMs += Date.now() - mem.heldSince; mem.heldSince = 0;
      console.log(`memory          ${gb(free)} GB free (RAM ${gb(m.ram)}, commit ${gb(m.commit)}): suites start again`);
    }
    if (wait && !memTimer) memTimer = setTimeout(() => { memTimer = null; pump(); }, MEM_LOOK_MS);
    if (!todo.length && !running.size) { clearTimeout(memTimer); done(); }
  };
  pump();
});
clearInterval(memWatch);
memProbe.stop();
if (mem.heldSince) { mem.heldMs += Date.now() - mem.heldSince; mem.heldSince = 0; }

// ---------------------------------------------------------------- report
const wall = (Date.now() - T0) / 1000;
const failed = results.filter((r) => r.status === "fail");
const flaky = results.filter((r) => r.status === "flaky");
// sccache.txt: what the build phase asked of the compiler cache, per step and in all.
const scTotal = sccacheDelta(sccacheFirst, sccacheLast);
const rate = (d) => (d.hits + d.misses ? `${Math.round((100 * d.hits) / (d.hits + d.misses))}% hit` : "no cacheable requests");
if (scTotal) {
  const row = (label, d, sec) => `${label.padEnd(22)} ${sec === undefined ? "" : String(sec).padStart(7) + " s  "}requests ${d.requests}, hits ${d.hits}, misses ${d.misses}, not cacheable ${d.notCacheable}, errors ${d.errors}  (${rate(d)})`;
  fs.writeFileSync(path.join(OUT, "sccache.txt"), [
    `sccache during the build phase (counters of the shared server: other runs compiling at the same time are in these numbers too)`,
    ...sccacheRows.map((d) => row(d.step, d, d.seconds)),
    row("build phase total", scTotal, +buildTotalSeconds().toFixed(1)),
    `server counters before: ${JSON.stringify(sccacheFirst)}`,
    `server counters after:  ${JSON.stringify(sccacheLast)}`,
  ].join("\n") + "\n");
}
function buildTotalSeconds() { return results.filter((r) => r.phase === "build").reduce((a, r) => a + r.seconds, 0); }
// Passes are kept as of the tree at the start: if a file changed while the suites ran, take them back.
if (store && cacheWritten.length) {
  const again = worktreeFiles(ROOT);
  if (again.error || filesDigest(again.files) !== filesAtStart) { for (const f of cacheWritten) store.remove(f); console.log(`cache: files changed during the run, its ${cacheWritten.length} passes were not kept`); cacheWritten.length = 0; }
}
// The record of times (the order above): the last 3 of each suite that ran here (a failure too: it mostly ran its course;
// not cached, skipped, or a suite that never started). Read, merged and renamed into place: runs ending together lose
// at most one update.
try {
  const rec = readJson(TIMES)?.suites || {};
  for (const r of results) if (r.phase === "test" && ["pass", "flaky", "fail"].includes(r.status) && r.seconds > 0) rec[r.suite] = [...(Array.isArray(rec[r.suite]) ? rec[r.suite] : []), r.seconds].slice(-3);
  fs.mkdirSync(path.dirname(TIMES), { recursive: true });
  const tmp = `${TIMES}.${process.pid}.tmp`;
  fs.writeFileSync(tmp, JSON.stringify({ v: 1, tier: timesTier(tier), suites: rec }, null, 0));
  fs.renameSync(tmp, TIMES);
} catch (e) { console.log(`sweep: the record of times ${TIMES} was not updated (${e.message})`); }
const pruned = store ? store.prune() : 0;
if (store) fs.writeFileSync(path.join(OUT, "cache.txt"), [`cache ${store.dir} (entries unused for ${KEEP_DAYS} days are removed; ${pruned} removed now); written by this run: ${cacheWritten.length}`, ...cacheNotes].join("\n") + "\n");
// Memory while the suites ran (nothing when none did).
const memory = Number.isFinite(mem.low) ? { lowestFreeGB: +mem.low.toFixed(1), lowestRamGB: +mem.lowRam.toFixed(1), lowestCommitGB: Number.isFinite(mem.lowCommit) ? +mem.lowCommit.toFixed(1) : undefined, lowestAt: new Date(mem.lowAt).toISOString(), lowestWith: mem.lowWith, minFreeGB: MIN_FREE_GB, heldTimes: mem.holds, heldSeconds: Math.round(mem.heldMs / 1000) } : undefined;
const result = { tier, host: os.hostname(), started: new Date(T0).toISOString(), seconds: +wall.toFixed(1), jobs: JOBS, ...toolchain, failed: failed.length, flaky: flaky.length, memory, selection: selection ? { ...selection, detail: undefined, line: undefined } : undefined, sccache: scTotal ? { total: scTotal, steps: sccacheRows } : undefined, suites: results };
fs.writeFileSync(path.join(OUT, "sweep-result.json"), JSON.stringify(result, null, 1));
const fmt = (s) => `${Math.floor(s / 60)}m${String(Math.round(s % 60)).padStart(2, "0")}s`;
const buildS = results.filter((r) => r.phase === "build").reduce((a, r) => a + r.seconds, 0);
const lines = [];
lines.push(`sweep ${tier} on ${os.hostname()}: ${failed.length ? "FAILED" : "passed"} in ${fmt(wall)} (builds ${fmt(buildS)}), ${results.length} suites: ${results.filter((r) => r.status === "pass").length} pass, ${results.filter((r) => r.status === "cached").length} cached, ${failed.length} fail, ${flaky.length} flaky, ${results.filter((r) => r.status === "skipped").length} skipped`);
if (selection) lines.push(selection.line);
if (DARWIN) lines.push(`맥에서 건너뜀 ${results.filter((r) => r.skip === "mac").length}개 (Windows 전용)${DARWIN_NO_BROWSER ? `; 브라우저 없어 건너뜀 ${results.filter((r) => r.skip === "browser").length}개 (${EDGE} 없음)` : ""}`);
if (store) { const c = results.filter((r) => r.status === "cached"); lines.push(`cache: ${c.length} suites reused (${Math.round(c.reduce((a, r) => a + (r.cached.seconds || 0), 0))} s of earlier test time not run), ${cacheWritten.length} passes kept; table in cache.txt`); }
lines.push(`${toolchain.rustc}; node ${toolchain.node}; ${JOBS} jobs; result ${path.relative(ROOT, path.join(OUT, "sweep-result.json"))}`);
if (scTotal && scTotal.requests > 0) lines.push(`sccache in builds: ${scTotal.hits} hits, ${scTotal.misses} misses of ${scTotal.requests} requests (${rate(scTotal)}); per step in sccache.txt`);
// Said when memory got short: a failure next to this line may be the machine's, not the suite's.
if (memory && (memory.heldTimes || memory.lowestFreeGB < 2 * (MIN_FREE_GB || 6))) lines.push(`memory: lowest ${memory.lowestFreeGB} GB free (RAM ${gb(mem.lowRam)}, commit ${gb(mem.lowCommit)}) at ${new Date(mem.lowAt).toTimeString().slice(0, 8)} (running: ${mem.lowWith.slice(0, 6).join(", ") || "-"}${mem.lowWith.length > 6 ? ", ..." : ""})` + (MIN_FREE_GB ? `; starts held back ${memory.heldTimes} times, ${memory.heldSeconds} s in all (below ${MIN_FREE_GB} GB)` : ""));
for (const f of failed.slice(0, 8)) lines.push(`FAIL  ${f.suite} (${f.why}) ${f.log}`);
if (failed.length > 8) lines.push(`... ${failed.length - 8} more failures in sweep-result.json`);
for (const f of flaky.slice(0, 4)) lines.push(`FLAKY ${f.suite}: ${f.why}`);
for (const s of results.filter((r) => r.status === "skipped").slice(0, 2)) lines.push(`skip  ${s.suite}: ${s.why}`);
const slow = [...results].filter((r) => r.status !== "skipped" && r.status !== "cached").sort((a, b) => b.seconds - a.seconds).slice(0, Math.max(3, 19 - lines.length));
if (slow.length) lines.push("slowest: " + slow.map((s) => `${s.suite} ${fmt(s.seconds)}`).join(", "));
const summary = lines.slice(0, 20).join("\n");
fs.writeFileSync(path.join(OUT, "summary.txt"), summary + "\n");
console.log("\n" + summary);
process.exit(failed.length ? 1 : 0);
