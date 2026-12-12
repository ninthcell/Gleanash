// The journey of a backup and a restore through the real desktop program
// and the real web app (as desktop_e2e.mjs: the desktop exe driven through its
// test-only control channel, headless Edge, a local relay):
//   1. the PC creates a library, a phone (browser) joins, the PC backs up to
//      another folder ("drive") and the backup is verified
//   2. after the backup the phone adds a picture and deletes one; the PC gets
//      both; then the PC dies: killed, its library folder and app data deleted
//   3. a "new PC" (new GLEANASH_APPDATA) makes a NEW library from the backup
//      (new_library_from_backup): the backup's state, every original, a new library
//      id and key; it is the root of the new library
//   4. a second phone (a second browser) joins the new library by "기기 추가" and
//      syncs; the old phone, still in the old library, never sees the new one
//   node web/tests/restore_e2e.mjs [browser.exe] [--port 8962] [--desktop path\to\gleanash.exe]
import { spawn, spawnSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import readline from "node:readline";
import zlib from "node:zlib";
import { startRelay } from "../../relay/test/dev.mjs";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, killTree, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe") && !a.includes("gleanash")) || EDGE;
const arg = (k, d) => { const i = argv.indexOf("--" + k); return i >= 0 ? argv[i + 1] : d; };
const PORT = +arg("port", process.env.RX_PORT_BASE ? +process.env.RX_PORT_BASE + 9 : 8962);
const PW1 = "desktop e2e password", PW2 = "changed in the browser", FPW = "folder secret", PWB = "browser made this one";
let fails = 0;
const T = {};
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 700))); if (!ok) fails++; return ok; };
const until = async (fn, ms = 30000, step = 150) => { const end = Date.now() + ms; for (;;) { let v; try { v = await fn(); } catch (_) { v = false; } if (v) return v; if (Date.now() > end) return false; await wait(step); } };
const sha = (b) => crypto.createHash("sha256").update(b).digest("hex");

// ---------------------------------------------------------------- pictures (PNG, written here)
const CRC = new Int32Array(256).map((_, n) => { let c = n; for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1; return c; });
const crc32 = (b) => { let c = -1; for (const x of b) c = CRC[(c ^ x) & 255] ^ (c >>> 8); return (c ^ -1) >>> 0; };
function png(w, h, seed) {
  const raw = Buffer.alloc((w * 3 + 1) * h);
  for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) { const o = y * (w * 3 + 1) + 1 + x * 3; raw[o] = (x * 255 / w + seed * 40) & 255; raw[o + 1] = (y * 255 / h) & 255; raw[o + 2] = (seed * 90 + x + y) & 255; }
  const chunk = (t, d) => { const len = Buffer.alloc(4); len.writeUInt32BE(d.length); const td = Buffer.concat([Buffer.from(t), d]); const c = Buffer.alloc(4); c.writeUInt32BE(crc32(td)); return Buffer.concat([len, td, c]); };
  const ihdr = Buffer.alloc(13); ihdr.writeUInt32BE(w, 0); ihdr.writeUInt32BE(h, 4); ihdr[8] = 8; ihdr[9] = 2;
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk("IHDR", ihdr), chunk("IDAT", zlib.deflateSync(raw)), chunk("IEND", Buffer.alloc(0))]);
}

// ---------------------------------------------------------------- setup
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-e2e-"));
const OUT = path.join(tmp, "dist");
const relayUrl = `ws://127.0.0.1:${PORT}`;
let DESK = arg("desktop", "");
if (!DESK) {
  const b = spawnSync("cargo", ["build", "-p", "gleanash-desktop"], { cwd: ROOT, encoding: "utf8" });
  if (b.status !== 0) { console.error(b.stderr); process.exit(1); }
  DESK = path.join(ROOT, "target", "debug", "gleanash-desktop.exe");
}
const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${OUT}`, `--relay=${relayUrl}`], { encoding: "utf8" });
if (r.status !== 0) { console.error(r.stderr); process.exit(1); }
console.log("  " + r.stdout.trim());
const PICS = { d1: png(320, 240, 1), d2: png(240, 320, 2), d3: png(500, 300, 3), web: png(400, 300, 4), b1: png(260, 260, 5) };
for (const [k, b] of Object.entries(PICS)) fs.writeFileSync(path.join(tmp, k + ".png"), b);
// The "web address" of step 6.
const img = http.createServer((req, res) => { if (req.url === "/pic.png") { res.writeHead(200, { "Content-Type": "image/png" }); res.end(PICS.web); } else { res.statusCode = 404; res.end(); } });
await new Promise((ok) => img.listen(0, "127.0.0.1", ok));
const IMG_URL = `http://127.0.0.1:${img.address().port}/pic.png`;

