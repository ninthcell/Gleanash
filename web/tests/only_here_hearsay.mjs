// The "heard from others" check of originals only here, in the web app, end to end: a real relay, the desktop-side peer as the archive
// (sync/examples/syncpeer.rs) and two browsers with their own profiles (Gleanash Go B and C). B never meets the archive A
// again before the check: C passes on what A acknowledged (`who_has` / `held_by`), and B's screen follows the engine.
//   1. A, B and C join one library; A has a device record (an archive); everything converges.
//   2. A off. B adds a picture: it is only here on B (sign on the card, one picture, the logout warning says so). C syncs and
//      opens the original (B has it, so C gets it from B).
//   3. B off (the browser closed). A on: it takes the record and the original from C and acknowledges it to C. A off.
//   4. B on, C on, A off: B's card sign, the "이 기기에만 있음" view, the count, the logout warning, the storage line and the
//      viewer's line all say it is no longer only here. B's original is still there, stored as only here (IndexedDB
//      `localonly`) and not freed (`mayEvict` is still false: eviction waits for A's own word).
//   5. A on, meeting B: `localonly` empties, `mayEvict` is true.
//   node web/tests/only_here_hearsay.mjs [browser.exe] [--port 8873]
import { spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import readline from "node:readline";
import { startRelay } from "../../relay/test/dev.mjs";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, killTree, EDGE } from "./cdp.mjs";
import { loadCore, HCore, HCrypto } from "./core_harness.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const arg = (k, d) => { const i = argv.indexOf("--" + k); return i >= 0 ? argv[i + 1] : d; };
const PORT = +arg("port", 8873);
const PW = "hearsay flow password";
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 600))); if (!ok) fails++; return ok; };
const until = async (fn, ms = 30000, step = 100) => { const end = Date.now() + ms; for (;;) { let v; try { v = await fn(); } catch (_) { v = false; } if (v) return v; if (Date.now() > end) return false; await wait(step); } };
const J = JSON.stringify;

