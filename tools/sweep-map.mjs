// The table behind `tools/sweep affected`: which suites of the
// fast tier a changed file can break. It lives here, beside tools/sweep.mjs, as data.
//
// How a file is classified, in this order:
//   1. ESCALATE: a shared format, an invariant, a build or tool file. `affected` then runs all of `fast`
//      and prints which file and why.
//   2. a fast suite's inputs (suiteInputs below) name it: the suite is selected, with the file as the reason.
//   3. NONE: no fast suite runs it (documents, tools of other tiers, tests that only `full` runs).
//   4. anything else is not in this table: ESCALATE ("not in the table").
// A suite that has no inputs here is selected every time (and `--check-map` complains).
//
// Rust: a suite of crate X (`rs:X/t`, `rel:X/t`) is built from X and everything X depends on. The crate
// graph below is `cargo metadata` by hand (`--check-map` compares them). Dependents of a changed crate
// are found by following it the other way. One edge is not plain: `sync` pulls in `store` and `net` only
// with its `native` feature, which the workspace build of the Rust suites switches on (the desktop app asks
// for it) and core.wasm never has. A test target (`X/tests/t.rs`) is also hit by its own file and by the
// data files of its folder.
//
// Browser and node suites: what they load. Every browser test builds the page (`web/build.mjs`: web/js,
// style.css, index.html, ... i18n/strings.json, the icons) with core.wasm in it, so it depends on the crates
// core.wasm is built from (wasm → core, sync, pqc).

const R = (...a) => a;

// ---------------------------------------------------------------- crates
// deps: normal dependencies inside the workspace; dev: dev-dependencies (only for the crate's own tests);
// native: the edges of sync's `native` feature. src: the files a *dependent's* build reads.
// dir: where the crate's own tests and files are.
export const CRATES = {
  core: { pkg: "gleanash-core", dir: "core", src: R("core/src/**"), deps: [] },
  pqc: { pkg: "gleanash-pqc", dir: "pqc", src: R("pqc/src/**", "pqc/tests/data/**", "pqc/tests/vectors_v4.json"), deps: [] },
  fileseal: { pkg: "gleanash-fileseal", dir: "fileseal", src: R("fileseal/src/**"), deps: [] },
  shared: { pkg: "gleanash-shared", dir: "shared", src: R("shared/src/**"), deps: [] },
  ident: { pkg: "gleanash-ident", dir: "ident", src: R("ident/src/**"), deps: ["core", "pqc"] },
  net: { pkg: "gleanash-net", dir: "net", src: R("net/src/**"), deps: ["pqc"] },
  store: { pkg: "gleanash-store", dir: "store", src: R("store/src/**"), deps: ["core"], dev: ["fileseal"] },
  sync: { pkg: "gleanash-sync", dir: "sync", src: R("sync/src/**"), deps: ["core"], dev: ["fileseal"], native: ["store", "net"] },
  // The signed update manifest embeds the trusted keys (update/src/trust.rs).
  update: { pkg: "gleanash-update", dir: "update", src: R("update/src/**", "packaging/update-keys.json"), deps: ["pqc"] },
  wasm: { pkg: "gleanash-wasm", dir: "wasm", src: R("wasm/src/**"), deps: ["core", "sync", "pqc"], dev: ["store", "ident", "fileseal"] },
  "release-sign": { pkg: "release-sign", dir: "tools/release-sign", src: R("tools/release-sign/src/**"), deps: ["ident", "pqc", "update"] },
  // The root crate `gleanash` (the desktop backend: src/). Its tests are inside src/ (`app/lib`); i18n/strings.json is
  // compiled in (src/i18n.rs) and checked against the sources.
  app: { pkg: "gleanash", dir: ".", src: R("src/**", "build.rs", "i18n/strings.json"), deps: ["core", "fileseal", "ident", "net", "shared", "store", "sync", "update"], dev: ["pqc"] },
  // What the Tauri shells share: the gl:// protocol and the page's rules.
  shell: { pkg: "gleanash-shell", dir: "shell", src: R("shell/src/**"), deps: ["app", "store"] },
  desktop: {
    pkg: "gleanash-desktop", dir: "desktop-tauri", deps: ["app", "shell", "store"],
    src: R("desktop-tauri/src/**", "desktop-tauri/build.rs", "desktop-tauri/capabilities/**", "desktop-tauri/tauri.conf.json", "desktop-tauri/windows-app-manifest.xml", "packaging/icon/**"),
  },
  mobile: {
    pkg: "gleanash-mobile", dir: "mobile-tauri", deps: ["app", "shell", "store"],
    src: R("mobile-tauri/src/**", "mobile-tauri/build.rs", "mobile-tauri/capabilities/**", "mobile-tauri/tauri.conf.json"),
  },
};