// ---------------------------------------------------------------- the desktop program
const desktops = [];
/** Start the desktop exe with its own profile; `cmd()` sends a control command, `ev()` waits for an event. */
function startDesktop(name, args) {
  const app = path.join(tmp, name + "-appdata");
  if (!fs.existsSync(app)) {
    fs.mkdirSync(app, { recursive: true });
    // No "still running in the tray" balloon on this machine's screen.
    fs.writeFileSync(path.join(app, "desktop-beta.json"), JSON.stringify({ tray_hint_shown: true }));
  }
  const p = spawn(DESK, [...args, "--relay", relayUrl, ...(process.env.E2E_VISIBLE ? [] : ["--background"])], { stdio: ["pipe", "pipe", "pipe"], windowsHide: true,
    env: { ...process.env, GLEANASH_APPDATA: app, GLEANASH_TEST_CONTROL: "1" } });
  const d = { name, p, app, events: [], waiting: new Map(), seq: 0, log: [], exited: false };
  p.on("exit", () => { d.exited = true; });
  readline.createInterface({ input: p.stdout }).on("line", (l) => {
    if (!l.startsWith("@")) return d.log.push(l);
    let m; try { m = JSON.parse(l.slice(1)); } catch (_) { return; }
    if (m.id != null && d.waiting.has(m.id)) { d.waiting.get(m.id)(m); d.waiting.delete(m.id); } else d.events.push(m);
  });
  readline.createInterface({ input: p.stderr }).on("line", (l) => { d.log.push(l); if (process.env.DESK_LOG) console.log(`    [${name}] ${l}`); });
  d.cmd = (c, ms = 60000) => new Promise((ok) => {
    const id = ++d.seq;
    const t = setTimeout(() => { d.waiting.delete(id); ok({ ok: false, error: "timeout: " + c.cmd }); }, ms);
    d.waiting.set(id, (m) => { clearTimeout(t); ok(m); });
    try { p.stdin.write(JSON.stringify({ v: 1, id, ...c }) + "\n"); } catch (e) { clearTimeout(t); ok({ ok: false, error: String(e) }); }
  });
  d.run = async (c, ms) => { const m = await d.cmd(c, ms); if (!m.ok) throw new Error(`${name} ${c.cmd}: ${m.error}`); return m.result; };
  d.state = async () => (await d.cmd({ cmd: "state" }, 10000)).result;
  d.ev = (pred, ms = 30000) => until(() => d.events.find(pred), ms, 100);
  d.quit = async () => { await d.cmd({ cmd: "quit" }, 5000); if (!(await until(() => d.exited, 20000))) killTree(p.pid); };
  desktops.push(d);
  return d;
}
const loaded = (d, ms = 60000) => until(async () => { const s = await d.state(); return s && s.loaded && s.open; }, ms, 200);
const dItem = async (d, id) => ((await d.state()).items || []).find((i) => i.id === id);

// ---------------------------------------------------------------- browsers
const relay = await startRelay({ port: PORT });
const srv = await serveDist(OUT);
const browsers = [];
const newBrowser = async () => { const pr = fs.mkdtempSync(path.join(tmp, "profile-")); const b = await browser({ exe: EXE, profile: pr, base: srv.base }); browsers.push(b); return b; };
const norm = (v) => JSON.stringify(Object.fromEntries(Object.entries(v || {}).sort()));
async function converged(tab, d, ms = 60000) {
  return until(async () => {
    const [b, s] = [await tab.js(`(() => { const i = L.store.info(); return { v: i.v, digest: i.digest }; })()`), await d.state()];
    return b && s && s.v && norm(b.v) === norm(s.v) && b.digest === s.digest;
  }, ms, 200);
}
const syncSt = (tab) => tab.js(`SYNC.st && { relayUp: SYNC.st.relayUp, peers: SYNC.st.peers.map((p) => ({ kind: p.kind, sync: p.sync, path: p.path, transfers: p.transfers.length })), local: SYNC.st.local_only.length, err: SYNC.st.lastError }`);
const bSha = (tab, id) => tab.js(`(async () => { const b = await originalBlob(itemById(${JSON.stringify(id)})); const d = await crypto.subtle.digest("SHA-256", await b.arrayBuffer()); return [...new Uint8Array(d)].map((x) => x.toString(16).padStart(2, "0")).join(""); })()`);
const cardShown = (tab, id) => tab.until(`(() => { renderVisible(); const c = [...document.querySelectorAll(".card")].find((c) => c.dataset.id === ${JSON.stringify(id)}); return !!(c && c.querySelector("img") && c.querySelector("img").naturalWidth > 0); })()`, 30000);
const noProblems = async (t, what) => {
  const csp = await t.js("JSON.stringify(window.__csp || [])");
  check(csp === "[]" && !t.errors.length, `${what}: no script errors or CSP violations`, { csp, errors: t.errors });
};


