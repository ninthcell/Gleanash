// "Erase Gleanash from this PC" with the real desktop program: the
// control channel's `erase_info` and `erase`, the helper that deletes what the running program cannot
// (`--erase <pid>`). Own profile (GLEANASH_APPDATA) and own temp
// folder (TEMP/TMP) per run, so nothing of the person's is touched; no relay, no browser, no window
// (--background, tray only).
//
//  A. library erased: the library folder, the app data folder, the remembered keys, the decrypted temp
//     files and the helper's own folder are gone; the program ended by itself; the exe stays
//  B. library kept, exe erased (a copy of the exe, so the build stays): the library folder is still
//     there and opens with the password; app data, keys, temp, the exe and the update files next to it
//     (`.new`, `.old`, `.bad`) are gone
//  C. "close library": a plain `close` keeps the remembered key (the next start opens by itself);
//     `close` with `forget` deletes it and turns automatic opening off (the next start asks the password)
//
//   node web/tests/erase_e2e.mjs [--desktop path\to\gleanash-desktop.exe]
// Without --desktop, `cargo build -p gleanash-desktop` (debug) is run first. DESK_LOG=1 prints the desktop's stderr.
import { spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import readline from "node:readline";
import { ROOT } from "../wasm.mjs";
import { wait, rmrf, killTree } from "./cdp.mjs";

const argv = process.argv.slice(2);
const arg = (k, d) => { const i = argv.indexOf("--" + k); return i >= 0 ? argv[i + 1] : d; };
const PW = "erase e2e password";
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 700))); if (!ok) fails++; return ok; };
const until = async (fn, ms = 30000, step = 150) => { const end = Date.now() + ms; for (;;) { let v; try { v = await fn(); } catch (_) { v = false; } if (v) return v; if (Date.now() > end) return false; await wait(step); } };
const has = (p) => fs.existsSync(p);

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-erase-e2e-"));
let DESK = arg("desktop", "");
if (!DESK) {
  const b = spawnSync("cargo", ["build", "-p", "gleanash-desktop"], { cwd: ROOT, encoding: "utf8" });
  if (b.status !== 0) { console.error(b.stderr); process.exit(1); }
  DESK = path.join(ROOT, "target", "debug", "gleanash-desktop.exe");
}
const procs = [];

/** Start the desktop exe `exe` with its own profile and temp folder; `cmd()` sends a control command. */
function start(name, exe, args) {
  const app = path.join(tmp, name + "-appdata");
  const temp = path.join(tmp, name + "-temp");
  fs.mkdirSync(app, { recursive: true });
  fs.mkdirSync(temp, { recursive: true });
  // No "still running in the tray" balloon on this machine's screen.
  fs.writeFileSync(path.join(app, "desktop-beta.json"), JSON.stringify({ tray_hint_shown: true }));
  const p = spawn(exe, [...args, "--no-sync", "--background"], { stdio: ["pipe", "pipe", "pipe"], windowsHide: true,
    env: { ...process.env, GLEANASH_APPDATA: app, GLEANASH_TEST_CONTROL: "1", TEMP: temp, TMP: temp } });
  const d = { name, p, app, temp, waiting: new Map(), seq: 0, log: [], exited: false };
  p.on("exit", (code) => { d.exited = true; d.code = code; });
  readline.createInterface({ input: p.stdout }).on("line", (l) => {
    if (!l.startsWith("@")) return d.log.push(l);
    let m; try { m = JSON.parse(l.slice(1)); } catch (_) { return; }
    if (m.id != null && d.waiting.has(m.id)) { d.waiting.get(m.id)(m); d.waiting.delete(m.id); }
  });
  readline.createInterface({ input: p.stderr }).on("line", (l) => { d.log.push(l); if (process.env.DESK_LOG) console.log(`    [${name}] ${l}`); });
  d.cmd = (c, ms = 60000) => new Promise((ok) => {
    const id = ++d.seq;
    const t = setTimeout(() => { d.waiting.delete(id); ok({ ok: false, error: "timeout: " + c.cmd }); }, ms);
    d.waiting.set(id, (m) => { clearTimeout(t); ok(m); });
    try { p.stdin.write(JSON.stringify({ v: 1, id, ...c }) + "\n"); } catch (e) { clearTimeout(t); ok({ ok: false, error: String(e) }); }
  });
  d.state = async () => (await d.cmd({ cmd: "state" }, 10000)).result;
  procs.push(p);
  return d;
}
const loaded = (d) => until(async () => { const s = await d.state(); return s && s.loaded && s.open; }, 60000, 200);
const plant = (d, rel) => { const f = path.join(d.temp, ...rel); fs.mkdirSync(path.dirname(f), { recursive: true }); fs.writeFileSync(f, "plain original"); return f; };