/** The crates a build of `root` reads: [crate, parent] pairs, root first. `native`: sync's native feature is on; `dev`: root's own dev-dependencies too. */
export function closure(root, { native = true, dev = false } = {}) {
  const seen = new Map();
  const visit = (c, parent, top) => {
    if (seen.has(c)) return;
    seen.set(c, parent);
    const d = CRATES[c];
    for (const x of [...d.deps, ...(native ? d.native || [] : []), ...(top && dev ? d.dev || [] : [])]) visit(x, c, false);
  };
  visit(root, null, true);
  return [...seen];
}

// ---------------------------------------------------------------- 1. fast for sure
// Each is a glob (`**` any depth, `*` inside one folder) and the reason that is printed.
export const ESCALATE = [
  { p: "Cargo.toml", why: "build file" },
  { p: "**/Cargo.toml", why: "build file" },
  { p: "Cargo.lock", why: "build file" },
  { p: "**/package.json", why: "build file" },
  { p: "**/package-lock.json", why: "build file" },
  { p: "rust-toolchain*", why: "build file" },
  { p: ".cargo/**", why: "build file" },
  { p: "tools/sweep*", why: "the sweep itself" },
  { p: "tools/rx*", why: "the run tool of the sweep" },
  { p: ".paseo/**", why: "the flaky list the sweep reads (.paseo/merge-batch.json)" },
  // `full: true` = an invariant of AGENTS.md: besides all of fast, the change needs `tools/sweep full` before its merge
  // (`affected --list --head` prints FULL for it).
  // AGENTS.md "Invariants": 1 dots, 3 merge, 4 own-edit log, 5 epoch guard, 7 checksums, 8 the byte formats are all in core/src
  // (store.rs, merge.rs, member/, wire.rs, vclock.rs); every other crate and every browser test is built on it.
  { p: "core/src/**", full: true, why: "core is the shared format and the invariants (AGENTS.md 1, 3, 4, 5, 7, 8); everything is built on it" },
  { p: "verify/**", full: true, why: "the Lean/ProVerif models the refinement tests are tied to (invariants)" },
  { p: "i18n/strings.json", why: "every UI string, shared by the desktop and the web (invariant 8, AGENTS.md)" },
  // Vectors that pin the Rust and the JavaScript side to the same bytes (invariant 8).
  { p: "**/vectors*.json", full: true, why: "shared test vectors (Rust and web are pinned to them; invariant 8)" },
  { p: "pqc/tests/data/**", full: true, why: "NIST vectors of the format v4 primitives (invariant 8)" },
  { p: "packaging/update-keys.json", why: "the trusted update keys" },
];