// ---------------------------------------------------------------- the journey
const LIB = path.join(tmp, "desk-lib"), BK = path.join(tmp, "backup-drive", "gleanash"), NEW = path.join(tmp, "new-pc-lib");
let D, A, a;
try {
  console.log("1: the PC makes a library, the phone joins, the PC backs up");
  D = startDesktop("desk", ["--library", LIB, "--password", PW1, "--create", "복원 시험"]);
  check(await loaded(D), "desktop: library created", D.log.slice(-5));
  const D1 = await D.run({ cmd: "add", path: path.join(tmp, "d1.png") });
  const D2 = await D.run({ cmd: "add", path: path.join(tmp, "d2.png") });
  await D.run({ cmd: "pair_offer" });
  const code = (await D.ev((e) => e.ev === "pair_code" || e.ev === "pair_failed", 30000)) || {};
  A = await newBrowser();
  a = await A.tab();
  await a.go("/#j=" + (code.code || "").replace(/-/g, ""));
  await a.until(`document.querySelector("#lf") && document.querySelector("#lf").dataset.mode === "join"`);
  await a.js(`document.querySelector("#lb").click()`);
  await a.until(`!document.querySelector("#pw").hidden`, 60000);
  await a.js(`document.querySelector("#pw").value = ${JSON.stringify(PW1)}; document.querySelector("#lb").click()`);
  check(await a.until(`!!document.querySelector("#fab")`, 40000), "phone (browser): joined");
  await D.run({ cmd: "pair_cancel" });
  check(await converged(a, D, 90000), "first sync", await syncSt(a));
  fs.mkdirSync(path.dirname(BK), { recursive: true });
  // The scrapbook password is given once so that the backup opens with it.
  await D.run({ cmd: "set_backup", dest: BK, every: "daily", password: PW1 });
  const last = await D.run({ cmd: "backup_now" }, 120000);
  check(last && last.ok && last.copied === 2, "desktop: backed up to another drive (2 originals, verified)", last);
  const bk = await D.run({ cmd: "backup" });
  check(bk.last && bk.last.ok && bk.due === false && bk.every === "daily", "desktop: last backup shown, next one tomorrow", bk);

  console.log("2: after the backup the phone adds a picture and deletes one; the PC gets both, then dies");
  const W = await a.js(`(async () => { const f = new File([Uint8Array.from(atob(${JSON.stringify(PICS.b1.toString("base64"))}), (c) => c.charCodeAt(0))], "after-backup.png", { type: "image/png" });
    const before = new Set(S.lib.items.map((i) => i.id)); await uploadFiles([f], { folders: [], tags: [] }); await new Promise((r) => setTimeout(r, 800)); closeAll(); await new Promise((r) => setTimeout(r, 400)); return S.lib.items.find((i) => !before.has(i.id)).id; })()`);
  await a.js(`(async () => { await editItems([${JSON.stringify(D2)}], { trash: true }); await deleteItems([${JSON.stringify(D2)}]); })()`);
  check(await until(async () => !!(await dItem(D, W)) && !(await dItem(D, D2)), 60000), "desktop: has the new picture, d2 deleted");
  check(await a.until(`syncLocalOnly().total === 0`, 60000), "phone: the desktop acknowledged its picture (the phone may now drop its copy)", await a.js(`syncLocalOnly()`));
  // The PC dies: killed, its library folder and its app data gone.
  killTree(D.p.pid);
  await until(() => D.exited, 20000);
  await rmrf(LIB);
  await rmrf(D.app);
  check(!fs.existsSync(LIB), "the PC's library folder is gone");

  console.log("3: a new PC makes a new library from the backup");
  const N = startDesktop("newpc", ["--library", path.join(tmp, "newpc-first-lib"), "--password", PW1, "--create", "새 PC"]);
  check(await loaded(N), "a desktop to make the new library with");
  const bad = await N.cmd({ cmd: "new_library_from_backup", backup: BK, password: "not the password", dir: NEW }, 120000);
  check(!bad.ok && !fs.existsSync(NEW), "a wrong password writes nothing", bad);
  const rr = await N.cmd({ cmd: "new_library_from_backup", backup: BK, password: PW1, dir: NEW }, 120000);
  check(rr.ok && rr.result.made && rr.result.made.items === 2 && rr.result.made.originals === 2 && fs.existsSync(path.join(NEW, "library.json")) && !fs.existsSync(path.join(NEW, "building.json")), "new_library_from_backup made the library in the new folder", rr);
  check(await loaded(N, 90000), "the new library is open");
  const st = await N.state();
  check(st.items.some((i) => i.id === D1) && st.items.some((i) => i.id === D2) && !st.items.some((i) => i.id === W), "the backup's state: d1 and d2 (d2 was deleted after the backup, the backup has it), not the later picture", st.items.map((i) => i.name));
  for (const [id, pic] of [[D1, PICS.d1], [D2, PICS.d2]]) {
    const r1 = await N.cmd({ cmd: "read", item: id, which: "original" });
    check(r1.ok && r1.result.sha256 === sha(pic), "the original of " + id + " decrypts to the same bytes", r1);
  }
  const devs = await N.run({ cmd: "devices" });
  const me = devs.find((d) => d.this);
  check(me && me.role === "archive" && devs.filter((d) => d.kind === "desktop").length === 1, "device list: only this PC (the dead one is not in the new library)", devs.map((d) => [d.name, d.kind, d.role, d.this]));
  const ms = await N.run({ cmd: "member_state" });
  const mem = await N.run({ cmd: "members" });
  check(mem.some((m) => m.id === ms.me) && mem.length === 1, "new PC: the root member of the new library", { me: ms.me, mem });

  console.log("4: a second phone joins the new library; the old phone never sees it");
  await N.run({ cmd: "pair_offer" });
  const code2 = (await N.ev((e) => e.ev === "pair_code" || e.ev === "pair_failed", 30000)) || {};
  const A2 = await newBrowser();
  const a2 = await A2.tab();
  await a2.go("/#j=" + (code2.code || "").replace(/-/g, ""));
  await a2.until(`document.querySelector("#lf") && document.querySelector("#lf").dataset.mode === "join"`);
  await a2.js(`document.querySelector("#lb").click()`);
  await a2.until(`!document.querySelector("#pw").hidden`, 60000);
  await a2.js(`document.querySelector("#pw").value = ${JSON.stringify(PW1)}; document.querySelector("#lb").click()`);
  check(await a2.until(`!!document.querySelector("#fab")`, 40000), "second phone (browser): joined the new library");
  await N.run({ cmd: "pair_cancel" });
  check(await converged(a2, N, 120000), "the second phone and the new PC converged (equal vectors and checksums)", { a: await syncSt(a2), n: (await N.state()).sync });
  check(await a2.js(`!!itemById(${JSON.stringify(D1)}) && !!itemById(${JSON.stringify(D2)}) && !itemById(${JSON.stringify(W)})`), "second phone: the backup's items, not the later picture");
  // The new library goes on; the second phone gets it, the old phone (old room, other keys) does not.
  const X = await N.run({ cmd: "add", path: path.join(tmp, "d3.png") });
  check(await a2.until(`!!itemById(${JSON.stringify(X)})`, 60000), "second phone: a picture the new PC adds arrives");
  await wait(6000);
  check(!(await a.js(`!!itemById(${JSON.stringify(X)})`)), "the old phone (old library) never sees it");
  check(await a.js(`!!itemById(${JSON.stringify(W)})`), "the old phone still has its own library");
  await noProblems(a, "old phone");
  await noProblems(a2, "second phone");
  await N.quit();
} catch (e) {
  console.log("  FAIL exception: " + (e.stack || e));
  fails++;
} finally {
  for (const d of desktops) if (!d.exited) killTree(d.p.pid);
  for (const b of browsers) await b.close();
  srv.close();
  img.close();
  await relay.stop();
  await rmrf(tmp);
}
console.log(fails ? `${fails} FAILED` : "all checks passed");
process.exit(fails ? 1 : 0);
