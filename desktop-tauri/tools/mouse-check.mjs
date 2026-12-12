// What needs a real mouse (desktop-tauri/README.md):
// files dragged from an Explorer window into the app; an item dragged out to an
// Explorer folder and into Paint; the tray icon (left click, right-click menu);
// the caption buttons (minimize, maximize, restore), dragging the window by the
// toolbar, Aero Snap to the left edge, the snap-layout flyout over the
// maximize button; the window's size and place after a close to the tray and
// after a restart. The Tauri beta in a temporary profile and library, test
// mode (CDP for reading what happened); input by tools/osinput.ps1 (the
// foreground checked before every burst), facts by tools/wininfo.ps1.
// Screenshots and results: desktop-tauri/results/mouse/.
//
//   node desktop-tauri/tools/mouse-check.mjs [--exe dist\windows\gleanash.exe]
import { spawn, spawnSync, execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import zlib from "node:zlib";
import { fileURLToPath } from "node:url";
import { connect } from "./cdp.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.dirname(path.dirname(HERE));
const argv = process.argv.slice(2);
const arg = (k, d) => { const i = argv.indexOf("--" + k); return i >= 0 ? argv[i + 1] : d; };
const EXE = path.resolve(arg("exe", path.join(ROOT, "dist", "windows", "gleanash.exe")));
const ONLY = arg("only", "");
const OUT = path.join(ROOT, "desktop-tauri", "results", "mouse");
const TMP = path.join(os.tmpdir(), `gl-mouse-${process.pid}`);
const PROFILE = path.join(TMP, "app"), LIB = path.join(TMP, "lib"), IN = path.join(TMP, "from-explorer"), OUTDIR = path.join(TMP, "to-explorer"), PW = "mouse-check-password";
const PORT = 9500 + (process.pid % 200);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const J = JSON.stringify;
const R = [];
const check = (name, ok, detail) => { R.push({ name, ok: !!ok, detail }); console.log(`${ok ? "verified" : "FAILED  "} ${name}${detail !== undefined ? "  " + J(detail).slice(0, 300) : ""}`); };
const want = (k) => !ONLY || ONLY.split(",").includes(k);
fs.mkdirSync(OUT, { recursive: true });

function ps(file, args) {
  const r = spawnSync("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", path.join(HERE, file), ...args], { encoding: "utf8", timeout: 120000 });
  const lines = (r.stdout || "").split(/\r?\n/).filter((l) => l.startsWith("{")).map((l) => JSON.parse(l));
  if (r.status !== 0) throw new Error(`${file} exit ${r.status}: ${r.stdout} ${r.stderr}`);
  return lines;
}
const info = (...a) => ps("wininfo.ps1", a)[0];
let stepN = 0;
function input(pid, steps, extra = []) {
  const f = path.join(TMP, `steps-${++stepN}.json`);
  fs.writeFileSync(f, J(steps));
  return ps("osinput.ps1", ["-TargetPid", String(pid), "-Steps", f, "-ShotDir", OUT, ...extra]);
}
/** A drag in screen coordinates: down, a few moves (the system drag starts after the threshold), up. */
// Then a short hover over the target with small moves: drop targets that answer DragOver
// asynchronously (Chromium, Paint) accept the drop only once they have answered one.
const dragSteps = (a, b, n = 14) => [{ down: a, screen: true, delay: 80 }, ...Array.from({ length: n }, (_, i) => ({ move: [Math.round(a[0] + ((b[0] - a[0]) * (i + 1)) / n), Math.round(a[1] + ((b[1] - a[1]) * (i + 1)) / n)], screen: true, delay: 45 })),
  ...[6, -6, 4, -4, 2, 0].map((d) => ({ move: [b[0] + d, b[1] + d], screen: true, delay: 150 })), { wait: 300 }, { up: b, screen: true, delay: 300 }];