// ---------------------------------------------------------------- 3. nothing in fast runs it
export const NONE = [
  { p: "**/*.md", why: "a Markdown document" },
  { p: "docs/**", why: "documents" },
  { p: "LICENSE", why: "the repository's licence text (not read by any build or test)" },
  { p: "packaging/**", why: "release packaging (not a fast suite)" },
  { p: "private/**", why: "the private notes (not in this repository)" },
  { p: "tools/pricing/**", why: "not a fast suite" },
  { p: "tools/pqc-xcheck/**", why: "runs in full only (verify:pqc-xcheck)" },
  { p: "tools/ff-video.mjs", why: "not a fast suite" },
  { p: "tools/moov-survey.mjs", why: "not a fast suite" },
  { p: "web/tests/video_zoo.mjs", why: "full only (web:video_zoo, gui:video_zoo_gpu)" },
  { p: "web/tests/mvhevc.mjs", why: "full only (the synthetic MV-HEVC file of gui:video_zoo_gpu and gui:mvhevc_e2e)" },
  { p: "web/tests/**", why: "a test that only full runs (the fast ones name their script themselves)" },
  { p: "desktop-tauri/tools/e2e-mvhevc.mjs", why: "full only (gui:mvhevc_e2e)" },
  { p: "desktop-tauri/tools/**", why: "desktop e2e tools: full only" },
  { p: "desktop-tauri/tauri.macos.conf.json", why: "the Mac app only (mac:app, on a Mac)" },
  { p: "desktop-tauri/Info.plist", why: "the Mac app only (mac:app, on a Mac)" },
  { p: "desktop-tauri/macos/**", why: "the Mac app only (mac:app, on a Mac)" },
  { p: "mobile-tauri/tools/**", why: "the iPhone app only (mac:ios, on a Mac)" },
  { p: "mobile-tauri/.gitignore", why: "not read by any build or test" },
  { p: "desktop-tauri/results/**", why: "measurement results" },
  { p: "desktop-tauri/dev/**", why: "the dev page of the shell" },
  { p: "desktop-tauri/tests/**", why: "desktop-tauri tests: full only" },
  { p: "desktop-tauri/.gitignore", why: "git settings" },
  { p: "relay/test/relay.test.mjs", why: "runs in full only (relay:test)" },
  { p: "net/tests/**", why: "net tests: full only (the fast ones: shared vectors, escalated above; net_unit takes net/src)" },
  // The test targets fast runs are matched above by name (`rs:X/t` → X/tests/t.rs); any other file of that kind is a target only full runs.
  { p: "**/tests/*.rs", why: "a Rust test target that only full runs (fast's own are matched by name above)" },
  { p: "net/examples/**", why: "an example binary only pwa_flow runs (named there)" },
  { p: "sync/examples/**", why: "an example binary only full runs" },
  { p: "store/examples/**", why: "an example binary only full runs" },
  { p: "fileseal/examples/**", why: "an example binary only full runs" },
  { p: "fileseal/tests/big.rs", why: "full only (rel:fileseal/big:2g)" },
  { p: "**/.gitignore", why: "git settings" },
  { p: "**/.gitattributes", why: "git settings" },
];

// ---------------------------------------------------------------- 2. what each fast suite reads
const J = (...f) => f.map((x) => `web/js/${x}`);
// core_harness.mjs: the module every node test of core.wasm loads (0-core.js, 0-crypto.js, MiniSession in 1b-session.js).
const HARNESS = ["web/tests/core_harness.mjs", "web/wasm.mjs", ...J("0-core.js", "0-crypto.js", "1b-session.js")];
// The page a browser test builds with web/build.mjs and drives through web/tests/cdp.mjs.
const PAGE = ["web/js/**", "web/third-party-licenses.json", "web/index.html", "web/style.css", "web/sw.js", "web/manifest.webmanifest", "web/vendor/**", "web/build.mjs", "web/wasm.mjs", "web/tests/cdp.mjs", "packaging/icon/**"];
// relay/test/dev.mjs starts the relay Worker under wrangler.
const RELAY = ["relay/src/**", "relay/test/dev.mjs", "relay/wrangler.toml"];
// wasm/tests/parity.rs compiles src/crypto.rs in unchanged and reads ident/tests/vectors.json.
const PARITY_RS = ["src/crypto.rs", "ident/src/**"];
// The date-taken explorer's shared fixture (core tests, wasm tests and web/tests/taken_probe.mjs).
const TAKEN_FX = "core/tests/fixtures/taken_vectors.json";

/**
 * The inputs of one fast suite. `paths`: globs; `wasm`: it loads core.wasm (the crates it is built from);
 * `crates`: [{ c, dev, native }] built from crate sources (Rust binaries it runs).
 * Rust suites (`rs:X/t`, `rel:X/t`) and a node/browser suite's own script come from the name and spec, in suiteInputs().
 */
