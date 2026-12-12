// End-to-end run of the Tauri shell with a real window, driven only through
// WebView2 remote debugging (CDP) and the program's own ways in (command
// line, a second start, the session-end window message). No keyboard or
// mouse input: the window opens unfocused in the bottom-right corner.
//
//   node desktop-tauri/tools/e2e.mjs            (GL_EXE: another gleanash-desktop.exe)
//
// The diagnostic page (`--page dev`); the web UI in the same shell: tools/e2e-ui.mjs.
// Covers: create → drop (files and a folder) → list → previews → original
// with a range → `/ipc` from the page, no navigation to another port of the
// app's host → video seek → edit → change event → close to the tray
// (webview gone, backend alive, memory) → a second start brings the window
// back (timed) → `--background` second start does nothing → `--quit`
// (clean) → the next open keeps the device id → the session-end message,
// then a kill → still the same id → a bare kill → a new id, items intact
// (the clean-marker rule) → no plaintext marker in the WebView2 profile.
// Results: desktop-tauri/results/e2e-<time>.json.
import { spawn, execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { connect } from "./cdp.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const CRATE = path.dirname(HERE), ROOT = path.dirname(CRATE);
const EXE = process.env.GL_EXE || [path.join(ROOT, "target", "release", "gleanash-desktop.exe"), path.join(ROOT, "target", "shell", "release", "gleanash-desktop.exe")].find((p) => fs.existsSync(p));
const TMP = path.join(os.tmpdir(), `gl-shell-e2e-${process.pid}`);
const PROFILE = path.join(TMP, "app"), LIB = path.join(TMP, "lib"), IN = path.join(TMP, "in");
const PW = "e2e-password-1";
const PORT = 9400 + (process.pid % 300);
const MARKER = "GLSHELL-PLAINTEXT";
const env = { ...process.env, GLEANASH_APPDATA: PROFILE, GLEANASH_TEST_CONTROL: "1" };
const R = { exe: EXE, steps: [], checks: [] };
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
function check(name, ok, detail) { R.checks.push({ name, ok: !!ok, detail }); console.log(`${ok ? "ok  " : "FAIL"} ${name}${detail !== undefined ? "  " + JSON.stringify(detail) : ""}`); }
function ps(file, args) { return JSON.parse(execFileSync("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", path.join(HERE, file), ...args], { encoding: "utf8" }).trim()); }
const mem = (pid) => ps("mem.ps1", ["-Id", String(pid)]);

/** The window's place: bottom-right corner of the primary screen (logical px). */
function corner() {
  try {
    const o = execFileSync("powershell", ["-NoProfile", "-Command", "Add-Type -AssemblyName System.Windows.Forms; $a=[System.Windows.Forms.Screen]::PrimaryScreen.WorkingArea; \"$($a.Right),$($a.Bottom)\""], { encoding: "utf8" }).trim().split(",").map(Number);
    return `${o[0] - 1000},${o[1] - 660},980,640`;
  } catch { return "40,40,980,640"; }
}
const POS = corner();

/** Start the program; its `@{mark}` lines are collected. */
let lastRun = null;
function start(args, extraEnv = {}) {
  const t = Date.now();
  const p = spawn(EXE, args, { env: { ...env, ...extraEnv }, stdio: ["ignore", "pipe", "pipe"] });
  const run = { p, t, marks: [], exited: null, err: "" };
  let buf = "";
  p.stdout.on("data", (d) => {
    buf += d;
    let i;
    while ((i = buf.indexOf("\n")) >= 0) {
      const line = buf.slice(0, i).trim(); buf = buf.slice(i + 1);
      if (line.startsWith("@")) { try { const m = JSON.parse(line.slice(1)); m.at = Date.now() - t; run.marks.push(m); } catch {} }
    }
  });
  p.stderr.on("data", (d) => { run.err += d; });
  p.on("exit", (code) => { run.exited = { code, at: Date.now() - t }; });
  run.mark = async (name, n = 1, timeout = 60000) => {
    const t0 = Date.now();
    for (;;) {
      const ms = run.marks.filter((m) => m.mark === name);
      if (ms.length >= n) return ms[n - 1];
      if (Date.now() - t0 > timeout) throw new Error(`no mark ${name} #${n}; have ${run.marks.map((m) => m.mark).join(",")}; stderr ${run.err.slice(-400)}`);
      await sleep(25);
    }
  };
  run.exit = async (timeout = 30000) => { const t0 = Date.now(); while (!run.exited && Date.now() - t0 < timeout) await sleep(50); return run.exited; };
  lastRun = run;
  return run;
}