try {
  // ---------------------------------------------------------------- A. the library goes too
  console.log("A: erase with the library folder");
  const libA = path.join(tmp, "lib-a");
  const A = start("a", DESK, ["--library", libA, "--password", PW, "--create", "Erase A"]);
  check(await loaded(A), "library created and open", A.log.slice(-5));
  const keysA = path.join(A.app, "keys");
  check(await until(() => has(keysA) && fs.readdirSync(keysA).length > 0, 10000), "the library key is remembered (DPAPI) in the app data folder", has(keysA) && fs.readdirSync(keysA));
  const open = plant(A, ["gleanash-open", "someid", "photo.png"]);
  const copy = plant(A, ["gleanash-copy", "otherid", "photo2.png"]);
  const info = (await A.cmd({ cmd: "erase_info" })).result || {};
  check(info.library_dir && path.resolve(info.library_dir) === path.resolve(libA), "erase_info names the library folder", info);
  // --no-sync: no engine runs, so what the other devices hold is unknown (null), not "safe".
  check(info.library_bytes > 0 && info.sole_archive === null && info.local_only === null, "erase_info: size; without a sync engine nothing is known about other devices", info);
  check(info.library_name === "Erase A" && info.open === true, "erase_info: the library's name, open", info);
  const answer = await A.cmd({ cmd: "erase", library: true, exe: false }, 90000);
  check(answer.ok && answer.result && answer.result.library_deleted === true && Array.isArray(answer.result.left) && answer.result.left.length === 0, "erase answers: library deleted, nothing left over", answer);
  check(await until(() => A.exited, 30000), "the program ends by itself", A.log.slice(-5));
  check(await until(() => !has(libA), 30000), "the library folder is gone");
  check(await until(() => !has(A.app), 60000), "the app data folder (settings, keys, markers, sync state) is gone, deleted by the helper after the program ended", has(A.app) && fs.readdirSync(A.app));
  check(!has(open) && !has(copy) && !has(path.join(A.temp, "gleanash-open")) && !has(path.join(A.temp, "gleanash-copy")), "the decrypted temp files are gone");
  check(await until(() => fs.readdirSync(A.temp).filter((n) => n.startsWith("gleanash-erase-")).length === 0, 30000), "the helper's own folder is gone", fs.readdirSync(A.temp));
  check(!has(path.join(A.temp, "gleanash-erase.log")), "nothing was left, so no log", has(path.join(A.temp, "gleanash-erase.log")) && fs.readFileSync(path.join(A.temp, "gleanash-erase.log"), "utf8"));
  check(has(DESK), "the exe is still there (it was not asked for)");

  // ---------------------------------------------------------------- B. the library stays, the exe goes
  console.log("B: erase without the library folder, with the exe");
  const exeB = path.join(tmp, "bin", "gleanash-erase-test.exe");
  fs.mkdirSync(path.dirname(exeB), { recursive: true });
  fs.copyFileSync(DESK, exeB);
  const extras = [".new", ".old", ".bad"].map((s) => exeB + s);
  for (const f of extras) fs.writeFileSync(f, "update leftover");
  const libB = path.join(tmp, "lib-b");
  const B = start("b", exeB, ["--library", libB, "--password", PW, "--create", "Erase B"]);
  check(await loaded(B), "library created and open", B.log.slice(-5));
  const tmpB = plant(B, ["gleanash-open", "x", "p.png"]);
  const infoB = (await B.cmd({ cmd: "erase_info" })).result || {};
  check(path.resolve(infoB.exe || "") === path.resolve(exeB), "erase_info names the exe", infoB);
  const ansB = await B.cmd({ cmd: "erase", library: false, exe: true }, 90000);
  check(ansB.ok && ansB.result.library_deleted === false && ansB.result.left.length === 0, "erase answers: library kept", ansB);
  check(await until(() => B.exited, 30000), "the program ends by itself");
  check(await until(() => !has(B.app), 60000), "the app data folder is gone", has(B.app) && fs.readdirSync(B.app));
  check(await until(() => !has(exeB), 30000), "the exe is gone, deleted by the helper");
  check(extras.every((f) => !has(f)), "the update files next to it are gone (.new, .old, .bad)", extras.filter(has));
  check(!has(tmpB), "the decrypted temp files are gone");
  check(has(path.join(libB, "library.json")) && has(path.join(libB, "keys.json")), "the library folder stays untouched");
  // It opens again with the password (a fresh profile, the real exe): no remembered key was needed.
  const B2 = start("b2", DESK, ["--library", libB, "--password", PW]);
  check(await loaded(B2), "the kept library opens again with its password", B2.log.slice(-5));
  const nameB = (await B2.state()) || {};
  check(JSON.stringify(nameB).includes("Erase B"), "...and is the same library (its name)");
  const q = await B2.cmd({ cmd: "quit" }, 10000);
  check(q.ok && (await until(() => B2.exited, 20000)) && B2.code === 0, "quit cleanly");

  // ---------------------------------------------------------------- C. "close library", with and without forgetting the key
  console.log("C: close the library: the remembered key stays, unless asked to forget it");
  const libC = path.join(tmp, "lib-c");
  const C = start("c", DESK, ["--library", libC, "--password", PW, "--create", "Close C"]);
  check(await loaded(C), "library created and open", C.log.slice(-5));
  const keys = () => (has(path.join(C.app, "keys")) ? fs.readdirSync(path.join(C.app, "keys")) : []);
  const remember = () => JSON.parse(fs.readFileSync(path.join(C.app, "config.json"), "utf8")).remember_key;
  const status = async (d) => (await d.cmd({ cmd: "status" }, 10000)).result || {};
  const quit = async (d) => { const a = await d.cmd({ cmd: "quit" }, 10000); return a.ok && (await until(() => d.exited, 20000)) && d.code === 0; };
  check(await until(() => keys().length === 1, 10000) && remember() === true, "the key is remembered and automatic opening is on", keys());
  const kept = await C.cmd({ cmd: "close" });
  check(kept.ok && (await status(C)).state === "closed" && keys().length === 1 && remember() === true, "close: the key and the setting stay", { kept, keys: keys(), remember: remember() });
  check(await quit(C), "quit cleanly");
  // The next start (no --library, no --password: the last library, as at a Windows sign-in).
  const C2 = start("c", DESK, []);
  check(await loaded(C2), "the next start opens it without the password", C2.log.slice(-5));
  const forgot = await C2.cmd({ cmd: "close", forget: true });
  check(forgot.ok && (await status(C2)).state === "closed" && keys().length === 0 && remember() === false, "close with forget: the key is deleted and the setting is off", { forgot, keys: keys(), remember: remember() });
  check(await quit(C2), "quit cleanly");
  const C3 = start("c", DESK, []);
  check(await until(async () => (await status(C3)).state === "locked", 30000), "the next start asks for the password", await status(C3));
  const opened = await C3.cmd({ cmd: "open", password: PW });
  check(opened.ok && (await loaded(C3)) && keys().length === 0, "the password opens it, and nothing is remembered again", { opened, keys: keys() });
  check(await quit(C3), "quit cleanly");

} catch (e) {
  console.error(e);
  fails++;
} finally {
  for (const p of procs) if (!p.killed && p.exitCode === null) killTree(p.pid);
  await wait(300);
  rmrf(tmp);
}
console.log(fails ? `\n${fails} FAILED` : "\nall passed");
process.exit(fails ? 1 : 0);