const mid = (r) => [Math.round(r.x + r.w / 2), Math.round(r.y + r.h / 2)];
function png(w, h, seed) {
  const rw = w * 3 + 1, raw = Buffer.alloc(rw * h);
  for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) raw.set([(x * seed) & 255, (y * 3) & 255, (seed * 40) & 255], y * rw + 1 + x * 3);
  const T = new Uint32Array(256).map((_, n) => { let c = n; for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1; return c >>> 0; });
  const crc = (b) => { let c = 0xffffffff; for (const x of b) c = T[(c ^ x) & 255] ^ (c >>> 8); return (c ^ 0xffffffff) >>> 0; };
  const ch = (t, d) => { const l = Buffer.alloc(4); l.writeUInt32BE(d.length); const td = Buffer.concat([Buffer.from(t), d]); const c = Buffer.alloc(4); c.writeUInt32BE(crc(td)); return Buffer.concat([l, td, c]); };
  const ih = Buffer.alloc(13); ih.writeUInt32BE(w, 0); ih.writeUInt32BE(h, 4); ih[8] = 8; ih[9] = 2;
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), ch("IHDR", ih), ch("IDAT", zlib.deflateSync(raw)), ch("IEND", Buffer.alloc(0))]);
}

const procs = [], opened = [];
let app = null, c = null;
const env = () => ({ ...process.env, GLEANASH_APPDATA: PROFILE, GLEANASH_TEST_CONTROL: "1" });
async function page() {
  for (let i = 0; ; i++) {
    try { const x = await connect(PORT, { timeout: 30000 }); await x.evaluate(`(async () => { while (!window.HMUI || !(document.querySelector("#d-side") || document.querySelector("#w-create"))) await new Promise(r => setTimeout(r, 50)); })()`); return x; }
    catch (e) { if (i > 5) throw e; await sleep(500); }
  }
}
function startApp(args = []) {
  const p = spawn(EXE, ["--cdp", String(PORT), "--no-sync", ...args], { env: env(), stdio: "ignore" });
  procs.push(p);
  return p;
}
/** A page element's centre in screen pixels. */
async function el(sel) {
  const r = await c.evaluate(`(() => { const e = document.querySelector(${J(sel)}); if (!e) return null; const b = e.getBoundingClientRect(); return { x: b.left, y: b.top, w: b.width, h: b.height, dpr: devicePixelRatio }; })()`);
  if (!r) throw new Error("no " + sel);
  const w = info("-ProcId", String(app.pid));
  return [Math.round(w.client.x + (r.x + r.w / 2) * r.dpr), Math.round(w.client.y + (r.y + r.h / 2) * r.dpr)];
}
const list = () => c.evaluate(`HMUI.S.list.length`);
async function waitFor(fn, ms = 15000) { const t = Date.now(); for (;;) { const v = await fn(); if (v) return v; if (Date.now() - t > ms) return false; await sleep(200); } }
const work = () => ps("wininfo.ps1", ["-Title", "\u0000none"]) && null;