const SUITES = {
  // Node, core.wasm
  "node:core_unit": { paths: HARNESS, wasm: true },
  "node:taken_probe": { paths: [...HARNESS, TAKEN_FX], wasm: true },
  "node:member_unit": { paths: HARNESS, wasm: true },
  // net.js against the shared handshake vectors; net/src is the Rust code those vectors come from (invariant 8).
  "node:net_unit": { paths: [...HARNESS, ...J("net.js"), "net/src/**"], wasm: true },
  // net.js reconnect timing under Node and what 1d-syncapp.js does when the relay turns a connection away, no relay.
  "node:net_reconnect": { paths: [...HARNESS, ...J("net.js", "1d-syncapp.js")], wasm: true },
  "node:pqc_member_unit": { paths: [...HARNESS, ...J("1e-member.js"), "ident/src/**"], wasm: true },
  "node:core_binding": { paths: ["web/js/**", "web/wasm.mjs", "web/tests/net_page.html", "web/tests/net_page_boot.js", "web/tests/net_driver.js"], wasm: true },
  "node:parity": { paths: [...HARNESS, "web/js/**", ...PARITY_RS, "net/src/**", TAKEN_FX], wasm: true, crates: [{ c: "wasm", dev: true, native: false }] },
  "node:sync_sim": { paths: [...HARNESS, ...J("1c-sync.js")], wasm: true },
  "node:sync_sim:evicted_ack": { paths: [...HARNESS, ...J("1c-sync.js")], wasm: true },
  // Node, plain files
  "node:qr_unit": { paths: J("0-qr.js") },
  "node:lhvc_unit": { paths: [...J("4a-stream.js", "4d-lhvc.js"), "web/tests/fixtures/lhvc.json"] },
  "node:embed_links": { paths: [...J("1-core.js"), "web/tests/embed_links.json"] },
  "node:device_list": { paths: J("1f-devices.js") },
  "node:device_name": { paths: J("5c-install.js", "1b-session.js") },
  "node:tauri_adapter": { paths: [...J("1-core.js", "1f-devices.js", "1f-source.js", "1g-tauri.js"), "web/tests/fixtures/dispatcher.json", "web/tests/fixtures/color_vectors.json"] },
  "node:contrast": { paths: ["web/style.css"] },
  "node:theme_color": { paths: ["web/index.html", "web/style.css", "web/manifest.webmanifest", "web/js/**"] },
  "node:html_escape": { paths: ["web/js/**"] },
  "node:sw_unit": { paths: ["web/sw.js"] },
  "node:fileseal": { paths: J("0-crypto.js") },
  "node:board_layout": { paths: J("8b-board-layout.js") },
  // Browser flows: each builds the page and loads core.wasm.
  "web:pwa_flow": {
    paths: [...PAGE, ...RELAY, ...PARITY_RS, "net/examples/**", TAKEN_FX], wasm: true,
    // netpeer (net/examples/netpeer.rs) and the desktop parity test of wasm/tests/parity.rs.
    crates: [{ c: "net", native: true }, { c: "wasm", dev: true, native: false }],
  },
  "web:member_flow": { paths: [...PAGE, ...RELAY], wasm: true, crates: [{ c: "desktop", native: true }] },
  "web:desktop_e2e": { paths: [...PAGE, ...RELAY], wasm: true, crates: [{ c: "desktop", native: true }] }, // (fast on a Mac only)
  "web:selection": { paths: PAGE, wasm: true },
  "web:zoom_lock": { paths: PAGE, wasm: true },
  "web:drawer": { paths: PAGE, wasm: true },
  "web:drawer_menu": { paths: PAGE, wasm: true },
  "web:sheet_swipe": { paths: PAGE, wasm: true },
  "web:phone_turn": { paths: PAGE, wasm: true },
  "web:add_button": { paths: PAGE, wasm: true },
  "web:locked_add": { paths: PAGE, wasm: true },
  "web:phone_filter_sort": { paths: PAGE, wasm: true },
  "web:link_urls": { paths: PAGE, wasm: true },
  "web:share_orig": { paths: PAGE, wasm: true },
  "web:link_items": { paths: PAGE, wasm: true },
  "web:picture_drop": { paths: [...PAGE, "web/tests/fixtures/**"], wasm: true },
  "web:embed_viewer": { paths: [...PAGE, "desktop-tauri/tauri.conf.json", "desktop-tauri/src/app.rs"], wasm: true },
  "web:color_filter_ui": { paths: PAGE, wasm: true },
  "web:back": { paths: PAGE, wasm: true },
  "web:longpress_scroll": { paths: PAGE, wasm: true },
  "web:grid_sync": { paths: PAGE, wasm: true },
  "web:player_bar": { paths: PAGE, wasm: true },
  "web:clip_flow": { paths: PAGE, wasm: true },
  "web:audio_flow": { paths: PAGE, wasm: true },
  "web:library_clip": { paths: PAGE, wasm: true },
  "web:desk_clip": { paths: PAGE, wasm: true },
  "web:desk_webdrop": { paths: PAGE, wasm: true },
  "web:board_view": { paths: PAGE, wasm: true },
  "web:board_edit": { paths: [...PAGE, ...RELAY], wasm: true },
  "web:board_group": { paths: PAGE, wasm: true },
  "web:board_thumb": { paths: PAGE, wasm: true },
  "web:board_text": { paths: [...PAGE, ...RELAY], wasm: true },
  "web:board_crop": { paths: [...PAGE, ...RELAY], wasm: true },
  "web:board_window": { paths: PAGE, wasm: true },
  "web:board_add": { paths: PAGE, wasm: true },
  "web:board_library": { paths: PAGE, wasm: true },
  "web:modal_stack": { paths: PAGE, wasm: true },
  "web:welcome_flow": { paths: PAGE, wasm: true },
  "web:lan_help": { paths: PAGE, wasm: true },
  "web:disconnect_safety": { paths: PAGE, wasm: true },
  "web:folder_import": { paths: PAGE, wasm: true },
  "web:taken_add": { paths: [...PAGE, TAKEN_FX], wasm: true },
  "web:csp_relay": { paths: [...PAGE, ...RELAY, "web/tests/fixtures/**"], wasm: true },
  "web:desk_start": { paths: [...PAGE, "desktop-tauri/src/app.rs"], wasm: true },
  "web:desk_margins": { paths: PAGE, wasm: true },
  "web:desk_drag": { paths: PAGE, wasm: true },
  // Page-only desktop tests with a fake window.__TAURI__ (no exe, no relay).
  "web:desk_tag_menu": { paths: PAGE, wasm: true },
  "web:desk_erase": { paths: PAGE, wasm: true },
  "web:desk_plain": { paths: PAGE, wasm: true },
  "web:desk_side_scroll": { paths: PAGE, wasm: true },
  "web:desk_update": { paths: PAGE, wasm: true },
  "web:licenses": { paths: PAGE, wasm: true },
  "web:edit_buffer": { paths: PAGE, wasm: true },
  "web:store_memory": { paths: [...PAGE, "web/tests/store_checks.mjs"], wasm: true },
  "web:public_pc": { paths: [...PAGE, ...RELAY], wasm: true },
  "web:go_demo": { paths: [...PAGE, ...RELAY, "web/demo/**"], wasm: true },
  // Cargo.toml / Cargo.lock escalate to all of fast, so a new or updated crate runs it too.
  "node:licenses": { paths: ["tools/licenses.mjs", "tools/licenses/**", "web/third-party-licenses.json", "web/vendor/**"] },
  "node:main_full": { paths: ["tools/main-full.mjs", "tools/main-full.test.mjs", "tools/rx-root.mjs", "tools/rx-root.txt"] },
};
// Rust suites with more inputs than their crate.
const RUST_EXTRA = {
  "rs:app/listing": ["web/tests/fixtures/color_vectors.json"], // the colour filter's vectors (include_str! in src/listing.rs)
  "rs:core/lib": ["web/tests/embed_links.json"],      // the table shared with node:embed_links (include_str! in core/src/embedlink.rs)
  "rs:app/i18n": ["web/js/**"],                       // scans web/js for the texts it uses
  "rs:wasm/parity": ["src/crypto.rs", "ident/src/**", TAKEN_FX], // compiles src/crypto.rs in; reads ident/tests/vectors.json and the date-taken fixture
  "rs:wasm/lib": [TAKEN_FX], // wasm/src/tests.rs reads the date-taken fixture (include_str!)
  // mobile-tauri/src/tests.rs reads the share extension's texts and the permissions', and compares its CSP with the Mac app's
  "rs:mobile/lib": ["mobile-tauri/ios/**", "desktop-tauri/tauri.conf.json", "desktop-tauri/tauri.macos.conf.json"],
};

