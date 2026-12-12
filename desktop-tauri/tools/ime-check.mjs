// Go condition 1: the real Microsoft Korean IME (TSF),
// driven with synthesized keys (tools/osinput.ps1: SendInput scan codes,
// VK_HANGUL, VK_HANJA) into the tag and note fields of
//   app   the desktop web UI (inspector)
//   dev   the diagnostic page (--page dev)
// Each uses a temporary profile and library. Stored values are read over CDP.
//
//   node desktop-tauri/tools/ime-check.mjs --target app|dev [--exe gleanash.exe] [--out dir]
//
// The foreground window is checked before every key burst (osinput.ps1 stops
// if it is not ours); the window that had the focus gets it back at the end,
// with its IME mode; every process started here is ended; temp folders go.
import { spawn, execFileSync } from "node:child_process";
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
const TARGET = arg("target", "app");
if (!["app", "dev"].includes(TARGET)) throw new Error("--target must be app or dev");
const EXE = arg("exe", path.join(ROOT, "dist", "windows", "gleanash.exe"));
const OUT = path.resolve(arg("out", path.join(ROOT, "desktop-tauri", "results", "ime")));
const TMP = path.join(os.tmpdir(), `gl-ime-${TARGET}-${process.pid}`);
const PROFILE = path.join(TMP, "app"), LIB = path.join(TMP, "lib"), PW = "ime-check-password";
const PORT = 9300 + (process.pid % 200);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const J = JSON.stringify;
const results = [];
fs.mkdirSync(OUT, { recursive: true });

// ---------------------------------------------------------------- keys (2-beolsik: the IME turns these into jamo)
const KO = { 한글: "gksrmf", 한국어: "gksrnrdj", 안녕하세요: "dkssudgktpdy", 입력: "dlqfur", 시험입니다: "tlgjadlqslek", 한: "gks", 가나다라마바사아자차카타파하: "rkskekfkakqktkdkwkckzkxkvkgk" };
const SENTENCE = "안녕하세요 한글 입력 시험입니다";
const sentenceKeys = [KO.안녕하세요, KO.한글, KO.입력, KO.시험입니다].join(" ");

/** Every case: the field, the key steps, what must be stored. */
function cases(name) {
  return [
    { id: "1-tag-enter", what: "한글 + Enter (after a pause)", field: "tag", expect: "한글",
      steps: [{ mode: "hangul" }, { keys: KO.한글 }, { wait: 400 }, { shot: `${name}-1-composing` }, { vk: "ENTER" }] },
    { id: "2-tag-enter-composing", what: "Enter at once while the last syllable composes", field: "tag", expect: "한국어",
      steps: [{ mode: "hangul" }, { keys: KO.한국어, delay: 25 }, { vk: "ENTER", delay: 0 }] },
    { id: "3-note-sentence", what: "a sentence into the note", field: "note", expect: SENTENCE,
      steps: [{ mode: "hangul" }, { keys: sentenceKeys }, { wait: 200 }, { shot: `${name}-3-note` }] },
    { id: "4-tag-backspace", what: "Backspace takes one jamo (한글 ⌫ 림 → 한그림)", field: "tag", expect: "한그림",
      steps: [{ mode: "hangul" }, { keys: KO.한글 }, { vk: "BACK" }, { wait: 150 }, { shot: `${name}-4-after-backspace` }, { keys: "fla" }, { vk: "ENTER" }] },
    { id: "5-tag-mixed", what: "English, 한/영, Korean, 한/영, English", field: "tag", expect: "abc한def",
      steps: [{ mode: "english" }, { keys: "abc" }, { vk: "HANGUL" }, { wait: 120 }, { keys: KO.한 }, { vk: "HANGUL" }, { wait: 120 }, { keys: "def" }, { vk: "ENTER" }] },
    { id: "6-note-fast", what: "fast: 14 syllables, 28 keys at 15 ms", field: "note", expect: "가나다라마바사아자차카타파하",
      steps: [{ mode: "hangul" }, { keys: KO.가나다라마바사아자차카타파하, delay: 15 }] },
    { id: "7-tag-paste", what: "Ctrl+V of Korean text, Enter", field: "tag", expect: "붙여넣은 한글", paste: "붙여넣은 한글",
      steps: [{ mode: "hangul" }, { ctrl: "v" }, { wait: 150 }, { vk: "ENTER" }] },
    { id: "8-hanja", what: "Hanja key: the candidate window (where it opens)", field: "tag", expect: null,
      steps: [{ mode: "hangul" }, { keys: KO.한 }, { vk: "HANJA" }, { wait: 700 }, { shot: `${name}-8-hanja-candidates` }, { vk: "ESCAPE" }, { wait: 150 }, { vk: "ESCAPE" }] },
  ];
}