async function main() {
  fs.rmSync(TMP, { recursive: true, force: true });
  for (const d of [PROFILE, IN, OUTDIR]) fs.mkdirSync(d, { recursive: true });
  fs.writeFileSync(path.join(PROFILE, "config.json"), J({ lang: "ko", keep_running: true }));
  for (let i = 1; i <= 2; i++) fs.writeFileSync(path.join(IN, `from-explorer-${i}.png`), png(500 + i * 40, 360, i * 7));
  const first = path.join(TMP, "first.png");
  fs.writeFileSync(first, png(640, 480, 3));
  // ---- the app: a library with one picture, window on the right half
  app = startApp(["--library", LIB]);
  c = await page();
  await c.evaluate(`(async () => { document.querySelector("#w-create").click(); await new Promise(r => setTimeout(r, 200)); HMUI.DK.pick = ${J(LIB)};
    const set = (s, v) => { const e = document.querySelector(s); e.value = v; e.dispatchEvent(new Event("input", { bubbles: true })); };
    set("#pw", ${J(PW)}); set("#pw2", ${J(PW)}); document.querySelector("#lf").requestSubmit();
    while (!document.querySelector("#d-side")) await new Promise(r => setTimeout(r, 50));
    await DS.shell("test_drop", { paths: [${J(first)}] });
    while (HMUI.S.list.length < 1) await new Promise(r => setTimeout(r, 50)); })()`);
  const scr = await c.evaluate(`({ w: screen.availWidth * devicePixelRatio, h: screen.availHeight * devicePixelRatio, dpr: devicePixelRatio })`);
  const W = Math.round(scr.w), H = Math.round(scr.h);
  const mine = info("-ProcId", String(app.pid));
  info("-Place", String(mine.hwnd), "-To", `${Math.round(W * 0.42)},${Math.round(H * 0.06)},${Math.round(W * 0.56)},${Math.round(H * 0.86)}`);
  await sleep(600);

  // ---------------------------------------------------------------- files from Explorer into the app
  if (want("in")) {
    spawn("explorer.exe", [IN], { detached: true, stdio: "ignore" }).unref();
    let ex = await waitFor(async () => { const x = info("-Explorer", IN, "-Item", "from-explorer-1.png"); return x && !x.none && x.item ? x : null; }, 15000);
    if (!ex) { check("Explorer window with the files", false); } else {
      opened.push(ex.hwnd);
      info("-Place", String(ex.hwnd), "-To", `${Math.round(W * 0.02)},${Math.round(H * 0.06)},${Math.round(W * 0.38)},${Math.round(H * 0.6)}`);
      await sleep(800);
      ex = info("-Explorer", IN, "-Item", "from-explorer-1.png");
      const n0 = await list();
      const target = await el("#main");
      input(ex.pid, [{ wait: 200 }, ...dragSteps(mid(ex.item), target), { wait: 400 }, { shot: "drag-in-after", region: [0, 0, W, H] }], ["-Hwnd", String(ex.hwnd)]);
      check("drag a file from Explorer into the window → added", await waitFor(async () => (await list()) === n0 + 1, 20000), { before: n0, after: await list() });
      info("-Close", String(ex.hwnd));
    }
  }
  // ---------------------------------------------------------------- an item out to an Explorer folder, and into Paint
  const OUTS = (process.env.MC_OUT || "explorer,paint,browser").split(",");
  if (want("out") && OUTS.includes("browser") && OUTS[0] === "browser") await outBrowser();
  if (want("out") && OUTS.includes("explorer")) {
    spawn("explorer.exe", [OUTDIR], { detached: true, stdio: "ignore" }).unref();
    let ex = await waitFor(async () => { const x = info("-Explorer", OUTDIR, "-Item", "x"); return x && !x.none && x.list ? x : null; }, 15000);
    if (!ex) check("Explorer window for the drop", false); else {
      opened.push(ex.hwnd);
      info("-Place", String(ex.hwnd), "-To", `${Math.round(W * 0.02)},${Math.round(H * 0.06)},${Math.round(W * 0.38)},${Math.round(H * 0.6)}`);
      await sleep(800);
      ex = info("-Explorer", OUTDIR, "-Item", "x");
      const card = await el(".card");
      input(app.pid, [...dragSteps(card, mid(ex.list), 18), { wait: 800 }, { shot: "drag-out-explorer", region: [0, 0, W, H] }]);
      const files = await waitFor(async () => { const f = fs.readdirSync(OUTDIR); return f.length ? f : null; }, 15000);
      check("drag an item out of the window into an Explorer folder → the original file there", files && files.length === 1 && fs.statSync(path.join(OUTDIR, files[0])).size > 1000, files);
      info("-Close", String(ex.hwnd));
    }
  }
  if (want("out") && OUTS.includes("paint")) {
    // Paint: the picture opens there.
    spawn("cmd.exe", ["/c", "start", "", "mspaint"], { detached: true, stdio: "ignore" }).unref(); // an app execution alias: through the shell
    let paint = await waitFor(async () => { const x = info("-Title", "그림판"); const y = x && !x.none ? x : info("-Title", "Paint"); return y && !y.none ? y : null; }, 20000);
    if (!paint) check("Paint started", false); else {
      opened.push(paint.hwnd);
      info("-Place", String(paint.hwnd), "-To", `${Math.round(W * 0.02)},${Math.round(H * 0.06)},${Math.round(W * 0.38)},${Math.round(H * 0.6)}`);
      await sleep(1500);
      paint = (() => { const x = info("-Title", "그림판"); return x && !x.none ? x : info("-Title", "Paint"); })();
      const card = await el(".card");
      const name = await c.evaluate(`HMUI.S.list.find((i) => document.querySelector(".card").dataset.id === i.id).name`);
      input(app.pid, [...dragSteps(card, [paint.rect.x + Math.round(paint.rect.w / 2), paint.rect.y + Math.round(paint.rect.h / 2)], 18), { wait: 2000 }, { shot: "drag-out-paint", region: [0, 0, W, H] }]);
      const t = await waitFor(async () => { const x = info("-Title", paint.title.includes("그림판") ? "그림판" : "Paint"); return x && !x.none && x.title.includes(name) ? x.title : null; }, 15000);
      check("drag an item out into Paint → Paint opens that picture", !!t, { title: t || (info("-Title", "그림판") || {}).title, name });
      info("-Close", String(paint.hwnd));
    }
  }
  if (want("out") && OUTS.includes("browser") && OUTS[0] !== "browser") await outBrowser();
  async function outBrowser() {
    // A browser upload field (Edge, its own throwaway profile): the page names the file dropped on it.
    const up = path.join(TMP, "upload.html");
    fs.writeFileSync(up, `<!doctype html><meta charset=utf-8><title>upload-wait</title><body style="margin:0;font:20px sans-serif">
      <label style="display:grid;place-items:center;position:fixed;inset:0;border:4px dashed #888">drop here<input type=file id=f style="position:fixed;inset:0;opacity:0"></label>
      <script>const f = document.getElementById("f"); f.onchange = () => { document.title = "upload-got " + [...f.files].map((x) => x.name + " " + x.size).join(","); };
      addEventListener("dragover", (e) => e.preventDefault()); addEventListener("drop", (e) => { e.preventDefault(); document.title = "upload-got " + [...e.dataTransfer.files].map((x) => x.name + " " + x.size).join(","); });</script>`);
    const EDGE = "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe";
    const edge = spawn(EDGE, [`--user-data-dir=${path.join(TMP, "edge")}`, "--no-first-run", "--no-default-browser-check", "--disable-sync", "--disable-features=msImplicitSignin,msEdgeOnRampFRE,msSigninPromo", `--app=file:///${up.replace(/\\/g, "/")}`, `--window-position=${Math.round(W * 0.02 / scr.dpr)},${Math.round(H * 0.06 / scr.dpr)}`, `--window-size=${Math.round(W * 0.36 / scr.dpr)},${Math.round(H * 0.5 / scr.dpr)}`], { stdio: "ignore" });
    procs.push(edge);
    let br = await waitFor(async () => { const x = info("-Title", "upload-wait"); return x && !x.none ? x : null; }, 20000);
    if (!br) check("Edge with an upload field", false); else {
      opened.push(br.hwnd);
      await sleep(1000);
      const card = await el(".card");
      const name = await c.evaluate(`HMUI.S.list.find((i) => document.querySelector(".card").dataset.id === i.id).name`);
      input(app.pid, [...dragSteps(card, [br.rect.x + Math.round(br.rect.w / 2), br.rect.y + Math.round(br.rect.h / 2)], 18), { wait: 1500 }, { shot: "drag-out-browser", region: [0, 0, W, H] }]);
      const t = await waitFor(async () => { const x = info("-Title", "upload-got"); return x && !x.none ? x.title : null; }, 10000);
      check("drag an item out into a browser's upload field → the page has the file", !!t && t.includes(name), { title: t, name });
    }
  }
  // ---------------------------------------------------------------- caption buttons, moving the window, snap, the snap-layout flyout
  if (want("caption")) {
    const w0 = info("-ProcId", String(app.pid));
    input(app.pid, [{ click: await el("#w-max"), screen: true, delay: 600 }]);
    check("maximize button → maximized", await waitFor(async () => info("-ProcId", String(app.pid)).zoomed, 5000));
    input(app.pid, [{ click: await el("#w-max"), screen: true, delay: 600 }]);
    check("…again → the previous size", await waitFor(async () => { const x = info("-ProcId", String(app.pid)); return !x.zoomed && Math.abs(x.rect.w - w0.rect.w) < 4 && Math.abs(x.rect.h - w0.rect.h) < 4; }, 5000));
    input(app.pid, [{ click: await el("#w-min"), screen: true, delay: 600 }]);
    check("minimize button → minimized", await waitFor(async () => info("-ProcId", String(app.pid)).iconic, 5000));
    // Back: a second start brings the window up (as the tray's 열기 does).
    spawn(EXE, [], { env: env(), stdio: "ignore" });
    await waitFor(async () => !info("-ProcId", String(app.pid)).iconic, 8000);
    await sleep(500);
    // Drag by the toolbar's empty part.
    const w1 = info("-ProcId", String(app.pid));
    const grip = await el("#d-toolbar .d-fill");
    input(app.pid, dragSteps(grip, [grip[0] - 120, grip[1] + 60], 10));
    const w2 = info("-ProcId", String(app.pid));
    check("drag the window by the toolbar", Math.abs(w2.rect.x - (w1.rect.x - 120)) < 12 && Math.abs(w2.rect.y - (w1.rect.y + 60)) < 12, { before: w1.rect, after: w2.rect });
    // Aero Snap: to the left edge.
    const g2 = await el("#d-toolbar .d-fill");
    input(app.pid, [...dragSteps(g2, [1, Math.round(H / 2)], 16), { wait: 900 }, { shot: "snap-left", region: [0, 0, W, H] }]);
    const w3 = info("-ProcId", String(app.pid));
    check("drag to the left edge → snapped to the left half", w3.rect.x <= 8 && Math.abs(w3.rect.w - W / 2) < W * 0.06 && w3.rect.h > H * 0.9, w3.rect);
    // Press Escape on any snap assist that opened, then put the window back.
    input(app.pid, [{ vk: "ESCAPE" }, { wait: 300 }]);
    info("-Place", String(w3.hwnd), "-To", `${Math.round(W * 0.42)},${Math.round(H * 0.06)},${Math.round(W * 0.56)},${Math.round(H * 0.86)}`);
    await sleep(800);
    // Hover the maximize button: the snap-layout flyout (Windows 11).
    const mx = await el("#w-max");
    input(app.pid, [{ move: [mx[0] - 30, mx[1] + 40], screen: true, delay: 200 }, { move: mx, screen: true, delay: 1800 }, { shot: "snap-layout-hover", region: [Math.max(0, mx[0] - 700), 0, 900, 520] }]);
    const hover = await c.evaluate(`(() => { const b = document.querySelector("#w-max"); return b.classList.contains("hover") || b.matches(":hover"); })()`);
    check("the pointer over the maximize button: its hover shows (the page's own, or the shell's sink with GLEANASH_SNAP_SINK=1)", hover);
    input(app.pid, [{ move: [mx[0] - 300, mx[1] + 300], screen: true, delay: 500 }]);
  }
  // ---------------------------------------------------------------- close to the tray, the tray icon, place remembered
  if (want("tray")) {
    const before = info("-ProcId", String(app.pid));
    input(app.pid, [{ click: await el("#w-close"), screen: true, delay: 800 }]);
    check("× → to the tray (window gone, process running)", await waitFor(async () => info("-ProcId", String(app.pid)).none && app.exitCode === null, 8000));
    const tray = info("-TrayPid", String(app.pid));
    if (!tray || tray.none) check("tray icon: found", false, tray);
    else {
      check("tray icon: found (Shell_NotifyIconGetRect)", true, tray.rect);
      // The icon belongs to explorer's taskbar: send the clicks with the taskbar as the target.
      const shellPid = Number(execFileSync("powershell", ["-NoProfile", "-Command", "(Get-Process explorer | Sort-Object StartTime | Select-Object -First 1).Id"], { encoding: "utf8" }).trim());
      // Windows 11 puts a new icon in the overflow: its rectangle is then the "^" button's. Open
      // the overflow and ask again (the icon's own rectangle while the flyout shows).
      const iconAt = () => {
        const t1 = info("-TrayPid", String(app.pid));
        input(shellPid, [{ click: mid(t1.rect), screen: true, delay: 800 }], ["-Hwnd", "0"]);
        const t2 = info("-TrayPid", String(app.pid));
        const moved = t2 && !t2.none && (t2.rect.x !== t1.rect.x || t2.rect.y !== t1.rect.y);
        return { at: mid(moved ? t2.rect : t1.rect), overflow: moved, first: t1.rect, second: t2 && t2.rect };
      };
      let w = iconAt();
      R.push({ name: "tray icon place", ok: true, detail: w });
      input(shellPid, [{ click: w.at, screen: true, button: "right", delay: 900 }, { shot: "tray-menu", region: [Math.max(0, w.at[0] - 500), Math.max(0, w.at[1] - 620), 700, 660] }, { vk: "ESCAPE" }, { wait: 300 }, { vk: "ESCAPE" }], ["-Hwnd", "0"]);
      w = w.overflow ? iconAt() : w;
      const at = w.at;
      input(shellPid, [{ click: at, screen: true, delay: 400 }], ["-Hwnd", "0"]);
      const back = await waitFor(async () => { const x = info("-ProcId", String(app.pid)); return x && !x.none ? x : null; }, 10000);
      check("tray icon left click → the window again", !!back);
      if (back) check("…at the same size and place", Math.abs(back.rect.x - before.rect.x) < 6 && Math.abs(back.rect.w - before.rect.w) < 6 && Math.abs(back.rect.h - before.rect.h) < 6, { before: before.rect, after: back.rect });
    }
    // A restart: quit, start again → the same place.
    c = await page();
    const r0 = info("-ProcId", String(app.pid));
    await c.evaluate(`DS.quit()`).catch(() => {});
    await waitFor(async () => app.exitCode !== null, 15000);
    app = startApp(["--library", LIB, "--password", PW]);
    c = await page();
    await sleep(800);
    const r1 = info("-ProcId", String(app.pid));
    check("restart → the window at the same size and place", r1 && !r1.none && Math.abs(r1.rect.x - r0.rect.x) < 6 && Math.abs(r1.rect.y - r0.rect.y) < 6 && Math.abs(r1.rect.w - r0.rect.w) < 6, { before: r0.rect, after: r1.rect });
  }
}

main().catch((e) => { console.error(e); R.push({ name: "error", ok: false, detail: String(e.stack || e) }); }).finally(async () => {
  try { if (c) await c.evaluate(`DS.quit()`).catch(() => {}); } catch {}
  await sleep(2000);
  for (const h of opened) { try { info("-Close", String(h)); } catch {} }
  for (const p of procs) if (p.exitCode === null) { try { execFileSync("taskkill", ["/F", "/T", "/PID", String(p.pid)]); } catch {} }
  try { execFileSync("powershell", ["-NoProfile", "-Command", `Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" | Where-Object { $_.CommandLine -like '*${PROFILE}*' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }`]); } catch {}
  const f = path.join(OUT, `mouse-${new Date().toISOString().replace(/[:.]/g, "-")}.json`);
  fs.writeFileSync(f, J(R, null, 1));
  for (let i = 0; i < 20; i++) { try { fs.rmSync(TMP, { recursive: true, force: true }); break; } catch { await sleep(500); } }
  console.log(`${R.filter((r) => r.ok).length}/${R.length} → ${f}`);
  process.exit(0);
});
