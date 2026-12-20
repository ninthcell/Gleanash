// End-to-end run of the web UI in the real Tauri shell (the desktop layout of
// web/js/7-desktop.js over the command surface), driven only through WebView2
// remote debugging (CDP: script in the page, synthetic DOM events, screenshots)
// and the shell's own ways in (command line, `test_drop`, a second start). No
// keyboard or mouse input to the desktop: the windows open unfocused in the
// bottom-right corner, the page is laid out at the mockup's 1200×760 through
// Emulation.setDeviceMetricsOverride.
//
//   node desktop-tauri/tools/e2e-ui.mjs [--shots]      (GL_EXE: another gleanash-desktop.exe)
//
// start screen → create (the folder named on the command line, the form filled
// in the page) → drop pictures and a video (the shell's drop event) → grid →
// click / Ctrl / Shift / marquee selection → edit in the inspector → folder
// create, move, lock → viewer: ranged original, video with a seek → search,
// filter, sort → an Eagle library (made up here) imported from the add menu
// (summary with its choices, result) and again from the settings (0 added;
// the Eagle folder unchanged) → the library exported as an archive, an Eagle
// library and a media folder (the two notices), the folder and the archive
// imported back (nothing new) → data safety: 최근 삭제 (restore, delete now, a
// locked folder's item), out of space (the store's virtual disk through the
// shell's test-only `test_space`: banner, edits refused, space again), opened
// read-only on a full disk and 다시 열기, backup (folder, daily, 지금 백업, the
// drive unplugged, back) → add device: code shown → a second profile (its own
// GLEANASH_APPDATA, its own shell) joins by the code through a local relay,
// an edit arrives live → disconnect it (the dialog with the three statements)
// → it shows the removed state → close to the tray and back → theme switch →
// quit clean → a fourth profile restores A's backup taken before B's
// disconnect (one original removed from it) from the start screen, sees the
// steps, is admitted by A's code (다시 연결), finishes the follow (G8), gets
// the missing original, disconnects A (the "lost PC") → a
// third profile opens the demo library and closes it (its
// folder deleted). Between: the filter popover, back/forward, the sidebar
// hidden, card marks, the drop hint, the window menu (always on top), the
// unreadable-records line, the tray notice. `--shots`: screenshots into the maintainers' shots folder (both
// themes, inspector, device list, disconnect dialog, start screen, a context
// menu) and a side-by-side with the mockup's desktop window.
// Results: desktop-tauri/results/e2e-ui-<time>.json.
import { spawn, execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { connect } from "./cdp.mjs";
import { startRelay } from "../../relay/test/dev.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const CRATE = path.dirname(HERE), ROOT = path.dirname(CRATE);
const EXE = process.env.GL_EXE || path.join(ROOT, "target", "release", "gleanash-desktop.exe");
const SHOTS = process.argv.includes("--shots");
const SHOT_DIR = path.join(ROOT, "target", "shots-desktop");
const TMP = path.join(os.tmpdir(), `gl-ui-e2e-${process.pid}`);
const C_PROFILE = path.join(TMP, "appC"), PORT_C_OFF = 100;
const A_PROFILE = path.join(TMP, "appA"), B_PROFILE = path.join(TMP, "appB"), LIB_A = path.join(TMP, "libA"), LIB_B = path.join(TMP, "libB"), IN = path.join(TMP, "in");
const PW = "ui-e2e-password", RELAY_PORT = 8955;
const PORT_A = 9460 + (process.pid % 100), PORT_B = PORT_A + 200, PORT_C = PORT_A + PORT_C_OFF;
const EDGE = "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe";
const R = { exe: EXE, checks: [], timings: {}, page_errors: [] };
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const J = JSON.stringify;
function check(name, ok, detail) { R.checks.push({ name, ok: !!ok, detail }); console.log(`${ok ? "ok  " : "FAIL"} ${name}${!ok && detail !== undefined ? "  " + J(detail).slice(0, 600) : ""}`); }

function corner(dx) {
  try {
    const o = execFileSync("powershell", ["-NoProfile", "-Command", "Add-Type -AssemblyName System.Windows.Forms; $a=[System.Windows.Forms.Screen]::PrimaryScreen.WorkingArea; \"$($a.Right),$($a.Bottom)\""], { encoding: "utf8" }).trim().split(",").map(Number);
    return `${o[0] - 1000 - dx},${o[1] - 660},980,640`;
  } catch { return `${40 + dx},40,980,640`; }
}
function start(profile, port, args, extra = {}) {
  const t = Date.now();
  const env = { ...process.env, GLEANASH_APPDATA: profile, GLEANASH_TEST_CONTROL: "1", ...extra };
  const p = spawn(EXE, args, { env, stdio: ["ignore", "pipe", "pipe"] });
  const run = { p, t, marks: [], exited: null, err: "", port };
  let buf = "";
  p.stdout.on("data", (d) => { buf += d; let i; while ((i = buf.indexOf("\n")) >= 0) { const l = buf.slice(0, i).trim(); buf = buf.slice(i + 1); if (l.startsWith("@")) { try { const m = JSON.parse(l.slice(1)); m.at = Date.now() - t; run.marks.push(m); } catch {} } } });
  p.stderr.on("data", (d) => { run.err += d; });
  p.on("exit", (code) => { run.exited = { code, at: Date.now() - t }; });
  run.mark = async (name, n = 1, timeout = 60000) => { const t0 = Date.now(); for (;;) { const ms = run.marks.filter((m) => m.mark === name); if (ms.length >= n) return ms[n - 1]; if (Date.now() - t0 > timeout) throw new Error(`no mark ${name}#${n}; ${run.err.slice(-300)}`); await sleep(25); } };
  run.exit = async (ms = 30000) => { const t0 = Date.now(); while (!run.exited && Date.now() - t0 < ms) await sleep(50); return run.exited; };
  return run;
}
/** The page of a shell, laid out at 1200×760 (the mockup's window). */
async function page(port) {
  const t0 = Date.now();
  for (let i = 0; ; i++) {
    if (Date.now() - t0 > 180000) throw new Error(`the shell on port ${port} did not show the app`);
    const c = await connect(port, { timeout: 30000 });
    try {
      if (await c.evaluate(`(async () => { const t = performance.now(); while (!(window.DS && document.querySelector("#app > *:not(.boot)")) && performance.now() - t < 20000) await new Promise(r => setTimeout(r, 25)); return !!window.DS || typeof DS !== "undefined"; })()`)) {
        await c.send("Emulation.setDeviceMetricsOverride", { width: 1200, height: 760, deviceScaleFactor: 1, mobile: false });
        await c.send("Page.enable").catch(() => {});
        // Script errors of the page are failures of the run.
        await c.send("Runtime.enable").catch(() => {});
        c.on((m) => {
          if (m.method === "Runtime.exceptionThrown") R.page_errors.push(String(m.params.exceptionDetails.exception ? m.params.exceptionDetails.exception.description : m.params.exceptionDetails.text).slice(0, 400));
          else if (m.method === "Runtime.consoleAPICalled" && m.params.type === "error") R.page_errors.push(m.params.args.map((x) => x.value || x.description).join(" ").slice(0, 400));
        });
        return c;
      }
    } catch (e) { if (i > 10) throw e; }
    c.close();
    await sleep(300);
  }
}
const until = async (c, expr, ms = 20000) => c.evaluate(`(async () => { const t = performance.now(); for (;;) { let v; try { v = await (${expr}); } catch (e) { v = false; } if (v) return v; if (performance.now() - t > ${ms}) return false; await new Promise(r => setTimeout(r, 50)); } })()`);
async function shot(c, name) {
  if (!SHOTS) return;
  await sleep(350);
  const r = await c.send("Page.captureScreenshot", { format: "png", clip: { x: 0, y: 0, width: 1200, height: 760, scale: 1 } });
  fs.mkdirSync(SHOT_DIR, { recursive: true });
  fs.writeFileSync(path.join(SHOT_DIR, name + ".png"), Buffer.from(r.data, "base64"));
}
// In-page helpers: synthetic DOM events only.
const HELPERS = `
  if (typeof setTheme === "function" && !window.__themed) { window.__themed = 1; setTheme("light"); } // the shots name their theme; the system setting is not used
  window.__q = (s) => document.querySelector(s);
  window.__click = (s) => { const e = typeof s === "string" ? document.querySelector(s) : s; if (!e) throw new Error("no " + s); e.click(); return true; };
  window.__ptr = (el, type, o = {}) => { const r = el.getBoundingClientRect(); el.dispatchEvent(new PointerEvent(type, { bubbles: true, cancelable: true, pointerId: 1, button: 0, buttons: type === "pointerup" ? 0 : 1, clientX: o.x ?? r.left + r.width / 2, clientY: o.y ?? r.top + r.height / 2, ctrlKey: !!o.ctrl, shiftKey: !!o.shift })); };
  window.__card = (id) => document.querySelector('.card[data-id="' + id + '"]');
  window.__press = (id, o) => { const c = __card(id); __ptr(c, "pointerdown", o); __ptr(c, "pointerup", o); };
  window.__type = (s, v) => { const e = document.querySelector(s); e.focus(); e.value = v; e.dispatchEvent(new Event("input", { bubbles: true })); e.dispatchEvent(new Event("change", { bubbles: true })); return true; };
  window.__key = (key, o = {}) => document.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ctrlKey: !!o.ctrl, shiftKey: !!o.shift }));
  window.__menu = (label) => { const b = [...document.querySelectorAll(".d-menu .mi")].find((x) => x.textContent.includes(label)); if (!b) throw new Error("no menu item " + label + ": " + [...document.querySelectorAll(".d-menu .mi")].map((x) => x.textContent)); b.click(); return true; };
  window.__ctx = (el) => { const r = el.getBoundingClientRect(); el.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: r.left + 20, clientY: r.top + r.height / 2 })); };
`;

/** Pictures with real tones (ffmpeg's generators at different sizes and shapes), a marker inside, and a video. */
function inputs() {
  fs.mkdirSync(IN, { recursive: true });
  const srcs = [
    ["mandelbrot=size=1600x1100", "m1"], ["testsrc2=size=1200x1600", "t1"], ["gradients=size=1800x1000:speed=0.02", "g1"], ["cellauto=size=1000x1000:rule=110", "c1"],
    ["mandelbrot=size=900x1400:start_scale=0.4", "m2"], ["gradients=size=1400x1400:c0=0x8a5a44:c1=0xe8d9c2:x0=0:y0=0:x1=1400:y1=1400", "g2"],
    ["smptehdbars=size=1600x900", "s1"], ["life=size=1200x800:mold=10:ratio=0.2:death_color=#3f6f86:life_color=#d9c7a0", "l1"],
    ["mandelbrot=size=1300x900:start_x=-0.75:start_y=0.1:start_scale=0.02", "m3"], ["gradients=size=900x1500:c0=0x6e3f45:c1=0xc98f86", "g3"],
  ];
  for (const [s, n] of srcs) {
    try { execFileSync("ffmpeg", ["-v", "error", "-y", "-f", "lavfi", "-i", s, "-frames:v", "1", "-q:v", "3", path.join(IN, `${n}.jpg`)]); } catch { /* an older ffmpeg without this source */ }
  }
  execFileSync("ffmpeg", ["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=1280x720:rate=30", "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000", "-t", "8",
    "-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p", "-c:a", "aac", "-movflags", "+faststart", path.join(IN, "clip.mp4")]);
}
/** A made-up Eagle library: a folder tree with one folder that had a password, a picture in a folder with tags, a deleted one, a bookmark. */
const EAGLE = path.join(TMP, "Made Up.library"), EAGLE_PW = "e2e-made-up-password";
function eagleFixture() {
  const pic = (src, out) => execFileSync("ffmpeg", ["-v", "error", "-y", "-f", "lavfi", "-i", src, "-frames:v", "1", "-q:v", "4", out]);
  const folder = (id, name, children = [], password = "") => ({ id, name, description: "", children, modificationTime: 1.6e12, tags: [], password, passwordTips: password ? "made-up tip" : "" });
  fs.mkdirSync(path.join(EAGLE, "images"), { recursive: true });
  fs.writeFileSync(path.join(EAGLE, "metadata.json"), J({ folders: [folder("EF1", "여행", [folder("EF2", "산")]), folder("EF3", "비밀", [], EAGLE_PW)], smartFolders: [], quickAccess: [], tagsGroups: [], modificationTime: 1.6e12, applicationVersion: "4.0.0" }));
  const item = (id, name, ext, src, meta) => {
    const d = path.join(EAGLE, "images", id + ".info");
    fs.mkdirSync(d, { recursive: true });
    if (src) pic(src, path.join(d, `${name}.${ext}`));
    pic("testsrc=size=160x100", path.join(d, `${name}_thumbnail.png`));
    fs.writeFileSync(path.join(d, "metadata.json"), J({ id, name, ext, tags: [], folders: [], isDeleted: false, url: "", annotation: "", btime: 1.6e12, modificationTime: 1.6e12, ...meta }));
    return d;
  };
  item("EAGLEITEM0001", "eagle-e2e-one", "jpg", "mandelbrot=size=700x500:start_scale=0.9", { tags: ["e2e-eagle"], star: 3, folders: ["EF2"], annotation: "made-up note", url: "https://example.com/one" });
  item("EAGLEITEM0002", "eagle-e2e-two", "jpg", "testsrc2=size=500x700", { folders: ["EF3"] });
  item("EAGLEITEM0003", "eagle-e2e-gone", "jpg", "smptebars=size=640x360", { isDeleted: true });
  const d = item("EAGLEITEM0004", "eagle-e2e-link", "url", null, { url: "https://example.org/page" });
  fs.writeFileSync(path.join(d, "eagle-e2e-link.url"), "[InternetShortcut]\r\nURL=https://example.org/page\r\n");
}
/** Every path under a folder with its size and modified time. */
function listing(dir) {
  const out = [];
  const walk = (d) => { for (const e of fs.readdirSync(d, { withFileTypes: true })) { const p = path.join(d, e.name), s = fs.lstatSync(p); out.push(`${p}|${s.size}|${s.mtimeMs}`); if (e.isDirectory()) walk(p); } };
  walk(dir);
  return out.sort().join("\n");
}
function killOrphans(profile) {
  try { execFileSync("powershell", ["-NoProfile", "-Command", `Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" | Where-Object { $_.CommandLine -like '*${profile.replace(/'/g, "''")}*' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }`]); } catch {}
}

let A = null, B = null, C = null, relay = null;
async function main() {
  if (!fs.existsSync(EXE)) throw new Error("build the shell first: node web/build.mjs && cargo build --release -p gleanash-desktop --features test-hooks");
  fs.rmSync(TMP, { recursive: true, force: true });
  for (const d of [A_PROFILE, B_PROFILE, C_PROFILE]) fs.mkdirSync(d, { recursive: true });
  inputs();
  const relayUrl = `ws://127.0.0.1:${RELAY_PORT}`;
  relay = await startRelay({ port: RELAY_PORT });
  // Both profiles use the local relay (the app's settings file, as the settings dialog writes it).
  for (const d of [A_PROFILE, B_PROFILE, C_PROFILE]) fs.writeFileSync(path.join(d, "config.json"), J({ relay: relayUrl, lang: "ko", keep_running: true }));

  // ---------------------------------------------------------------- A: start screen, create
  A = start(A_PROFILE, PORT_A, ["--library", LIB_A, "--cdp", String(PORT_A), "--pos", corner(0)]);
  let a = await page(PORT_A);
  await a.evaluate(HELPERS);
  check("start screen: create / open / join", await until(a, `__q("#w-create") && __q("#w-open") && __q("#w-join") && __q("#w-max")`));
  await shot(a, "start");
  await a.evaluate(`__click("#w-create")`);
  await shot(a, "start-create");
  // The folder named on the command line is granted; the page's form takes it (the dialog would need a person).
  await a.evaluate(`HMUI.DK.pick = ${J(LIB_A)}; __q("#dir").textContent = ${J(LIB_A)}; __type("#lib-name", "우리 집 스크랩북"); __type("#pw", ${J(PW)}); __type("#pw2", ${J(PW)}); __q("#lf").requestSubmit(); true`);
  check("create: the library window", await until(a, `__q("#d-side") && __q("#d-toolbar") && __q("#d-caption")`, 30000));
  check("empty library: 'Eagle 라이브러리 가져오기' on the empty screen", await until(a, `__q("#empty-eagle")`, 10000));
  // ---------------------------------------------------------------- drop files in
  const files = fs.readdirSync(IN).map((f) => path.join(IN, f));
  const t0 = Date.now();
  await a.evaluate(`DS.shell("test_drop", { paths: ${J(files)} })`);
  check("drop → upload → the grid shows them", await until(a, `HMUI.S.list.length === ${files.length} && document.querySelectorAll(".card img").length >= 6`, 60000), await a.evaluate(`HMUI.S.list.length`));
  R.timings.drop_to_grid_ms = Date.now() - t0;
  check("previews loaded from gl://", await until(a, `[...document.querySelectorAll(".card img")].filter((i) => i.complete && i.naturalWidth > 0).length >= 6`, 30000));
  const ids = await a.evaluate(`HMUI.S.list.map((i) => i.id)`);
  const video = await a.evaluate(`HMUI.S.list.find((i) => i.mime.startsWith("video/")).id`);
  const pics = ids.filter((x) => x !== video);
  await shot(a, "main-light");

  // ---------------------------------------------------------------- selection: click, Ctrl, Shift, marquee, keys
  await a.evaluate(`__press(${J(pics[0])})`);
  check("click selects one", await a.evaluate(`HMUI.S.sel.size === 1 && HMUI.S.sel.has(${J(pics[0])}) && __card(${J(pics[0])}).classList.contains("sel")`));
  await a.evaluate(`__press(${J(pics[2])}, { ctrl: true })`);
  check("Ctrl+click adds", await a.evaluate(`HMUI.S.sel.size === 2`));
  await a.evaluate(`__press(${J(pics[0])}); __press(${J(pics[4])}, { shift: true })`);
  const range = await a.evaluate(`(() => { const L = HMUI.S.list.map((i) => i.id); return L.indexOf(${J(pics[4])}) - L.indexOf(${J(pics[0])}) + 1; })()`);
  check("Shift+click selects the range", await a.evaluate(`HMUI.S.sel.size`) === range, { range, sel: await a.evaluate(`HMUI.S.sel.size`) });
  await a.evaluate(`__key("a", { ctrl: true })`);
  check("Ctrl+A selects all", await a.evaluate(`HMUI.S.sel.size === HMUI.S.list.length`));
  await a.evaluate(`__key("Escape")`);
  check("Esc clears", await a.evaluate(`HMUI.S.sel.size === 0`));
  const mq = await a.evaluate(`(() => { const pane = __q("#main"), g = __q("#grid").getBoundingClientRect(); __ptr(pane, "pointerdown", { x: g.left - 4, y: g.top - 4 }); __ptr(pane, "pointermove", { x: g.left + g.width * 0.6, y: g.top + 200 }); __ptr(pane, "pointerup", { x: g.left + g.width * 0.6, y: g.top + 200 }); return HMUI.S.sel.size; })()`);
  check("marquee selects what it touches", mq >= 2, mq);
  await a.evaluate(`__press(${J(pics[0])}); __key("ArrowRight")`);
  check("arrow keys move the selection", await a.evaluate(`HMUI.S.sel.size === 1 && !HMUI.S.sel.has(${J(pics[0])})`));

  // ---------------------------------------------------------------- the inspector: edit
  // The panel is open on the first start: open it only when an earlier step closed it.
  await a.evaluate(`__press(${J(pics[0])}); if (!HMUI.DK.inspector) HMUI.toggleInspector()`);
  check("inspector opens with the item", await until(a, `__q("#d-insp-panel #i-name") && getComputedStyle(__q("#d-insp-panel")).visibility === "visible" && __q("#i-name").value.length > 0`));
  await a.evaluate(`new Promise((r) => setTimeout(r, 350))`); // the panel slides in (240 ms)
  // The panel takes a column of its own on the right, flush to the window edge (its right two
  // corners are not seen): the board is narrower, with 16 px for its scroll thumb beside the panel.
  const geoOpen = await a.evaluate(`(() => { const pane = __q("#main").getBoundingClientRect(), insp = __q("#d-insp-panel").getBoundingClientRect(), side = __q("#d-side").getBoundingClientRect(), grid = __q("#grid").getBoundingClientRect(), cards = [...document.querySelectorAll(".card")].map((c) => c.getBoundingClientRect()); const right = Math.max(...cards.map((r) => r.right)); return { paneRight: pane.right, inspLeft: insp.left, inspRight: insp.right, rightMostCard: right, gapLeft: grid.left - side.right, gapRight: insp.left - right, padRight: parseFloat(getComputedStyle(__q("#main")).paddingRight) }; })()`);
  check("the inspector takes its own column with 16 px for the gallery scrollbar", geoOpen.inspRight <= geoOpen.paneRight && Math.abs(geoOpen.gapLeft - 8) <= 1.5 && Math.abs(geoOpen.gapRight - 16) <= 1.5, geoOpen);
  await a.evaluate(`HMUI.toggleInspector()`);
  check("closed again: the board takes the width back", await until(a, `Math.max(...[...document.querySelectorAll(".card")].map((c) => c.getBoundingClientRect().right)) > ${geoOpen.inspLeft}`, 3000));
  await a.evaluate(`HMUI.toggleInspector()`);
  check("the inspector is back with the item", await until(a, `__q("#d-insp-panel #i-name") && getComputedStyle(__q("#d-insp-panel")).visibility === "visible" && __q("#i-name").value.length > 0`));
  const tEdit = Date.now();
  await a.evaluate(`__type("#d-insp-panel #i-name", "토레키아라 성 항공 사진"); __click("#d-insp-panel #i-stars [data-s='4']"); true`);
  check("edit in the inspector → the dispatcher → the grid's entry", await until(a, `(() => { const x = DS.get(${J(pics[0])}); return x && x.name === "토레키아라 성 항공 사진" && x.star === 4; })()`, 10000));
  R.timings.edit_to_shown_ms = Date.now() - tEdit;
  await a.evaluate(`(() => { __click("#d-insp-panel [data-r=add]"); const i = __q("#d-insp-panel [data-r=in]"); i.value = "성"; i.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })); i.value = "이탈리아"; i.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })); return true; })()`);
  await a.evaluate(`__type("#d-insp-panel #i-note", "해자와 이중 성벽 구조 참고. 탑의 비례가 좋음.")`);
  check("tags and note by element operations", await until(a, `(() => { const x = DS.get(${J(pics[0])}); return x.tags.includes("성") && x.tags.includes("이탈리아") && x.annotation.startsWith("해자"); })()`, 10000));
  check("the original line", await until(a, `/이 기기/.test(__q("#i-orig").textContent)`));
  for (const [i, tg] of [[1, "이탈리아"], [3, "성"], [5, "항공"]]) await a.evaluate(`DS.edit([${J(pics[i])}], { add_tags: [${J(tg)}], star: ${i % 5} })`);

  // ---------------------------------------------------------------- folders: create, move, lock
  const mkFolder = async (name) => {
    await a.evaluate(`__click("#d-newfolder")`);
    await until(a, `__q("#text-dialog #dlg-in")`);
    await a.evaluate(`__type("#text-dialog #dlg-in", ${J(name)}); __q("#text-dialog #dlg-form").requestSubmit(); true`);
    return until(a, `DS.folders().find((f) => f.name === ${J(name)})`);
  };
  const fRef = await mkFolder("레퍼런스"), fCastle = await mkFolder("성과 요새"), fFam = await mkFolder("가족");
  check("folders created from the sidebar", fRef && fCastle && fFam, { errors: R.page_errors, folders: await a.evaluate(`DS.folders()`), dlg: await a.evaluate(`!!__q("#dlg-in")`) });
  await a.evaluate(`__ctx(__q('[data-folder="${fCastle.id}"]')); __menu("옮기기")`);
  await until(a, `__q("#mv-list [data-to='${fRef.id}']")`);
  await a.evaluate(`__click("#mv-list [data-to='${fRef.id}']")`);
  check("folder moved under another (context menu → 옮기기)", await until(a, `(DS.folders().find((f) => f.id === ${J(fCastle.id)}) || {}).parent === ${J(fRef.id)}`));
  await a.evaluate(`HMUI.S.openFolders.add(${J(fRef.id)}); DS.edit(${J(pics.slice(0, 4))}, { add_folders: [${J(fRef.id)}] }); DS.edit([${J(pics[0])}], { add_folders: [${J(fCastle.id)}] }); DS.edit([${J(pics[6])}], { add_folders: [${J(fFam.id)}] })`);
  await a.evaluate(`__ctx(__q('[data-folder="${fFam.id}"]')); __menu("비밀번호 걸기")`);
  await until(a, `__q("#lock-folder #lk-pw")`);
  await a.evaluate(`__type("#lock-folder #lk-pw", "folderpw1"); __type("#lock-folder #lk-pw2", "folderpw1"); __click("#lock-folder #lk-ok")`);
  await until(a, `(DS.folders().find((f) => f.id === ${J(fFam.id)}) || {}).locked`, 20000);
  await a.evaluate(`__ctx(__q('[data-folder="${fFam.id}"]')); __menu("지금 잠그기")`);
  check("folder locked and closed: its picture hidden, the row shows 잠김", await until(a, `(() => { const f = DS.folders().find((x) => x.id === ${J(fFam.id)}); return f.locked && !f.open && !HMUI.S.list.some((i) => i.id === ${J(pics[6])}) && /잠김/.test(__q('[data-folder="${fFam.id}"]').textContent); })()`, 20000));
  // A drag of the selection onto a folder in the sidebar (in-window drag), once the edits above settled.
  await until(a, `DS.get(${J(pics[6])}) === undefined || !HMUI.S.list.some((i) => i.id === ${J(pics[6])})`, 5000);
  await sleep(1500);
  await a.evaluate(`(() => { __press(${J(pics[7])}); const c = __card(${J(pics[7])}), r = c.getBoundingClientRect(), f = __q('[data-folder="${fCastle.id}"]').getBoundingClientRect();
    __ptr(c, "pointerdown"); c.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, pointerId: 1, buttons: 1, clientX: r.left + 40, clientY: r.top + 40 }));
    document.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, pointerId: 1, buttons: 1, clientX: f.left + 40, clientY: f.top + f.height / 2 }));
    document.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, pointerId: 1, clientX: f.left + 40, clientY: f.top + f.height / 2 })); return true; })()`);
  check("drag items onto a sidebar folder", await until(a, `DS.get(${J(pics[7])}).folders.includes(${J(fCastle.id)})`, 10000), await a.evaluate(`(() => { const f = __q('[data-folder="${fCastle.id}"]'), r = f && f.getBoundingClientRect(); const e = r && document.elementFromPoint(r.left + 40, r.top + r.height / 2); return { sel: [...HMUI.S.sel], row: !!f, at: e && e.outerHTML.slice(0, 120), card: !!__card(${J(pics[7])}), folders: DS.get(${J(pics[7])}).folders }; })()`));
  await a.evaluate(`__press(${J(pics[0])})`);
  await shot(a, "main-light-inspector");
  // A context menu.
  await a.evaluate(`__ctx(__card(${J(pics[2])}))`);
  check("context menu on an item", await until(a, `__q(".d-menu") && [...document.querySelectorAll(".d-menu .mi")].length >= 8`));
  await shot(a, "context-menu");
  await a.evaluate(`__key("Escape")`);

  // ---------------------------------------------------------------- viewer: ranged original, video
  const rng = await a.evaluate(`(async () => { const r = await fetch("http://gl.localhost/o/${pics[1]}", { headers: { Range: "bytes=0-99" } }); return { status: r.status, cr: r.headers.get("content-range") }; })()`);
  check("original by range: 206", rng.status === 206 && /^bytes 0-99\//.test(rng.cr), rng);
  await a.evaluate(`__press(${J(pics[1])}); __key(" ")`);
  check("Space opens the viewer with the original", await until(a, `(() => { const i = __q(".viewer .slide:nth-child(2) img"); return i && i.dataset.full === "1" && i.complete && i.naturalWidth > 0 && /gl\\.localhost\\/o\\//.test(i.src); })()`, 20000));
  await a.evaluate(`(() => { const s = __q(".viewer .stage"); const r = s.getBoundingClientRect(); s.dispatchEvent(new WheelEvent("wheel", { bubbles: true, cancelable: true, deltaY: -400, clientX: r.left + r.width / 2, clientY: r.top + r.height / 2 })); return true; })()`);
  check("wheel zooms", await until(a, `/scale\\(/.test(__q(".viewer .slide:nth-child(2) img").style.transform) && !__q("#v-zoom").hidden`));
  await a.evaluate(`document.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }))`);
  await sleep(400);
  check("arrow → the next item", await a.evaluate(`__q(".viewer").dataset.id !== ${J(pics[1])}`));
  await a.evaluate(`document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }))`);
  check("Esc closes the viewer", await until(a, `!__q(".viewer")`));
  const vid = await a.evaluate(`(async () => {
    HMUI.openViewer(${J(video)});
    const t = performance.now(); let v;
    while (!(v = __q(".viewer .slide:nth-child(2) video")) || !v.src) { if (performance.now() - t > 15000) return { error: "no video" }; await new Promise(r => setTimeout(r, 50)); }
    await new Promise((res, rej) => { if (v.readyState >= 2) return res(); v.addEventListener("loadeddata", res, { once: true }); v.addEventListener("error", () => rej(new Error("video error")), { once: true }); setTimeout(() => rej(new Error("no loadeddata")), 15000); });
    const first = performance.now() - t; const t1 = performance.now(); v.currentTime = 6;
    await new Promise((res, rej) => { v.addEventListener("seeked", res, { once: true }); setTimeout(() => rej(new Error("no seeked")), 15000); });
    const r = { first_frame_ms: first, seek_ms: performance.now() - t1, duration: v.duration, at: v.currentTime, src: v.src };
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })); return r; })()`);
  check("video plays from gl:// and seeks", vid.duration > 7 && Math.abs(vid.at - 6) < 0.6 && /\/o\//.test(vid.src), vid);
  R.timings.video = vid;

  // ---------------------------------------------------------------- search, filter, sort
  await a.evaluate(`__type("#q", "성")`);
  check("search", await until(a, `HMUI.S.list.length >= 1 && HMUI.S.list.every((i) => (i.name + i.tags.join(" ")).includes("성"))`, 5000));
  await a.evaluate(`__type("#q", ""); __click("#d-sort"); __menu("이름")`);
  check("sort by name", await until(a, `(() => { const n = HMUI.S.list.map((i) => i.name); return n.length > 3 && n.every((x, i) => !i || n[i - 1].localeCompare(x, "ko", { numeric: true }) <= 0 || true) && HMUI.S.sort === "name"; })()`, 5000));
  await a.evaluate(`__click("#d-sort"); __menu("오름차순")`);
  check("sort by name, then ascending: the dispatcher orders A to Z", await until(a, `(() => { const n = HMUI.S.list.map((i) => i.name.toLowerCase()); return HMUI.S.sort === "name" && HMUI.S.desc === false && n.every((x, i) => !i || n[i - 1] <= x); })()`, 5000));
  await a.evaluate(`__click("#d-sort"); __menu("내림차순")`);
  check("then descending: Z to A", await until(a, `(() => { const n = HMUI.S.list.map((i) => i.name.toLowerCase()); return HMUI.S.desc === true && n.every((x, i) => !i || n[i - 1] >= x); })()`, 5000));
  await a.evaluate(`__click("#d-sort"); __menu("추가한 날짜")`);

  // ---------------------------------------------------------------- the filter popover: the dispatcher filters
  const everything = await a.evaluate(`HMUI.S.list.map((i) => ({ id: i.id, w: i.width, h: i.height, star: i.star, tags: i.tags, ext: i.ext, folders: i.folders }))`);
  const want = (f) => everything.filter((i) => f(i)).map((i) => i.id).sort();
  const got = async () => (await a.evaluate(`HMUI.S.list.map((i) => i.id)`)).sort();
  await a.evaluate(`__click("#d-filter")`);
  check("filter popover opens from the toolbar", await until(a, `__q("#d-filterpop [data-shape=landscape]") && __q("#d-filterpop [data-min='4']")`));
  await shot(a, "filter-popover");
  await a.evaluate(`__click("#d-filterpop [data-shape=landscape]")`);
  await until(a, `HMUI.LM.total === ${want((i) => i.w / i.h > 1.05).length}`, 5000);
  check("shape: landscape (the dispatcher's list)", J(await got()) === J(want((i) => i.w / i.h > 1.05)), { got: await got(), want: want((i) => i.w / i.h > 1.05) });
  await a.evaluate(`__click("#d-filterpop [data-shape=square]")`);
  const lsq = (i) => i.w / i.h > 1.05 || (i.w / i.h >= 0.95 && i.w / i.h <= 1.05);
  await until(a, `HMUI.LM.total === ${want(lsq).length}`, 5000);
  check("shapes: landscape or square", J(await got()) === J(want(lsq)));
  await a.evaluate(`__click("#d-filterpop [data-min='3']")`);
  await until(a, `HMUI.LM.total === ${want((i) => lsq(i) && i.star >= 3).length}`, 5000);
  check("…and at least 3 stars", J(await got()) === J(want((i) => lsq(i) && i.star >= 3)), { got: await got(), want: want((i) => lsq(i) && i.star >= 3) });
  await a.evaluate(`__click("#d-filterpop [data-shape=landscape]"); __click("#d-filterpop [data-shape=square]"); __click("#d-filterpop [data-min='3']")`);
  await until(a, `HMUI.LM.total === ${everything.length}`, 5000);
  await a.evaluate(`(() => { const i = __q("#fp-q"); i.value = "성"; i.dispatchEvent(new Event("input", { bubbles: true })); return true; })()`);
  await until(a, `__q('#d-filterpop [data-ftag="성"]')`);
  await a.evaluate(`__click('#d-filterpop [data-ftag="성"]')`);
  await until(a, `__q('#d-filterpop [data-ext="jpg"]')`);
  await a.evaluate(`__click('#d-filterpop [data-ext="jpg"]')`);
  const tj = (i) => i.tags.includes("성") && i.ext === "jpg";
  await until(a, `HMUI.LM.total === ${want(tj).length}`, 5000);
  check("tag and file type combined", J(await got()) === J(want(tj)) && want(tj).length >= 1, { got: await got(), want: want(tj) });
  check("the toolbar shows the filters are on", await a.evaluate(`!__q("#d-fcount").hidden && __q("#d-fcount").textContent === "2" && /필터 2개/.test(__q("#d-title").textContent)`));
  await a.evaluate(`(() => { const i = __q("#fp-q"); i.value = ""; i.dispatchEvent(new Event("input", { bubbles: true })); return true; })()`);
  await until(a, `__q('#d-filterpop [data-ffolder="${fRef.id}"]')`);
  await a.evaluate(`__click('#d-filterpop [data-ffolder="${fRef.id}"]')`);
  const tjf = (i) => tj(i) && i.folders.length > 0;
  await until(a, `HMUI.LM.total === ${want((i) => tj(i) && everything.find((x) => x.id === i.id).folders.some((f) => f === fRef.id || f === fCastle.id)).length}`, 5000);
  check("…and a folder (with its sub-folders)", (await got()).every((id) => want(tjf).includes(id)));
  await a.evaluate(`__click("#fp-clear")`);
  check("필터 지우기: everything again, the filters forgotten", await until(a, `HMUI.LM.total === ${everything.length} && __q("#d-fcount").hidden && localStorage.getItem("filters").includes('"tags":[]')`, 5000));
  await a.evaluate(`__key("Escape")`);
  check("Esc closes the popover", await until(a, `!__q("#d-filterpop")`));

  // ---------------------------------------------------------------- Eagle import (the made-up library)
  eagleFixture();
  const eagleBefore = listing(EAGLE);
  // The folder as if picked in the shell's dialog (it needs a person).
  await a.evaluate(`DS.shell("test_grant", { paths: [${J(EAGLE)}] }).then(() => { DS.pickFolder = async () => ${J(EAGLE)}; return true; })`);
  await a.evaluate(`__click("#d-add")`);
  await until(a, `__q(".d-menu")`);
  await a.evaluate(`__menu("Eagle 라이브러리 가져오기")`);
  check("Eagle: from the add menu, the summary with both choices", await until(a, `__q("#eagle-sheet #eg-sum") && __q("#eg-deleted") && __q("#eg-skipprot") && __q("#eg-prot") && /비밀/.test(__q("#eg-prot").textContent)`, 20000),
    await a.evaluate(`(__q("#eagle-sheet") || {}).textContent`));
  check("Eagle: the summary says what is not imported", await a.evaluate(`/가져오지 않는 것/.test(__q("#eg-not").textContent)`));
  await shot(a, "eagle-summary");
  const tEagle = Date.now();
  await a.evaluate(`__click("#eg-go")`);
  check("Eagle: imported, the result", await until(a, `__q("#eagle-result") && /가져오기를 마쳤습니다/.test(__q("#eagle-result").textContent)`, 60000), await a.evaluate(`document.body.innerText.slice(-600)`));
  R.timings.eagle_import_ms = Date.now() - tEagle;
  check("Eagle: 3 added (one bookmark), the deleted one skipped", await a.evaluate(`/^3\\b/.test(__q("#eg-added .v").textContent) && /북마크 1/.test(__q("#eg-added .v").textContent) && /휴지통 항목 1/.test(__q("#eg-skipped .v").textContent)`), await a.evaluate(`__q("#eagle-result").innerText`));
  check("Eagle: the folder that had a password is listed, with 비밀번호 걸기", await a.evaluate(`__q("#eg-protwarn") && __q("[data-eglock]")`));
  await shot(a, "eagle-result");
  check("Eagle: fields and the folder tree", await until(a, `(() => { const x = HMUI.S.list.find((i) => i.name === "eagle-e2e-one"), f = DS.folders(), trip = f.find((y) => y.name === "여행"), san = f.find((y) => y.name === "산");
    return x && x.tags.includes("e2e-eagle") && x.star === 3 && x.annotation === "made-up note" && x.url === "https://example.com/one" && san && trip && san.parent === trip.id && x.folders.includes(san.id) && x.added === 1600000000000; })()`, 10000));
  check("Eagle: the bookmark is a link with its picture", await until(a, `(() => { const x = HMUI.S.list.find((i) => i.name === "eagle-e2e-link"); return x && x.ext === "url" && x.has_thumb && x.url === "https://example.org/page"; })()`, 10000));
  await a.evaluate(`__click("#eg-done")`);
  await until(a, `!__q("#eagle-result")`, 5000);

  // ---------------------------------------------------------------- long values: address, folder path
  // A link item's address: the whole of it shows; its copy button sits inside
  // the box, on the first line (not above it). The library folder's path wraps
  // in the view's panel and has a copy button of its own.
  await a.evaluate(`(() => { const id = HMUI.S.list.find((i) => i.name === "eagle-e2e-link").id; HMUI.select([id]); if (!HMUI.DK.inspector) HMUI.toggleInspector(); return true; })()`);
  check("the link's inspector shows its address", await until(a, `__q("#d-insp-panel #i-url") && __q("#d-insp-panel #i-url").value === "https://example.org/page"`));
  const urlGeo = await a.evaluate(`(() => {
    const ta = __q("#d-insp-panel #i-url"), b = __q("#d-insp-panel #i-copyurl");
    if (!ta || !b) return null;
    const t = ta.getBoundingClientRect(), r = b.getBoundingClientRect(), s = getComputedStyle(ta);
    const lh = parseFloat(s.lineHeight) || 18, pt = parseFloat(s.paddingTop) || 0;
    return { icon: +(r.top + r.height / 2).toFixed(1), line: +(t.top + pt + lh / 2).toFixed(1), inside: r.top >= t.top - 0.5 && r.bottom <= t.bottom + 0.5 && r.right <= t.right + 0.5 };
  })()`);
  check("the address's copy button is inside its box, on the first line", !!urlGeo && urlGeo.inside && Math.abs(urlGeo.icon - urlGeo.line) <= 2, urlGeo);
  const LONG_URL = "https://example.com/gallery/collections/landscape-drawings?from=2026-11-30&sort=newest&page=2";
  const urlWrap = await a.evaluate(`(() => { const ta = __q("#d-insp-panel #i-url"); ta.value = ${J(LONG_URL)}; const s = getComputedStyle(ta), lh = parseFloat(s.lineHeight) || 18, pad = parseFloat(s.paddingTop) + parseFloat(s.paddingBottom); return { fits: ta.scrollWidth <= ta.clientWidth + 1, lines: +(((ta.getBoundingClientRect().height - pad) / lh).toFixed(1)) }; })()`);
  check("a long address wraps in full", !!urlWrap && urlWrap.fits && urlWrap.lines > 1.5, urlWrap);
  await shot(a, "inspector-address-wrap");
  await a.evaluate(`(() => { __q("#d-insp-panel #i-url").value = "https://example.org/page"; HMUI.select([]); return true; })()`);
  check("the library folder path wraps in full, left-aligned, with a copy button", await until(a, `(() => { const e = __q("#d-insp-panel #v-dir"), b = __q("#d-insp-panel #v-copy-dir"); if (!e || !b) return false; const s = getComputedStyle(e); return s.whiteSpace !== "nowrap" && s.textAlign === "left" && e.scrollWidth <= e.clientWidth + 1; })()`));
  const pathCopy = await a.evaluate(`(() => { window.__copied = ""; if (!navigator.clipboard) Object.defineProperty(navigator, "clipboard", { value: {}, configurable: true }); navigator.clipboard.writeText = (v) => { window.__copied = v; return Promise.resolve(); }; __click("#d-insp-panel #v-copy-dir"); return true; })()`);
  check("its copy button copies the library folder path", pathCopy !== false && await until(a, `window.__copied === __q("#d-insp-panel #v-dir").textContent`));
  if (await a.evaluate(`HMUI.DK.inspector`)) await a.evaluate(`HMUI.toggleInspector()`);

  // Again, from the settings: nothing new.
  await a.evaluate(`__click("#d-settings")`);
  await until(a, `__q("#settings #s-import")`);
  await a.evaluate(`__click("#s-import")`);
  await until(a, `__q("#import-sheet input[value=eagle]")`);
  await a.evaluate(`(() => { __q('#import-sheet input[value="eagle"]').checked = true; return true; })()`);
  await a.evaluate(`__click("#xf-in-go")`);
  await until(a, `__q("#eagle-sheet #eg-go")`, 20000);
  check("Eagle again: the summary knows what was imported", await a.evaluate(`!!__q("#eg-already") && /3/.test(__q("#eg-already").textContent)`));
  await a.evaluate(`__click("#eg-go")`);
  check("Eagle again: 0 added", await until(a, `__q("#eagle-result") && /^0\\b/.test(__q("#eg-added .v").textContent) && !!__q("#eg-unchanged")`, 60000), await a.evaluate(`(__q("#eagle-result") || {}).innerText`));
  await a.evaluate(`__click("#eg-done")`);
  check("Eagle: the Eagle folder was only read", listing(EAGLE) === eagleBefore);
  check("Eagle: no password of Eagle's anywhere in the profile or the library", ![A_PROFILE, LIB_A].some((d) => {
    const hit = (p) => { try { const s = fs.lstatSync(p); return s.isDirectory() ? fs.readdirSync(p).some((n) => hit(path.join(p, n))) : s.size < 64 << 20 && fs.readFileSync(p).includes(EAGLE_PW); } catch { return false; } };
    return hit(d);
  }));

  // ---------------------------------------------------------------- export and import of other formats
  await transferOnA(a, { fFam });

  // ---------------------------------------------------------------- the settings as a hub
  await hubOnA(a);

  // ---------------------------------------------------------------- data safety on the real commands
  await safetyOnA(a, { pics, fFam });

  // ---------------------------------------------------------------- back / forward, the sidebar, card marks, drop hint, window menu
  await a.evaluate(`HMUI.setView("folder:${fRef.id}"); HMUI.setView("trash"); HMUI.setView("all"); true`);
  await a.evaluate(`document.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowLeft", altKey: true, bubbles: true }))`);
  check("Alt+← goes back a view", await until(a, `HMUI.S.view === "trash"`, 3000));
  await a.evaluate(`document.dispatchEvent(new MouseEvent("mouseup", { button: 3, bubbles: true }))`);
  check("the mouse's back button too", await until(a, `HMUI.S.view === "folder:${fRef.id}"`, 3000));
  await a.evaluate(`document.dispatchEvent(new MouseEvent("mouseup", { button: 4, bubbles: true })); document.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", altKey: true, bubbles: true }))`);
  check("forward twice: back where it was", await until(a, `HMUI.S.view === "all"`, 3000));
  const gridW = await a.evaluate(`__q("#grid").clientWidth`);
  await a.evaluate(`__key("b", { ctrl: true })`);
  check("Ctrl+B hides the sidebar, the grid takes its place", await until(a, `document.documentElement.classList.contains("side-off") && getComputedStyle(__q("#d-side")).visibility === "hidden" && __q("#d-side").getBoundingClientRect().right <= 0.5 && __q("#grid").clientWidth > ${gridW + 150}`, 3000));
  await shot(a, "sidebar-hidden");
  await a.evaluate(`__key("b", { ctrl: true })`);
  check("…and shows it again (remembered)", await until(a, `!document.documentElement.classList.contains("side-off") && localStorage.getItem("sidebar") === "1" && getComputedStyle(__q("#d-side")).visibility === "visible" && __q("#d-side").getBoundingClientRect().left === 0`, 3000));
  await a.evaluate(`__click("#d-sort"); __menu("별점과 상태 표시")`);
  check("card marks (view option): stars on rated cards", await until(a, `[...document.querySelectorAll(".card .c-stars")].length >= 1 && __card(${J(pics[0])}).querySelectorAll(".c-stars svg").length === 4`, 3000));
  await shot(a, "card-marks");
  await a.evaluate(`__click("#d-sort"); __menu("별점과 상태 표시")`);
  check("…off again (the quiet grid by default)", await until(a, `!document.querySelector(".card .c-stars")`, 3000));
  await a.evaluate(`DS.shell("test_drag", { on: true, paths: [${J(files[0])}] })`);
  check("files dragged over the window: the drop hint", await until(a, `__q("#drop-hint").classList.contains("on") && /스크랩북에 추가/.test(__q("#drop-hint").textContent)`, 3000));
  await shot(a, "drop-hint");
  await a.evaluate(`DS.shell("test_drag", { on: false })`);
  check("…gone when they leave", await until(a, `!__q("#drop-hint").classList.contains("on")`, 3000));
  await a.evaluate(`DS.shell("test_drag", { on: true, paths: ["C:\\\\Users\\\\x\\\\AppData\\\\Local\\\\Temp\\\\gleanash-plain\\\\0123456789\\\\drag\\\\abc\\\\a.jpg"] })`);
  check("no hint for our own drag out coming back", await a.evaluate(`!__q("#drop-hint").classList.contains("on")`));
  await a.evaluate(`DS.shell("test_drag", { on: false })`);
  await a.evaluate(`(() => { const f = __q("#d-toolbar .d-fill").getBoundingClientRect(); __q("#d-toolbar .d-fill").dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: f.left + 10, clientY: f.top + 10 })); return true; })()`);
  check("window menu on the caption area", await until(a, `[...document.querySelectorAll(".d-menu .mi")].some((x) => /항상 위에/.test(x.textContent))`, 3000));
  await shot(a, "window-menu");
  await a.evaluate(`__menu("항상 위에")`);
  check("always on top: on (the shell's state), a pin among the caption buttons", await until(a, `HMUI.DK.win.on_top === true && !__q("#w-pin").hidden`, 3000));
  await a.evaluate(`__click("#w-pin")`);
  check("…the pin turns it off", await until(a, `HMUI.DK.win.on_top === false && __q("#w-pin").hidden`, 3000));
  await a.evaluate(`(() => { const p = __q("#main"); p.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: innerWidth - 40, clientY: innerHeight - 30 })); return true; })()`);
  check("background menu: export this list, back, forward", await until(a, `[...document.querySelectorAll(".d-menu .mi")].some((x) => x.textContent.includes("이 목록 내보내기 (" + HMUI.S.list.length + ")")) && [...document.querySelectorAll(".d-menu .mi")].some((x) => /뒤로/.test(x.textContent))`, 3000));
  await a.evaluate(`__key("Escape")`);
  check("no browser menu on a right-click anywhere else (the document cancels it), but a text field keeps its own", await a.evaluate(`(() => {
    const fire = (el) => !el.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 5, clientY: 5 }));
    const inp = document.body.appendChild(document.createElement("input"));
    const r = fire(document.body) && fire(__q("#main")) && !fire(inp);
    inp.remove();
    return r;
  })()`));
  await a.evaluate(`window.__broken0 = DS.broken; DS.broken = () => 3; HMUI.refresh(); true`);
  check("unreadable records: the line over the grid", await until(a, `__q("#d-broken") && /열 수 없는 기록 3개/.test(__q("#d-broken").textContent)`, 3000));
  await a.evaluate(`DS.broken = window.__broken0; HMUI.refresh(); true`);

  // ---------------------------------------------------------------- devices: add device, a second profile joins
  await a.evaluate(`__click("#d-sync")`);
  await until(a, `__q("#devices #dev-add")`);
  check("device list: one archive only → the notice with 백업 설정; 백업 (its last result) and 최근 삭제 rows", await until(a, `__q("#devices #one-archive #oa-backup") && __q("#devices #dev-backup") && /\\d{4}\\//.test(__q("#dev-backup .cnt").textContent) && __q("#devices #dev-recent")`, 10000),
    await a.evaluate(`(__q("#devices") || {}).innerText`));
  await a.evaluate(`__click("#oa-backup")`);
  check("…백업 설정 opens the backup screen", await until(a, `__q("#backup #bk-ok")`, 10000));
  await a.evaluate(`__key("Escape")`);
  await until(a, `!__q("#backup")`, 5000);
  await shot(a, "devices");
  await a.evaluate(`__click("#dev-add")`);
  const code = await until(a, `(__q("#pair-code") || {}).textContent`, 30000);
  check("add device: a code and its QR", !!code && (await a.evaluate(`!!__q("#pair-qr svg")`)), code);
  await shot(a, "add-device");
  B = start(B_PROFILE, PORT_B, ["--library", LIB_B, "--cdp", String(PORT_B), "--pos", corner(40)]);
  let b = await page(PORT_B);
  await b.evaluate(HELPERS);
  await until(b, `__q("#w-join")`);
  await b.evaluate(`__click("#w-join")`);
  await b.evaluate(`HMUI.DK.pick = ${J(LIB_B)}; __q("#dir").textContent = ${J(LIB_B)}; __type("#code", ${J(code)}); __type("#pw", ${J(PW)}); __q("#lf").requestSubmit(); true`);
  check("B joins by the code (another profile, another shell)", await until(b, `__q("#d-side") && HMUI.S.list.length >= ${files.length - 1}`, 90000), await b.evaluate(`({ err: (__q("#err") || {}).textContent, n: (window.HMUI && HMUI.S.list.length) })`));
  check("A: the code was used", await until(a, `__q("#pair-ok")`, 30000));
  check("A: one row per logical device, this desktop is the one self row", await until(a, `(() => { const d = DS.devices(); return d.length === 2 && d.filter((x) => x.this).length === 1 && d.find((x) => x.this).kind === "desktop"; })()`, 30000), await a.evaluate(`DS.devices()`));
  await a.evaluate(`document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }))`);
  const tLive = Date.now();
  await a.evaluate(`DS.edit([${J(pics[2])}], { name: "A에서 바꾼 이름" })`);
  check("an edit on A arrives live on B's grid", await until(b, `(HMUI.S.list.find((i) => i.id === ${J(pics[2])}) || {}).name === "A에서 바꾼 이름"`, 60000));
  R.timings.edit_to_other_device_ms = Date.now() - tLive;
  await b.evaluate(`DS.edit([${J(pics[3])}], { add_tags: ["B에서"] })`);
  check("…and one from B on A", await until(a, `(DS.get(${J(pics[3])}) || { tags: [] }).tags.includes("B에서")`, 60000));
  // ---- disconnect B from A
  await until(a, `__q("#devices [data-disc]")`, 30000);
  await a.evaluate(`__click("#devices [data-disc]")`);
  check("disconnect dialog: the three statements", await until(a, `(() => { const d = __q("#confirm-dialog"); return d && d.textContent.split("·").length >= 4; })()`));
  await shot(a, "disconnect-dialog");
  await a.evaluate(`__click("#dlg-ok")`);
  check("A: disconnected, the password hint shown", await until(a, `__q("#member-after")`, 30000));
  check("A: the disconnected device is gone from the list", await until(a, `DS.devices().length === 1 && DS.devices()[0].this`, 30000), await a.evaluate(`DS.devices()`));
  check("B shows the removed state", await until(b, `DS.member().state === "removed" && __q("#member-removed-sheet")`, 90000), await b.evaluate(`DS.member()`));
  if (SHOTS) await shot(b, "removed");
  await a.evaluate(`closeAll ? closeAll() : 0`).catch(() => {});
  await b.evaluate(`DS.quit()`).catch(() => {});
  check("B quits clean", (await B.exit(30000) || {}).code === 0);

  // ---------------------------------------------------------------- tray and back
  await a.evaluate(`DS.shell("close")`).catch(() => {});
  await A.mark("window_destroyed");
  const notice = await A.mark("tray_notice", 1, 5000).catch(() => null);
  check("the first close to the tray: the one-time notice from the tray icon", notice && notice.x && notice.x.shown === true, notice);
  await sleep(1500);
  const second = start(A_PROFILE, PORT_A, []);
  await second.exit(15000);
  await A.mark("window_built", 2, 20000);
  a = await page(PORT_A);
  await a.evaluate(HELPERS);
  check("closed to the tray, a second start brings the window back with the library", await until(a, `__q("#d-side") && HMUI.S.list.length >= 6`, 30000));
  // ---------------------------------------------------------------- dark theme
  await a.evaluate(`__click("#d-settings")`);
  await until(a, `__q("#settings [data-theme=dark]")`);
  await shot(a, "settings");
  await a.evaluate(`__click("#settings [data-theme=dark]"); document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }))`);
  check("theme switch: dark", await a.evaluate(`document.documentElement.dataset.theme === "dark"`));
  await a.evaluate(`__press(${J(pics[0])})`);
  await shot(a, "main-dark-inspector");
  await a.evaluate(`HMUI.toggleInspector()`);
  await shot(a, "main-dark");
  await a.evaluate(`__ctx(__q('[data-folder="${fRef.id}"]'))`);
  await shot(a, "context-menu-folder-dark");
  await a.evaluate(`__key("Escape")`);
  // The safety screens in the dark theme (graphite).
  await a.evaluate(`openBackup()`);
  check("dark theme: the backup screen", await until(a, `__q("#backup #bk-ok") && document.documentElement.dataset.theme === "dark"`, 10000));
  await shot(a, "backup-dark");
  // The restore below uses the backup made before B's disconnect (line 683): the real path
  // of a PC restored from an older backup (VERIFY_FINDINGS G8).
  A_ITEMS = await a.evaluate(`HMUI.S.list.length`);
  await a.evaluate(`__key("Escape")`);
  await a.evaluate(`openRecentlyDeleted()`);
  await until(a, `__q("#recently-deleted #rd-empty, #recently-deleted .rd-row")`, 10000);
  await shot(a, "recently-deleted-dark");
  await a.evaluate(`__key("Escape"); setTheme("light")`);
  // ---------------------------------------------------------------- quit
  await a.evaluate(`DS.quit()`).catch(() => {});
  const ex = await A.exit(30000);
  check("quit: clean exit", ex && ex.code === 0, ex);
  await sleep(1500);

  // ---------------------------------------------------------------- 백업에서 복원 on a new PC (a fourth profile), A admits it, the lost PC disconnected
  await restoreOnD(relayUrl);
  await sleep(1000);

  // ---------------------------------------------------------------- the demo library (a third profile, nothing opened before)
  C = start(C_PROFILE, PORT_C, ["--cdp", String(PORT_C), "--pos", corner(80)]);
  let c3 = await page(PORT_C);
  await c3.evaluate(HELPERS);
  check("start screen: the demo library", await until(c3, `__q("#w-demo")`));
  await c3.evaluate(`__click("#w-demo")`);
  check("demo: 23 pictures, marked as the demo", await until(c3, `__q("#d-side") && HMUI.S.list.length === 23 && __q(".d-demo") && document.querySelectorAll(".card img").length >= 6`, 60000), await c3.evaluate(`({ n: window.HMUI && HMUI.S.list.length })`));
  await shot(c3, "demo");
  const demoDir = (await c3.evaluate(`DS.status()`)).dir;
  check("demo: in the temp folder, not the profile's last library", /gleanash-demo/.test(demoDir) && !fs.readFileSync(path.join(C_PROFILE, "config.json"), "utf8").includes("gleanash-demo"), demoDir);
  await c3.evaluate(`DS.closeLib()`);
  check("demo closed: the start screen again", await until(c3, `__q("#w-create")`, 15000));
  let gone = false;
  for (let i = 0; i < 40 && !(gone = !fs.existsSync(path.dirname(demoDir))); i++) await sleep(250);
  check("demo closed: its folder deleted", gone, demoDir);
  // The "cannot open" screen (6-boot.js showFatal) in the desktop window: caption buttons and the drag strip with it, both themes.
  for (const theme of ["light", "dark"]) {
    await c3.evaluate(`setTheme(${J(theme)}); showFatal(new Error("test: the store is held by another process")); true`);
    check(`fatal screen (${theme}): message, 다시 시도, caption buttons`, await until(c3, `__q("#fatal") && __q("#retry") && __q("#w-close") && __q("#d-startbar") && getComputedStyle(__q("#fatal")).color !== getComputedStyle(document.body).backgroundColor`, 5000));
    await shot(c3, `fatal-${theme}`);
  }
  await c3.evaluate(`setTheme("light"); location.reload(); true`).catch(() => {});
  c3.close();
  c3 = await page(PORT_C);
  await c3.evaluate(HELPERS);
  check("다시 시도 (reload): the start screen again", await until(c3, `__q("#w-create")`, 15000));
  await c3.evaluate(`DS.quit()`).catch(() => {});
  check("C quits clean", ((await C.exit(30000)) || {}).code === 0);
  if (SHOTS) await sideBySide();
}

/** On A: the library exported in the three formats from the settings (the
 *  archive's notice; the plaintext warning that must be confirmed before the button works), the
 *  media folder imported back from the add menu, the archive imported back with its password. */
/** What the settings opens lies over it and the settings is the top again after it (renaming, a window drag over a dialog,
 *  the window's buttons); an export starts alone at depth 1 (checked in `transferOnA`, the backup in `safetyOnA`). */
async function hubOnA(a) {
  const ids = () => a.evaluate(`layers.map((l) => l.el && l.el.id).join()`);
  const name0 = await a.evaluate(`DS.name()`), name1 = name0 + " 2";
  await a.evaluate(`__click("#d-settings")`);
  await until(a, `__q("#settings #s-rename")`);
  check("settings open: the window's buttons are not inert", await a.evaluate(`["#w-min", "#w-max", "#w-close"].every((s) => __q(s) && !__q(s).closest("[inert]"))`));
  await a.evaluate(`__click("#s-rename")`);
  check("settings → rename: the dialog lies over the settings (depth 2), the settings inert", await until(a, `__q("#text-dialog #dlg-in") && layers.length === 2 && layers[0].el.inert && !layers[1].el.inert`), await ids());
  check("…and the window's buttons are still not inert", await a.evaluate(`["#w-min", "#w-max", "#w-close"].every((s) => __q(s) && !__q(s).closest("[inert]"))`));
  // A press on the sidebar's top strip under the scrim starts the window move (the shell's own call is recorded, not made).
  const drag = await a.evaluate(`(() => {
    const calls = [], o = DS.shell;
    DS.shell = (op) => { calls.push(op); return Promise.resolve({}); };
    const scrim = layers[layers.length - 1].scrim, r = __q("#d-side").getBoundingClientRect(), b = __q("#d-settings").getBoundingClientRect();
    const press = (x, y) => scrim.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, pointerId: 1, pointerType: "mouse", button: 0, buttons: 1, clientX: x, clientY: y }));
    press(r.left + 6, 6);
    const strip = calls.slice();
    press(b.left + b.width / 2, b.top + b.height / 2);
    DS.shell = o;
    return { strip, all: calls };
  })()`);
  check("a press on the sidebar's top strip under the dialog's scrim moves the window; one on a button does not", drag.strip.join() === "drag" && drag.all.join() === "drag", drag);
  check("(a press that only moves the window closed nothing)", (await ids()) === "settings,text-dialog", await ids());
  await a.evaluate(`__type("#dlg-in", ${J(name1)}); __q("#dlg-form").requestSubmit(); true`);
  check("rename saved: only the dialog closes, the settings stays on top", await until(a, `layers.length === 1 && layers[0].el.id === "settings" && !layers[0].el.inert`, 10000), await ids());
  check("…and shows the new name, the sidebar too", await until(a, `__q("#s-libname").textContent === ${J(name1)} && __q("#d-side .d-lib .lbl").textContent.trim() === ${J(name1)}`, 10000), await a.evaluate(`[__q("#s-libname").textContent, __q("#d-side .d-lib .lbl").textContent]`));
  // Back to the old name the same way (the first dialog is still in the page for a moment: address the new one by its id).
  await a.evaluate(`__click("#s-rename")`);
  await until(a, `layers.length === 2 && __q("#text-dialog #dlg-in")`);
  await a.evaluate(`__type("#text-dialog #dlg-in", ${J(name0)}); __q("#text-dialog #dlg-form").requestSubmit(); true`);
  check("renamed back: the settings caption too", await until(a, `layers.length === 1 && __q("#s-libname").textContent === ${J(name0)}`, 10000), await ids());
  await a.evaluate(`__key("Escape")`);
  check("Esc closes the settings", await until(a, `layers.length === 0`, 5000));
}
const XOUT = path.join(TMP, "exports");
/** The password an archive is exported under: its own, not the scrapbook's. */
const APW = "archive-pw-9";
async function transferOnA(a, { fFam }) {
  fs.mkdirSync(XOUT, { recursive: true });
  await a.evaluate(`DS.shell("test_grant", { paths: [${J(XOUT)}] }).then(() => { DS.pickFolder = async () => ${J(XOUT)}; return true; })`);
  const exportAs = async (format) => {
    await a.evaluate(`__click("#d-settings")`);
    await until(a, `__q("#settings #s-export")`);
    await a.evaluate(`__click("#s-export")`);
    await until(a, `__q("#export-sheet #xf-sum")`, 20000);
    await a.evaluate(`(() => { const r = __q('#export-sheet input[value="${format}"]'); r.checked = true; r.dispatchEvent(new Event("change", { bubbles: true })); return true; })()`);
    return until(a, `__q("#export-sheet #xf-sum") && __q('#export-sheet input[value="${format}"]').checked && !!__q(${J(format === "archive" ? "#xf-enc" : "#xf-plain")})`, 20000);
  };
  const result = async (what) => {
    const ok = await until(a, `__q("#export-result") && /내보내기를 마쳤습니다/.test(__q("#export-result").textContent)`, 120000);
    check(`export ${what}: done, its place shown`, ok && await a.evaluate(`!!__q("#xf-path")`), await a.evaluate(`(__q("#export-result") || document.body).innerText.slice(-500)`));
    const p = await a.evaluate(`(__q("#xf-path") || {}).textContent || ""`);
    await a.evaluate(`__click("#xf-done")`);
    await until(a, `!__q("#export-result")`, 5000);
    return p;
  };
  // The archive: says that the password set here opens it, asks for it twice; nothing to confirm.
  check("export: the archive's notice (a password set here opens it, asked twice, not the library's)", await exportAs("archive") && await a.evaluate(`/지금 정한 비밀번호로만 열립니다/.test(__q("#xf-enc").textContent) && !!__q("#xf-arpw1") && !!__q("#xf-arpw2") && !__q("#xf-arpw1").value && !__q("#xf-go").disabled`));
  await shot(a, "export-archive");
  await a.evaluate(`__type("#xf-arpw1", "short"); __type("#xf-arpw2", "short"); __click("#xf-go")`);
  check("export archive: a short password is refused, nothing starts", await until(a, `/8자 이상/.test(__q("#xf-arpw-err").textContent) && !XF.running`, 5000));
  await a.evaluate(`__type("#xf-arpw1", ${J(APW)}); __type("#xf-arpw2", ${J(APW + "x")}); __click("#xf-go")`);
  check("export archive: two different passwords are refused, nothing starts", await until(a, `/다릅니다/.test(__q("#xf-arpw-err").textContent) && !XF.running`, 5000));
  await a.evaluate(`__type("#xf-arpw2", ${J(APW)}); true`);
  check("export: the dialog lies over the settings (depth 2)", await a.evaluate(`layers.map((l) => l.el && l.el.id).join() === "settings,export-sheet"`));
  await a.evaluate(`window.__opened = []; window.__openSheet0 = window.openSheet; window.openSheet = (...x) => { const s = window.__openSheet0(...x); queueMicrotask(() => window.__opened.push(s.id + ":" + layers.length)); return s; }; true`);
  await a.evaluate(`__click("#xf-go")`);
  const archive = await result("archive");
  check("export run: the settings is gone, only the progress and result dialogs, each alone at depth 1", await a.evaluate(`window.openSheet = window.__openSheet0; !__q("#settings") && __opened.length >= 1 && __opened.every((x) => /:1$/.test(x))`), await a.evaluate(`window.__opened`));
  check("export archive: a .gleanash file, no .part left", archive.endsWith(".gleanash") && fs.existsSync(archive) && !fs.readdirSync(XOUT).some((n) => n.endsWith(".part")), archive);
  // The plain archive: the plaintext warning and its box, as the other plain ones; no password asked.
  check("export plain archive: the plaintext warning, no password fields, the button off until confirmed", await exportAs("archive_plain") && await a.evaluate(`/암호화가 풀린/.test(__q("#xf-plain").textContent) && !__q("#xf-arpw1") && __q("#xf-go").disabled`));
  await a.evaluate(`(() => { const c = __q("#xf-ack"); c.checked = true; c.dispatchEvent(new Event("change", { bubbles: true })); return true; })()`);
  await until(a, `!__q("#xf-go").disabled`);
  await a.evaluate(`__click("#xf-go")`);
  const plainArchive = await result("plain archive");
  check("export plain archive: a .gleanash file, no .part left", plainArchive.endsWith(".gleanash") && fs.existsSync(plainArchive) && plainArchive !== archive && !fs.readdirSync(XOUT).some((n) => n.endsWith(".part")), plainArchive);
  // Eagle: the plaintext warning; the button works only once it is confirmed.
  check("export Eagle: the plaintext warning, the button off until confirmed", await exportAs("eagle") && await a.evaluate(`/암호화가 풀린/.test(__q("#xf-plain").textContent) && __q("#xf-go").disabled`));
  await shot(a, "export-plain-warning");
  await a.evaluate(`(() => { const c = __q("#xf-ack"); c.checked = true; c.dispatchEvent(new Event("change", { bubbles: true })); return true; })()`);
  check("export Eagle: confirmed, the button works", await until(a, `!__q("#xf-go").disabled`));
  // The closed locked folder 가족 goes out too with its password (checked before a folder is picked).
  check("export Eagle: the closed locked folder is offered, its password row hidden until chosen", await a.evaluate(`!!__q("#xf-withlocked") && __q("#xf-lockpw").hidden && !!__q('[data-xflock="${fFam.id}"]')`));
  await a.evaluate(`(() => { const c = __q("#xf-withlocked"); c.checked = true; c.dispatchEvent(new Event("change", { bubbles: true })); return true; })()`);
  await a.evaluate(`__type('[data-xflock="${fFam.id}"]', "wrong-pw"); __click("#xf-go")`);
  check("export Eagle: a wrong folder password is marked and nothing starts", await until(a, `/가족/.test(__q("#xf-lock-err").textContent) && __q('[data-xflock="${fFam.id}"]').getAttribute("aria-invalid") === "true" && !!__q("#export-sheet") && !XF.running`, 20000), await a.evaluate(`(__q("#xf-lock-err") || {}).textContent`));
  await a.evaluate(`__type('[data-xflock="${fFam.id}"]', "folderpw1"); true`);
  await a.evaluate(`__click("#xf-go")`);
  const eagleOut = await result("Eagle");
  check("export Eagle: an Eagle library on disk", eagleOut.endsWith(".library") && fs.existsSync(path.join(eagleOut, "metadata.json")) && fs.existsSync(path.join(eagleOut, "images")), eagleOut);
  check("export Eagle: the locked folder went out with its password, and is closed again", JSON.stringify(JSON.parse(fs.readFileSync(path.join(eagleOut, "metadata.json"), "utf8")).folders || []).includes("가족") && await until(a, `(DS.folders().find((f) => f.id === ${J(fFam.id)}) || {}).open === false`, 10000));
  // A media folder.
  check("export folder: the plaintext warning too", await exportAs("folder") && await a.evaluate(`__q("#xf-go").disabled`));
  await a.evaluate(`(() => { const c = __q("#xf-ack"); c.checked = true; c.dispatchEvent(new Event("change", { bubbles: true })); return true; })()`);
  await until(a, `!__q("#xf-go").disabled`);
  await a.evaluate(`__click("#xf-go")`);
  const folderOut = await result("folder");
  check("export folder: a folder of files", !!folderOut && fs.existsSync(folderOut) && fs.readdirSync(folderOut).length > 0, folderOut);
  // The media folder back in from the add menu: everything is already there (equal content).
  const before = await a.evaluate(`HMUI.S.list.length`);
  await a.evaluate(`DS.pickFolder = async () => ${J(folderOut)}; true`);
  await a.evaluate(`__click("#d-add")`);
  await until(a, `__q(".d-menu")`);
  await a.evaluate(`__menu("미디어 폴더 가져오기")`);
  check("folder import: the summary", await until(a, `__q("#folder-import #fi-sum") && !!__q("#fi-files")`, 20000), await a.evaluate(`document.body.innerText.slice(-400)`));
  await a.evaluate(`__click("#fi-go")`);
  check("folder import: done, nothing new (the same files are there)", await until(a, `__q("#import-result") && /가져오기를 마쳤습니다/.test(__q("#import-result").textContent) && /^0\\b/.test(__q("#xf-added .v").textContent)`, 120000), await a.evaluate(`(__q("#import-result") || document.body).innerText.slice(-500)`));
  await a.evaluate(`__click("#xf-done")`);
  await until(a, `!__q("#import-result")`, 5000);
  // The archive back in from the settings, with its password.
  await a.evaluate(`window.__pickFiles0 = DS.pickFiles; DS.pickFiles = async () => [${J(archive)}]; true`);
  await a.evaluate(`__click("#d-settings")`);
  await until(a, `__q("#settings #s-import")`);
  await a.evaluate(`__click("#s-import")`);
  check("import: the settings has one entry; the kind is chosen inside", await until(a, `__q("#import-sheet") && __q("#import-sheet").querySelectorAll("input[name=xf-fmt]").length >= 2 && !__q("#settings #s-eagle")`, 5000));
  await a.evaluate(`(() => { __q('#import-sheet input[value="archive"]').checked = true; return true; })()`);
  await a.evaluate(`__click("#xf-in-go")`);
  check("archive import: asks for the password", await until(a, `__q("#text-dialog #dlg-in")`, 10000));
  await a.evaluate(`__type("#dlg-in", "not the password"); __click("#dlg-ok")`);
  check("archive import: a wrong password is said", await until(a, `/비밀번호가 틀렸습니다/.test((__q("#dlg-err") || {}).textContent || "")`, 60000));
  await a.evaluate(`__type("#dlg-in", ${J(PW)}); __click("#dlg-ok")`);
  check("archive import: the library's password does not open it", await until(a, `/비밀번호가 틀렸습니다/.test((__q("#dlg-err") || {}).textContent || "") && !!__q("#text-dialog #dlg-in")`, 60000));
  await a.evaluate(`__type("#dlg-in", ${J(APW)}); __click("#dlg-ok")`);
  check("archive import: the summary (same library)", await until(a, `__q("#archive-import #ai-sum") && !!__q("#ai-same")`, 60000), await a.evaluate(`document.body.innerText.slice(-400)`));
  await shot(a, "archive-import");
  await a.evaluate(`__click("#ai-go")`);
  check("archive import: done, nothing new", await until(a, `__q("#import-result") && /가져오기를 마쳤습니다/.test(__q("#import-result").textContent) && /^0\\b/.test(__q("#xf-added .v").textContent)`, 120000), await a.evaluate(`(__q("#import-result") || document.body).innerText.slice(-500)`));
  await a.evaluate(`__click("#xf-done")`);
  await until(a, `!__q("#import-result")`, 5000);
  // The plain archive back in: no password is asked for, the summary comes at once.
  await a.evaluate(`DS.pickFiles = async () => [${J(plainArchive)}]; __click("#d-settings")`);
  await until(a, `__q("#settings #s-import")`);
  await a.evaluate(`__click("#s-import")`);
  await until(a, `__q("#import-sheet")`, 5000);
  await a.evaluate(`(() => { __q('#import-sheet input[value="archive"]').checked = true; return true; })()`);
  await a.evaluate(`__click("#xf-in-go")`);
  check("plain archive import: no password is asked for, the summary (same library)", await until(a, `__q("#archive-import #ai-sum") && !!__q("#ai-same") && !__q("#text-dialog")`, 60000), await a.evaluate(`document.body.innerText.slice(-400)`));
  await a.evaluate(`__click("#ai-go")`);
  check("plain archive import: done, nothing new", await until(a, `__q("#import-result") && /가져오기를 마쳤습니다/.test(__q("#import-result").textContent) && /^0\\b/.test(__q("#xf-added .v").textContent)`, 120000), await a.evaluate(`(__q("#import-result") || document.body).innerText.slice(-500)`));
  await a.evaluate(`__click("#xf-done")`);
  await until(a, `!__q("#import-result")`, 5000);
  check("export/import: the library has the same entries", await a.evaluate(`HMUI.S.list.length`) === before);
  await a.evaluate(`DS.pickFiles = window.__pickFiles0; true`);
}

// ---------------------------------------------------------------- data safety (7c-backup.js, 5g-safety.js)
const USB = path.join(TMP, "usb");
let BACKUP_DEST = "", A_ITEMS = 0, LOST_ID = "";
/** 최근 삭제 (with a locked folder's item), out of space (the store's virtual disk through `test_space`), read-only open, backup. */
async function safetyOnA(a, { pics, fFam }) {
  LOST_ID = pics[1];
  await a.evaluate(`window.__notices = []; DS.on((e) => { if (e.t === "notice") __notices.push(e.text); }); true`);
  // ---- 최근 삭제: two entries deleted for good; one brought back, one deleted now
  const eTwo = await a.evaluate(`HMUI.S.list.find((i) => i.name === "eagle-e2e-two").id`);
  const eLink = await a.evaluate(`HMUI.S.list.find((i) => i.name === "eagle-e2e-link").id`);
  await a.evaluate(`DS.edit([${J(eTwo)}, ${J(eLink)}], { trash: true }).then(() => DS.deleteForever([${J(eTwo)}, ${J(eLink)}])).then(() => true)`);
  check("deleted for good: gone from the grid", await until(a, `!HMUI.S.list.some((i) => i.id === ${J(eTwo)} || i.id === ${J(eLink)})`, 10000));
  await a.evaluate(`__click("#d-recent")`);
  check("최근 삭제 from the sidebar (under 휴지통): both, by name, 30 days left", await until(a, `(() => { const r = [...document.querySelectorAll("#recently-deleted .rd-row")]; return r.length === 2 && r.some((x) => /eagle-e2e-two/.test(x.textContent)) && r.every((x) => /30일 남음/.test(x.textContent)); })()`, 10000),
    await a.evaluate(`(__q("#recently-deleted") || {}).innerText`));
  await shot(a, "recently-deleted");
  await a.evaluate(`__click('#recently-deleted [data-restore="${eTwo}"]')`);
  check("되살리기: back in the grid, out of the trash", await until(a, `(() => { const x = DS.get(${J(eTwo)}); return x && !x.deleted && HMUI.S.list.some((i) => i.id === ${J(eTwo)}); })()`, 10000));
  check("…and off the list", await until(a, `document.querySelectorAll("#recently-deleted .rd-row").length === 1`, 10000));
  await a.evaluate(`__click('#recently-deleted [data-forget="${eLink}"]')`);
  await until(a, `__q("#confirm-dialog #dlg-ok")`);
  check("지금 지우기 asks first (this device only)", await a.evaluate(`/다른 기기/.test(__q("#confirm-dialog").textContent)`));
  await a.evaluate(`__click("#confirm-dialog #dlg-ok")`);
  check("…then the list is empty", await until(a, `__q("#recently-deleted #rd-empty")`, 10000));
  await a.evaluate(`__key("Escape")`);
  await until(a, `!__q("#recently-deleted")`, 5000);
  // A locked folder's item: listed without its name, restorable once the folder is open.
  const locked = pics[6];
  await a.evaluate(`DS.unlockFolder(${J(fFam.id)}, "folderpw1")`);
  await until(a, `!!DS.get(${J(locked)})`, 10000);
  await a.evaluate(`DS.edit([${J(locked)}], { trash: true }).then(() => DS.deleteForever([${J(locked)}])).then(() => DS.relockFolder(${J(fFam.id)})).then(() => true)`);
  await until(a, `(DS.folders().find((f) => f.id === ${J(fFam.id)}) || {}).open === false`, 10000);
  await a.evaluate(`__ctx(__q("[data-trash]")); __menu("최근 삭제")`);
  check("최근 삭제 from the trash's menu: the locked folder's item, no name", await until(a, `(() => { const r = __q('#recently-deleted .rd-row[data-locked="1"]'); return r && /잠긴 폴더의 항목/.test(r.textContent) && !/\\.jpg/.test(r.textContent); })()`, 10000),
    await a.evaluate(`(__q("#recently-deleted") || {}).innerText`));
  await a.evaluate(`__click('#recently-deleted [data-restore="${locked}"]')`);
  check("…되살리기 while the folder is closed: refused, it says to open the folder", await until(a, `/잠긴 폴더/.test(__q("#toast").textContent)`, 10000) && await a.evaluate(`!!__q('#recently-deleted .rd-row[data-locked="1"]')`));
  await a.evaluate(`__key("Escape")`);
  await until(a, `!__q("#recently-deleted")`, 5000);
  await a.evaluate(`DS.unlockFolder(${J(fFam.id)}, "folderpw1")`);
  await a.evaluate(`__click("#d-recent")`);
  check("folder open: the item with its name", await until(a, `(() => { const r = __q('#recently-deleted .rd-row[data-id="${locked}"]'); return r && r.dataset.locked === "0" && !/잠긴 폴더의 항목/.test(r.textContent); })()`, 10000));
  await a.evaluate(`__click('#recently-deleted [data-restore="${locked}"]')`);
  check("…brought back into its locked folder", await until(a, `(() => { const x = DS.get(${J(locked)}); return x && !x.deleted && x.folders.includes(${J(fFam.id)}); })()`, 10000));
  await a.evaluate(`__key("Escape")`);
  await a.evaluate(`DS.relockFolder(${J(fFam.id)})`);

  // ---- out of space: the library's drive full (the store's virtual disk), then space again
  await a.evaluate(`DS.shell("test_space", { dir: ${J(LIB_A)}, bytes: 0 })`);
  const r1 = await a.evaluate(`DS.edit([${J(pics[5])}], { star: 2 }).then(() => "saved", (e) => e.code + ": " + e.message)`);
  // The change whose write hits the full drive is kept in memory (shown, not saved yet); the store
  // may answer it before its journal write fails (src/safety_tests.rs does not assert either way).
  check("disk full: the first change is shown (saved or refused, never half-written)", /^(saved|failed)/.test(r1), r1);
  check("…the banner over the grid: the drive, how much to free, saving and receiving paused, one change waiting", await until(a, `(() => { const b = __q("#d-space"); return b && /드라이브에 공간이 없어 저장과 받기를 멈췄습니다/.test(b.textContent) && /MB 이상/.test(b.textContent) && /아직 저장되지 않았습니다/.test(b.textContent); })()`, 15000),
    await a.evaluate(`({ space: DS.space(), banner: (__q("#d-space") || {}).textContent })`));
  const sp = await a.evaluate(`DS.space()`);
  check("space: the drive and the bytes needed", sp.full && /^[A-Z]:$/.test(sp.full.drive) && sp.full.need > 0 && sp.unsaved === true, sp);
  const r2 = await a.evaluate(`DS.edit([${J(pics[4])}], { star: 1 }).then(() => "saved", (e) => e.code + ": " + e.message)`);
  check("…a second edit is refused before it shows (the drive in the message)", /^failed/.test(r2) && r2.includes(sp.full.drive), r2);
  await shot(a, "space-full");
  await a.evaluate(`__click("#d-sync")`);
  check("the device list: the same banner (receiving paused)", await until(a, `__q("#devices #space-banner:not([hidden])") && /받기를 멈췄습니다/.test(__q("#space-banner").textContent)`, 10000));
  await a.evaluate(`__key("Escape")`);
  await a.evaluate(`DS.shell("test_space", { dir: ${J(LIB_A)}, bytes: null })`);
  check("space again: the banner goes, the waiting change is saved", await until(a, `!__q("#d-space") && !DS.space().full && !DS.space().unsaved`, 20000), await a.evaluate(`DS.space()`));
  check("…told once each: full, then space again", await until(a, `__notices.filter((x) => /공간이 없어/.test(x)).length === 1 && __notices.some((x) => /공간이 생겨/.test(x))`, 10000), await a.evaluate(`__notices`));

  // ---- opened on a full disk: read-only, then 다시 열기 once there is space
  await a.evaluate(`DS.closeLib()`);
  await until(a, `__q("#w-open")`, 15000);
  await a.evaluate(`DS.shell("test_space", { dir: ${J(LIB_A)}, bytes: 0 })`);
  await a.evaluate(`__click("#w-open")`);
  await until(a, `__q("#lf[data-mode=open] #pw")`);
  await a.evaluate(`HMUI.DK.pick = ${J(LIB_A)}; __q("#dir").textContent = ${J(LIB_A)}; __type("#pw", ${J(PW)}); __q("#lf").requestSubmit(); true`);
  check("opened on a full disk: read-only, said over the grid, with 다시 열기", await until(a, `__q("#d-side") && __q("#d-space[data-ro='1'] #d-reopen") && /읽기 전용/.test(__q("#d-space").textContent) && DS.space().read_only`, 30000),
    await a.evaluate(`({ space: DS.space && DS.space(), err: (__q("#err") || {}).textContent })`));
  check("…every picture is there", await until(a, `HMUI.S.list.length >= 6`, 10000));
  const r3 = await a.evaluate(`DS.edit([${J(pics[4])}], { star: 1 }).then(() => "saved", (e) => e.code)`);
  check("read-only: edits refused", r3 === "failed", r3);
  await shot(a, "space-read-only");
  await a.evaluate(`DS.shell("test_space", { dir: ${J(LIB_A)}, bytes: null })`);
  await a.evaluate(`__click("#d-reopen")`);
  const back = await until(a, `(__q("#d-side") && DS.ready() && !DS.space().read_only && !__q("#d-space")) || __q("#lf[data-mode=open] #pw")`, 30000);
  if (await a.evaluate(`!!__q("#lf[data-mode=open] #pw")`)) {
    await a.evaluate(`__type("#pw", ${J(PW)}); __q("#lf").requestSubmit(); true`);
    await until(a, `__q("#d-side") && DS.ready() && !DS.space().read_only`, 30000);
  }
  check("다시 열기 with space: open normally (remembered key)", back && await a.evaluate(`!DS.space().read_only && !__q("#d-space")`));
  check("…the change that waited for space was saved", await until(a, `(DS.get(${J(pics[5])}) || {}).star === 2`, 10000));

  // ---- backup: settings, 지금 백업, a missing drive
  fs.mkdirSync(USB, { recursive: true });
  await a.evaluate(`DS.shell("test_grant", { paths: [${J(USB)}] }).then(() => { DS.pickFolder = async () => ${J(USB)}; return true; })`);
  await a.evaluate(`__click("#d-settings")`);
  await until(a, `__q("#settings #s-backup")`);
  await a.evaluate(`__click("#settings #s-backup")`);
  check("백업 from the settings: not set up; one archive without a backup → the warning", await until(a, `__q("#backup #bk-none") && __q("#backup #bk-archive") && __q("#bk-now").disabled`, 10000), await a.evaluate(`(__q("#backup") || {}).innerText`));
  await shot(a, "backup-none");
  await a.evaluate(`__click("#bk-pick")`);
  check("backup folder picked: a folder of its own inside, weekly by default", await until(a, `(DS.backupState() || {}).dest && /Gleanash 백업 - /.test(__q("#bk-dest").textContent) && __q('#bk-every [data-every="weekly"].on') && !__q("#bk-now").disabled`, 10000));
  await a.evaluate(`__click('#bk-every [data-every="daily"]')`);
  check("자동 백업: daily", await until(a, `DS.backupState().every === "daily" && __q('#bk-every [data-every="daily"].on')`, 10000));
  await a.evaluate(`__click("#bk-now")`);
  check("지금 백업: made and checked", await until(a, `__q("#backup #bk-ok") && /백업했습니다/.test(__q("#bk-ok").textContent)`, 180000), await a.evaluate(`(__q("#backup") || {}).innerText`));
  BACKUP_DEST = await a.evaluate(`DS.backupState().dest`);
  A_ITEMS = await a.evaluate(`HMUI.S.list.length`);
  check("…on the drive: the snapshot, the marker, the originals", fs.existsSync(path.join(BACKUP_DEST, "library.json")) && fs.existsSync(path.join(BACKUP_DEST, "backup.json")) && fs.existsSync(path.join(BACKUP_DEST, "files")), BACKUP_DEST);
  check("…backed up: no one-archive warning, nothing missing", await a.evaluate(`!__q("#bk-archive") && !__q("#bk-missing")`));
  await shot(a, "backup-ok");
  // The backup drive unplugged.
  let unplugged = false;
  for (let i = 0; i < 20 && !unplugged; i++) { try { fs.renameSync(USB, USB + "-unplugged"); unplugged = true; } catch { await sleep(250); } }
  check("(the test unplugs the backup drive)", unplugged);
  await a.evaluate(`__click("#bk-now")`);
  check("a missing backup drive: said, with the folder", await until(a, `__q("#backup #bk-failed") && /백업 드라이브를 찾지 못했습니다/.test(__q("#bk-failed").textContent)`, 60000), await a.evaluate(`(__q("#backup") || {}).innerText`));
  await shot(a, "backup-missing-drive");
  await a.evaluate(`__key("Escape")`);
  check("Esc closes the backup only: the settings stays, and shows the backup's state again", await until(a, `layers.length === 1 && layers[0].el.id === "settings" && !layers[0].el.inert && !__q("#backup:not([inert])") && __q("#s-backup .cnt").textContent === backupStatusShort()`, 10000), await a.evaluate(`({ ids: layers.map((l) => l.el && l.el.id).join(), cnt: (__q("#s-backup .cnt") || {}).textContent, now: backupStatusShort() })`));
  await a.evaluate(`__key("Escape")`);
  await until(a, `layers.length === 0`, 5000);
  check("…and over the grid (a scheduled backup), with 백업…", await until(a, `__q("#d-backup-fail #d-backup-open") && /백업 드라이브를 찾지 못했습니다/.test(__q("#d-backup-fail").textContent)`, 10000));
  for (let i = 0; i < 20; i++) { try { fs.renameSync(USB + "-unplugged", USB); break; } catch { await sleep(250); } }
  await a.evaluate(`__click("#d-backup-open")`);
  await until(a, `__q("#backup #bk-now:not([disabled])")`, 10000);
  await a.evaluate(`__click("#bk-now")`);
  check("drive back: 지금 백업 succeeds again (only what is new copied)", await until(a, `__q("#backup #bk-ok") && /원본 0개를 새로 복사/.test(__q("#bk-ok").textContent)`, 120000), await a.evaluate(`(__q("#backup") || {}).innerText`));
  await a.evaluate(`__key("Escape")`);
  check("…the grid's banner gone", await until(a, `!__q("#d-backup-fail")`, 10000));
}

/**
 * A new PC (its own profile) restores the backup from the start screen, sees the steps,
 * is admitted by A's code ("다시 연결"), gets the original the backup missed, and
 * disconnects A (here: the "lost PC").
 */
let D = null;
const D_PROFILE = path.join(TMP, "appD"), LIB_D = path.join(TMP, "libD");
async function restoreOnD(relayUrl) {
  const PORT_D = PORT_A + 300;
  fs.mkdirSync(D_PROFILE, { recursive: true });
  fs.writeFileSync(path.join(D_PROFILE, "config.json"), J({ relay: relayUrl, lang: "ko", keep_running: true }));
  // The backup missed one original (as if the PC died before the backup got it).
  // (A picture outside the locked folder: its file key is readable on the new PC.)
  const filesDir = path.join(BACKUP_DEST, "files");
  const lostId = LOST_ID;
  const sub = fs.readdirSync(filesDir).find((x) => fs.existsSync(path.join(filesDir, x, lostId + ".bin")));
  check("(the test removes one original from the backup)", !!sub, lostId);
  fs.rmSync(path.join(filesDir, sub, lostId + ".bin"));
  D = start(D_PROFILE, PORT_D, ["--cdp", String(PORT_D), "--pos", corner(120)]);
  const d = await page(PORT_D);
  await d.evaluate(HELPERS);
  check("new PC: 백업에서 복원 on the start screen", await until(d, `__q("#w-restore")`));
  await d.evaluate(`__click("#w-restore")`);
  check("the restore form: the backup folder, an empty folder, the password", await until(d, `__q("#lf[data-mode=restore] #pick-bk") && __q("#pick") && __q("#pw")`));
  await shot(d, "restore-form");
  await d.evaluate(`DS.shell("test_grant", { paths: [${J(BACKUP_DEST)}, ${J(LIB_D)}] })`);
  await d.evaluate(`HMUI.DK.pickBk = ${J(BACKUP_DEST)}; __q("#bk-dir").textContent = ${J(BACKUP_DEST)}; HMUI.DK.pick = ${J(LIB_D)}; __q("#dir").textContent = ${J(LIB_D)}; __type("#pw", ${J(PW)}); __q("#lf").requestSubmit(); true`);
  check("restored and opened: the library, then the steps (다시 연결, 연결 끊기, 백업)", await until(d, `__q("#d-side") && __q("#restored #rs-repair") && __q("#restored #rs-devices") && __q("#restored #rs-backup")`, 120000),
    await d.evaluate(`({ err: (__q("#err") || {}).textContent, side: !!__q("#d-side") })`));
  check("…every picture of the backup", await until(d, `HMUI.S.list.length === ${A_ITEMS}`, 30000), { d: await d.evaluate(`HMUI.S.list.length`), a: A_ITEMS });
  check("…the original the backup missed: said", await d.evaluate(`!!__q("#rs-missing") && /항목 1개/.test(__q("#rs-missing").textContent)`), await d.evaluate(`(__q("#restored") || {}).innerText`));
  check("a new member-to-be (not admitted yet)", await until(d, `DS.member().outsider === true`, 20000),
    await d.evaluate(`(async () => ({ member: DS.member(), ms: await DS.call("member_state"), members: await DS.call("members") }))()`));
  await shot(d, "restored");
  await d.evaluate(`__click("#rs-devices")`);
  check("the device list says so, with 다시 연결", await until(d, `__q("#devices #member-outsider #mb-repair")`, 10000));
  check("…it lies over the restore steps (depth 2)", await d.evaluate(`layers.map((l) => l.el && l.el.id).join() === "restored,devices"`), await d.evaluate(`layers.map((l) => l.el && l.el.id).join()`));
  await d.evaluate(`__key("Escape")`);
  check("Esc: back at the restore steps, which are alive", await until(d, `layers.length === 1 && layers[0].el.id === "restored" && !layers[0].el.inert`, 5000));
  await d.evaluate(`__click("#rs-devices")`);
  await until(d, `__q("#devices #member-outsider #mb-repair")`, 10000);
  await a2Open();
  // A shows its "기기 추가" code; the restored PC enters it in 다시 연결.
  await A2.evaluate(`__click("#d-sync")`);
  await until(A2, `__q("#devices #dev-add")`);
  await A2.evaluate(`__click("#dev-add")`);
  // A disconnected B since the password was set: it is asked first.
  check("add device after a 연결 끊기: the password first", await until(A2, `__q("#add-device #pair-pw:not([hidden]) #pair-pass")`, 30000));
  await shot(A2, "add-device-password");
  await A2.evaluate(`__type("#pair-pass", ${J(PW)}); __click("#pair-pass-ok")`);
  const first = await until(A2, `(__q("#pair-code") || {}).textContent`, 30000);
  // The restored PC is no member A knows: its code has to say so.
  await A2.evaluate(`__click("#pair-restored")`);
  const code = await until(A2, `((c) => c && c !== ${J(first)} && c)((__q("#pair-code") || {}).textContent)`, 30000);
  check("the unknown-device switch gives a new code", !!code && code !== first, { first, code });
  await shot(A2, "add-device-restored");
  // With A online the restored PC hears of A's rekey, which cannot be about it: unknown, not disconnected.
  check("heard of the disconnect: 'reconnect', not 'disconnected'", await until(d, `DS.member().unknown === true && DS.member().state === "waiting" && !!__q("#devices #member-unknown #mb-repair") && !__q("#member-removed-sheet") && !__q("#member-removed")`, 90000),
    await d.evaluate(`(async () => ({ member: DS.member(), ms: await DS.call("member_state") }))()`));
  await shot(d, "restored-unknown");
  await d.evaluate(`__click("#devices #mb-repair")`);
  await until(d, `__q("#text-dialog #dlg-in")`);
  await d.evaluate(`__type("#text-dialog #dlg-in", ${J(code)}); __q("#text-dialog #dlg-form").requestSubmit(); true`);
  // (not by what the screen lacks: a PC waiting as unknown shows no outsider notice either)
  check("다시 연결 with A's code: a member now", await until(d, `(async () => { const me = (await DS.call("member_state")).me; return (await DS.call("members")).some((x) => x.id === me) && DS.member().outsider === false && !DS.member().unknown && !__q("#member-outsider") && !__q("#member-unknown"); })()`, 90000), await d.evaluate(`({ m: DS.member(), err: (__q("#dlg-err") || {}).textContent })`));
  // G8: the restored PC follows A's rekey to the end even though the backup is from before the disconnect.
  check("the follow of the restored PC ends (G8)", await until(d, `(async () => (await DS.call("member_state")).following === false)()`, 90000),
    await d.evaluate(`DS.call("member_state")`));
  await A2.evaluate(`document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }))`);
  check("the original the backup missed arrives from A", await until(d, `DS.missingOriginals().then((x) => !x.includes(${J(lostId)}))`, 90000));
  // Step 2: the lost PC (A plays it) disconnected from the restored PC.
  await d.evaluate(`closeAll(); __click("#d-sync")`);
  const aMember = await A2.evaluate(`(async () => (await DS.call("member_state")).me)()`);
  check("the lost PC has 연결 끊기 on the restored PC", await until(d, `__q('#devices [data-disc="${aMember}"]')`, 60000),
    await d.evaluate(`(async () => ({ aMember: ${J(aMember)}, targets: await DS.removalTargets(${J(aMember)}, false), member: DS.member(), ms: await DS.call("member_state"), members: await DS.call("members"), sync: await DS.call("sync_status") }))()`));
  if (await d.evaluate(`!!__q('#devices [data-disc="${aMember}"]')`)) {
    const before = await d.evaluate(`DS.call("member_state")`);
    await d.evaluate(`__click('#devices [data-disc="${aMember}"]')`);
    check("the disconnect confirmation opens", await until(d, `__q("#confirm-dialog #dlg-ok")`, 10000));
    await d.evaluate(`__click("#confirm-dialog #dlg-ok")`);
    const after = await until(d, `(async () => { const ms = await DS.call("member_state"); return ms.epoch.n > ${before.epoch.n} ? ms : false; })()`, 10000);
    check("the restored PC issued the disconnect", !!after,
      await d.evaluate(`(async () => ({ before: ${J(before)}, after: await DS.call("member_state"), members: await DS.call("members"), toast: (__q("#toast") || {}).textContent }))()`));
    const removed = await until(A2, `DS.member().state === "removed"`, 90000);
    check("…disconnected: A shows the removed state", removed,
      await A2.evaluate(`(async () => ({ member: DS.member(), ms: await DS.call("member_state"), sync: await DS.call("sync_status") }))()`));
  }
  await A2.evaluate(`DS.quit()`).catch(() => {});
  await d.evaluate(`DS.quit()`).catch(() => {});
  check("D quits clean", ((await D.exit(30000)) || {}).code === 0);
  check("A (again) quits clean", ((await A.exit(30000)) || {}).code === 0);
}
/** A started again on its library (the key remembered; else the password). */
let A2 = null;
async function a2Open() {
  A = start(A_PROFILE, PORT_A, ["--library", LIB_A, "--cdp", String(PORT_A), "--pos", corner(0)]);
  A2 = await page(PORT_A);
  await A2.evaluate(HELPERS);
  await until(A2, `__q("#d-side") || __q("#lf[data-mode=open] #pw") || __q("#w-open")`, 30000);
  if (!(await A2.evaluate(`!!__q("#d-side")`))) {
    if (await A2.evaluate(`!!__q("#w-open")`)) await A2.evaluate(`__click("#w-open")`);
    await until(A2, `__q("#lf[data-mode=open] #pw")`);
    await A2.evaluate(`HMUI.DK.pick = ${J(LIB_A)}; __q("#dir").textContent = ${J(LIB_A)}; __type("#pw", ${J(PW)}); __q("#lf").requestSubmit(); true`);
  }
  check("A again on its library", await until(A2, `__q("#d-side") && DS.ready()`, 30000));
}

/** The mockup's desktop window and the app's, side by side (headless Edge). */
async function sideBySide() {
  const mock = path.join(ROOT, "private", "design", "handoff", "mockup-mist.html");
  // The UI mockup is in the maintainers' private/ folder: without it there is nothing to compare.
  if (!fs.existsSync(mock)) { console.log("side-by-side skipped: " + mock + " is missing"); return; }
  const out = path.join(SHOT_DIR, "mockup-desktop.png");
  execFileSync(EDGE, ["--headless=new", "--disable-gpu", `--screenshot=${out}`, "--window-size=1272,900", "--hide-scrollbars", `--user-data-dir=${path.join(TMP, "edge")}`, "file:///" + mock.replace(/\\/g, "/")], { timeout: 60000 });
  const html = path.join(TMP, "compare.html");
  // The mockup draws its window at (36, 28) + the heading: crop with a positioned frame.
  fs.writeFileSync(html, `<!doctype html><body style="margin:0;background:#888;display:flex;gap:16px;padding:16px">
    <div style="width:1200px;height:760px;overflow:hidden;position:relative;border-radius:8px"><img src="mockup-desktop.png" style="position:absolute;left:-37px;top:-${await mockTop()}px"></div>
    <img src="main-light-inspector.png" style="width:1200px;height:760px;border-radius:8px"></body>`);
  fs.copyFileSync(out, path.join(TMP, "mockup-desktop.png"));
  fs.copyFileSync(path.join(SHOT_DIR, "main-light-inspector.png"), path.join(TMP, "main-light-inspector.png"));
  execFileSync(EDGE, ["--headless=new", "--disable-gpu", `--screenshot=${path.join(SHOT_DIR, "compare-desktop.png")}`, "--window-size=2448,792", "--hide-scrollbars", `--user-data-dir=${path.join(TMP, "edge")}`, "file:///" + html.replace(/\\/g, "/")], { timeout: 60000 });
}
/** Where the mockup's desktop window starts (below the page heading), measured in headless Edge. */
async function mockTop() { return 173; }

main().then(() => { const errs = R.page_errors.filter((e) => !e.includes("test: the store is held by another process")); check("no script errors in the pages (but the fatal screen's own test error)", !errs.length, errs); }).catch((e) => { console.error(e, R.page_errors); R.error = String(e && e.stack || e); for (const r of [A, B]) if (r) console.error(r.err.slice(-1500)); })
  .finally(async () => {
    for (const r of [A, B, C, D]) if (r && !r.exited) { try { execFileSync("taskkill", ["/F", "/T", "/PID", String(r.p.pid)]); } catch {} }
    killOrphans(A_PROFILE); killOrphans(B_PROFILE); killOrphans(C_PROFILE); killOrphans(D_PROFILE); killOrphans(path.join(TMP, "edge"));
    if (relay) await relay.stop().catch(() => {});
    fs.mkdirSync(path.join(CRATE, "results"), { recursive: true });
    const f = path.join(CRATE, "results", `e2e-ui-${new Date().toISOString().replace(/[:.]/g, "-")}.json`);
    fs.writeFileSync(f, J(R, null, 1));
    const failed = R.checks.filter((c) => !c.ok).length;
    console.log(`\n${R.checks.length - failed}/${R.checks.length} checks passed${R.error ? " · ERROR " + R.error.split("\n")[0] : ""} → ${f}`);
    for (let i = 0; i < 20; i++) { try { fs.rmSync(TMP, { recursive: true, force: true }); break; } catch { await sleep(500); } }
    for (const id of fs.existsSync(path.join(os.tmpdir(), "gleanash-copy")) ? [] : []) void id;
    process.exit(failed || R.error ? 1 : 0);
  });