function drive(pid, steps, restore = false) {
  const f = path.join(TMP, `steps-${Date.now()}.json`);
  fs.writeFileSync(f, J(steps));
  const r = spawnSync("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", path.join(HERE, "osinput.ps1"), "-TargetPid", String(pid), "-Steps", f, "-ShotDir", OUT, ...(restore ? ["-Restore"] : [])], { encoding: "utf8", timeout: 120000 });
  const lines = (r.stdout || "").split(/\r?\n/).filter((l) => l.startsWith("{")).map((l) => JSON.parse(l));
  if (r.status !== 0) throw new Error(`osinput exit ${r.status}: ${r.stdout} ${r.stderr}`);
  return lines;
}
const clip = { get: () => execFileSync("powershell", ["-NoProfile", "-Command", "Get-Clipboard -Raw"], { encoding: "utf8" }), set: (s) => execFileSync("powershell", ["-NoProfile", "-Command", `Set-Clipboard -Value '${s.replace(/'/g, "''")}'`]) };

function png(w, h) {
  const rw = w * 3 + 1, raw = Buffer.alloc(rw * h);
  for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) raw.set([(x * 255 / w) | 0, (y * 255 / h) | 0, 140], y * rw + 1 + x * 3);
  const crcT = new Uint32Array(256).map((_, n) => { let c = n; for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1; return c >>> 0; });
  const crc = (b) => { let c = 0xffffffff; for (const x of b) c = crcT[(c ^ x) & 255] ^ (c >>> 8); return (c ^ 0xffffffff) >>> 0; };
  const chunk = (t, d) => { const l = Buffer.alloc(4); l.writeUInt32BE(d.length); const td = Buffer.concat([Buffer.from(t), d]); const c = Buffer.alloc(4); c.writeUInt32BE(crc(td)); return Buffer.concat([l, td, c]); };
  const ih = Buffer.alloc(13); ih.writeUInt32BE(w, 0); ih.writeUInt32BE(h, 4); ih[8] = 8; ih[9] = 2;
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk("IHDR", ih), chunk("IDAT", zlib.deflateSync(raw)), chunk("IEND", Buffer.alloc(0))]);
}

