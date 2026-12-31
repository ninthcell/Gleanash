// End-to-end run of the app's own update: the swap of the exe, the watcher and the rollback
// (docs/DESKTOP_UPDATE.md §3 B, §4-4, §4-5; the contract is docs/DESKTOP_IPC.md "The app's own update").
//
//   node desktop-tauri/tools/update-swap.mjs            (GL_EXE: another gleanash-desktop.exe; --only=well,dies,timeout,locked,job,window,notice; --shots)
//
// No window is ever opened: every copy of the program runs in the tray (`--background`) and is driven
// through the control channel on its stdin/stdout (test mode: GLEANASH_TEST_CONTROL=1 and its own
// profile in GLEANASH_APPDATA). No keyboard or mouse input. Each scenario has its own temporary folder
// with the program copied to `bin/gleanash.exe`, a profile and a library, and the "new" release put
// there by hand as `bin/gleanash.exe.new` with a `staged` record in update-state.json (nothing is
// downloaded or signed here: that is src/update_tests.rs). The "new" exe is the same program with
// bytes appended (another hash), or, for the crash case, a program that ends at once (node.exe).
//
// Scenarios: the swap goes well (new exe says it is well, `.old` deleted at the next start, the
// notice), the new exe dies at once (rolled back, release marked failed), the new exe never says it
// is well (90 s shortened to a few: rolled back), the rename fails (nothing changed, tried again),
// a job runs (waiting; forced; and waited for).
// With a window (`--only=window,notice`, the sweep's `gui:update_window`): the old program shows the band (`ready`),
// [업데이트] is pressed in the page (a DOM click over CDP: no keyboard or mouse input), the page says "업데이트하는 중…" and
// never falls back to the start screen while the library closes, the new program opens its window by itself and its page shows the
// "updated" band with the notes; and the tray notice (`notice`): a `ready` event while the window is hidden says "new version"
// once per release (kept across starts) and a click on the notice opens the window. Windows open unfocused in the screen's
// bottom-right corner (`GLEANASH_TEST_POS`, `GLEANASH_TEST_CDP`: the swapped-in program gets no command line of ours, only the
// environment); `--shots` writes screenshots of the band.
// Every process the test starts is ended at the end. Results: desktop-tauri/results/update-swap-<time>.json.
import { spawn, execFileSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { connect } from "./cdp.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const CRATE = path.dirname(HERE), ROOT = path.dirname(CRATE);
// The program and its page carry one version, the root Cargo.toml's `[package]` version (the same read web/build.mjs does), so a
// release bump cannot break the checks. The release number (11) is the test env's pin and stays typed.
const VERSION = (fs.readFileSync(path.join(ROOT, "Cargo.toml"), "utf8").match(/^\[package\][^[]*?^\s*version\s*=\s*"([^"]+)"/m) || [])[1];
if (!/^\d+\.\d+\.\d+$/.test(VERSION || "")) { console.error("cannot read the program version from Cargo.toml: " + VERSION); process.exit(2); }
const EXE = process.env.GL_EXE || [path.join(ROOT, "target", "debug", "gleanash-desktop.exe"), path.join(ROOT, "target", "release", "gleanash-desktop.exe"), path.join(ROOT, "target", "shell", "release", "gleanash-desktop.exe")].find((p) => fs.existsSync(p));
if (!EXE) { console.error("no gleanash-desktop.exe (cargo build -p gleanash-desktop, or GL_EXE)"); process.exit(2); }
const SHOTS = process.argv.includes("--shots");
const SHOT_DIR = path.join(ROOT, "target", "shots-desktop");
// The debugging port of the window runs: inside the sweep's block of ports, else by process id.
const CDP_PORT = process.env.GLEANASH_TEST_RELAY_PORT ? +process.env.GLEANASH_TEST_RELAY_PORT + 8 : 9600 + (process.pid % 200);
const only = (process.argv.find((a) => a.startsWith("--only=")) || "").slice(7).split(",").filter(Boolean);
const TMP = path.join(os.tmpdir(), `gl-update-swap-${process.pid}`);
const PW = "update-swap-1";
const RUN_NAME = `GleanashTest-${process.pid}`; // the only Run value this test may write (the shell refuses any other under a test profile)
const RUN_KEY = "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run";
/** The test's own Run value, or null. */
function runValue() {
  try {
    const m = /REG_SZ\s+(.*)/.exec(execFileSync("reg", ["query", RUN_KEY, "/v", RUN_NAME], { encoding: "utf8" }));
    return m ? m[1].trim() : null;
  } catch { return null; }
}
const OLD_SEQ = 11;
const R = { exe: EXE, checks: [], scenarios: {} };
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let scenarioName = "";
function check(name, ok, detail) {
  R.checks.push({ scenario: scenarioName, name, ok: !!ok, detail });
  console.log(`${ok ? "ok  " : "FAIL"} [${scenarioName}] ${name}${detail !== undefined ? "  " + JSON.stringify(detail) : ""}`);
}
async function until(f, ms, what) {
  const t0 = Date.now();
  for (;;) {
    let v;
    try { v = await f(); } catch { v = false; }
    if (v) return v;
    if (Date.now() - t0 > ms) throw new Error(`timed out (${ms} ms): ${what}`);
    await sleep(100);
  }
}
const size = (p) => { try { return fs.statSync(p).size; } catch { return -1; } };
const sha = (b) => crypto.createHash("sha256").update(b).digest("hex");

/** Processes whose image lies under `dir`: [{pid, name, path, cmd}]. */
function procs(dir) {
  const ps = `Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath -and $_.ExecutablePath.StartsWith('${dir.replace(/'/g, "''")}', 'OrdinalIgnoreCase') } | ForEach-Object { [pscustomobject]@{ pid = $_.ProcessId; name = $_.Name; path = $_.ExecutablePath; cmd = $_.CommandLine } } | ConvertTo-Json -Compress`;
  const out = execFileSync("powershell", ["-NoProfile", "-Command", ps], { encoding: "utf8" }).trim();
  if (!out) return [];
  const v = JSON.parse(out);
  return Array.isArray(v) ? v : [v];
}
function killAll(dir) {
  for (let i = 0; i < 5; i++) {
    const ps = procs(dir);
    if (!ps.length) return;
    for (const p of ps) { try { process.kill(p.pid, "SIGKILL"); } catch {} }
    execFileSync("powershell", ["-NoProfile", "-Command", "Start-Sleep -Milliseconds 300"]);
  }
}

/** A copy of the program with its control channel: `send` answers by id, `events` are every event line. */
function start(exe, args, env) {
  const p = spawn(exe, args, { env, stdio: ["pipe", "pipe", "pipe"] });
  const run = { p, events: [], marks: [], answers: new Map(), exited: null, err: "", nextId: 1 };
  let buf = "";
  p.stdout.on("data", (d) => {
    buf += d;
    let i;
    while ((i = buf.indexOf("\n")) >= 0) {
      const line = buf.slice(0, i).trim(); buf = buf.slice(i + 1);
      if (!line.startsWith("@")) continue;
      let m; try { m = JSON.parse(line.slice(1)); } catch { continue; }
      if (m.mark) { run.marks.push(m); continue; }
      if (m.ev) run.events.push(m);
      else if (m.id !== undefined) { const w = run.answers.get(m.id); if (w) { run.answers.delete(m.id); w(m); } else run.answers.set(m.id, m); }
    }
  });
  p.stderr.on("data", (d) => { run.err += d; });
  p.on("exit", (code) => { run.exited = { code, at: Date.now() }; });
  run.send = (cmd, extra = {}, timeout = 60000) => new Promise((res, rej) => {
    const id = run.nextId++;
    const t = setTimeout(() => rej(new Error(`no answer to ${cmd} in ${timeout} ms`)), timeout);
    run.answers.set(id, (m) => { clearTimeout(t); res(m); });
    p.stdin.write(JSON.stringify({ v: 1, id, cmd, ...extra }) + "\n");
  });
  run.event = (f, ms = 60000, what = "event") => until(() => run.events.find(f), ms, what);
  run.markOf = (name, ms = 60000) => until(() => run.marks.find((m) => m.mark === name), ms, `mark ${name}`);
  run.exit = (ms = 30000) => until(() => run.exited, ms, "the program to end");
  return run;
}

function stateFile(app) {
  try { return JSON.parse(fs.readFileSync(path.join(app, "update-state.json"), "utf8")); } catch { return null; }
}

/** A scenario's folders, its two programs and the profile. */
async function setup(name, { newKind = "same", watchSecs = 60, env: extra = {} } = {}) {
  const dir = path.join(TMP, name), bin = path.join(dir, "bin"), app = path.join(dir, "app"), lib = path.join(dir, "lib");
  for (const d of [bin, app]) fs.mkdirSync(d, { recursive: true });
  const exe = path.join(bin, "gleanash.exe");
  fs.copyFileSync(EXE, exe);
  const env = { ...process.env, GLEANASH_APPDATA: app, GLEANASH_TEST_CONTROL: "1", GLEANASH_TEST_SEQ: String(OLD_SEQ), GLEANASH_UPDATE_WATCH_SECS: String(watchSecs), GLEANASH_TEST_RUN_VALUE: RUN_NAME, ...extra };
  const S = { name, dir, bin, app, lib, exe, env, oldSize: size(exe), runs: [] };
  S.begin = (args = []) => { const r = start(exe, ["--background", "--library", lib, "--password", PW, ...args], env); S.runs.push(r); return r; };
  // The library, made once; its key is remembered, so the new exe opens it without a password.
  const first = start(exe, ["--background", "--library", lib, "--create", "Swap test", "--password", PW], env);
  S.runs.push(first);
  await first.event((e) => e.ev === "opened", 90000, "the library to be made");
  await first.send("quit");
  await first.exit();
  // The "new" release waits next to the exe, with its record.
  const fileNew = exe + ".new";
  const body = newKind === "node" ? fs.readFileSync(process.execPath) : Buffer.concat([fs.readFileSync(EXE), Buffer.from(`GLEANASH-TEST-NEW ${name}\n`)]);
  fs.writeFileSync(fileNew, body);
  S.newSize = body.length;
  S.newSha = sha(body);
  S.stage = () => {
    const st = { format: 1, max_seq: 12, revoked: [], failed_seqs: [], profile_random: "", seen_seq: 0, seen_issued: 0,
      staged: { seq: 12, version: "0.12.0", size: S.newSize, sha256: S.newSha, notes: { en: "Test notes of 12", ko: "시험 노트" }, prev_max_seq: 0, downloaded_at: Math.floor(Date.now() / 1000) } };
    fs.writeFileSync(path.join(app, "update-state.json"), JSON.stringify(st, null, 1));
  };
  S.stage();
  return S;
}

/** The old program, started and ready with a verified file waiting. */
async function startOld(S) {
  const a = S.begin();
  await a.event((e) => e.ev === "opened", 90000, "the library to open");
  const st = await a.send("update_status");
  check("the downloaded file is `ready`", st.ok && st.result.state === "ready" && st.result.new.version === "0.12.0", st.result && { state: st.result.state, new: st.result.new });
  return a;
}

/** The swap ran: the old program ended on its own; what the folder and the process list look like at the end. */
async function expectGone(a) {
  const ex = await a.exit(45000);
  check("the old program ended by itself (cleanly)", ex && ex.code === 0, ex && ex.code);
}

async function quitRunning(S, label) {
  // A second start asks the running copy to quit (like the tray's "end"): the library is closed cleanly.
  const q = start(S.exe, ["--quit"], S.env);
  await q.exit(30000).catch(() => {});
  await until(() => procs(S.bin).filter((p) => /^gleanash\.exe$/i.test(p.name)).length === 0, 30000, `${label}: the running copy to end`).catch(() => {});
}

// ---------------------------------------------------------------- scenarios

async function swapWell() {
  const S = await setup("well");
  const a = await startOld(S);
  // "Start with Windows" is on (the test's own Run value): the swap must leave it alone (the exe's path stays).
  const au = await a.send("set_settings", { autostart: true });
  const runBefore = runValue();
  check("the test's Run value is `\"<exe>\" --background`", au.ok && runBefore === `"${S.exe}" --background`, runBefore);
  const t0 = Date.now();
  const r = await a.send("update_apply");
  check("update_apply answers `applying` with the release",r.ok && r.result.state === "applying" && r.result.new.seq === 12, r.result);
  await expectGone(a);
  // The names: the new file is the exe, the old one `.old`, no `.new`.
  await until(() => size(S.exe) === S.newSize, 20000, "the new exe in place");
  check("exe is the new file; `.old` is the previous one; `.new` is gone", size(S.exe) === S.newSize && size(S.exe + ".old") === S.oldSize && !fs.existsSync(S.exe + ".new"), { exe: size(S.exe), old: size(S.exe + ".old"), new: size(S.exe + ".new") });
  // The new program was started by the watcher and said it is well.
  const st = await until(() => { const s = stateFile(S.app); return s && s.swap && s.swap.phase === "healthy" ? s : null; }, 60000, "phase healthy");
  const wellMs = Date.now() - t0;
  check("the new program said it is well", true, { ms: wellMs });
  check("the record: swapped release, `staged` cleared, `updated` set", st.swap.seq === 12 && st.swap.from_seq === OLD_SEQ && !st.staged && st.updated && st.updated.to === "0.12.0" && st.updated.from === VERSION, { swap: st.swap, updated: st.updated });
  const ps = procs(S.bin);
  const running = ps.filter((p) => /^gleanash\.exe$/i.test(p.name));
  check("one new program runs from the exe (`--after-update --background`)", running.length === 1 && /--after-update/.test(running[0].cmd) && /--background/.test(running[0].cmd), running.map((p) => p.cmd));
  const log = fs.readFileSync(path.join(S.app, "update-watch.log"), "utf8");
  check("the watcher's note says it is well", /is well after/.test(log), log.split("\n").slice(-3));
  check("the Run value is unchanged after `--after-update --background` (no migrate_autostart side effect)", runValue() === runBefore, runValue());
  const streams = execFileSync("powershell", ["-NoProfile", "-Command", `(Get-Item -LiteralPath '${S.exe.replace(/'/g, "''")}' -Stream *).Stream -join ','`], { encoding: "utf8" }).trim();
  check("the swapped exe has no Zone.Identifier stream (nothing to start SmartScreen with)", !/Zone\.Identifier/i.test(streams), streams);
  await until(() => procs(S.bin).every((p) => !/^gleanash\.exe\.old$/i.test(p.name)), 20000, "the watcher to end").then(() => check("the watcher ended", true), () => check("the watcher ended", false));
  check(".old stays while the new program runs (the watcher ran from it; the next start deletes it)", fs.existsSync(S.exe + ".old"));
  await quitRunning(S, "after the swap");
  // The next start cleans up and tells the page once.
  const b = S.begin();
  await b.event((e) => e.ev === "opened", 90000, "the new program to open the library");
  check("the next start deleted `.old` and the record", !fs.existsSync(S.exe + ".old") && stateFile(S.app).swap === null, stateFile(S.app).swap);
  const us = await b.send("update_status");
  check("status: `updated` {from, to, notes}, state idle", us.ok && us.result.state === "idle" && us.result.updated && us.result.updated.from === VERSION && us.result.updated.to === "0.12.0" && us.result.updated.notes.en === "Test notes of 12" && us.result.rolled_back === null && us.result.new === null, us.result);
  const ack = await b.send("update_ack");
  check("update_ack clears it, also on disk", ack.ok && ack.result.updated === null && stateFile(S.app).updated === null, ack.result && ack.result.updated);
  const na = await b.send("update_apply");
  check("update_apply with nothing waiting is `not_ready`", !na.ok && na.code === "not_ready", na);
  await b.send("quit");
  await b.exit();
  R.scenarios.well = { wellMs };
}

async function dies() {
  const S = await setup("dies", { newKind: "node" });
  const a = await startOld(S);
  await a.send("set_settings", { autostart: true });
  const runBefore = runValue();
  await a.send("update_apply");
  await expectGone(a);
  // The new "program" ended at once: the watcher put the old exe back and started it.
  const st = await until(() => { const s = stateFile(S.app); return s && s.failed_seqs.includes(12) && s.rolled_back ? s : null; }, 60000, "the rollback to be recorded");
  check("rolled back: release 12 failed, notice `died`", st.rolled_back.seq === 12 && st.rolled_back.reason === "died" && st.rolled_back.version === "0.12.0", st.rolled_back);
  await until(() => size(S.exe) === S.oldSize, 30000, "the old exe back in place");
  check("exe is the old program again, `.old` gone", size(S.exe) === S.oldSize && !fs.existsSync(S.exe + ".old"), { exe: size(S.exe), old: size(S.exe + ".old") });
  const running = await until(() => { const p = procs(S.bin).filter((p) => /^gleanash\.exe$/i.test(p.name)); return p.length ? p : null; }, 30000, "the old program to run again");
  check("the old program was started again, in the tray (`--background`)", running.length === 1 && /--background/.test(running[0].cmd) && !/--after-update/.test(running[0].cmd), running.map((p) => p.cmd));
  await until(() => !fs.existsSync(S.exe + ".bad") && stateFile(S.app).swap === null, 30000, "the old program's start to delete `.bad`");
  check("its start deleted `.bad` and the record", true);
  check("the Run value is unchanged by the rollback and the restart", runValue() === runBefore && runBefore === `"${S.exe}" --background`, runValue());
  const log = fs.readFileSync(path.join(S.app, "update-watch.log"), "utf8");
  check("the watcher's note", /ended before it was well/.test(log) && /rolled back \(died\)/.test(log), log.split("\n").slice(-4));
  await quitRunning(S, "after the rollback");
  // The next start of the old program: the notice, once; the failed release is not offered.
  const b = S.begin();
  await b.event((e) => e.ev === "opened", 90000, "the old program to open the library");
  const us = await b.send("update_status");
  check("status: `rolled_back` {version, seq, reason}, nothing waiting", us.ok && us.result.rolled_back && us.result.rolled_back.version === "0.12.0" && us.result.rolled_back.seq === 12 && us.result.rolled_back.reason === "died" && us.result.new === null && us.result.state === "idle", us.result);
  check("update_apply is `not_ready` (the file is gone)", !(await b.send("update_apply")).ok);
  const ack = await b.send("update_ack");
  check("update_ack clears it", ack.ok && ack.result.rolled_back === null && stateFile(S.app).rolled_back === null);
  check("release 12 stays in failed_seqs and max_seq", stateFile(S.app).failed_seqs.includes(12) && stateFile(S.app).max_seq >= 12, { failed: stateFile(S.app).failed_seqs, max: stateFile(S.app).max_seq });
  await b.send("quit");
  await b.exit();
}

async function neverWell() {
  const secs = 6;
  const S = await setup("timeout", { watchSecs: secs, env: { GLEANASH_TEST_NO_HEALTHY: "1" } });
  const a = await startOld(S);
  await a.send("update_apply");
  await expectGone(a);
  const t0 = Date.now();
  const st = await until(() => { const s = stateFile(S.app); return s && s.rolled_back ? s : null; }, 90000, "the rollback to be recorded");
  const took = Date.now() - t0;
  check(`rolled back after the shortened time (${secs} s), reason timeout`, st.rolled_back.reason === "timeout" && took >= (secs - 2) * 1000, { took, reason: st.rolled_back.reason });
  await until(() => size(S.exe) === S.oldSize, 30000, "the old exe back in place");
  const running = await until(() => { const p = procs(S.bin).filter((p) => /^gleanash\.exe$/i.test(p.name)); return p.length === 1 ? p : null; }, 30000, "only the old program to run");
  check("the new program was ended and the old one runs alone", running.length === 1 && !/--after-update/.test(running[0].cmd), running.map((p) => p.cmd));
  check("release 12 is marked failed", stateFile(S.app).failed_seqs.includes(12));
  await quitRunning(S, "after the timeout rollback");
}

async function renameFails() {
  const S = await setup("locked");
  const a = await startOld(S);
  // Another program holds the waiting file open (read sharing only): it can be read, not renamed.
  const lock = spawn("powershell", ["-NoProfile", "-Command", `$f=[IO.File]::Open('${(S.exe + ".new").replace(/'/g, "''")}','Open','Read','Read'); 'locked'; Start-Sleep 300`], { stdio: ["ignore", "pipe", "ignore"] });
  await new Promise((res) => lock.stdout.on("data", (d) => String(d).includes("locked") && res()));
  const r = await a.send("update_apply");
  check("update_apply answers `applying`", r.ok && r.result.state === "applying", r.result && r.result.state);
  const ev = await a.event((e) => e.ev === "update" && e.status.state === "error", 60000, "the swap to fail");
  check("state error, code swap_failed, the release still named", ev.status.error === "swap_failed" && ev.status.new && ev.status.new.seq === 12, { error: ev.status.error, new: ev.status.new });
  check("nothing changed: exe, no `.old`, the file waits, no record", size(S.exe) === S.oldSize && !fs.existsSync(S.exe + ".old") && size(S.exe + ".new") === S.newSize && stateFile(S.app).swap === null && stateFile(S.app).staged && a.exited === null, { exe: size(S.exe) });
  const lib = await a.send("status");
  check("the old version goes on with its library open", lib.ok && lib.result.state === "open", lib.result && lib.result.state);
  // Let go of the file and try again.
  lock.kill();
  await sleep(500);
  const again = await a.send("update_apply");
  check("trying again is allowed from `error` and works", again.ok && again.result.state === "applying", again.result && again.result.state);
  await expectGone(a);
  await until(() => { const s = stateFile(S.app); return s && s.swap && s.swap.phase === "healthy"; }, 60000, "phase healthy");
  check("the second try swapped and the new program is well", size(S.exe) === S.newSize);
  await quitRunning(S, "after the retry");
}

/** Many files to import, so that the import lasts a few seconds. */
function manyFiles(dir, n, kb) {
  fs.mkdirSync(dir, { recursive: true });
  const blob = crypto.randomBytes(kb * 1024);
  for (let i = 0; i < n; i++) { blob.writeUInt32LE(i, 0); fs.writeFileSync(path.join(dir, `f${String(i).padStart(4, "0")}.bin`), blob); }
}

async function waitsForAJob() {
  const S = await setup("job");
  const files = path.join(S.dir, "files");
  manyFiles(files, +(process.env.GL_JOB_FILES || 800), 256);
  // ---- forced
  let a = await startOld(S);
  const imp = a.send("folder_import", { path: files, all_files: true, async: true }, 300000);
  await a.event((e) => e.ev === "import", 60000, "the import to start");
  const r = await a.send("update_apply");
  check("a running import: state `waiting`, cancellable", r.ok && r.result.state === "waiting" && r.result.waiting && r.result.waiting.cancellable === true && r.result.new.seq === 12, r.result);
  await sleep(1200);
  check("nothing is swapped while it waits, and the import goes on", size(S.exe) === S.oldSize && a.exited === null, { exe: size(S.exe) });
  const st = await a.send("update_status");
  check("update_status says `waiting` too", st.ok && st.result.state === "waiting", st.result.state);
  const t0 = Date.now();
  const f = await a.send("update_apply", { force: true });
  check("update_apply {force: true} while waiting is the same apply", f.ok && (f.result.state === "waiting" || f.result.state === "applying"), f.result.state);
  const out = await imp;
  check("the forced apply cancelled the import (its answer says so)", out.ok && out.result && out.result.cancelled === true, out.result && { cancelled: out.result.cancelled, added: out.result.added });
  await expectGone(a);
  const forcedMs = Date.now() - t0;
  await until(() => { const s = stateFile(S.app); return s && s.swap && s.swap.phase === "healthy"; }, 60000, "phase healthy after the forced swap");
  check("then the swap went through and the new program is well", size(S.exe) === S.newSize, { forcedMs });
  await quitRunning(S, "after the forced swap");
  R.scenarios.job = { forcedMs };

  // ---- waited for: a second release, no force; the import ends by itself and the swap follows
  fs.rmSync(S.exe + ".old", { force: true });
  const body = Buffer.concat([fs.readFileSync(EXE), Buffer.from("GLEANASH-TEST-NEW2 job\n")]);
  fs.writeFileSync(S.exe + ".new", body);
  const st2 = stateFile(S.app);
  st2.swap = null; st2.updated = null; st2.max_seq = 13;
  st2.staged = { seq: 13, version: "0.13.0", size: body.length, sha256: sha(body), notes: { en: "Test notes of 13" }, prev_max_seq: 12, downloaded_at: Math.floor(Date.now() / 1000) };
  fs.writeFileSync(path.join(S.app, "update-state.json"), JSON.stringify(st2, null, 1));
  const files2 = path.join(S.dir, "files2");
  manyFiles(files2, 150, 256);
  // The program that runs now is the swapped-in one (seq 11 in this test env): it is the "old" one of this release.
  a = S.begin();
  await a.event((e) => e.ev === "opened", 90000, "the library to open");
  const imp2 = a.send("folder_import", { path: files2, all_files: true, async: true }, 300000);
  await a.event((e) => e.ev === "import", 60000, "the second import to start");
  const w = await a.send("update_apply");
  check("waiting for a job that is not cancelled", w.ok && w.result.state === "waiting" && w.result.new.seq === 13, w.result);
  const done = await imp2;
  check("the import ended by itself (not cancelled)", done.ok && done.result.cancelled === false && done.result.added >= 100, done.result && { cancelled: done.result.cancelled, added: done.result.added });
  await expectGone(a);
  await until(() => { const s = stateFile(S.app); return s && s.swap && s.swap.phase === "healthy" && s.swap.seq === 13; }, 60000, "phase healthy after the second swap");
  check("the swap followed the job and went through", size(S.exe) === body.length);
  await quitRunning(S, "after the second swap");
}

// ---------------------------------------------------------------- with a window and the tray

/** The screen's bottom-right corner, as `x,y,w,h` (the windows of a test run open there, unfocused). */
function corner() {
  try {
    const o = execFileSync("powershell", ["-NoProfile", "-Command", "Add-Type -AssemblyName System.Windows.Forms; $a=[System.Windows.Forms.Screen]::PrimaryScreen.WorkingArea; \"$($a.Right),$($a.Bottom)\""], { encoding: "utf8" }).trim().split(",").map(Number);
    return `${o[0] - 1000},${o[1] - 660},980,640`;
  } catch { return "40,40,980,640"; }
}
/** The page of the program on the debugging port, laid out at 1200×760, once the app drew something (waits through the language reload). */
async function page(port) {
  const t0 = Date.now();
  for (let i = 0; ; i++) {
    if (Date.now() - t0 > 120000) throw new Error(`no page on port ${port}`);
    let c;
    try {
      c = await connect(port, { timeout: 30000 });
      if (await c.evaluate(`(async () => { const t = performance.now(); while (!(window.DS && document.querySelector("#app > *:not(.boot)")) && performance.now() - t < 20000) await new Promise((r) => setTimeout(r, 25)); return typeof DS !== "undefined"; })()`)) {
        await c.send("Emulation.setDeviceMetricsOverride", { width: 1200, height: 760, deviceScaleFactor: 1, mobile: false });
        return c;
      }
    } catch { /* reloading (the profile's language), or not up yet */ }
    try { c && c.close(); } catch {}
    await sleep(300);
  }
}
const pageUntil = (c, expr, ms = 30000) => c.evaluate(`(async () => { const t = performance.now(); for (;;) { let v; try { v = await (${expr}); } catch (e) { v = false; } if (v) return v; if (performance.now() - t > ${ms}) return false; await new Promise((r) => setTimeout(r, 40)); } })()`);
async function shot(c, name) {
  if (!SHOTS) return;
  await sleep(350);
  const r = await c.send("Page.captureScreenshot", { format: "png", clip: { x: 0, y: 0, width: 1200, height: 760, scale: 1 } });
  fs.mkdirSync(SHOT_DIR, { recursive: true });
  fs.writeFileSync(path.join(SHOT_DIR, name + ".png"), Buffer.from(r.data, "base64"));
}
/** The windows of a window run: a profile in Korean, a port and a place for them. */
async function windowSetup(name) {
  const S = await setup(name, { env: { GLEANASH_TEST_CDP: String(CDP_PORT), GLEANASH_TEST_POS: corner() } });
  // Korean: the page would otherwise reload once into the profile's language, and the texts below are Korean.
  const first = S.begin(); // (a tray run; it ends again at once)
  await first.event((e) => e.ev === "opened", 90000, "the library to open");
  await first.send("set_settings", { lang: "ko" });
  await first.send("quit");
  await first.exit();
  return S;
}

async function windowPath() {
  const S = await windowSetup("window");
  // The old program with a window.
  const a = start(S.exe, ["--library", S.lib, "--password", PW], S.env);
  S.runs.push(a);
  await a.event((e) => e.ev === "opened", 90000, "the library to open");
  let c = await page(CDP_PORT);
  // What the page shows while the swap runs is read from marks it sends itself (`shell mark`): the window is gone within a second.
  await c.evaluate(`(() => {
    const note = () => { const b = document.getElementById("update-bar"); DS.shell("mark", { name: "band", data: { state: b ? b.dataset.state : null, text: b ? b.innerText.replace(/\\s+/g, " ").trim() : null, startScreen: !!document.querySelector("#lf"), side: !!document.querySelector("#d-side") } }); };
    let last = "";
    new MutationObserver(() => { const b = document.getElementById("update-bar"); const k = (b ? b.dataset.state : "") + "|" + !!document.querySelector("#lf"); if (k !== last) { last = k; note(); } }).observe(document.body, { childList: true, subtree: true, attributes: true, characterData: true });
    return true;
  })()`);
  check("the band says `ready` in the real window", await pageUntil(c, `document.getElementById("update-bar") && document.getElementById("update-bar").dataset.state === "ready"`, 30000));
  const text = await c.evaluate(`document.getElementById("update-bar").innerText.replace(/\\s+/g, " ").trim()`);
  check("band text: 새 버전이 있습니다 0.12.0 업데이트", text === "새 버전이 있습니다 0.12.0 업데이트", text);
  await shot(c, "update-window-ready");
  // Settings: the version line and the group.
  await c.evaluate(`(() => { openDeskSettings(); return true; })()`);
  await pageUntil(c, `document.querySelector("#settings #s-upd-line")`, 10000);
  const sv = await c.evaluate(`({ build: document.querySelector("#s-build").textContent, line: document.querySelector("#s-upd-line").innerText.trim(), row: !!document.querySelector("#d-update"), auto: document.querySelector("#s-upd-auto").checked })`);
  const V = VERSION.replace(/\./g, "\\.");
  check("settings: `Gleanash <version> (11) · 웹 <version>-…` (the test's release number 11)", new RegExp(`^Gleanash ${V} \\(11\\) · 웹 ${V}-[0-9a-f]+`).test(sv.build), sv.build);
  check("settings: status line, menu row and the switch are there", sv.line === "새 버전이 있습니다 0.12.0" && sv.row && sv.auto, sv);
  await c.evaluate(`(() => { document.querySelector("#settings").scrollIntoView(); const g = document.querySelector("#settings #s-upd"); if (g) g.scrollIntoView({ block: "center" }); return true; })()`);
  await shot(c, "update-window-settings");
  await c.evaluate(`(() => { closeAll(); return true; })()`);
  await sleep(400);
  // [업데이트]: a DOM click.
  const t0 = Date.now();
  await c.evaluate(`(() => { document.getElementById("update-go").click(); return true; })()`);
  await shot(c, "update-window-applying").catch(() => {});
  await expectGone(a);
  const bands = a.marks.filter((m) => m.mark === "band").map((m) => m.x);
  check("the page showed 업데이트하는 중… (and the window closed)", bands.some((b) => b.state === "applying" && b.text.startsWith("업데이트하는 중…")), bands);
  check("the page never showed the start screen while the library closed", !bands.some((b) => b.startScreen), bands);
  try { c.close(); } catch {}
  // The new program opens its window on the same port by itself.
  await until(() => size(S.exe) === S.newSize, 20000, "the new exe in place");
  const st = await until(() => { const s = stateFile(S.app); return s && s.swap && s.swap.phase === "healthy" ? s : null; }, 60000, "phase healthy (window)");
  check("the new program said it is well (the page's `ready` and the library: with a window)", st.swap.seq === 12, { ms: Date.now() - t0 });
  const running = procs(S.bin).filter((p) => /^gleanash\.exe$/i.test(p.name));
  check("one new program runs, with a window (`--after-update`, no `--background`)", running.length === 1 && /--after-update/.test(running[0].cmd) && !/--background/.test(running[0].cmd), running.map((p) => p.cmd));
  c = await page(CDP_PORT);
  check("the new program's page shows the `updated` band", await pageUntil(c, `document.getElementById("update-bar") && document.getElementById("update-bar").dataset.state === "updated"`, 30000));
  const ut = await c.evaluate(`document.getElementById("update-bar").innerText.replace(/\\s+/g, " ").trim()`);
  check("band text: 0.12.0 버전으로 업데이트했습니다 + [바뀐 점]", ut === "0.12.0 버전으로 업데이트했습니다 바뀐 점", ut);
  await shot(c, "update-window-updated");
  await c.evaluate(`document.getElementById("update-notes-open").click()`);
  check("[바뀐 점] shows the notes of the release", await pageUntil(c, `document.getElementById("upd-notes") && document.getElementById("upd-notes").textContent === "시험 노트"`, 10000), await c.evaluate(`(document.getElementById("upd-notes") || {}).textContent`));
  await shot(c, "update-window-notes");
  const acked = await c.evaluate(`DS.update.status()`);
  check("the notice was acknowledged (status: no `updated`, state idle) and is on disk", acked.updated === null && acked.state === "idle" && stateFile(S.app).updated === null, { state: acked.state, updated: acked.updated });
  check("the settings' version line is the new program's (here the same program: the test env pins release 11)", acked.current && acked.current.seq === 11 && acked.current.version === VERSION, acked.current);
  try { c.close(); } catch {}
  await quitRunning(S, "after the window swap");
  R.scenarios.window = { wellMs: Date.now() - t0 };
}

async function trayNotice() {
  const S = await windowSetup("notice");
  const prefs = () => { try { return JSON.parse(fs.readFileSync(path.join(S.app, "desktop-beta.json"), "utf8")); } catch { return {}; } };
  // Without the "still running in the tray" balloon of the first close.
  fs.writeFileSync(path.join(S.app, "desktop-beta.json"), JSON.stringify({ tray_hint_shown: true }));
  // ---- a tray run (no window): a `ready` event says it once
  let a = S.begin();
  await a.event((e) => e.ev === "opened", 90000, "the library to open");
  const st = await a.send("update_status");
  check("`ready` waits, no window", st.ok && st.result.state === "ready" && !a.marks.some((m) => m.mark === "window_built"), st.result && st.result.state);
  // A setting change makes the status event (the status is the same `ready`): the release is announced.
  await a.send("update_set_auto", { auto: false });
  const n1 = await a.markOf("update_notice", 15000);
  check("a `ready` event while the window is hidden: one tray notice, for release 12", n1.x.seq === 12 && n1.x.shown === true, n1.x);
  await a.send("update_set_auto", { auto: true });
  await a.send("update_set_auto", { auto: false });
  await sleep(500);
  check("later events of the same release say nothing more", a.marks.filter((m) => m.mark === "update_notice").length === 1, a.marks.filter((m) => m.mark === "update_notice").length);
  check("the release is kept in the profile (`update_notified_seq`)", prefs().update_notified_seq === 12, prefs());
  // ---- a click on the notice opens the window (Windows' message to the tray icon, posted by the program itself)
  const click = await a.send("test_balloon_click");
  check("the tray icon's window took the click message", click.ok && click.result.posted === true, click);
  const w = await a.markOf("window_built", 30000).catch(() => null);
  check("a click on the notice opens the window", !!w, a.marks.map((m) => m.mark).slice(-6));
  if (w) {
    const c = await page(CDP_PORT);
    check("and the window shows the band", await pageUntil(c, `document.getElementById("update-bar") && document.getElementById("update-bar").dataset.state === "ready"`, 30000));
    try { c.close(); } catch {}
  }
  await a.send("quit");
  await a.exit();
  // ---- the next start: the same release is not announced again
  a = S.begin();
  await a.event((e) => e.ev === "opened", 90000, "the library to open again");
  await a.send("update_set_auto", { auto: true });
  await a.send("update_set_auto", { auto: false });
  await sleep(600);
  check("a restart does not announce the same release again", !a.marks.some((m) => m.mark === "update_notice"), a.marks.filter((m) => m.mark === "update_notice"));
  // ---- a newer release while the window is hidden: announced
  fs.rmSync(S.exe + ".new", { force: true });
  await a.send("quit");
  await a.exit();
  const body = Buffer.concat([fs.readFileSync(EXE), Buffer.from("GLEANASH-TEST-NEW2 notice\n")]);
  fs.writeFileSync(S.exe + ".new", body);
  const st2 = stateFile(S.app);
  st2.max_seq = 13;
  st2.staged = { seq: 13, version: "0.13.0", size: body.length, sha256: sha(body), notes: { en: "Test notes of 13" }, prev_max_seq: 12, downloaded_at: Math.floor(Date.now() / 1000) };
  fs.writeFileSync(path.join(S.app, "update-state.json"), JSON.stringify(st2, null, 1));
  a = S.begin();
  await a.event((e) => e.ev === "opened", 90000, "the library to open (release 13)");
  await a.send("update_set_auto", { auto: true });
  const n2 = await a.markOf("update_notice", 15000);
  check("a newer release is announced once more", n2.x.seq === 13 && n2.x.shown === true && prefs().update_notified_seq === 13, { x: n2.x, prefs: prefs() });
  await a.send("quit");
  await a.exit();
}

// ---------------------------------------------------------------- main

fs.mkdirSync(TMP, { recursive: true });
const ALL = { well: swapWell, dies, timeout: neverWell, locked: renameFails, job: waitsForAJob, window: windowPath, notice: trayNotice };
let failed = false;
try {
  for (const [name, fn] of Object.entries(ALL)) {
    if (only.length && !only.includes(name)) continue;
    scenarioName = name;
    try { await fn(); } catch (e) { failed = true; check("scenario ran to its end", false, String(e && e.message || e)); }
  }
} finally {
  for (const s of fs.readdirSync(TMP)) killAll(path.join(TMP, s));
  try { execFileSync("reg", ["delete", RUN_KEY, "/v", RUN_NAME, "/f"], { stdio: "ignore" }); } catch {}
  await sleep(500);
  try { fs.rmSync(TMP, { recursive: true, force: true }); } catch {}
}
const bad = R.checks.filter((c) => !c.ok);
fs.mkdirSync(path.join(CRATE, "results"), { recursive: true });
fs.writeFileSync(path.join(CRATE, "results", `update-swap-${new Date().toISOString().replace(/[:.]/g, "-")}.json`), JSON.stringify(R, null, 1));
console.log(`${R.checks.length - bad.length}/${R.checks.length} checks passed`);
process.exit(bad.length || failed ? 1 : 0);
