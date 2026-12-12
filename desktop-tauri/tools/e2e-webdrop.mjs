// End-to-end run of a browser's picture dropped on the window (DESKTOP_IPC.md
// §11.5) in the real Tauri shell, driven only through WebView2 remote debugging (CDP) and the program's own ways in (command line,
// `test_drop`, `test_drag`, `test_web_drop`). No keyboard or mouse input: the window opens unfocused in the bottom-right corner, the page
// is laid out at 1200×760. `test_web_drop` makes the same event and token as a real drop (the bytes stay in the shell), the page asks
// for them with `web_drop {token, folder}`, the dispatcher adds the item.
//
//   node desktop-tauri/tools/e2e-webdrop.mjs [--shots]      (GL_EXE: another gleanash-desktop.exe)
//
// create a library → (a) a picture dropped on the grid is an item at once, its name the file's, its source the picture's address,
// the toast says so → (e) the hint "스크랩북에 추가" for a browser's drag (no paths; Firefox's temp file; none in the trash; none for
// our own drag out's copy) → (b) in the trash the drop is refused (said, nothing added, the shell's bytes are not taken) → (d) an
// address alone (count 0) is not a hang: answered → a video page's picture is a link item → (c) on a mood board the item lands where
// it was dropped (and the board's hint) → a file drop still works.
// Results: desktop-tauri/results/e2e-webdrop-<time>.json.
import { spawn, execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import zlib from "node:zlib";
import { fileURLToPath } from "node:url";
import { connect } from "./cdp.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const CRATE = path.dirname(HERE), ROOT = path.dirname(CRATE);
const EXE = process.env.GL_EXE || path.join(ROOT, "target", "release", "gleanash-desktop.exe");
const TMP = path.join(os.tmpdir(), `gl-webdrop-e2e-${process.pid}`);
const PROFILE = path.join(TMP, "app"), LIB = path.join(TMP, "lib"), IN = path.join(TMP, "in");
const PW = "webdrop-e2e-password";
const PORT = 9660 + (process.pid % 100);
const R = { exe: EXE, checks: [], timings: {}, page_errors: [] };
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const J = JSON.stringify;
function check(name, ok, detail) { R.checks.push({ name, ok: !!ok, detail }); console.log(`${ok ? "ok  " : "FAIL"} ${name}${!ok && detail !== undefined ? "  " + J(detail).slice(0, 2500) : ""}`); }

function corner() {
  try {
    const o = execFileSync("powershell", ["-NoProfile", "-Command", "Add-Type -AssemblyName System.Windows.Forms; $a=[System.Windows.Forms.Screen]::PrimaryScreen.WorkingArea; \"$($a.Right),$($a.Bottom)\""], { encoding: "utf8" }).trim().split(",").map(Number);
    return `${o[0] - 1000},${o[1] - 660},980,640`;
  } catch { return "40,40,980,640"; }
}
function start(args) {
  const t = Date.now();
  const p = spawn(EXE, args, { env: { ...process.env, GLEANASH_APPDATA: PROFILE, GLEANASH_TEST_CONTROL: "1" }, stdio: ["ignore", "pipe", "pipe"] });
  const run = { p, exited: null, err: "" };
  p.stdout.on("data", () => {});
  p.stderr.on("data", (d) => { run.err += d; });
  p.on("exit", (code) => { run.exited = { code, at: Date.now() - t }; });
  run.exit = async (ms = 30000) => { const t0 = Date.now(); while (!run.exited && Date.now() - t0 < ms) await sleep(50); return run.exited; };
  return run;
}
async function page() {
  const t0 = Date.now();
  for (let i = 0; ; i++) {
    if (Date.now() - t0 > 180000) throw new Error("the shell did not show the app");
    const c = await connect(PORT, { timeout: 30000 });
    try {
      if (await c.evaluate(`(async () => { const t = performance.now(); while (!(window.DS && document.querySelector("#app > *:not(.boot)")) && performance.now() - t < 20000) await new Promise(r => setTimeout(r, 25)); return !!window.DS || typeof DS !== "undefined"; })()`)) {
        await c.send("Emulation.setDeviceMetricsOverride", { width: 1200, height: 760, deviceScaleFactor: 1, mobile: false });
        await c.send("Runtime.enable").catch(() => {});
        c.on((m) => {
          if (m.method === "Runtime.exceptionThrown") R.page_errors.push(String(m.params.exceptionDetails.exception ? m.params.exceptionDetails.exception.description : m.params.exceptionDetails.text).slice(0, 400));
        });
        await c.evaluate(HELPERS);
        return c;
      }
    } catch (e) { if (i > 10) throw e; }
    c.close();
    await sleep(300);
  }
}
const until = async (c, expr, ms = 20000) => c.evaluate(`(async () => { const t = performance.now(); for (;;) { let v; try { v = await (${expr}); } catch (e) { v = false; } if (v) return v; if (performance.now() - t > ${ms}) return false; await new Promise(r => setTimeout(r, 50)); } })()`);
const HELPERS = `
  window.__q = (s) => document.querySelector(s);
  window.__click = (s) => { const e = typeof s === "string" ? document.querySelector(s) : s; if (!e) throw new Error("no " + s); e.click(); return true; };
  window.__type = (s, v) => { const e = document.querySelector(s); e.focus(); e.value = v; e.dispatchEvent(new Event("input", { bubbles: true })); e.dispatchEvent(new Event("change", { bubbles: true })); return true; };
  window.__toast = () => { const e = document.querySelector("#toast.show"); return e ? e.textContent : null; };
  window.__clearToast = () => { const e = document.querySelector("#toast"); e.classList.remove("show"); e.textContent = ""; return true; };
  window.__hint = () => { const h = document.querySelector("#drop-hint"); return h && h.classList.contains("on") ? h.textContent : null; };
`;

/** A PNG (the zlib and the CRC by hand; no tool needed). */
function png(w, h, seed) {
  const crcT = new Int32Array(256).map((_, n) => { let c = n; for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1; return c; });
  const crc = (b) => { let c = -1; for (const x of b) c = crcT[(c ^ x) & 255] ^ (c >>> 8); return (c ^ -1) >>> 0; };
  const chunk = (t, d) => { const b = Buffer.alloc(12 + d.length); b.writeUInt32BE(d.length, 0); b.write(t, 4); d.copy(b, 8); b.writeUInt32BE(crc(b.subarray(4, 8 + d.length)), 8 + d.length); return b; };
  const ihdr = Buffer.alloc(13); ihdr.writeUInt32BE(w, 0); ihdr.writeUInt32BE(h, 4); ihdr[8] = 8; ihdr[9] = 2;
  const raw = Buffer.alloc((w * 3 + 1) * h);
  for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) { const o = y * (w * 3 + 1) + 1 + x * 3; raw[o] = (x * 3 + seed) & 255; raw[o + 1] = (y * 5 + seed * 7) & 255; raw[o + 2] = (x ^ y ^ seed) & 255; }
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk("IHDR", ihdr), chunk("IDAT", zlib.deflateSync(raw)), chunk("IEND", Buffer.alloc(0))]);
}
// Returns once they are gone (30 s at most): a shell started while one still holds the profile's WebView2 data folder cannot make its webview.
function killOrphans() {
  try { execFileSync("powershell", ["-NoProfile", "-Command", `for ($i = 0; $i -lt 150; $i++) { $p = @(Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" | Where-Object { $_.CommandLine -like '*${PROFILE.replace(/'/g, "''")}*' }); if (-not $p.Count) { break }; $p | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }; Start-Sleep -Milliseconds 200 }`]); } catch {}
}