// ---------------------------------------------------------------- the Tauri beta (web UI or the diagnostic page), read through CDP
async function tauri(dev) {
  const name = dev ? "tauri-dev" : "tauri-app";
  const env = { ...process.env, GLEANASH_APPDATA: PROFILE, GLEANASH_TEST_CONTROL: "1" };
  fs.writeFileSync(path.join(PROFILE, "config.json"), J({ lang: "ko", keep_running: false }));
  const pic = path.join(TMP, "picture.png");
  fs.writeFileSync(pic, png(640, 480));
  // The library is made through the web UI first (both pages then open it).
  let p = spawn(EXE, ["--library", LIB, "--cdp", String(PORT), "--no-sync"], { env, stdio: "ignore" });
  procs.push(p);
  // The first start of a profile may reload the page once (the app's language): connect again then.
  let c;
  for (let k = 0; ; k++) {
    c = await connect(PORT, { timeout: 60000 });
    try { await c.evaluate(`(async () => { while (!window.HMUI || !document.querySelector("#w-create")) await new Promise(r => setTimeout(r, 50)); await new Promise(r => setTimeout(r, 1500)); if (!document.querySelector("#w-create")) throw new Error("reloaded"); })()`); break; }
    catch (e) { c.close(); if (k > 5) throw e; await sleep(500); }
  }
  await c.evaluate(`(async () => { document.querySelector("#w-create").click(); await new Promise(r => setTimeout(r, 200)); HMUI.DK.pick = ${J(LIB)};
    const set = (s, v) => { const e = document.querySelector(s); e.value = v; e.dispatchEvent(new Event("input", { bubbles: true })); };
    set("#pw", ${J(PW)}); set("#pw2", ${J(PW)}); document.querySelector("#lf").requestSubmit();
    while (!document.querySelector("#d-side")) await new Promise(r => setTimeout(r, 50));
    await DS.shell("test_drop", { paths: [${J(pic)}] });
    while (HMUI.S.list.length < 1) await new Promise(r => setTimeout(r, 50)); })()`);
  let id = await c.evaluate(`HMUI.S.list[0].id`);
  if (dev) {
    await c.evaluate(`DS.quit()`).catch(() => {});
    c.close();
    await new Promise((r) => p.on("exit", r));
    p = spawn(EXE, ["--library", LIB, "--password", PW, "--page", "dev", "--cdp", String(PORT), "--no-sync"], { env, stdio: "ignore" });
    procs.push(p);
    for (let k = 0; ; k++) {
      c = await connect(PORT, { timeout: 60000 });
      try { await c.evaluate(`(async () => { while (!window.HM) await new Promise(r => setTimeout(r, 50)); for (let i = 0; i < 200; i++) { try { const s = await HM.call("status"); if (s.state === "open") break; } catch {} await new Promise(r => setTimeout(r, 100)); } })()`); break; }
      catch (e) { console.log("dev page: again after", e.message); c.close(); if (k > 5) throw e; await sleep(500); }
    }
    await sleep(1500);
    await c.evaluate(`HM.select(${J(id)})`);
  } else {
    await c.evaluate(`HMUI.select([${J(id)}]); if (!HMUI.DK.inspector) HMUI.toggleInspector(); true`);
  }
  await sleep(800);
  const read = async () => dev ? c.evaluate(`HM.call("item", { id: ${J(id)} }).then((x) => ({ tags: x.tags || [], annotation: x.annotation || "" }))`) : c.evaluate(`(() => { const x = DS.get(${J(id)}); return { tags: x.tags, annotation: x.annotation }; })()`);
  const focus = async (field) => {
    // A clean field each time: the note emptied through the surface, the tag field cleared.
    if (field === "note") {
      await c.evaluate(dev ? `HM.call("edit", { ids: [${J(id)}], edit: { annotation: "" } })` : `DS.edit([${J(id)}], { annotation: "" })`);
      await sleep(500);
    }
    drive(p.pid, [{ state: "focus" }]); // the window to the front (and checked)
    await c.evaluate(dev
      ? `(() => { const e = document.getElementById(${J(field)}); e.value = ""; e.focus(); return true; })()`
      : `(() => { if (${J(field)} === "tag") { const ed = document.querySelector("#d-insp-panel [data-r=edit]"); if (ed && ed.hidden) document.querySelector("#d-insp-panel [data-r=add]").click(); const i = document.querySelector("#d-insp-panel [data-r=in]"); i.value = ""; i.focus(); } else { const n = document.querySelector("#d-insp-panel #i-note"); n.value = ""; n.focus(); } return true; })()`);
    await sleep(200);
  };
  const commitNote = async () => {
    // As a person does: leave the field (the composition commits), then (dev) "메모 저장".
    drive(p.pid, [{ vk: "TAB" }]);
    await sleep(300);
    if (dev) await c.evaluate(`document.getElementById("savenote").click()`);
    await sleep(800);
  };
  const fieldValue = (field) => c.evaluate(dev ? `document.getElementById(${J(field)}).value` : field === "tag" ? `(document.querySelector("#d-insp-panel [data-r=in]") || {}).value` : `(document.querySelector("#d-insp-panel #i-note") || {}).value`);
  // The composition marker (7-desktop.js imeMark): visible, under the last syllable of the field's text.
  const mark = dev ? null : async () => c.evaluate(`(() => { const b = document.querySelector(".ime-mark"), i = document.activeElement; if (!b || !i) return { shown: false }; const r = b.getBoundingClientRect(), f = i.getBoundingClientRect(); return { shown: getComputedStyle(b).display !== "none" && r.width > 3, x: Math.round(r.left - f.left), y: Math.round(r.top - f.top), w: Math.round(r.width), field_h: Math.round(f.height), value: i.value }; })()`);
  if (argv.includes("--inject")) await c.evaluate(fs.readFileSync(arg("inject"), "utf8"));
  await runCases(name, p.pid, { read, focus, commitNote, fieldValue, mark });
  await c.evaluate(dev ? `HM.shell("quit")` : `DS.quit()`).catch(() => {});
  c.close();
}