/** WebView2 processes still running on this test's profile (orphans after a kill). */
function killOrphans() {
  try {
    execFileSync("powershell", ["-NoProfile", "-Command", `Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" | Where-Object { $_.CommandLine -like '*${PROFILE.replace(/'/g, "''")}*' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue; $_.ProcessId }`], { encoding: "utf8" });
  } catch {}
}
function countOrphans() {
  try {
    return Number(execFileSync("powershell", ["-NoProfile", "-Command", `@(Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" | Where-Object { $_.CommandLine -like '*${PROFILE.replace(/'/g, "''")}*' }).Count`], { encoding: "utf8" }).trim());
  } catch { return -1; }
}

/** A JPEG with a comment segment carrying the plaintext marker. */
function markedJpeg(src, dst) {
  const b = fs.readFileSync(src);
  const text = Buffer.from(MARKER + " " + path.basename(dst));
  const seg = Buffer.alloc(4); seg[0] = 0xff; seg[1] = 0xfe; seg.writeUInt16BE(text.length + 2, 2);
  fs.writeFileSync(dst, Buffer.concat([b.subarray(0, 2), seg, text, b.subarray(2)]));
}

function inputs() {
  fs.mkdirSync(path.join(IN, "sub"), { recursive: true });
  for (let i = 0; i < 3; i++) {
    const raw = path.join(TMP, `raw${i}.jpg`);
    execFileSync("ffmpeg", ["-v", "error", "-y", "-f", "lavfi", "-i", `testsrc2=size=${1600 + i * 200}x${1000 + i * 100}:rate=1`, "-frames:v", "1", "-q:v", "3", raw]);
    markedJpeg(raw, i < 2 ? path.join(IN, `pic${i}.jpg`) : path.join(IN, "sub", `pic${i}.jpg`));
  }
  execFileSync("ffmpeg", ["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=1280x720:rate=30", "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000", "-t", "8",
    "-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p", "-c:a", "aac", "-movflags", "+faststart", "-metadata", `comment=${MARKER}`, path.join(IN, "clip.mp4")]);
}

async function page(timeout = 30000) {
  // A target of the previous (killed) process may still answer for a moment, or
  // the page may still be loading: try again until window.HM answers.
  for (let i = 0; ; i++) {
    const c = await connect(PORT, { timeout });
    try {
      if (await c.evaluate(`(async () => { const t = performance.now(); while (!window.HM && performance.now() - t < 20000) await new Promise(r => setTimeout(r, 25)); return !!window.HM; })()`)) return c;
    } catch (e) { if (i >= 10) throw e; }
    c.close();
    await sleep(300);
  }
}
const J = (x) => JSON.stringify(x);