// ---------------------------------------------------------------- build
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-hearsay-"));
const OUT = path.join(tmp, "dist");
const relayUrl = `ws://127.0.0.1:${PORT}`;
let r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${OUT}`, `--relay=${relayUrl}`], { encoding: "utf8" });
if (r.status !== 0) { console.error(r.stderr); process.exit(1); }
r = spawnSync("cargo", ["build", "-p", "gleanash-sync", "--features", "native", "--release", "--example", "syncpeer"], { cwd: ROOT, encoding: "utf8" });
if (r.status !== 0) { console.error(r.stderr); process.exit(1); }
const SYNCPEER = path.join(ROOT, "target", "release", "examples", process.platform === "win32" ? "syncpeer.exe" : "syncpeer");

// ---------------------------------------------------------------- the library, made here as a desktop would
await loadCore();
const raw = HCrypto.random(32);
const DK_HEX = Buffer.from(raw).toString("hex");
const DK = await HCrypto.aesKey(raw.slice());
const LIB = HCore.call("member.bound_lib", { sign: Buffer.alloc(2592, 7).toString("base64") });
const BUNDLE = { lib: LIB, relay: relayUrl, ...(await HCrypto.newBundle(PW, raw.slice(), 2000)) };
const scratch = HCore.call("replica.new", { lib: LIB, device: "scratch" }).h;
const sclock = HCore.call("clock.new", { device: "scratch" }).h;

// ---------------------------------------------------------------- the desktop-side peer (the archive A)
class Peer {
  constructor(name) {
    this.name = name;
    this.p = spawn(SYNCPEER, [], { stdio: ["pipe", "pipe", "pipe"], windowsHide: true });
    this.seq = 0; this.wait = new Map();
    readline.createInterface({ input: this.p.stdout }).on("line", (l) => {
      let e; try { e = JSON.parse(l); } catch (_) { return; }
      const w = e.tag != null && this.wait.get(e.tag);
      if (w) { this.wait.delete(e.tag); w(e); }
    });
    readline.createInterface({ input: this.p.stderr }).on("line", (l) => { if (process.env.PEER_LOG) console.log(`    [${name} stderr] ${l}`); });
  }
  cmd(c, ms = 120000) {
    const tag = ++this.seq;
    return new Promise((res, rej) => {
      const timer = setTimeout(() => { this.wait.delete(tag); rej(new Error(`${this.name}: ${c.cmd} timed out`)); }, ms);
      this.wait.set(tag, (e) => { clearTimeout(timer); if (e.ev === "error") rej(new Error(`${this.name}: ${c.cmd}: ${e.error}`)); else res(e); });
      this.p.stdin.write(JSON.stringify({ ...c, tag }) + "\n");
    });
  }
  status() { return this.cmd({ cmd: "status" }); }
  async stop() { try { await this.cmd({ cmd: "stop" }, 20000); } catch (_) { /* gone */ } await until(() => this.p.exitCode !== null, 5000); killTree(this.p.pid); }
}
const peers = [];
let archiveDevice = "";
/** The archive switched on: its store is the same folder every time. It makes sure the library has its device record (an archive). */
async function startArchive() {
  const p = new Peer("desk");
  peers.push(p);
  const dir = path.join(tmp, "desk");
  const e = await p.cmd({ cmd: "open", dir: path.join(dir, "lib"), app: path.join(dir, "app"), lib: LIB, bundle: { salt: BUNDLE.salt, iter: BUNDLE.iter, wrapped_dk: BUNDLE.wrapped_dk }, dk: DK_HEX, relay: relayUrl, role: "archive", fetcher: true, instance: "inst-desk" });
  p.device = e.device;
  if (e.device !== archiveDevice) {
    archiveDevice = e.device;
    const o = HCore.call("merge.edit_meta", { h: scratch, clock: sclock, now: Date.now(), id: e.device, kind: "d", device: { name: "Desktop A", kind: "desktop", role: "archive", created: Date.now() } });
    await p.cmd({ cmd: "commit", ops: [{ t: "put", id: o.id, kind: o.kind, v: await HCrypto.sealRecord(DK, o.kind, o.id, o.doc) }] });
  }
  return p;
}

// ---------------------------------------------------------------- the browsers (B and C: own profiles)
const relay = await startRelay({ port: PORT });
const srv = await serveDist(OUT);
const profiles = {}, open = new Set();
const startBrowser = async (name) => {
  profiles[name] ||= fs.mkdtempSync(path.join(tmp, `profile-${name}-`));
  // A profile just closed may be locked for a moment (and the machine may be busy): try again.
  for (let i = 0; ; i++) {
    try { const b = await browser({ exe: EXE, profile: profiles[name], base: srv.base }); open.add(b); return b; }
    catch (e) { if (i >= 3) throw e; await wait(3000); }
  }
};
const stopBrowser = async (b) => { open.delete(b); await b.close().catch(() => {}); };
const bState = (tab) => tab.js(`(() => { const i = L.store.info(); return { v: JSON.stringify(i.v), digest: i.digest }; })()`);
const convergedTabs = (t1, t2, ms = 60000) => until(async () => { const [a, b] = [await bState(t1), await bState(t2)]; return a && b && a.v === b.v && a.digest === b.digest; }, ms, 150);
async function joinTab(tab) {
  await tab.go("/");
  const ok = await tab.js(`(async () => { if (!(await joinLibrary(${J(BUNDLE)}, ${J(PW)}))) return "wrong password"; enterLibrary(); return true; })()`);
  return ok === true && (await tab.until(`!!document.querySelector("#fab") && !!S.lib && !!SYNC.engine`, 30000));
}
const convergedWith = async (tab, p, ms = 60000) => until(async () => {
  const [a, s] = [await bState(tab), await p.status()];
  return a && a.v === JSON.stringify(s.v) && a.digest === s.digest;
}, ms, 150);
const sees = (tab, device) => tab.until(`SYNC.st && SYNC.st.peers.some((p) => p.device === ${J(device)} && p.sync === "in_sync")`, 30000);

let B, C, b, c, A;
try {
  console.log("1: A (archive), B and C (Gleanash Go) in one library");
  A = await startArchive();
  B = await startBrowser("b");
  b = await B.tab();
  check(await joinTab(b), "B joined");
  check(await convergedWith(b, A, 60000), "B in sync with A");
  C = await startBrowser("c");
  c = await C.tab();
  check(await joinTab(c), "C joined");
  check(await convergedWith(c, A, 60000) && await convergedTabs(b, c, 60000), "C in sync with A and B");
  check(await b.js(`DS.archives().length === 1`) && await c.js(`DS.archives().length === 1`), "both know A as an archive device (its device record)", await b.js(`DS.devices().map((d) => d.role)`));

  console.log("2: A off; B adds a picture; C syncs and opens its original");
  await A.stop();
  check(await until(() => b.js(`!SYNC.st.peers.some((p) => p.role === "archive" && p.sync !== "hello")`), 15000), "B: no archive connected");
  const id = await b.js(`(async () => { const cv = document.createElement("canvas"); cv.width = 640; cv.height = 480; const g = cv.getContext("2d"); g.fillStyle = "#a33"; g.fillRect(0, 0, 640, 480);
    const file = new File([await new Promise((r) => cv.toBlob(r, "image/jpeg", 0.9))], "from-b.jpg", { type: "image/jpeg" });
    const n0 = new Set(S.lib.items.map((i) => i.id)); await uploadFiles([file], { folders: [], tags: [] }); await new Promise((r) => setTimeout(r, 700)); closeAll(); await new Promise((r) => setTimeout(r, 400));
    return S.lib.items.find((i) => !n0.has(i.id)).id; })()`);
  check(typeof id === "string" && id.length > 0, "B added a picture", id);
  check(await until(() => b.js(`syncLocalOnly().pictures === 1 && L.onlyHere.has(${J(id)}) && SYNC.st.local_only.includes(${J(id)})`), 15000), "B: only here (count 1, engine lists it)", await b.js(`({ lo: syncLocalOnly(), eng: SYNC.st.local_only })`));
  check(await b.js(`!!document.querySelector('.card[data-id=${J(id)}] .c-mark.oh')`), "B: the card has the sign");
  check(await convergedTabs(b, c, 60000), "C got the record from B");
  await c.js(`window.__dl = { done: false }; syncFetchOriginal(itemById(${J(id)})).then(() => { window.__dl.done = true; })`);
  check(await c.until(`window.__dl.done === true`, 60000) && await c.js(`L.store.blobs.has(${J(id)}, "original")`), "C opened the original (from B) and keeps it");
  check(await c.js(`!SYNC.engine.mayEvict([${J(id)}], syncFks([${J(id)}])).length`), "C: nothing acknowledged it yet (not evictable)");

  console.log("3: B off; A on takes the original from C and acknowledges it; A off");
  await stopBrowser(B); B = b = null;
  A = await startArchive();
  check(await sees(c, A.device), "C meets A");
  check(await until(async () => (await A.status()).originals >= 1, 60000), "A took the original from C", (await A.status()).originals);
  check(await until(() => c.js(`SYNC.engine.mayEvict([${J(id)}], syncFks([${J(id)}])).length === 1`), 60000), "C: A acknowledged the original with its file key (directly)", await c.js(`SYNC.st.peers.map((p) => [p.device, p.sync])`));
  await wait(1500); // A's vector (it holds B's record now) reaches C with its next ack
  await A.stop();
  check(await until(() => c.js(`!SYNC.st.peers.some((p) => p.role === "archive" && p.sync !== "hello")`), 15000), "C: A is off again");

  console.log("4: B on with C on, A off: nothing is only here on B any more");
  B = await startBrowser("b");
  b = await B.tab();
  await b.go("/");
  check(await b.until(`!!S.lib && !!SYNC.engine`, 30000), "B reopened: library and engine");
  const cDev = await c.js(`L.store.device`);
  check(await sees(b, cDev), "B meets C", await b.js(`SYNC.st && SYNC.st.peers.map((p) => [p.device, p.sync, p.role])`));
  check(await b.js(`!SYNC.st.peers.some((p) => p.role === "archive" && p.sync !== "hello")`), "B: no archive connected");
  check(await until(() => b.js(`!SYNC.st.local_only.includes(${J(id)}) && SYNC.st.heard_clear.includes(${J(id)})`), 60000), "B: the engine no longer lists it and names it in `heard_clear` (C passed on A's word)", await b.js(`({ eng: SYNC.st.local_only, lw: SYNC.st.local_writes, lr: SYNC.st.local_records })`));
  check(await until(() => b.js(`syncLocalOnly().total === 0 && syncLocalOnly().pictures === 0 && L.onlyHere.size === 0`), 15000), "B: count 0, not in L.onlyHere", await b.js(`syncLocalOnly()`));
  await b.js(`closeAll()`); await wait(500);
  check(await b.until(`!!document.querySelector('.card[data-id=${J(id)}]')`, 15000), "B: the card is on screen");
  check(await b.js(`!document.querySelector('.card[data-id=${J(id)}] .c-mark.oh')`), "B: the card has no sign");
  await b.js(`setView("onlyhere")`);
  check(await b.until(`!!document.querySelector("#oh-empty")`, 15000), "B: the view 'only on this device' says all went over (모두 보관 기기로 넘어갔습니다)", await b.js(`S.list.length`));
  await b.js(`setView("all")`);
  check(await b.js(`DS.localOnly().total === 0 && notYetElsewhere() === 0`), "B: logout and move-phone counts are 0", await b.js(`({ lo: DS.localOnly(), n: notYetElsewhere() })`));
  await b.js(`logout()`); await wait(800);
  const sheet = await b.js(`[...document.querySelectorAll(".sheet, .modal, dialog")].map((e) => e.textContent).join(" | ")`);
  check(typeof sheet === "string" && sheet.includes("로그아웃") && !sheet.includes("이 기기에만 있는 사진"), "B: the logout warning does not list a picture only here", sheet);
  await b.js(`closeAll()`);
  const cu = await b.js(`cacheUsage()`);
  check(cu && cu.onlyHere === 0 && cu.original > 0, "B: the storage line counts no bytes only here, the original is still held", cu);
  check(await b.js(`DS.originalState(itemById(${J(id)}))`) === await b.js(`t("이 기기에 있음")`), "B: the viewer's line says it is on this device (not only)", await b.js(`DS.originalState(itemById(${J(id)}))`));
  // The file and its protection stay until an archive says so itself.
  check(await b.js(`L.store.blobs.has(${J(id)}, "original")`), "B: the original is still stored");
  check(await b.js(`L.store.localOnly().then((s) => s.has(${J(id)}))`) && await b.js(`L.localOnly.has(${J(id)})`), "B: still marked in IndexedDB `localonly` (protected, offered)");
  check(await b.js(`SYNC.engine.mayEvict([${J(id)}], syncFks([${J(id)}])).length === 0`), "B: mayEvict is still false (hearsay never frees an original)");
  await wait(3000);
  check(await b.js(`L.localOnly.has(${J(id)}) && syncLocalOnly().total === 0`), "B: a later status publish changes none of that");
  // Missing from the engine's list is not enough: an original the engine leaves out for another reason (an archive's word it may
  // not rely on any more, a dead record) is still shown as only here unless the engine names it in `heard_clear`.
  check(await b.js(`(() => { const keep = SYNC.st; SYNC.st = { ...keep, local_only: [], heard_clear: [] }; const n = syncLocalOnly().pictures; SYNC.st = keep; return n; })()`) === 1, "B: not named in `heard_clear` (and not in `local_only`): still counted as only here");

  console.log("5: A on and meeting B: the mark goes and the original may be freed");
  A = await startArchive();
  check(await sees(b, A.device), "B meets A", await b.js(`SYNC.st.peers.map((p) => [p.device, p.sync, p.role])`));
  check(await until(() => b.js(`L.localOnly.size === 0 && SYNC.engine.mayEvict([${J(id)}], syncFks([${J(id)}])).length === 1`), 60000), "B: A acknowledged it itself: `localonly` is empty, evictable", await b.js(`({ set: [...L.localOnly], eng: SYNC.st.local_only })`));
  check(await b.js(`syncLocalOnly().total === 0`), "B: count still 0");
  const errs = [...(b ? b.errors : []), ...(c ? c.errors : [])];
  check(!errs.length, "no script errors", errs);
} catch (e) {
  console.log("  FAIL " + (e && e.stack || e));
  fails++;
} finally {
  for (const p of peers) await p.stop().catch(() => {});
  for (const x of [...open]) await x.close().catch(() => {});
  srv.close();
  await relay.stop().catch(() => {});
  await rmrf(tmp);
}
console.log(fails ? `${fails} FAILED` : "all checks passed");
process.exit(fails ? 1 : 0);