// ---------------------------------------------------------------- the cases, the same for every target
async function runCases(name, pid, io) {
  const clipBefore = (() => { try { return clip.get(); } catch { return null; } })();
  try {
    for (const k of cases(name)) {
      const before = await io.read();
      await io.focus(k.field);
      if (k.paste) clip.set(k.paste);
      const t0 = Date.now();
      // Case 1 stops while 글 is composing: what marks it (the page's underline, desktop web UI).
      let mark;
      let lines;
      if (k.id === "1-tag-enter" && io.mark) {
        const at = k.steps.findIndex((s) => s.shot);
        lines = drive(pid, k.steps.slice(0, at + 1));
        mark = await io.mark();
        lines = lines.concat(drive(pid, k.steps.slice(at + 1)));
      } else lines = drive(pid, k.steps);
      const keyMs = Date.now() - t0;
      if (k.field === "note") await io.commitNote(); else await sleep(900);
      const after = await io.read();
      const left = await io.fieldValue(k.field).catch(() => null);
      let ok, got;
      if (k.expect === null) { ok = true; got = "(screenshot)"; }
      else if (k.field === "tag") {
        const added = after.tags.filter((t) => !before.tags.includes(t));
        got = added;
        ok = added.length === 1 && added[0] === k.expect && (left === null || left === "");
      } else { got = after.annotation; ok = after.annotation === k.expect; }
      const shots = lines.filter((l) => l.shot).map((l) => path.basename(l.shot));
      if (mark) { console.log("  composition marker while 글 composes:", J(mark)); }
      results.push({ target: name, case: k.id, what: k.what, ok, expect: k.expect, got, field_left: left, ms: keyMs, shots, mark });
      console.log(`${ok ? "pass" : "FAIL"} ${name} ${k.id}: ${k.what} → ${J(got)}${left ? " (left in the field: " + J(left) + ")" : ""} ${shots.join(" ")}`);
      // Tags made by the case go again, so the next case starts the same way.
      const made = after.tags.filter((t) => !before.tags.includes(t));
      if (made.length) await io.removeTags?.(made);
    }
  } finally {
    if (clipBefore !== null) { try { clip.set(clipBefore.replace(/\r?\n$/, "")); } catch {} }
    // The IME mode this window had at the start (read), then the focus and mode of the window before.
    try { drive(pid, [{ state: "end" }], true); } catch (e) { console.log("restore:", e.message); }
  }
}

const procs = [];
async function main() {
  fs.rmSync(TMP, { recursive: true, force: true });
  fs.mkdirSync(PROFILE, { recursive: true });
  await tauri(TARGET === "dev");
}
main().catch((e) => { console.error(e); process.exitCode = 1; }).finally(async () => {
  await sleep(1500);
  for (const p of procs) if (p.exitCode === null) { try { execFileSync("taskkill", ["/F", "/T", "/PID", String(p.pid)]); } catch {} }
  try { execFileSync("powershell", ["-NoProfile", "-Command", `Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" | Where-Object { $_.CommandLine -like '*${PROFILE}*' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }`]); } catch {}
  const f = path.join(OUT, `ime-${TARGET}-${new Date().toISOString().replace(/[:.]/g, "-")}.json`);
  if (results.length) fs.writeFileSync(f, J(results, null, 1));
  for (let i = 0; i < 20; i++) { try { fs.rmSync(TMP, { recursive: true, force: true }); break; } catch { await sleep(500); } }
  console.log(`${results.filter((r) => r.ok).length}/${results.length} → ${f}`);
});