async function main() {
  if (!EXE) throw new Error("no gleanash-desktop.exe; build it (cargo build --release -p gleanash-desktop --features test-hooks) or set GL_EXE");
  fs.rmSync(TMP, { recursive: true, force: true });
  fs.mkdirSync(PROFILE, { recursive: true });
  inputs();
  console.log("exe", EXE, "\ntmp", TMP, "\nwindow", POS, "port", PORT);

  // ---------------------------------------------------------------- run A
  // The prepared-drag grace time is 30 s; this run shortens it (test control only) to see the copy go.
  const A = start(["--page", "dev", "--library", LIB, "--cdp", String(PORT), "--pos", POS, "--no-sync"], { GLEANASH_TEST_PLAIN_PREPARE_MS: "2000" });
  const built = await A.mark("window_built");
  let c = await page();
  const painted = await A.mark("first_paint");
  R.steps.push({ run: "A", window_built_ms: built.t, first_paint_ms: painted.t, spawn_to_paint_ms: painted.at });
  await c.evaluate(`HM.call("create", ${J({ dir: LIB, name: "E2E 스크랩북", password: PW })})`);
  check("create (the folder named on the command line is granted)", true);
  const refused = await c.evaluate(`HM.call("add", ${J({ path: "C:\\Windows\\win.ini" })}).then(() => "accepted", (e) => e.code)`);
  check("a path the person did not choose is refused", refused === "not_chosen", refused);
  // A drop of two files, a folder and a video, as Explorer would hand them over.
  await c.evaluate(`HM.shell("test_drop", ${J({ paths: [path.join(IN, "pic0.jpg"), path.join(IN, "pic1.jpg"), path.join(IN, "sub"), path.join(IN, "clip.mp4")] })})`);
  const total = await c.evaluate(`(async () => { const t = performance.now(); while (HM.S.total < 4 && performance.now() - t < 30000) await new Promise(r => setTimeout(r, 50)); return HM.S.total; })()`);
  check("drop → upload (the folder by its file)", total === 4, total);
  const drop = await c.evaluate(`HM.drops[0]`);
  check("drop event carries the expanded files", drop && drop.files.length === 4, drop && drop.files.length);
  // Our own drop target: on the webview's windows, and a browser's picture dropped the way the OS would (the same event
  // and token as a real drag; the OS drag itself needs a mouse). The bytes of a picture already there: merged, so the
  // counts below stay the same.
  const targets = await c.evaluate(`HM.shell("test_drop_targets")`);
  const mk = A.marks.find((m) => m.mark === "drop_targets");
  check("the window's own drop target is registered on the webview's windows", targets >= 1 && mk && mk.x.windows === targets, { targets, mark: mk && mk.x });
  const web = await c.evaluate(`HM.shell("test_web_drop", ${J({ name: "from browser.jpg", bytes_b64: fs.readFileSync(path.join(IN, "pic0.jpg")).toString("base64"), url: "https://site.example/post/1", src: "https://cdn.example/pic0.jpg", x: 12, y: 34 })})`);
  check("test_web_drop answers what the page gets: a token, names and addresses, no bytes", web && /^wd-/.test(web.token) && web.count === 1 && web.names[0] === "from browser.jpg" && web.src === "https://cdn.example/pic0.jpg" && web.url === "https://site.example/post/1" && !JSON.stringify(web).includes("/9j/"), web);
  const wev = await c.evaluate(`(async () => { const t = performance.now(); while (!HM.drops.some((d) => d.web) && performance.now() - t < 10000) await new Promise(r => setTimeout(r, 25)); return HM.drops.find((d) => d.web) || null; })()`);
  check("the drop event carries the token and the point, not paths or bytes", wev && wev.web.token === web.token && wev.x === 12 && wev.y === 34 && wev.paths === undefined && wev.files === undefined, wev);
  // (the diagnostic page adds it at once: `web_drop {token}`)
  const wans = await c.evaluate(`(async () => { const t = performance.now(); while (!HM.webAnswers.length && performance.now() - t < 30000) await new Promise(r => setTimeout(r, 50)); return HM.webAnswers[0] || null; })()`);
  check("web_drop {token}: the picture is added (here: merged into the one already there)", wans && wans.ok === true && wans.result.ids.length === 1 && typeof wans.result.message === "string", wans);
  const again = await c.evaluate(`HM.shell("web_drop", ${J({ token: web.token })})`);
  check("the token works once", again.ok === false && again.code === "not_found", again);
  const noToken = await c.evaluate(`HM.shell("web_drop", ${J({ token: "wd-expired" })})`);
  check("an unknown token is refused in an envelope's shape", noToken.ok === false && noToken.code === "not_found" && typeof noToken.error === "string", noToken);
  const dropLog = fs.existsSync(path.join(PROFILE, "drop.log")) ? fs.readFileSync(path.join(PROFILE, "drop.log"), "utf8") : "";
  check("drop.log has the line of the drop: formats and counts, no name, address or byte", /^\d{4}-\d\d-\d\dT[\d:.]+ drop formats=\[test_web_drop=\d+\] web files=1 bytes=\d+ skipped=0 url=y src=y\n$/.test(dropLog) && !/site\.example|cdn\.example|browser|\/9j\//.test(dropLog), dropLog);
  const ft = await c.evaluate(`HM.waitFirstThumbs(30000)`);
  check("previews on screen", !!ft);
  const list = await c.evaluate(`HM.call("list", {offset: 0, limit: 1000})`);
  const video = list.items.find((i) => (i.mime || "").startsWith("video/"));
  const jpg = list.items.find((i) => i.name === "pic0");
  check("list: four items, one video", list.items.length === 4 && !!video, list.items.map((i) => i.mime));
  // An original with a range, compared with the file.
  const want = fs.readFileSync(path.join(IN, "pic0.jpg"));
  const rng = await c.evaluate(`(async () => { const r = await fetch("http://gl.localhost/o/${jpg.id}", { headers: { Range: "bytes=0-99" } }); const b = new Uint8Array(await r.arrayBuffer()); return { status: r.status, cr: r.headers.get("content-range"), ct: r.headers.get("content-type"), bytes: Array.from(b) }; })()`);
  check("original range: 206, Content-Range, the file's bytes", rng.status === 206 && rng.cr === `bytes 0-99/${want.length}` && Buffer.from(rng.bytes).equals(want.subarray(0, 100)), { status: rng.status, cr: rng.cr, ct: rng.ct });
  const full = await c.evaluate(`(async () => { const r = await fetch("http://gl.localhost/o/${jpg.id}"); const b = new Uint8Array(await r.arrayBuffer()); let h = 0; for (const x of b) h = (h * 31 + x) >>> 0; return { status: r.status, len: b.length, h }; })()`);
  let h = 0; for (const x of want) h = (h * 31 + x) >>> 0;
  check("original whole: the same bytes", full.status === 200 && full.len === want.length && full.h === h, full);
  // `/ipc` asks for the app's Origin: WebView2 sends it from the page.
  const post = await c.evaluate(`fetch("http://gl.localhost/ipc", { method: "POST", headers: { "Content-Type": "text/plain" }, body: '{"cmd":"status"}' }).then(async (r) => ({ status: r.status, ok: (await r.json()).ok }))`);
  check("POST /ipc from the app page is answered", post.status === 200 && post.ok === true, post);
  // Another port of the app's host (Tauri would trust a page there): the window stays on its page.
  await c.evaluate(`window.__stayed = true; location.href = "http://tauri.localhost:8080/"; 0`);
  await sleep(2000);
  const at = await c.evaluate(`({ origin: location.origin, same_page: !!window.__stayed })`);
  check("no navigation to another port of the app's host", at.origin === "http://tauri.localhost" && at.same_page, at);
  // The video: first frame, then a seek (range requests).
  const vid = await c.evaluate(`(async () => {
    const it = await HM.call("item", { id: "${video.id}" });
    const t0 = performance.now(); const v = HM.openViewer(it);
    await new Promise((res, rej) => { v.addEventListener("loadeddata", res, { once: true }); v.addEventListener("error", () => rej(new Error("video error " + (v.error && v.error.code))), { once: true }); setTimeout(() => rej(new Error("no loadeddata")), 15000); });
    const first = performance.now() - t0; v.pause();
    const t1 = performance.now(); v.currentTime = 6;
    await new Promise((res, rej) => { v.addEventListener("seeked", res, { once: true }); setTimeout(() => rej(new Error("no seeked")), 15000); });
    const r = { first_frame_ms: first, seek_ms: performance.now() - t1, duration: v.duration, at: v.currentTime };
    HM.closeViewer(); return r; })()`);
  check("video plays and seeks", vid.duration > 7 && Math.abs(vid.at - 6) < 0.5, vid);
  // An edit and its event.
  const before = await c.evaluate(`HM.events.length`);
  const t0 = Date.now();
  await c.evaluate(`HM.call("edit", ${J({ ids: [jpg.id], edit: { add_tags: ["e2e-태그"], annotation: "안녕하세요 한글" } })})`);
  const ev = await c.evaluate(`(async () => { const t = performance.now(); for (;;) { const e = HM.events.slice(${before}).find((x) => x.ev === "library" && (x.ids || []).includes("${jpg.id}")); if (e) return e; if (performance.now() - t > 10000) return null; await new Promise(r => setTimeout(r, 10)); } })()`);
  check("edit → library event with the item", !!ev, ev && { rev: ev.rev, ms: Date.now() - t0 });
  const item = await c.evaluate(`HM.call("item", { id: "${jpg.id}" })`);
  check("edit stored", item.tags.includes("e2e-태그") && item.annotation === "안녕하세요 한글", { tags: item.tags, annotation: item.annotation });
  // Drag out: the decrypted file where `copy` puts it (the OS drag itself needs a mouse).
  const prep = await c.evaluate(`HM.shell("prepare_drag", { ids: ["${jpg.id}"] })`);
  // `%TEMP%\gleanash-plain\<instance key>\drag\<id>\<name>` (src/plaincopies.rs; the key is a hash of the app data folder).
  const plainRoot = path.join(os.tmpdir(), "gleanash-plain");
  const plainDirs = (id) => (fs.existsSync(plainRoot) ? fs.readdirSync(plainRoot) : []).map((k) => path.join(plainRoot, k, "drag", id));
  const dragFile = plainDirs(jpg.id).map((d) => path.join(d, "pic0.jpg")).find((f) => fs.existsSync(f)) || path.join(plainRoot, "<instance>", "drag", jpg.id, "pic0.jpg");
  check("drag-out file prepared in %TEMP%\\gleanash-plain\\<instance>\\drag", prep === 1 && fs.existsSync(dragFile) && fs.readFileSync(dragFile).equals(want), dragFile);
  // Nobody dragged: the prepared copy goes after the grace time, without a call.
  const tGrace = Date.now();
  while (fs.existsSync(dragFile) && Date.now() - tGrace < 20000) await sleep(100);
  check("a prepared drag that never starts: its copy is removed after the grace time", !fs.existsSync(dragFile), { ms: Date.now() - tGrace });
  // The real drag out, with no mouse button down (nobody holds one in a test): the system drag is not started
  // (it would drop at once wherever the pointer is), the answer says so and the copy goes at once.
  const tOut = Date.now();
  const out = await c.evaluate(`HM.shell("drag_out", { ids: ["${jpg.id}"] })`).catch((e) => "error: " + e.message);
  check("drag out with the button up → \"released\", nothing started, its copy removed", out === "released" && !fs.existsSync(dragFile) && Date.now() - tOut < 5000, { out, ms: Date.now() - tOut });
  // The shell's watch of a drag inside the window: with no button down it ends at once; the page's word
  // (`now`) runs the drag all the same: with no button it does not start ("started" never comes), and "end" says why.
  const watched = await c.evaluate(`(async () => {
    const got = [];
    const un = await window.__TAURI__.event.listen("gl:shell", (e) => { if (e.payload.kind === "drag_out") got.push(e.payload); });
    await HM.shell("drag_watch", { ids: ["${jpg.id}"] });
    await new Promise((r) => setTimeout(r, 300));
    await HM.shell("drag_watch", { ids: ["${jpg.id}"], now: true });
    const t = performance.now();
    while (!got.some((x) => x.state === "end") && performance.now() - t < 5000) await new Promise((r) => setTimeout(r, 20));
    un();
    return got;
  })()`);
  check("drag watch: the page's word runs it → no \"started\", end \"released\"; its copy removed", watched.length === 1 && watched[0].state === "end" && watched[0].result === "released" && watched[0].n === 1 && !fs.existsSync(dragFile), watched);
  const none = await c.evaluate(`HM.call("plain_copies")`);
  check("plain_copies: none left, and the list names no path", none.n === 0 && none.copies.length === 0 && !JSON.stringify(none).includes("gleanash-plain"), none);
  const onTop = await c.evaluate(`HM.shell("on_top", { on: true }).then((s) => s.on_top)`);
  const offTop = await c.evaluate(`HM.shell("on_top", { on: false }).then((s) => s.on_top)`);
  check("always on top toggles", onTop === true && offTop === false, { onTop, offTop });
  const keys = await c.evaluate(`(async () => { const s = JSON.stringify(await HM.call("state")) + JSON.stringify(await HM.call("list")); return s.includes('"fk"'); })()`);
  check("no file keys in answers", !keys);
  const info = await c.evaluate(`HM.call("info")`);
  const device = info.device;
  R.device = device;
  await sleep(1500);
  const memOpen = mem(A.p.pid);
  R.mem_open = memOpen;
  check("memory with the window open", memOpen.alive, memOpen);

  // ---- close to the tray: the webview goes, the backend stays.
  // A copy made just before: closing the window removes every copy (§4), well before the grace time would.
  await c.evaluate(`HM.shell("prepare_drag", { ids: ["${jpg.id}"] })`);
  const madeAgain = fs.existsSync(dragFile);
  const tClose = Date.now();
  c.evaluate(`HM.shell("close")`).catch(() => {});
  await A.mark("window_destroyed");
  check("closing the window to the tray removes the decrypted copies", madeAgain && !fs.existsSync(dragFile) && Date.now() - tClose < 1500, { madeAgain, ms: Date.now() - tClose });
  const gone = await Promise.race([A.mark("webview_gone", 1, 15000).then((m) => ({ gone: m.x.ms })), A.mark("webview_reaped", 1, 15000).then((m) => ({ reaped: m.x.processes }))]).catch((e) => ({ error: String(e) }));
  await sleep(3000);
  const memTray = mem(A.p.pid);
  R.mem_tray = memTray; R.webview_after_close = gone;
  check("closed to the tray: no WebView2 process, the program runs", memTray.alive && memTray.webview === 0 && !A.exited, { ...memTray, ...gone, ms: Date.now() - tClose });
  // ---- a second start brings the window back.
  const tSecond = Date.now();
  const B = start([]);
  const bExit = await B.exit(15000);
  const built2 = await A.mark("window_built", 2, 20000);
  const paint2 = await A.mark("first_paint", 2, 20000);
  c = await page();
  const thumbs2 = await c.evaluate(`HM.waitFirstThumbs(20000).then(() => HM.S.total)`);
  const ft2 = await A.mark("first_thumbs", 2, 20000);
  R.reopen = { second_exit_ms: bExit && bExit.at, window_built_ms: built2.x.ms, request_to_paint_ms: paint2.x.since_asked_ms, spawn_to_paint_ms: paint2.at - (tSecond - A.t), spawn_to_thumbs_ms: ft2.at - (tSecond - A.t) };
  check("a second start brings the window back (the second copy exits)", bExit && bExit.code === 0 && thumbs2 === 4, R.reopen);
  // A second start with --background does not.
  const Cbg = start(["--background"]);
  await Cbg.exit(15000);
  await sleep(800);
  check("a second start with --background leaves it alone", A.marks.filter((m) => m.mark === "window_built").length === 2);
  // A window made again (out of the tray) takes the drops again: its own targets, the old ones revoked with the old window.
  const dts = A.marks.filter((m) => m.mark === "drop_targets");
  const targets2 = await c.evaluate(`HM.shell("test_drop_targets")`);
  check("the window made again has its own drop target registered (the first window's were revoked)", dts.length === 2 && dts[1].x.windows >= 1 && targets2 === dts[1].x.windows, { marks: dts.map((m) => m.x.windows), targets2 });
  // ---- quit from a second start: clean.
  c.close();
  const Q = start(["--quit"]);
  await Q.exit(15000);
  const aExit = await A.exit(30000);
  check("--quit: the running copy closes the library and exits", aExit && aExit.code === 0 && A.marks.some((m) => m.mark === "shut"), aExit);
  await sleep(1500);
  check("no WebView2 process left after quitting", countOrphans() === 0, countOrphans());

  // ---------------------------------------------------------------- run B: clean close kept the id
  const Bn = start(["--page", "dev", "--library", LIB, "--password", PW, "--cdp", String(PORT), "--pos", POS, "--no-sync"]);
  await Bn.mark("library_open", 1, 30000);
  c = await page();
  let d = (await c.evaluate(`HM.call("info")`)).device;
  check("after a clean quit the next open keeps the device id", d === device, { before: device, after: d });
  // The Windows session ends: the session-end window closes the library, then Windows ends the process.
  const es = ps("endsession.ps1", ["-Id", String(Bn.p.pid)]);
  await Bn.mark("session_end", 1, 5000);
  c.close();
  execFileSync("taskkill", ["/F", "/PID", String(Bn.p.pid)]);
  await Bn.exit(10000);
  killOrphans();
  check("session end handled before the process is ended", es.found && es.query === 1, es);

  const Cn = start(["--page", "dev", "--library", LIB, "--password", PW, "--cdp", String(PORT), "--pos", POS, "--no-sync"]);
  await Cn.mark("library_open", 1, 30000);
  c = await page();
  d = (await c.evaluate(`HM.call("info")`)).device;
  check("after the session end (then a kill) the id is kept", d === device, { before: device, after: d });
  // ---- a bare kill: the documented recovery (a new device id, nothing lost).
  c.close();
  execFileSync("taskkill", ["/F", "/PID", String(Cn.p.pid)]);
  await Cn.exit(10000);
  killOrphans();
  const Dn = start(["--page", "dev", "--library", LIB, "--password", PW, "--cdp", String(PORT), "--pos", POS, "--no-sync"]);
  const lo = await Dn.mark("library_open", 1, 60000);
  c = await page();
  const st = await c.evaluate(`HM.call("status")`);
  d = (await c.evaluate(`HM.call("info")`)).device;
  check("after a kill: a new device id (clean-marker rule), every item there", d !== device && st.items === 4, { before: device, after: d, items: st.items, open_ms: lo.x.ms });
  await c.evaluate(`HM.call("quit")`).catch(() => {});
  const dExit = await Dn.exit(30000);
  check("quit command: clean exit", dExit && dExit.code === 0, dExit);
  await sleep(1500);
  killOrphans();

  // ---- nothing decrypted on disk in the WebView2 profile
  const hits = [];
  const walk = (p) => { for (const e of fs.readdirSync(p, { withFileTypes: true })) { const f = path.join(p, e.name); if (e.isDirectory()) walk(f); else { try { if (fs.readFileSync(f).includes(MARKER)) hits.push(f); } catch {} } } };
  walk(path.join(PROFILE, "webview2"));
  let control = 0; for (const f of ["pic0.jpg", "pic1.jpg", "clip.mp4"]) if (fs.readFileSync(path.join(IN, f)).includes(MARKER)) control++;
  check("no plaintext marker in the WebView2 profile (control: the inputs have it)", hits.length === 0 && control === 3, { hits, control });
  for (const it of list.items) for (const d of plainDirs(it.id)) fs.rmSync(d, { recursive: true, force: true });
}

main().catch((e) => { console.error(e); R.error = String(e && e.stack || e); if (lastRun) { R.last_run = { args: lastRun.p.spawnargs, marks: lastRun.marks, exited: lastRun.exited, stderr: lastRun.err.slice(-2000) }; console.error(JSON.stringify(R.last_run).slice(0, 1500)); } }).finally(() => {
  killOrphans();
  fs.mkdirSync(path.join(CRATE, "results"), { recursive: true });
  const out = path.join(CRATE, "results", `e2e-${new Date().toISOString().replace(/[:.]/g, "-")}.json`);
  fs.writeFileSync(out, JSON.stringify(R, null, 1));
  const failed = R.checks.filter((c) => !c.ok).length;
  console.log(`\n${R.checks.length - failed}/${R.checks.length} checks passed${R.error ? " · ERROR " + R.error.split("\n")[0] : ""} → ${out}`);
  for (let i = 0; i < 20; i++) { try { fs.rmSync(TMP, { recursive: true, force: true }); break; } catch { execFileSync("powershell", ["-NoProfile", "-Command", "Start-Sleep -Milliseconds 500"]); } }
  process.exit(failed || R.error ? 1 : 0);
});
