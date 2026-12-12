// End-to-end run of the "풀어 둔 원본" screen (web/js/7f-plain.js) in the real Tauri shell, driven
// only through WebView2 remote debugging (CDP) and the program's own ways in (command line, `test_drop`, `test_grant`). No keyboard
// or mouse input: the window opens unfocused in the bottom-right corner, the page is laid out at 1200×760.
//
//   node desktop-tauri/tools/e2e-plain.mjs [--shots]      (GL_EXE: another gleanash-desktop.exe)
//
// create a library, drop two pictures → a pointer-down alone (`prepare_drag`) is not counted: no line, no toast → a drag that was dropped
// in a folder (`prepare_drag` + the shell's test op `test_drag_drop`: the same copies as "open original", without starting the default
// app, no OS drag) → the line "풀어 둔 원본 1개" and the first-time toast → the sheet → a file an app saved beside the copy (the test
// writes it into the copy's folder) → 지금 모두 지우기 removes the copy and keeps the file, which the sheet lists as "다른 앱이 저장한
// 파일" → 버리기 (asked first) → the line is gone; 스크랩북에 추가 (the library has one more picture); 내보내기 (a folder the shell
// does not know is refused; a granted one gets the file); nothing the page or the answers say names a path (`gleanash-plain`) → quit,
// start again with a file left → the sheet opens by itself once → 버리기 → 0.
// Results: desktop-tauri/results/e2e-plain-<time>.json. `--shots`: also writes screenshots (plain-*.png).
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
const SHOTS = process.argv.includes("--shots");
const SHOT_DIR = path.join(ROOT, "target", "shots-desktop");
const TMP = path.join(os.tmpdir(), `gl-plain-e2e-${process.pid}`);
const PROFILE = path.join(TMP, "app"), LIB = path.join(TMP, "lib"), IN = path.join(TMP, "in"), OUT = path.join(TMP, "out"), OTHER = path.join(TMP, "other");
const PW = "plain-e2e-password";
const PORT = 9560 + (process.pid % 100);
const R = { exe: EXE, checks: [], page_errors: [] };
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
async function shot(c, name) {
  if (!SHOTS) return;
  await sleep(450);
  const r = await c.send("Page.captureScreenshot", { format: "png", clip: { x: 0, y: 0, width: 1200, height: 760, scale: 1 } });
  fs.mkdirSync(SHOT_DIR, { recursive: true });
  fs.writeFileSync(path.join(SHOT_DIR, name + ".png"), Buffer.from(r.data, "base64"));
}
const HELPERS = `
  window.__q = (s) => document.querySelector(s);
  window.__click = (s) => { const e = typeof s === "string" ? document.querySelector(s) : s; if (!e) throw new Error("no " + s); e.click(); return true; };
  window.__type = (s, v) => { const e = document.querySelector(s); e.focus(); e.value = v; e.dispatchEvent(new Event("input", { bubbles: true })); e.dispatchEvent(new Event("change", { bubbles: true })); return true; };
  window.__toast = () => { const e = document.querySelector("#toast.show"); return e ? e.textContent : null; };
  window.__pill = () => { const e = document.querySelector("#d-plain"); return e && !e.hidden && getComputedStyle(e).display !== "none" ? e.textContent.trim() : null; };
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
/** A copy that counts: decrypted ahead of a drag (pointer-down), then a drag that was dropped in a folder (the shell's test op: no OS drag). */
async function dragged(c, id) {
  await c.evaluate(`DS.prepareDrag([${J(id)}])`);
  await c.evaluate(`DS.shell("test_drag_drop", { ids: [${J(id)}] })`);
}
/** The folders of the decrypted copies of this instance (the key is a hash of the app data folder): the test knows them only to play "another app". */
function copyDirs(id) {
  const root = path.join(os.tmpdir(), "gleanash-plain");
  const out = [];
  for (const k of fs.existsSync(root) ? fs.readdirSync(root) : []) for (const purpose of ["open", "copy", "drag"]) {
    const d = path.join(root, k, purpose, id);
    if (fs.existsSync(d)) out.push(d);
  }
  return out;
}
// Returns once they are gone (30 s at most): a shell started while one still holds the profile's WebView2 data folder
// cannot make its webview (0x800700AA, "the requested resource is in use").
function killOrphans() {
  try { execFileSync("powershell", ["-NoProfile", "-Command", `for ($i = 0; $i -lt 150; $i++) { $p = @(Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" | Where-Object { $_.CommandLine -like '*${PROFILE.replace(/'/g, "''")}*' }); if (-not $p.Count) { break }; $p | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }; Start-Sleep -Milliseconds 200 }`]); } catch {}
}

let A = null;
async function main() {
  if (!fs.existsSync(EXE)) throw new Error("build the shell first: node web/build.mjs && cargo build --release -p gleanash-desktop --features test-hooks");
  fs.rmSync(TMP, { recursive: true, force: true });
  for (const d of [PROFILE, IN, OUT, OTHER]) fs.mkdirSync(d, { recursive: true });
  fs.writeFileSync(path.join(IN, "one.png"), png(160, 110, 3));
  fs.writeFileSync(path.join(IN, "two.png"), png(120, 150, 9));
  fs.writeFileSync(path.join(PROFILE, "config.json"), J({ lang: "ko", keep_running: true }));
  const pos = corner();

  // ---------------------------------------------------------------- the library, two pictures
  A = start(["--library", LIB, "--cdp", String(PORT), "--pos", pos, "--no-sync"]);
  let a = await page();
  await until(a, `__q("#w-create")`);
  await a.evaluate(`__click("#w-create")`);
  await a.evaluate(`HMUI.DK.pick = ${J(LIB)}; __q("#dir").textContent = ${J(LIB)}; __type("#lib-name", "풀어 둔 원본 시험"); __type("#pw", ${J(PW)}); __type("#pw2", ${J(PW)}); __q("#lf").requestSubmit(); true`);
  check("create: the library window", await until(a, `__q("#d-side") && __q("#d-caption")`, 30000));
  check("no copy yet: no line at the bottom, no unpacked originals", (await a.evaluate(`__pill()`)) === null && (await a.evaluate(`DS.plainCopies().then((r) => r.n === 0 && r.foreign === 0 && r.copies.length === 0)`)));
  await a.evaluate(`DS.shell("test_drop", { paths: ${J([path.join(IN, "one.png"), path.join(IN, "two.png")])} })`);
  check("two pictures dropped in", await until(a, `HMUI.S.list.length === 2`, 60000));
  const ids = await a.evaluate(`HMUI.S.list.map((i) => i.id)`);
  await a.evaluate(`document.querySelector("#toast").classList.remove("show"); true`);

  // ---------------------------------------------------------------- only prepared (a pointer-down on a picture): nothing is said
  await a.evaluate(`DS.prepareDrag([${J(ids[1])}])`);
  check("a pointer-down alone: the copy is decrypted on disk", await until(a, `DS.plainCopies().then((r) => r.copies.length === 1 && r.copies[0].prepared === true)`, 10000));
  await sleep(800);
  const prepList = await a.evaluate(`DS.plainCopies()`);
  check("…but it is not counted: n 0, no line, no toast", prepList.n === 0 && (await a.evaluate(`__pill()`)) === null && (await a.evaluate(`__toast()`)) === null, { prepList, pill: await a.evaluate(`__pill()`) });
  await a.evaluate(`DS.plainClear()`);
  check("…and 지금 모두 지우기 still takes it", await until(a, `DS.plainCopies().then((r) => r.copies.length === 0)`, 10000) && copyDirs(ids[1]).length === 0);

  // ---------------------------------------------------------------- a decrypted copy: the line, the toast
  await dragged(a, ids[0]);
  check("the line: 풀어 둔 원본 1개", await until(a, `__pill() === "풀어 둔 원본 1개"`, 10000), await a.evaluate(`__pill()`));
  check("the first-time toast", await until(a, `__toast() === "원본을 이 PC에 임시로 풀었습니다. 15분 동안 쓰지 않거나 창을 닫으면 지웁니다."`, 5000), await a.evaluate(`__toast()`));
  await shot(a, "plain-pill");
  const dirs = copyDirs(ids[0]);
  check("the copy is on disk where the backend keeps it (the test looks, the page never shows)", dirs.length === 1 && fs.readdirSync(dirs[0]).length === 1, dirs);

  // ---------------------------------------------------------------- the sheet
  await a.evaluate(`__click("#d-plain")`);
  check("the line opens the sheet", await until(a, `__q("#plain #pl-copies .pl-row")`, 5000));
  const row = await a.evaluate(`__q("#plain #pl-copies .pl-row").innerText.replace(/\\s+/g, " ").trim()`);
  check("its row: the name, the use, when it goes", /드래그|끌어내기/.test(row) && /쓰이지 않으면 1[0-5]분 뒤/.test(row) && row.includes(".png"), row);
  const listed = await a.evaluate(`DS.plainCopies()`);
  // The library's own folder is on the screen on purpose (the info panel, open on the first start), and
  // this test keeps it under TMP (in AppData when run by hand): it is taken out first. Any other drive path fails.
  const noLib = (s) => [LIB, LIB.replaceAll("\\", "/")].reduce((t, l) => t.split(l).join("<library>"), s);
  const shown = noLib(await a.evaluate(`document.documentElement.outerHTML`));
  const shownText = noLib(await a.evaluate(`document.body.innerText`));
  const leaks = [...new Set([...(shown.match(/.{0,60}(gleanash-plain|%TEMP%|AppData).{0,60}/gi) || []), ...(shownText.match(/.{0,40}[A-Za-z]:\\.{0,60}/g) || [])])];
  check("no `gleanash-plain` path in the list answer or anywhere on the screen", !J(listed).includes("gleanash-plain") && leaks.length === 0, { listed, leaks });
  check("the list has ids and no path field", listed.copies.length === 1 && /^[0-9a-f]{16}$/.test(listed.copies[0].id) && !("path" in listed.copies[0]));
  await shot(a, "plain-sheet");

  // ---------------------------------------------------------------- an app saves a file next to the copy
  const saved1 = path.join(dirs[0], "edited-by-another-app.png");
  fs.writeFileSync(saved1, png(90, 90, 21));
  await a.evaluate(`__click("#pl-clear")`);
  check("지금 모두 지우기: the copy is gone, the saved file stays and is asked about first", await until(a, `__q("#plain #pl-foreign .pl-row") && !__q("#plain #pl-copies")`, 10000));
  check("…on disk: the file is still there, the copy is not", fs.existsSync(saved1) && fs.readdirSync(dirs[0]).length === 1);
  check("the line counts the file: 풀어 둔 원본 1개", (await a.evaluate(`__pill()`)) === "풀어 둔 원본 1개", await a.evaluate(`__pill()`));
  const f1 = await a.evaluate(`DS.plainCopies()`);
  check("plain_copies: foreign 1, n 0, and still no name of the file or path", f1.foreign === 1 && f1.n === 0 && !J(f1).includes("edited-by-another-app") && !J(f1).includes("gleanash-plain"), f1);
  await shot(a, "plain-foreign");
  // 버리기, after the question.
  await a.evaluate(`__click("#pl-foreign [data-act=discard]")`);
  check("버리기 asks first", await until(a, `__q("#confirm-dialog #dlg-ok")`, 5000));
  check("…nothing is deleted before the answer", fs.existsSync(saved1));
  await shot(a, "plain-discard-ask");
  await a.evaluate(`__click("#confirm-dialog #dlg-ok")`);
  check("버리기: the file is deleted, the line is gone", await until(a, `__pill() === null && !__q("#pl-foreign")`, 10000) && !fs.existsSync(saved1));
  check("…and the folders of the copy are cleaned up", copyDirs(ids[0]).length === 0, copyDirs(ids[0]));
  await a.evaluate(`closeAll(); true`);

  // ---------------------------------------------------------------- 스크랩북에 추가
  await dragged(a, ids[1]);
  await until(a, `__pill() === "풀어 둔 원본 1개"`, 10000);
  const d2 = copyDirs(ids[1])[0];
  const saved2 = path.join(d2, "saved-again.png");
  fs.writeFileSync(saved2, png(130, 70, 33));
  await a.evaluate(`DS.plainClear()`);
  await a.evaluate(`document.querySelector("#toast").classList.remove("show"); __click("#d-plain")`);
  check("a second file is listed", await until(a, `__q("#plain #pl-foreign .pl-row")`, 10000));
  await a.evaluate(`__click("#pl-foreign [data-act=add]")`);
  check("스크랩북에 추가: the library has one more picture", await until(a, `HMUI.S.list.length === 3`, 30000), await a.evaluate(`HMUI.S.list.length`));
  check("…the file is deleted and the line is gone", await until(a, `__pill() === null`, 10000) && !fs.existsSync(saved2));
  check("…the toast", await until(a, `__toast() === "스크랩북에 추가했습니다"`, 5000), await a.evaluate(`__toast()`));
  await a.evaluate(`closeAll(); true`);

  // ---------------------------------------------------------------- 내보내기: only a folder the person picked
  await dragged(a, ids[0]);
  await until(a, `__pill() === "풀어 둔 원본 1개"`, 10000);
  const d3 = copyDirs(ids[0])[0];
  const saved3 = path.join(d3, "kept.png");
  fs.writeFileSync(saved3, png(60, 60, 5));
  await a.evaluate(`DS.plainClear()`);
  const fid = await a.evaluate(`DS.plainCopies().then((r) => r.copies.find((c) => c.foreign).id)`);
  const refused = await a.evaluate(`DS.plainKeep(${J(fid)}, "export", ${J(OTHER)}).then(() => "went", (e) => e.code)`);
  check("내보내기 to a folder nobody picked is refused (not_chosen)", refused === "not_chosen" && fs.existsSync(saved3) && fs.readdirSync(OTHER).length === 0, refused);
  await a.evaluate(`DS.shell("test_grant", { paths: [${J(OUT)}] })`);
  const msg = await a.evaluate(`DS.plainKeep(${J(fid)}, "export", ${J(OUT)})`);
  check("내보내기 into the picked folder: the file is moved there", msg === "내보냈습니다" && fs.existsSync(path.join(OUT, "kept.png")) && !fs.existsSync(saved3), { msg, out: fs.readdirSync(OUT) });
  check("…nothing is left: the line is gone", await until(a, `__pill() === null`, 10000));

  // ---------------------------------------------------------------- 지금 모두 지우기 with only a copy: all gone
  await dragged(a, ids[0]);
  await until(a, `__pill() === "풀어 둔 원본 1개"`, 10000);
  await a.evaluate(`__click("#d-plain")`);
  // (the first sheet is still fading out for a moment: wait for the new one's row, not for its button)
  await until(a, `__q("#plain #pl-copies .pl-row")`, 5000);
  await a.evaluate(`__click("#plain #pl-clear")`);
  check("지금 모두 지우기: the copy goes, the line goes, the sheet closes", await until(a, `__pill() === null && !__q("#plain")`, 10000) && copyDirs(ids[0]).length === 0, { pill: await a.evaluate(`__pill()`), sheet: await a.evaluate(`(__q("#plain") || {}).innerText`), list: await a.evaluate(`DS.plainCopies()`), dirs: copyDirs(ids[0]) });
  check("…the toast says so", await until(a, `__toast() === "풀어 둔 원본을 지웠습니다"`, 5000), await a.evaluate(`__toast()`));

  // ---------------------------------------------------------------- left at the start: the sheet opens by itself
  await dragged(a, ids[1]);
  await until(a, `__pill() === "풀어 둔 원본 1개"`, 10000);
  const d4 = copyDirs(ids[1])[0];
  fs.writeFileSync(path.join(d4, "left-behind.png"), png(50, 50, 8));
  await a.evaluate(`DS.plainClear()`);
  check("a saved file is left", await until(a, `__pill() === "풀어 둔 원본 1개"`, 10000));
  const Q = start(["--quit"]);
  check("--quit: the running copy exits cleanly", ((await A.exit(30000)) || {}).code === 0);
  await Q.exit(10000);
  killOrphans();
  check("…the file is still there after the app ended (it is the person's)", fs.existsSync(path.join(d4, "left-behind.png")));
  A = start(["--library", LIB, "--cdp", String(PORT), "--pos", pos, "--no-sync"]);
  a = await page();
  await until(a, `__q("#d-side") || __q("#lf[data-mode=open] #pw") || __q("#w-open")`, 30000);
  if (!(await a.evaluate(`!!__q("#d-side")`))) {
    if (await a.evaluate(`!!__q("#w-open")`)) await a.evaluate(`__click("#w-open")`);
    await until(a, `__q("#lf[data-mode=open] #pw")`);
    await a.evaluate(`HMUI.DK.pick = ${J(LIB)}; __q("#dir").textContent = ${J(LIB)}; __type("#pw", ${J(PW)}); __q("#lf").requestSubmit(); true`);
  }
  check("started again: the sheet 풀어 둔 원본 opens by itself, with the file", await until(a, `__q("#plain #pl-foreign .pl-row")`, 30000));
  await a.evaluate(`__click("#pl-foreign [data-act=discard]")`);
  await until(a, `__q("#confirm-dialog #dlg-ok")`, 5000);
  await a.evaluate(`__click("#confirm-dialog #dlg-ok")`);
  check("버리기: nothing left", await until(a, `__pill() === null && !__q("#pl-foreign")`, 10000) && copyDirs(ids[1]).length === 0);
  check("the final list is empty", await a.evaluate(`DS.plainCopies().then((r) => r.n === 0 && r.foreign === 0 && r.copies.length === 0)`));
  await a.evaluate(`closeAll(); true`);
  a.close();
  const Q2 = start(["--quit"]);
  check("quits clean", ((await A.exit(30000)) || {}).code === 0);
  await Q2.exit(10000);
}

main().then(() => { check("no script errors in the page", !R.page_errors.length, R.page_errors); }).catch((e) => { console.error(e, R.page_errors); R.error = String(e && e.stack || e); if (A) console.error(A.err.slice(-1500)); }).finally(async () => {
  try { if (A && !A.exited) A.p.kill(); } catch {}
  killOrphans();
  const fails = R.checks.filter((c) => !c.ok).length + (R.error ? 1 : 0);
  fs.mkdirSync(path.join(CRATE, "results"), { recursive: true });
  fs.writeFileSync(path.join(CRATE, "results", `e2e-plain-${new Date().toISOString().replace(/[:.]/g, "-")}.json`), J(R, null, 1));
  // A killed WebView2 lets go of its files a moment later (EPERM): try again, as the other shell runs do.
  for (let i = 0; i < 20; i++) { try { fs.rmSync(TMP, { recursive: true, force: true }); break; } catch { await sleep(500); } }
  console.log(fails ? `${fails} FAILED` : "all checks passed");
  process.exit(fails ? 1 : 0);
});
