// End-to-end run of the backup, roll-back and new-scrapbook screens (web/js/7c-backup.js, 7c-restore.js, 7-desktop.js) in the real Tauri shell, driven only through
// WebView2 remote debugging (CDP) and the program's own ways in (command line, `test_drop`, `test_grant`). No keyboard or mouse
// input: the window opens unfocused in the bottom-right corner, the page is laid out at 1200×760.
//
//   node desktop-tauri/tools/e2e-restore.mjs [--shots]      (GL_EXE: the gleanash-desktop.exe, built with --features test-hooks;
//                                                            default target/release, else target/debug)
//
// create a scrapbook with two pictures → 백업: the folder chosen with no password, 지금 백업, the line "아직 스크랩북 비밀번호로 열 수
// 없습니다" → 비밀번호 넣기… → the line is gone → the list "날짜별 사본" (one row), 고정 / 고정 풀기 → (the test files today's copy as
// yesterday's) → edit one picture, delete one, add one → 이 날짜로 되돌리기… on today's copy: blocked ("today") → on yesterday's:
// the numbers (되돌릴 1, 다시 살릴 1, 그대로 둘 1) and the warning → 되돌리기 → the result, the pinned copy from just before → the
// scrapbook is as yesterday's (plus the new picture) → 백업에서 원본 채우기 → the settings: the password sentence → 닫기 → the start
// screen "백업으로 새 스크랩북 만들기": a wrong password says so and writes nothing; the right one shows the copies, the empty
// folder and the new password → the new scrapbook opens with the steps → 새 스크랩북으로 옮기기… (the probe's numbers, the
// passwords asked twice) → the moved scrapbook opens with the steps.
// Results: desktop-tauri/results/e2e-restore-<time>.json. `--shots`: also writes screenshots (restore-*.png).
import { spawn, execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import zlib from "node:zlib";
import { fileURLToPath } from "node:url";
import { connect } from "./cdp.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const CRATE = path.dirname(HERE), ROOT = path.dirname(CRATE);
const EXE = process.env.GL_EXE || [path.join(ROOT, "target", "release", "gleanash-desktop.exe"), path.join(ROOT, "target", "debug", "gleanash-desktop.exe")].find((p) => fs.existsSync(p)) || path.join(ROOT, "target", "release", "gleanash-desktop.exe");
const SHOTS = process.argv.includes("--shots");
const SHOT_DIR = path.join(ROOT, "target", "shots-desktop");
const TMP = path.join(os.tmpdir(), `gl-restore-e2e-${process.pid}`);
const PROFILE = path.join(TMP, "app"), LIB = path.join(TMP, "lib"), IN = path.join(TMP, "in"), USB = path.join(TMP, "usb"), NEW1 = path.join(TMP, "new1"), NEW2 = path.join(TMP, "new2");
const PW = "restore-e2e-password", PW_NEW = "another-password-1", PW_MOVED = "moved-password-2";
const PORT = 9660 + (process.pid % 100);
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
  window.__txt = (s) => { const e = document.querySelector(s); return e ? e.innerText.replace(/\\s+/g, " ").trim() : null; };
  window.__click = (s) => { const e = typeof s === "string" ? document.querySelector(s) : s; if (!e) throw new Error("no " + s); e.click(); return true; };
  window.__type = (s, v) => { const e = document.querySelector(s); e.focus(); e.value = v; e.dispatchEvent(new Event("input", { bubbles: true })); e.dispatchEvent(new Event("change", { bubbles: true })); return true; };
  window.__day = (back) => { const d = new Date(Date.now() - back * 864e5), p = (n) => String(n).padStart(2, "0"); return d.getFullYear() + "-" + p(d.getMonth() + 1) + "-" + p(d.getDate()); };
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
// Returns once they are gone (30 s at most): a shell started while one still holds the profile's WebView2 data folder
// cannot make its webview (0x800700AA, "the requested resource is in use").
function killOrphans() {
  try { execFileSync("powershell", ["-NoProfile", "-Command", `for ($i = 0; $i -lt 150; $i++) { $p = @(Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" | Where-Object { $_.CommandLine -like '*${PROFILE.replace(/'/g, "''")}*' }); if (-not $p.Count) { break }; $p | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }; Start-Sleep -Milliseconds 200 }`]); } catch {}
}

let A = null;
async function main() {
  if (!fs.existsSync(EXE)) throw new Error("build the shell first: node web/build.mjs && cargo build -p gleanash-desktop --features test-hooks");
  fs.rmSync(TMP, { recursive: true, force: true });
  for (const d of [PROFILE, IN, USB]) fs.mkdirSync(d, { recursive: true });
  for (const [n, seed] of [["one", 3], ["two", 9], ["three", 21]]) fs.writeFileSync(path.join(IN, n + ".png"), png(160 + seed, 110, seed));
  fs.writeFileSync(path.join(PROFILE, "config.json"), J({ lang: "ko", keep_running: true }));
  const pos = corner();

  // ---------------------------------------------------------------- the scrapbook, two pictures
  A = start(["--library", LIB, "--cdp", String(PORT), "--pos", pos, "--no-sync"]);
  const a = await page();
  await until(a, `__q("#w-create")`);
  await a.evaluate(`__click("#w-create")`);
  await a.evaluate(`HMUI.DK.pick = ${J(LIB)}; __q("#dir").textContent = ${J(LIB)}; __type("#lib-name", "되돌리기 시험"); __type("#pw", ${J(PW)}); __type("#pw2", ${J(PW)}); __q("#lf").requestSubmit(); true`);
  check("create: the scrapbook window", await until(a, `__q("#d-side") && __q("#d-caption")`, 30000));
  await a.evaluate(`DS.shell("test_grant", { paths: [${J(USB)}, ${J(TMP)}] })`);
  await a.evaluate(`DS.shell("test_drop", { paths: ${J([path.join(IN, "one.png"), path.join(IN, "two.png")])} })`);
  check("two pictures dropped in", await until(a, `HMUI.S.list.length === 2`, 60000));
  const named = await a.evaluate(`(async () => { const l = HMUI.S.list.map((i) => ({ id: i.id, name: i.name })); await DS.call("edit", { ids: [l[0].id], edit: { name: "Sunset" } }); await DS.call("edit", { ids: [l[1].id], edit: { name: "Harbour" } }); return l; })()`);
  const [idA, idB] = named.map((x) => x.id);
  check("named Sunset and Harbour", await until(a, `(DS.get(${J(idA)}) || {}).name === "Sunset" && (DS.get(${J(idB)}) || {}).name === "Harbour"`, 10000));

  // ---------------------------------------------------------------- 백업: no password the first time
  await a.evaluate(`DS.pickFolder = async () => ${J(USB)}; __click("#d-settings")`);
  await until(a, `__q("#settings #s-backup")`);
  await a.evaluate(`__click("#settings #s-backup")`);
  check("백업: nothing set up; a password field that may stay empty; the reason for backups", await until(a, `__q("#backup #bk-none") && __q("#backup #bk-pw") && /되돌리려면 백업이 필요합니다/.test(__txt("#bk-why"))`, 10000), await a.evaluate(`__txt("#backup")`));
  await shot(a, "restore-backup-none");
  await a.evaluate(`__click("#bk-pick")`);
  check("folder picked (no password)", await until(a, `(DS.backupState() || {}).dest && __q("#bk-now") && !__q("#bk-now").disabled && !__q("#bk-pw")`, 10000));
  await a.evaluate(`__click("#bk-now")`);
  check("지금 백업 with no password: made (this scrapbook was made with its password, so the key is under it already: no line)", await until(a, `__q("#backup #bk-ok") && !__q("#bk-pw-need")`, 120000), await a.evaluate(`__txt("#backup")`));
  // A backup whose key no password has wrapped (the scrapbook was opened with a remembered key): the state is faked here, the click is real.
  await a.evaluate(`window.__bk = DS.backup; DS.backup = async () => { const b = await window.__bk(); return { ...b, last: { ...b.last, password_needed: true } }; }; renderBackup(); true`);
  check("password_needed: the line's words and its button", await until(a, `__q("#bk-pw-need #bk-pw-give") && /아직 스크랩북 비밀번호로 열 수 없습니다. 이 PC의 기기를 모두 잃으면 열 수 없습니다/.test(__txt("#bk-pw-need"))`, 10000), await a.evaluate(`__txt("#backup")`));
  await shot(a, "restore-password-needed");
  await a.evaluate(`__click("#bk-pw-give")`);
  await until(a, `__q("#bk-pw-dialog #bk-pw-in")`);
  await a.evaluate(`DS.backup = window.__bk; __type("#bk-pw-in", ${J(PW)}); __click("#bk-pw-ok")`);
  check("비밀번호 넣기…: a backup with the password; the line is gone", await until(a, `__q("#backup #bk-ok") && !__q("#bk-pw-need") && !BK.running && !__q("#bk-pw-dialog")`, 120000), await a.evaluate(`__txt("#backup")`));
  BACKUP_DEST = await a.evaluate(`DS.backupState().dest`);

  // ---------------------------------------------------------------- the dated copies
  const today = await a.evaluate(`__day(0)`), yesterday = await a.evaluate(`__day(1)`);
  check("날짜별 사본: one row, today's, with its number of records", await until(a, `document.querySelectorAll("#bk-gens .row.gen").length === 1 && __q('#bk-gens [data-gen="${today}"]') && /기록 [1-9]/.test(__txt("#bk-gens"))`, 10000), await a.evaluate(`__txt("#bk-gens")`));
  await a.evaluate(`__click('#bk-gens [data-pin="${today}"]')`);
  check("고정: the row says 고정됨, the button 고정 풀기", await until(a, `/고정됨/.test(__txt("#bk-gens")) && __txt('#bk-gens [data-pin]') === "고정 풀기"`, 10000), await a.evaluate(`__txt("#bk-gens")`));
  await shot(a, "restore-gens");
  await a.evaluate(`__click('#bk-gens [data-pin="${today}"]')`);
  check("고정 풀기: back to 고정", await until(a, `!/고정됨/.test(__txt("#bk-gens")) && __txt('#bk-gens [data-pin]') === "고정"`, 10000));
  // Yesterday's copy: today's file filed under yesterday (the dump is bound to the scrapbook, not to its day).
  const gens = path.join(BACKUP_DEST, "gens");
  fs.copyFileSync(path.join(gens, today + ".bin"), path.join(gens, yesterday + ".bin"));
  const mfPath = path.join(BACKUP_DEST, "backup.json"), mf = JSON.parse(fs.readFileSync(mfPath, "utf8"));
  mf.gens[yesterday] = { ...mf.gens[today] };
  fs.writeFileSync(mfPath, J(mf));
  await a.evaluate(`closeTop(); true`);
  await sleep(300);

  // ---------------------------------------------------------------- what the damage looks like: one edited, one deleted, one new
  await a.evaluate(`(async () => { await DS.call("edit", { ids: [${J(idA)}], edit: { name: "Overwritten" } }); await DS.call("edit", { ids: [${J(idB)}], edit: { trash: true } }); await DS.call("empty_trash"); })()`);
  await a.evaluate(`DS.shell("test_drop", { paths: ${J([path.join(IN, "three.png")])} })`);
  check("edited, deleted and added since the copy", await until(a, `(DS.get(${J(idA)}) || {}).name === "Overwritten" && !DS.get(${J(idB)}) && HMUI.S.list.length === 2`, 30000), await a.evaluate(`HMUI.S.list.map((i) => i.name)`));

  // ---------------------------------------------------------------- 이 날짜로 되돌리기…: today's copy is refused
  await a.evaluate(`openBackup()`);
  await until(a, `document.querySelectorAll("#bk-gens .row.gen").length === 2`, 10000);
  check("the list: two copies, newest first", await a.evaluate(`[...document.querySelectorAll("#bk-gens .row.gen")].map((r) => r.dataset.gen).join()`) === `${today},${yesterday}`, await a.evaluate(`__txt("#bk-gens")`));
  await a.evaluate(`__click('#bk-gens [data-restore="${today}"]')`);
  check("today's copy: blocked, with its sentence; 되돌리기 is off", await until(a, `__q("#restore-dialog #rt-blocked") && __q("#restore-dialog #rt-go").disabled`, 15000), await a.evaluate(`__txt("#restore-dialog")`));
  await shot(a, "restore-blocked");
  await a.evaluate(`__click("#restore-dialog #rt-close")`);
  await until(a, `!__q("#restore-dialog")`, 5000);

  // ---------------------------------------------------------------- yesterday's: the preview
  await a.evaluate(`__click('#bk-gens [data-restore="${yesterday}"]')`);
  check("the preview: 되돌릴 1, 다시 살릴 1, 그대로 둘 1", await until(a, `__q("#restore-dialog #rt-sum") && __txt("#restore-dialog #rt-revert .v") === "1" && __txt("#restore-dialog #rt-revive .v") === "1" && __txt("#restore-dialog #rt-kept .v") === "1"`, 15000), await a.evaluate(`__txt("#restore-dialog")`));
  check("…the sentence about the edits since, the button on, the originals button", await a.evaluate(`/그 날짜 뒤 이 항목들에 한 편집도 사라집니다/.test(__txt("#restore-dialog #rt-warn")) && !__q("#restore-dialog #rt-go").disabled && !!__q("#restore-dialog #rt-fill")`), await a.evaluate(`__txt("#restore-dialog")`));
  await shot(a, "restore-plan");
  await a.evaluate(`__click("#restore-dialog #rt-go")`);
  check("되돌리기: the result with the numbers and the copy kept from just before", await until(a, `__q("#restore-dialog #rt-result") && __txt("#restore-dialog #rt-r-reverted .v") === "1" && __txt("#restore-dialog #rt-r-revived .v") === "1" && !!__q("#restore-dialog #rt-before")`, 120000), await a.evaluate(`__txt("#restore-dialog")`));
  check("…the result sentence", await a.evaluate(`(__txt("#restore-dialog #rt-text") || "").length > 5`), await a.evaluate(`__txt("#restore-dialog #rt-text")`));
  await shot(a, "restore-done");
  await a.evaluate(`__click("#restore-dialog #rt-close")`);
  check("the scrapbook is as that day's: the name back, the deleted one back, the new one kept", await until(a, `(DS.get(${J(idA)}) || {}).name === "Sunset" && (DS.get(${J(idB)}) || {}).name === "Harbour" && HMUI.S.list.length === 3`, 30000), await a.evaluate(`HMUI.S.list.map((i) => i.name)`));
  check("the list: today's copy is pinned now (the state from just before)", await until(a, `new RegExp("${today}[^]*고정됨").test(__txt('#bk-gens [data-gen="${today}"]') || "")`, 10000), await a.evaluate(`__txt("#bk-gens")`));
  await a.evaluate(`__click('#bk-gens [data-restore="${yesterday}"]')`);
  check("the preview again: nothing differs", await until(a, `__q("#restore-dialog #rt-same") && __txt("#restore-dialog #rt-revert .v") === "0" && __q("#restore-dialog #rt-go").disabled`, 15000), await a.evaluate(`__txt("#restore-dialog")`));
  await a.evaluate(`__click("#restore-dialog #rt-fill")`);
  check("백업에서 원본 채우기: the result", await until(a, `__q("#restore-dialog #rt-result #rt-r-filled")`, 60000), await a.evaluate(`__txt("#restore-dialog")`));
  await a.evaluate(`__click("#restore-dialog #rt-close")`);
  await until(a, `!__q("#restore-dialog")`, 5000);

  // ---------------------------------------------------------------- the password screen
  await a.evaluate(`closeAll(); __click("#d-settings")`);
  await until(a, `__q("#settings #s-pass")`);
  await a.evaluate(`__click("#settings #s-pass")`);
  check("비밀번호 바꾸기: the sentence about the backup folder", await until(a, `/다음 백업 때 새 비밀번호로도 열리게 됩니다/.test(__txt("#change-password #cp-backup"))`, 5000), await a.evaluate(`__txt("#change-password")`));
  await a.evaluate(`closeAll(); true`);

  // ---------------------------------------------------------------- 백업으로 새 스크랩북 만들기 (the start screen)
  await a.evaluate(`DS.closeLib()`);
  check("closed: the start screen", await until(a, `__q("#w-restore")`, 20000));
  check("the button's name", await a.evaluate(`__txt("#w-restore") === "백업으로 새 스크랩북 만들기"`), await a.evaluate(`__txt("#w-restore")`));
  await a.evaluate(`__click("#w-restore")`);
  await until(a, `__q("#lf[data-mode=restore] #pick-bk")`);
  await a.evaluate(`HMUI.DK.pickBk = ${J(BACKUP_DEST)}; __q("#bk-dir").textContent = ${J(BACKUP_DEST)}; __type("#pw", "not the password"); __q("#lf").requestSubmit(); true`);
  check("a wrong password: said at once, nothing else asked, nothing written", await until(a, `/비밀번호가 틀렸습니다/.test(__txt("#err")) && __q("#rs-st2").hidden`, 20000), await a.evaluate(`__txt("#err")`));
  await a.evaluate(`__type("#pw", ${J(PW)}); __q("#lf").requestSubmit(); true`);
  check("the right one: the copies, the name, the empty folder and the new password are asked", await until(a, `!__q("#rs-st2").hidden && document.querySelectorAll("#rs-day option").length >= 2 && __txt("#rs-name .v") === "되돌리기 시험" && __q("#pick") && __q("#rs-npw")`, 20000), await a.evaluate(`__txt("#lf")`));
  check("…the way on: the copies as options, the end notice", await a.evaluate(`[...document.querySelectorAll("#rs-day option")].some((o) => o.value === ${J(yesterday)}) && /기기 추가로 다시 연결하세요/.test(__txt("#rs-note"))`), await a.evaluate(`__txt("#lf")`));
  await shot(a, "restore-start");
  // Yesterday's copy (Sunset, Harbour), the new scrapbook with another password.
  await a.evaluate(`__q("#rs-day").value = ${J(yesterday)}; __q("#rs-day").dispatchEvent(new Event("change")); HMUI.DK.pick = ${J(NEW1)}; __q("#dir").textContent = ${J(NEW1)}; __type("#rs-npw", ${J(PW_NEW)}); __q("#lf").requestSubmit(); true`);
  check("the new scrapbook opens: Sunset and Harbour, nothing else", await until(a, `__q("#d-side") && HMUI.S.list.length === 2 && HMUI.S.list.some((i) => i.name === "Sunset") && HMUI.S.list.some((i) => i.name === "Harbour")`, 120000), await a.evaluate(`({ err: (__q("#err") || {}).textContent, names: window.HMUI && HMUI.S.list.map((i) => i.name) })`));
  check("…the steps: the other devices, the backup, the end notice", await until(a, `__q("#newlib-done #nl-devices") && __q("#nl-backup") && /기기 추가로 다시 연결하세요. 옛 스크랩북의 기기는 새 스크랩북을 보지 못합니다/.test(__txt("#nl-note")) && /항목 2개/.test(__txt("#nl-made") || "")`, 15000), await a.evaluate(`__txt("#newlib-done")`));
  await shot(a, "restore-newlib-done");
  check("…it is another scrapbook, in the folder chosen", await a.evaluate(`DS.status().then((s) => s.dir === ${J(NEW1)})`));
  await a.evaluate(`__click("#nl-done")`);
  await until(a, `!__q("#newlib-done")`, 5000);

  // ---------------------------------------------------------------- 새 스크랩북으로 옮기기…
  await a.evaluate(`DS.shell("test_grant", { paths: [${J(NEW2)}] }); DS.pickFolder = async () => ${J(NEW2)}; __click("#d-settings")`);
  await until(a, `__q("#settings #s-moveto")`);
  await a.evaluate(`__click("#settings #s-moveto")`);
  check("옮기기: what it carries, the lead", await until(a, `__q("#move-sheet #mv-sum") && __txt("#mv-items .v") === "2" && /키가 샜거나 끊을 기기가 없을 때. 모든 기기를 새로 연결해야 합니다/.test(__txt("#mv-lead")) && !__q("#mv-missing")`, 15000), await a.evaluate(`__txt("#move-sheet")`));
  await shot(a, "restore-move");
  await a.evaluate(`__click("#mv-go")`);
  check("…no folder: asked for it", await a.evaluate(`/폴더를 골라 주세요/.test(__txt("#mv-err"))`), await a.evaluate(`__txt("#mv-err")`));
  await a.evaluate(`__click("#mv-pick")`);
  await until(a, `__txt("#mv-dir")`);
  await a.evaluate(`__type("#mv-pw", ${J(PW_MOVED)}); __type("#mv-pw2", "different-password"); __click("#mv-go")`);
  check("…two different passwords: refused", await a.evaluate(`/두 비밀번호가 다릅니다/.test(__txt("#mv-err"))`), await a.evaluate(`__txt("#mv-err")`));
  await a.evaluate(`__type("#mv-pw2", ${J(PW_MOVED)}); __click("#mv-go")`);
  check("moved: the new scrapbook opens with the steps", await until(a, `__q("#newlib-done #nl-devices") && /항목 2개/.test(__txt("#nl-made") || "")`, 120000), await a.evaluate(`__txt("#newlib-done") || __txt("#move-sheet") || __txt("#app")`));
  check("…in the folder chosen, the old one left as it was", await a.evaluate(`DS.status().then((s) => s.dir === ${J(NEW2)})`) && fs.existsSync(path.join(NEW1, "library.json")) && fs.existsSync(path.join(LIB, "library.json")));
  await a.evaluate(`closeAll(); true`);
  a.close();
  const Q = start(["--quit"]);
  check("quits clean", ((await A.exit(30000)) || {}).code === 0);
  await Q.exit(10000);
}
let BACKUP_DEST = "";

main().then(() => { check("no script errors in the page", !R.page_errors.length, R.page_errors); }).catch((e) => { console.error(e, R.page_errors); R.error = String(e && e.stack || e); if (A) console.error(A.err.slice(-1500)); }).finally(async () => {
  try { if (A && !A.exited) A.p.kill(); } catch {}
  killOrphans();
  const fails = R.checks.filter((c) => !c.ok).length + (R.error ? 1 : 0);
  fs.mkdirSync(path.join(CRATE, "results"), { recursive: true });
  fs.writeFileSync(path.join(CRATE, "results", `e2e-restore-${new Date().toISOString().replace(/[:.]/g, "-")}.json`), J(R, null, 1));
  // A killed WebView2 lets go of its files a moment later (EPERM): try again, as the other shell runs do.
  for (let i = 0; i < 20; i++) { try { fs.rmSync(TMP, { recursive: true, force: true }); break; } catch { await sleep(500); } }
  console.log(fails ? `${fails} FAILED` : "all checks passed");
  process.exit(fails ? 1 : 0);
});