// ---------------------------------------------------------------- matching
/** `**` matches any depth (also none), `*` anything but a slash. */
const globs = new Map();
export function glob(p) {
  let re = globs.get(p);
  if (!re) {
    re = new RegExp("^" + p.replace(/[.+^${}()|[\]\\?]/g, "\\$&").replace(/\*\*\//g, "\u0001").replace(/\*\*/g, "\u0002").replace(/\*/g, "[^/]*").replace(/\u0001/g, "(?:.*/)?").replace(/\u0002/g, ".*") + "$");
    globs.set(p, re);
  }
  return re;
}
const matches = (p, file) => glob(p).test(file);

/** The matchers of one suite: [{ p, why }] (first match wins, so list the narrow reasons first). */
export function suiteInputs(name, spec) {
  const out = [];
  const add = (paths, why) => { for (const p of paths) out.push({ p, why }); };
  const addCrates = (root, why, opt) => {
    for (const [c, parent] of closure(root, opt)) {
      const how = c === root ? `crate ${c}` : `crate ${c}, which ${parent} depends on`;
      add(CRATES[c].src, `${why}: ${how}`);
    }
  };
  // mac:rust (macOS only): the whole workspace's tests, so every crate's sources and test folders, any Rust file, and the data files the Rust
  // tests read (RUST_EXTRA, except web/js, which only rs:app/i18n scans: a web change is for the web: suites there).
  if (name === "mac:rust") {
    for (const [c, d] of Object.entries(CRATES)) {
      add(d.src, `the tests of the workspace: crate ${c}`);
      const dir = d.dir === "." ? "" : d.dir + "/";
      add([`${dir}tests/**`, `${dir}examples/**`, `${dir}benches/**`], `the tests of the workspace: ${c}'s test folder`);
    }
    add(["**/*.rs"], "the tests of the workspace: a Rust file");
    add([...new Set(Object.values(RUST_EXTRA).flat())].filter((p) => !p.startsWith("web/js/")), "a data file a Rust test reads");
    return out;
  }
  // mac:app (macOS only): the debug desktop app with the page in it, what only the Mac app reads, and the files it adds.
  if (name === "mac:app") {
    add(["desktop-tauri/tools/e2e-mac.mjs", "desktop-tauri/tools/mac-app.mjs"], "its own script");
    add(["desktop-tauri/tauri.macos.conf.json", "desktop-tauri/Info.plist", "desktop-tauri/macos/**"], "the Mac app's settings");
    add(PAGE, "the page in the app");
    add(["web/demo/nga-107104.webp", "docs/whitepaper/sync.pdf"], "a file it adds");
    addCrates("wasm", "core.wasm in the page", { native: false, dev: false });
    addCrates("desktop", "the app it runs", { native: true });
    return out;
  }
  // mac:ios (macOS only): the iPhone app in a simulator, with the page in it, and the files it adds.
  if (name === "mac:ios") {
    add(["mobile-tauri/tools/e2e-ios.mjs"], "its own script");
    add(["mobile-tauri/ios/**"], "the app's Swift and its Xcode project");
    add(PAGE, "the page in the app");
    add(["src/testdata/h264_320x180.mp4"], "a file it adds");
    addCrates("wasm", "core.wasm in the page", { native: false, dev: false });
    addCrates("mobile", "the app it runs", { native: true });
    return out;
  }
  const rust = /^(?:rs|rel):([^/]+)\/(.+)$/.exec(name);
  if (rust) {
    const [, c, t] = rust;
    const crate = CRATES[c];
    if (!crate) return null;
    addCrates(c, "built from", { native: true, dev: true });
    // This test target's own file, and the files in its folder that are not another target (data, helpers).
    if (t !== "lib") {
      const dir = crate.dir === "." ? "" : crate.dir + "/";
      out.push({ p: `${dir}tests/${t}.rs`, why: `its test file` });
      out.push({ p: `${dir}tests/${t}/**`, why: `its test folder` });
    }
    add(RUST_EXTRA[name] || [], "it reads this");
    return out;
  }
  const s = SUITES[name];
  if (!s) return null;
  const own = spec && spec.argv && spec.argv[1] && /^web\/|^net\/|^relay\/|^desktop-tauri\//.test(spec.argv[1]) ? spec.argv[1].replace(/\\/g, "/") : null;
  if (own) out.push({ p: own, why: "its own script" });
  add(s.paths, "it loads this");
  if (s.wasm) addCrates("wasm", "core.wasm", { native: false, dev: false });
  for (const x of s.crates || []) addCrates(x.c, "a binary it runs", { native: x.native !== false, dev: !!x.dev });
  return out;
}

/** Does a changed file touch an invariant (an ESCALATE entry marked `full`)? Returns "file: reason" of the first, or null. */
export function needsFull(files) {
  for (const f of files) {
    const e = ESCALATE.find((r) => r.full && matches(r.p, f));
    if (e) return `${f}: ${e.why}`;
  }
  return null;
}

/** Which suites does the changed-file list select? `suites`: name → spec of the fast tier. */
export function select(files, suites) {
  const md = (f) => /\.md$/i.test(f);
  const notes = [];
  const picked = new Map();   // suite → [{ file, why }]
  const ignored = [];         // [{ file, why }]
  const inputs = Object.fromEntries(Object.entries(suites).map(([n, s]) => [n, suiteInputs(n, s)]));
  const unmapped = Object.keys(inputs).filter((n) => !inputs[n]);
  for (const f of files) {
    const e = ESCALATE.find((r) => matches(r.p, f));
    if (e) return { escalate: `${f}: ${e.why}`, picked, ignored, notes, unmapped };
  }
  for (const f of files) {
    let hit = false;
    for (const [n, list] of Object.entries(inputs)) {
      const r = list && list.find((x) => matches(x.p, f));
      if (!r) continue;
      hit = true;
      if (!picked.has(n)) picked.set(n, []);
      picked.get(n).push({ file: f, why: r.why });
    }
    if (hit) continue;
    const none = NONE.find((r) => matches(r.p, f));
    if (none) { ignored.push({ file: f, why: none.why }); continue; }
    return { escalate: `${f}: not in the table (tools/sweep-map.mjs)`, picked, ignored, notes, unmapped };
  }
  // A fast suite without inputs in the table is always run: a gap there must not turn into a missed test.
  for (const n of unmapped) { picked.set(n, [{ file: "(any)", why: "no entry in tools/sweep-map.mjs" }]); }
  return { escalate: null, picked, ignored, notes, unmapped };
}

/** Compare CRATES with `cargo metadata --no-deps` output; returns the differences (empty when the table is right). */
export function checkCrates(meta) {
  const bad = [];
  const byPkg = new Map(Object.entries(CRATES).map(([k, v]) => [v.pkg, k]));
  const nameOf = (p) => byPkg.get(p);
  for (const p of meta.packages) {
    const k = nameOf(p.name);
    if (!k) { bad.push(`package ${p.name} is not in CRATES`); continue; }
    const c = CRATES[k];
    const want = (kind) => new Set(p.dependencies.filter((d) => byPkg.has(d.name) && (d.kind || "normal") === kind).map((d) => nameOf(d.name)));
    const have = new Set([...(c.deps || []), ...(c.native || [])]);
    const normal = want("normal");
    for (const x of normal) if (!have.has(x)) bad.push(`${k}: depends on ${x} (Cargo.toml), not in CRATES`);
    for (const x of c.deps) if (!normal.has(x)) bad.push(`${k}: CRATES lists dependency ${x}, Cargo.toml does not`);
    for (const x of c.native || []) if (!normal.has(x)) bad.push(`${k}: CRATES lists native dependency ${x}, Cargo.toml does not`);
    const dev = want("dev");
    for (const x of dev) if (!(c.dev || []).includes(x)) bad.push(`${k}: dev-depends on ${x} (Cargo.toml), not in CRATES`);
    for (const x of c.dev || []) if (!dev.has(x)) bad.push(`${k}: CRATES lists dev-dependency ${x}, Cargo.toml does not`);
  }
  for (const k of Object.keys(CRATES)) if (!meta.packages.some((p) => p.name === CRATES[k].pkg)) bad.push(`CRATES has ${k} (${CRATES[k].pkg}), the workspace does not`);
  return bad;
}

/** Does this suite load core.wasm (so the build step for it is needed)? Browser suites all do. */
export function usesWasm(name) {
  return name.startsWith("web:") || !!(SUITES[name] && SUITES[name].wasm);
}