let A = null;
async function main() {
  if (!fs.existsSync(EXE)) throw new Error("build the shell first: node web/build.mjs && cargo build --release -p gleanash-desktop --features test-hooks");
  fs.rmSync(TMP, { recursive: true, force: true });
  for (const d of [PROFILE, IN]) fs.mkdirSync(d, { recursive: true });
  const PIC = png(160, 110, 3), PIC2 = png(120, 150, 9), PIC3 = png(90, 90, 21);
  fs.writeFileSync(path.join(IN, "file.png"), png(100, 80, 5));
  fs.writeFileSync(path.join(PROFILE, "config.json"), J({ lang: "ko", keep_running: true }));
  const web = (name, bytes, extra = {}) => `DS.shell("test_web_drop", ${J({ name, bytes_b64: bytes ? bytes.toString("base64") : "", ...extra })})`;

  // ---------------------------------------------------------------- the library
  A = start(["--library", LIB, "--cdp", String(PORT), "--pos", corner(), "--no-sync"]);
  const a = await page();
  await until(a, `__q("#w-create")`);
  await a.evaluate(`__click("#w-create")`);
  await a.evaluate(`HMUI.DK.pick = ${J(LIB)}; __q("#dir").textContent = ${J(LIB)}; __type("#lib-name", "웹 놓기 시험"); __type("#pw", ${J(PW)}); __type("#pw2", ${J(PW)}); __q("#lf").requestSubmit(); true`);
  check("create: the library window", await until(a, `__q("#d-side") && __q("#d-caption")`, 30000));
  const count = () => a.evaluate(`HMUI.S.list.length`);
  const toast = () => a.evaluate(`__toast()`);

  // ---------------------------------------------------------------- (a) on the grid: an item at once
  await a.evaluate(`__clearToast()`);
  const t0 = Date.now();
  const w1 = await a.evaluate(web("pic.png", PIC, { url: "https://example.invalid/page", src: "https://example.invalid/pic.png" }));
  check("test_web_drop answers what the page gets: a token, one file named pic.png", w1 && w1.token && w1.count === 1 && J(w1.names) === '["pic.png"]' && w1.src === "https://example.invalid/pic.png", w1);
  check("(a) the drop is an item at once", await until(a, `HMUI.S.list.length === 1`, 20000), await count());
  R.timings.web_drop_to_item_ms = Date.now() - t0;
  const it1 = await a.evaluate(`HMUI.S.list[0]`);
  check("(a) its name is the file's and its source the picture's own address", it1 && it1.name === "pic" && it1.url === "https://example.invalid/pic.png" && it1.width === 160 && it1.height === 110, it1);
  check("(a) the toast says it was added", await until(a, `(__toast() || "").includes("추가했습니다")`, 5000), await toast());
  check("(a) the picture is drawn", await until(a, `[...document.querySelectorAll(".card img")].some((i) => i.complete && i.naturalWidth > 0)`, 20000));
  check("(a) the drop's token is used once: asking again is refused", await a.evaluate(`DS.webDrop(${J(w1.token)}, "").then(() => "added", (e) => e.code)`) === "not_found");

  // ---------------------------------------------------------------- (e) the hint
  await a.evaluate(`DS.shell("test_drag", { on: true, paths: [], web: true })`);
  check("(e) a browser's drag (no paths): 스크랩북에 추가", await until(a, `__hint() === "스크랩북에 추가"`, 3000), await a.evaluate(`__hint()`));
  await a.evaluate(`DS.shell("test_drag", { on: false })`);
  check("(e) …gone when it leaves", await until(a, `__hint() === null`, 3000));
  await a.evaluate(`DS.shell("test_drag", { on: true, paths: ["C:\\\\Users\\\\x\\\\AppData\\\\Local\\\\Temp\\\\firefox\\\\x.png"], web: true })`);
  check("(e) Firefox's temp file with it: the hint too", await until(a, `__hint() === "스크랩북에 추가"`, 3000));
  await a.evaluate(`DS.shell("test_drag", { on: false })`);
  await a.evaluate(`DS.shell("test_drag", { on: true, paths: ["C:\\\\Users\\\\x\\\\AppData\\\\Local\\\\Temp\\\\gleanash-plain\\\\0123456789\\\\drag\\\\abc\\\\a.jpg"] })`);
  await sleep(300);
  check("(e) our own drag out coming back: no hint", (await a.evaluate(`__hint()`)) === null);
  await a.evaluate(`DS.shell("test_drag", { on: false })`);

  // ---------------------------------------------------------------- (b) the trash refuses
  await a.evaluate(`setView("trash"); true`);
  await a.evaluate(`DS.shell("test_drag", { on: true, paths: [], web: true })`);
  await sleep(300);
  check("(e) in the trash: no hint", (await a.evaluate(`__hint()`)) === null);
  await a.evaluate(`DS.shell("test_drag", { on: false }); __clearToast()`);
  const w2 = await a.evaluate(web("trash.png", PIC2, { src: "https://example.invalid/trash.png" }));
  check("(b) in the trash the drop is refused and said", await until(a, `(__toast() || "").includes("휴지통에는 붙여넣을 수 없습니다")`, 5000), await toast());
  await sleep(500);
  await a.evaluate(`setView("all"); true`);
  check("(b) …nothing was added", await until(a, `HMUI.S.list.length === 1`, 5000), await count());
  // The refusal came before the shell was asked: it still holds the bytes, so the same token adds them from another view.
  check("(b) …the shell was not asked: its bytes are still there to take", await a.evaluate(`DS.webDrop(${J(w2.token)}, "").then(() => true, () => false)`) && await until(a, `HMUI.S.list.length === 2`, 20000), await count());

  // ---------------------------------------------------------------- (d) an address alone
  await a.evaluate(`__clearToast()`);
  const w3 = await a.evaluate(web("", null, { url: "https://example.invalid/page-only" }));
  check("(d) an address alone: count 0, no names", w3 && w3.count === 0 && w3.names.length === 0 && w3.url === "https://example.invalid/page-only", w3);
  // The host does not exist, so nothing can be fetched: the shell answers (it does not hang) with an address-only item of that page.
  check("(d) answered, not hung: a toast and an address-only item of the page", await until(a, `__toast() !== null && __toast() !== "" && HMUI.S.list.length === 3 && HMUI.S.list.some((i) => i.url === "https://example.invalid/page-only")`, 90000), [await toast(), await a.evaluate(`HMUI.S.list.map((i) => [i.name, i.url])`)]);

  // ---------------------------------------------------------------- a video page's picture: a link item
  const w4 = await a.evaluate(web("hqdefault.jpg", PIC3, { url: "https://www.youtube.com/watch?v=dQw4w9WgXcQ", src: "https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg" }));
  check("a video page's picture: a link item of the page", await until(a, `HMUI.S.list.length === 4 && HMUI.S.list.some((i) => i.url === "https://www.youtube.com/watch?v=dQw4w9WgXcQ" && isLink(i))`, 20000), [w4, await a.evaluate(`HMUI.S.list.map((i) => [i.name, i.url])`)]);

  // ---------------------------------------------------------------- (c) on a mood board: where it was dropped
  const boardId = await a.evaluate(`DS.boardNew("웹 놓기 보드", "", [HMUI.S.list.find((i) => i.url === "https://example.invalid/pic.png").id])`);
  check("a board of the first picture", await until(a, `HMUI.S.list.length === 5`, 20000), await count());
  await a.evaluate(`openBoard(${J(boardId)}); true`);
  check("the board is open", await until(a, `!!BOARD && BOARD.root.dataset.state === "ready" && BOARD.els.length === 1`, 15000));
  await a.evaluate(`DS.shell("test_drag", { on: true, paths: [], web: true })`);
  check("(e) over the board: the board's own hint, not the grid's", await until(a, `!document.querySelector(".mboard .bd-drophint").hidden && __hint() === null`, 3000));
  await a.evaluate(`DS.shell("test_drag", { on: false })`);
  check("(e) …gone when it leaves", await until(a, `document.querySelector(".mboard .bd-drophint").hidden`, 3000));
  await a.evaluate(web("onboard.png", png(130, 100, 33), { src: "https://example.invalid/onboard.png", x: 700, y: 400 }));
  check("(c) the board takes it: a second element", await until(a, `BOARD.els.length === 2`, 20000), await a.evaluate(`BOARD.els.length`));
  await sleep(1000);
  const at = await a.evaluate(`(() => { const e = BOARD.els[BOARD.els.length - 1]; const r = document.querySelector('.mboard .bd-el[data-el="' + e.id + '"]').getBoundingClientRect(); return { cx: (r.left + r.right) / 2, cy: (r.top + r.bottom) / 2, dpr: devicePixelRatio }; })()`);
  check("(c) where it was dropped (x 700, y 400)", Math.abs(at.cx - 700 / at.dpr) <= 4 && Math.abs(at.cy - 400 / at.dpr) <= 4, at);
  check("(c) …and an entry of the library too", await a.evaluate(`DS.counts().all >= 6`));

  // ---------------------------------------------------------------- a file drop still works
  await a.evaluate(`closeLayer(BOARD.root); true`);
  await until(a, `!BOARD`, 10000);
  const before = await a.evaluate(`DS.counts().all`);
  await a.evaluate(`DS.shell("test_drop", { paths: ${J([path.join(IN, "file.png")])} })`);
  check("a file drop (paths) is an upload still", await until(a, `DS.counts().all === ${before + 1}`, 30000), [before, await a.evaluate(`DS.counts().all`)]);

  await a.evaluate(`closeAll(); true`);
  a.close();
  const Q = start(["--quit"]);
  check("quits clean", ((await A.exit(30000)) || {}).code === 0);
  await Q.exit(10000);
}

main().then(() => { check("no script errors in the page", !R.page_errors.length, R.page_errors); }).catch((e) => { console.error(e, R.page_errors); R.error = String(e && e.stack || e); if (A) console.error(A.err.slice(-1500)); }).finally(async () => {
  try { if (A && !A.exited) A.p.kill(); } catch {}
  killOrphans();
  const fails = R.checks.filter((c) => !c.ok).length + (R.error ? 1 : 0);
  fs.mkdirSync(path.join(CRATE, "results"), { recursive: true });
  fs.writeFileSync(path.join(CRATE, "results", `e2e-webdrop-${new Date().toISOString().replace(/[:.]/g, "-")}.json`), J(R, null, 1));
  for (let i = 0; i < 20; i++) { try { fs.rmSync(TMP, { recursive: true, force: true }); break; } catch { await sleep(500); } }
  console.log(fails ? `${fails} FAILED` : "all checks passed");
  process.exit(fails ? 1 : 0);
});
