// Live sync of the web app, end to end: the app as built (web/build.mjs, CSP
// from _headers) in headless Edge, a local relay (relay/test/dev.mjs), and a
// desktop-side peer: sync/examples/syncpeer.rs (the desktop's own store and
// sync driver, `native::Node`), whose records and files the test seals with
// the web app's crypto (web/js/0-crypto.js under Node).
//
//  1. join + first sync of a few thousand records into the browser; the grid
//     fetches previews on demand (only what is on screen), LRU budget kept
//  2. edits both ways converge (equal vectors and digests), latency
//  3. an original opened in the browser comes from the peer (progress, shown);
//     3b. a large (200 MB, --big-mb) segmented original fetched, checked streaming, in OPFS
//     3c. the end of another one read through the service worker while it is still arriving (`want_range`, the
//         range buffer: docs)
//     3d. three videos opened one after the other in the viewer: the one on screen is served first
//         (`focus_original`; `--focus-mb`, SYNC_FLOW_NOFOCUS=1 must make it fail)
//     3e. a video opened on an idle direct connection is told its progress and played while it arrives
//     3f. a download being finished (check, copy into OPFS) does not hold back the next original; `blob_have` only once
//         it is stored
//  4. pictures added in the browser are back-filled to the archive peer, the
//     local-only count drops to 0 (banner / logout warning count)
//  5. the tab killed mid-transfer and reopened: the download resumes
//  6. leader hand-over: two tabs, the leader closed mid-sync, the other takes
//     over (reconnects) and converges; the follower showed the leader's status
//  7. long-absent browser: the peer deleted more than its tomb cap meanwhile →
//     full reconcile
//  8. forced tunnel: originals at or above the 10 MiB hard cap stay off the
//     relay (a browser picture is not pushed; opening one waits for a direct
//     path, with no relay override button)
//  9. fetch_url: an address-only item is filled by the peer's (fake) fetcher
// 10. relay restart, 11. offline start
// 12. browser ↔ browser: a second profile joins, both-way edits, a preview
//     and an original from the other browser
//
//   node web/tests/sync_flow.mjs [browser.exe] [--port 8871] [--items 3000] [--only 1,2,3]
import { spawn, spawnSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import readline from "node:readline";
import zlib from "node:zlib";
import { startRelay } from "../../relay/test/dev.mjs";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, killTree, EDGE } from "./cdp.mjs";
import { loadCore, HCore, HCrypto, MiniSession } from "./core_harness.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const arg = (k, d) => { const i = argv.indexOf("--" + k); return i >= 0 ? argv[i + 1] : d; };
const PORT = +arg("port", 8871);
const N_ITEMS = +arg("items", 3000);
const ONLY = arg("only", "") ? new Set(arg("only").split(",").map(Number)) : null;
const on = (n) => !ONLY || ONLY.has(n);
const PW = "sync flow password";
let fails = 0;
const T = {};
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 600))); if (!ok) fails++; return ok; };
const until = async (fn, ms = 30000, step = 100) => { const end = Date.now() + ms; for (;;) { let v; try { v = await fn(); } catch (_) { v = false; } if (v) return v; if (Date.now() > end) return false; await wait(step); } };
const timed = async (name, fn) => { const t0 = Date.now(); const r = await fn(); T[name] = Date.now() - t0; return r; };

// ---------------------------------------------------------------- build: app, syncpeer
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-sync-"));
const OUT = path.join(tmp, "dist");
const relayUrl = `ws://127.0.0.1:${PORT}`;
let r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${OUT}`, `--relay=${relayUrl}`], { encoding: "utf8" });
if (r.status !== 0) { console.error(r.stderr); process.exit(1); }
console.log("  " + r.stdout.trim());
r = spawnSync("cargo", ["build", "-p", "gleanash-sync", "--features", "native", "--release", "--example", "syncpeer"], { cwd: ROOT, encoding: "utf8" });
if (r.status !== 0) { console.error(r.stderr); process.exit(1); }
const SYNCPEER = path.join(ROOT, "target", "release", "examples", process.platform === "win32" ? "syncpeer.exe" : "syncpeer");

// ---------------------------------------------------------------- the library (made here, as a desktop would)
await loadCore();
const raw = HCrypto.random(32);
const DK_HEX = Buffer.from(raw).toString("hex");
const DK = await HCrypto.aesKey(raw.slice());
// A library id of the current format (the app opens no other): bound to a model ML-DSA-87 key.
const LIB = HCore.call("member.bound_lib", { sign: Buffer.alloc(2592, 7).toString("base64") });
const BUNDLE = { lib: LIB, relay: relayUrl, ...(await HCrypto.newBundle(PW, raw.slice(), 2000)) };
const scratch = HCore.call("replica.new", { lib: LIB, device: "scratch" }).h;
const sclock = HCore.call("clock.new", { device: "scratch" }).h;
let fileSeq = 0;
const tmpFile = (bytes) => { const p = path.join(tmp, "f" + ++fileSeq); fs.writeFileSync(p, bytes); return p; };

// A PNG without dependencies (stored deflate of RGB rows).
const CRC = new Uint32Array(256).map((_, n) => { let c = n; for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1; return c >>> 0; });
const crc32 = (b) => { let c = 0xffffffff; for (const x of b) c = CRC[(c ^ x) & 255] ^ (c >>> 8); return (c ^ 0xffffffff) >>> 0; };
function png(w, h, rgb, noise = false) {
  const row = w * 3 + 1, rawb = noise ? crypto.randomBytes(row * h) : Buffer.alloc(row * h);
  for (let y = 0; y < h; y++) { rawb[y * row] = 0; if (!noise) for (let x = 0; x < w; x++) rawb.set([(rgb[0] + x) & 255, (rgb[1] + y) & 255, rgb[2]], y * row + 1 + x * 3); }
  const chunk = (type, data) => { const len = Buffer.alloc(4); len.writeUInt32BE(data.length); const td = Buffer.concat([Buffer.from(type), data]); const c = Buffer.alloc(4); c.writeUInt32BE(crc32(td)); return Buffer.concat([len, td, c]); };
  const ihdr = Buffer.alloc(13); ihdr.writeUInt32BE(w, 0); ihdr.writeUInt32BE(h, 4); ihdr[8] = 8; ihdr[9] = 2;
  return new Uint8Array(Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk("IHDR", ihdr), chunk("IDAT", zlib.deflateSync(rawb, { level: noise ? 0 : 6 })), chunk("IEND", Buffer.alloc(0))]));
}

/** Sealed item record (a new item) as the desktop or the app writes it. */
async function itemOp(id, name, file, url = "") {
  const o = HCore.call("merge.new_item", { h: scratch, clock: sclock, now: Date.now(), id, name, file, url });
  return { t: "put", id, kind: "i", v: await HCrypto.sealRecord(DK, "i", id, o.doc) };
}

// ---------------------------------------------------------------- the desktop-side peer
class Peer {
  constructor(name) {
    this.name = name;
    this.p = spawn(SYNCPEER, [], { stdio: ["pipe", "pipe", "pipe"], windowsHide: true });
    this.seq = 0; this.wait = new Map(); this.notes = []; this.onFetch = null; this.errLog = [];
    readline.createInterface({ input: this.p.stdout }).on("line", (l) => {
      let e; try { e = JSON.parse(l); } catch (_) { return; }
      if (e.ev === "fetch") { if (this.onFetch) this.onFetch(e); return; }
      if (e.ev === "note") { this.notes.push(e.note); if (e.note.note === "error" && process.env.PEER_LOG) console.log(`    [${name}] ${e.note.text}`); return; }
      const w = e.tag != null && this.wait.get(e.tag);
      if (w) { this.wait.delete(e.tag); w(e); }
    });
    readline.createInterface({ input: this.p.stderr }).on("line", (l) => { this.errLog.push(l); if (process.env.PEER_LOG) console.log(`    [${name} stderr] ${l}`); });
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
async function startPeer(name, extra = {}) {
  const p = new Peer(name);
  peers.push(p);
  const dir = path.join(tmp, name);
  const e = await p.cmd({ cmd: "open", dir: path.join(dir, "lib"), app: path.join(dir, "app"), lib: LIB, bundle: { salt: BUNDLE.salt, iter: BUNDLE.iter, wrapped_dk: BUNDLE.wrapped_dk }, dk: DK_HEX, relay: relayUrl, role: "archive", fetcher: true, tomb_cap: 6, instance: "inst-" + name, ...extra });
  p.device = e.device;
  return p;
}
/** Items with sealed previews (and originals) on the peer; returns their ids. */
async function peerPictures(p, n, { thumb = true, original = true, w = 300, h = 200, noise = false, name = "pic", addedBase = Date.now() } = {}) {
  const ids = [], ops = [];
  for (let i = 0; i < n; i++) {
    const id = HCrypto.newId(), fk = HCrypto.newFileKey();
    const orig = png(w, h, [i * 37, i * 11, 90], noise);
    const file = { ext: "png", mime: "image/png", size: orig.length, width: w, height: h, added: addedBase + i, fk, has_thumb: thumb };
    if (thumb) await p.cmd({ cmd: "blob", id, kind: "thumb", path: tmpFile(await HCrypto.sealFile(fk, id, "thumb", png(64, 48, [i * 37, 200, i * 5]))) });
    if (original) await p.cmd({ cmd: "blob", id, kind: "original", path: tmpFile(await HCrypto.sealFile(fk, id, "original", orig)) });
    ops.push(await itemOp(id, `${name} ${i}`, file));
    ids.push(id);
  }
  await p.cmd({ cmd: "commit", ops });
  return ids;
}
/** Records only (no files), in commits of `per`. */
async function peerRecords(p, n, per = 500, name = "rec", addedBase = Date.now() - 1e9) {
  const ids = [];
  for (let i = 0; i < n; i += per) {
    const ops = [];
    for (let j = i; j < Math.min(n, i + per); j++) { const id = HCrypto.newId(); ids.push(id); ops.push(await itemOp(id, `${name} ${j}`, { added: addedBase + j, ext: "png", mime: "image/png", size: 1000 + j })); }
    await p.cmd({ cmd: "commit", ops });
  }
  return ids;
}
/** Edit items on the peer as the desktop would: its replica, opened with the DK, the edit helper, sealed. */
async function peerEdit(p, ids, patch) {
  const snap = (await p.cmd({ cmd: "snapshot" })).snapshot;
  const h = HCore.call("replica.restore", { snapshot: snap }).h;
  try {
    const s = new MiniSession(h, DK, "desk-editor");
    await s.open();
    const out = HCore.call("merge.edit_items", { h, clock: s.clock, now: Date.now(), keys: [], ids, patch });
    const ops = [];
    for (const o of out.ops) ops.push(o.delete ? { t: "delete", id: o.id } : { t: "put", id: o.id, kind: o.kind, v: await HCrypto.sealRecord(DK, o.kind, o.id, o.doc) });
    await p.cmd({ cmd: "commit", ops });
    return out.ops.length;
  } finally { HCore.call("obj.free", { h }); }
}

// ---------------------------------------------------------------- browsers
let relay = await startRelay({ port: PORT });
const srv = await serveDist(OUT);
const browsers = [], profiles = [];
const newBrowser = async () => { const pr = fs.mkdtempSync(path.join(tmp, "profile-")); profiles.push(pr); const b = await browser({ exe: EXE, profile: pr, base: srv.base }); browsers.push(b); return b; };
const bState = (tab) => tab.js(`(() => { const i = L.store.info(); return { v: JSON.stringify(i.v), digest: i.digest, n: S.lib ? S.lib.items.length : -1, device: i.device }; })()`);
const pState = async (p) => { const s = await p.status(); return { v: JSON.stringify(s.v), digest: s.digest, s }; };
// (Up to two minutes: a record is journaled on both sides before it counts, and a flush that takes a millisecond alone
// took seconds while other tests wrote to the same drive. It returns as soon as the two are equal.)
async function converged(tab, p, ms = 120000) {
  return until(async () => { const [a, b] = [await bState(tab), await pState(p)]; return a && a.v === b.v && a.digest === b.digest; }, ms, 150);
}
async function convergedTabs(t1, t2, ms = 60000) {
  return until(async () => { const [a, b] = [await bState(t1), await bState(t2)]; return a && b && a.v === b.v && a.digest === b.digest; }, ms, 150);
}
const syncSt = (tab) => tab.js(`SYNC.st && { relayUp: SYNC.st.relayUp, peers: SYNC.st.peers.map((p) => ({ device: p.device, sync: p.sync, path: p.path, transfers: p.transfers.length })), local: SYNC.st.local_only.length, stats: SYNC.st.stats, wanted: SYNC.st.wanted, err: SYNC.st.lastError }`);
async function joinTab(tab) {
  await tab.go("/");
  const ok = await tab.js(`(async () => { if (!(await joinLibrary(${JSON.stringify(BUNDLE)}, ${JSON.stringify(PW)}))) return "wrong password"; enterLibrary(); return true; })()`);
  return ok === true && (await tab.until(`!!document.querySelector("#fab") && !!S.lib && !!SYNC.engine`, 30000));
}
const thumbsHere = (tab) => tab.js(`L.store.blobs.all().then((l) => l.filter((m) => m.kind === "thumb" && m.where !== "part").length)`);
// A large original is asked for in the page and left running there (window.__dl), never awaited inside one DevTools call:
// each call is answered within 60 s (cdp.mjs), and 200 MB takes longer than that on a loaded machine or a drive that
// flushes slowly (every received piece is one strict transaction).
const askOriginal = (id) => `window.__dl = { done: false, ms: 0 }; { const d = window.__dl, t0 = performance.now(); syncFetchOriginal(itemById(${JSON.stringify(id)})).then(() => { d.ms = performance.now() - t0; d.done = true; }); }`;
/**
 * Wait for transfers as long as they make progress (`look()` → {done, got: a count that grows while they do, finishing}):
 * false once it did not for `stallMs`. After the last byte a download is finished (`finishPart`, web/js/1a-store.js: the pieces are
 * copied into the file, the file is checked with its key, then the record says it is here): `got` stands still for that
 * time, and for 200 MB that was over a minute while other tests flushed the same drive. So while `finishing` says how
 * many downloads are in that step, the step gets `finishMs` instead, counted from when it began.
 */
async function whileArriving(look, stallMs = 60000, finishMs = 300000) {
  let got = 0, since = Date.now(), fin = 0;
  for (;;) {
    const s = await look();
    if (s && s.done === true) return true;
    const f = (s && s.finishing) || 0;
    if (s && (s.got > got || f !== fin)) { got = Math.max(got, s.got); fin = f; since = Date.now(); }
    else if (Date.now() - since > (f ? finishMs : stallMs)) { console.log(`    no progress for ${Math.round((Date.now() - since) / 1000)} s (at ${got}${f ? ", being finished" : ""})`, JSON.stringify(s)); return false; }
    await wait(200);
  }
}
/** How many downloads the tab's engine is finishing now (`ids`: only these; all without). */
const finishingJs = (ids) => `(SYNC.engine ? SYNC.engine.finishing : [])${ids ? `.filter((k) => ${JSON.stringify(ids.map((id) => id + "/original"))}.includes(k))` : ""}.length`;
/** The steps of the store's last finish, in ms from its start (`copied`, `checked`, `stored`: those it got through). */
const lastFinish = (tab) => tab.js(`L.store.blobs.lastFinish ? { ...L.store.blobs.lastFinish, now: Math.round(performance.now() - L.store.blobs.lastFinish.t0), t0: undefined } : null`);
/** The original asked with `askOriginal` is stored here. */
const stored = (tab, id) => whileArriving(() => tab.js(`L.store.blobs.meta(${JSON.stringify(id)}, "original").then((m) => ({ done: window.__dl.done, got: (m && m.got) || 0, finishing: ${finishingJs([id])} }))`));

let A, a, P;
try {
  // ---------------------------------------------------------------- 1. join, first sync, previews on demand
  console.log(`1: a desktop peer with ${N_ITEMS} records; the browser joins`);
  P = await startPeer("desk");
  await timed("peer: seal + commit records", () => peerRecords(P, N_ITEMS - 60));
  const PICS = await peerPictures(P, 60, { addedBase: Date.now() + 1e6 });
  A = await newBrowser();
  a = await A.tab();
  const t1 = Date.now();
  check(await joinTab(a), "browser joined the library (bundle + password), engine running in the leader tab");
  check(await converged(a, P, 120000), `first sync: ${N_ITEMS} records in the browser, vectors and checksums equal`, await syncSt(a));
  T[`join (open, device record) + first sync of ${N_ITEMS} records`] = Date.now() - t1;
  check(await a.until(`S.lib.items.length === ${N_ITEMS}`, 20000), "all items merged and shown", await a.js("S.lib.items.length"));
  check(await a.until(`(() => { const p = SYNC.st && SYNC.st.peers[0]; return p && p.sync === "in_sync" && p.kind === "desktop" && p.role === "archive"; })()`, 20000), "status: the desktop peer, archive, in sync", await syncSt(a));
  await a.js(`closeAll()`); await wait(300);
  const tPrev = Date.now();
  check(await a.until(`[...document.querySelectorAll(".card img")].filter((i) => i.src.startsWith("blob:") && i.naturalWidth > 0).length >= 8`, 30000), "the grid shows previews fetched from the peer", await a.js(`[...document.querySelectorAll(".card img")].length`));
  T["first previews on screen"] = Date.now() - tPrev;
  await wait(1500);
  const shown = await a.js(`[...document.querySelectorAll(".card")].filter((c) => itemById(c.dataset.id) && itemById(c.dataset.id).has_thumb).length`);
  const got1 = await thumbsHere(a);
  check(got1 > 0 && got1 <= shown + 24 && got1 < 60, `previews on demand: ${got1} fetched for ${shown} cards on screen (60 exist)`, { got1, shown });
  await a.js(`window.scrollTo(0, 1600)`);
  check(await until(async () => (await thumbsHere(a)) > got1, 20000), "scrolling fetches the next previews", await thumbsHere(a));
  await a.js(`window.scrollTo(0, 0)`);
  // LRU budget: a small preview budget, housekeeping keeps under it (once the screen has what it asked for).
  await a.until(`SYNC.pOut.size === 0 && SYNC.pq.size === 0`, 20000);
  await wait(500);
  const lru = await a.js(`(async () => { await L.store.setMeta("settings", { ...(await L.store.settings()), thumbBudget: 20000 }); await L.store.write(() => L.store.housekeeping()); return (await L.store.blobs.usage()).thumb; })()`);
  check(lru <= 20000, "preview cache trimmed to its LRU budget", lru);
  await a.js(`(async () => L.store.setMeta("settings", { ...(await L.store.settings()), thumbBudget: 500 * 1024 * 1024 }))()`);

  // ---------------------------------------------------------------- 2. edits both ways
  if (on(2)) {
    console.log("2: edits both ways");
    const [e1, e2] = [PICS[0], PICS[1]];
    const tA = Date.now();
    await a.js(`patchItem(${JSON.stringify(e1)}, { name: "from the browser", star: 3 })`);
    check(await converged(a, P), "browser edit reached the peer (vectors + checksums equal)");
    T["browser → peer edit"] = Date.now() - tA;
    const tB = Date.now();
    await peerEdit(P, [e2], { name: "from the desktop", tags: ["desk"] });
    check(await a.until(`(itemById(${JSON.stringify(e2)}) || {}).name === "from the desktop"`, 30000), "peer edit shows in the browser");
    T["peer → browser edit"] = Date.now() - tB;
    // Concurrent edits of the same item: both sides end equal.
    await Promise.all([a.js(`patchItem(${JSON.stringify(e1)}, { annotation: "note A" })`), peerEdit(P, [e1], { annotation: "note B", star: 5 })]);
    check(await converged(a, P), "concurrent edits of one item converge");
    const x = await a.js(`(() => { const x = itemById(${JSON.stringify(e1)}); return { n: x.name, a: x.annotation, s: x.star }; })()`);
    check(x.n === "from the browser" && ["note A", "note B"].includes(x.a), "merged item (field by field)", x);
    // "Compare again" (the sheet's button): a new machine and new sessions, hello and checksums again.
    await a.js(`openSyncSheet()`);
    check(await a.until(`!!document.querySelector("#sync-sheet .sync-peer[data-sync=in_sync][data-path]")`, 10000), "sync sheet: the peer, its path and state", await a.js(`(document.querySelector("#sync-sheet") || {}).textContent`));
    await a.js(`document.querySelector("#sync-again").click()`);
    check(await a.until(`SYNC.engine.counters.restarts >= 1 && SYNC.st && SYNC.st.peers.length === 1 && SYNC.st.peers[0].sync === "in_sync"`, 30000), "compare again: reconnected, in sync again", await syncSt(a));
    await a.js(`closeAll()`); await wait(300);
  }

  // ---------------------------------------------------------------- 3. an original opened in the browser
  if (on(3)) {
    console.log("3: an original opened in the browser");
    const id = PICS[2];
    check(!(await a.js(`L.store.blobs.has(${JSON.stringify(id)}, "original")`)), "the original is not on the browser yet");
    const t0 = Date.now();
    await a.js(`openViewer(S.list.findIndex((i) => i.id === ${JSON.stringify(id)}))`);
    check(await a.until(`(() => { const e = document.querySelector(".viewer .slide:nth-child(2) [data-orig]"); return e && e.dataset.full === "1"; })()`, 30000), "viewer shows the original fetched from the peer", await a.js(`(document.querySelector(".viewer .vstate") || {}).textContent`));
    T["original opened (300×200 PNG)"] = Date.now() - t0;
    check(await a.js(`L.store.blobs.has(${JSON.stringify(id)}, "original")`), "kept in the browser's store");
    await a.js(`closeAll()`); await wait(400);
  }

  // ---------------------------------------------------------------- 3b. a large original opened in the browser
  if (on(3)) {
    const MB = +(argv[argv.indexOf("--big-mb") + 1] || 0) || 200;
    console.log(`3b: a ${MB} MB original opened in the browser (segmented, checked streaming, moved to OPFS piece by piece)`);
    const id = HCrypto.newId(), fk = HCrypto.newFileKey(), n = MB * 1048576;
    const plain = Buffer.alloc(n);
    for (let i = 0; i < n; i += 4096) plain.writeUInt32LE(i >>> 0, i);
    const sealed = await HCrypto.sealFile(fk, id, "original", plain);
    const ch = crypto.createHash("sha256").update(plain).digest("base64");
    await P.cmd({ cmd: "blob", id, kind: "original", path: tmpFile(sealed) });
    await P.cmd({ cmd: "blob", id, kind: "thumb", path: tmpFile(await HCrypto.sealFile(fk, id, "thumb", png(64, 48, [30, 60, 90]))) });
    await P.cmd({ cmd: "commit", ops: [await itemOp(id, "big file", { ext: "bin", mime: "application/octet-stream", size: n, added: Date.now(), fk, ch, has_thumb: true })] });
    check(await converged(a, P), "the large original's record reached the browser");
    check(await a.until(`SYNC.st && SYNC.st.peers.some((p) => p.path === "direct")`, 30000), "a direct path is up for the large original", await syncSt(a));
    const t0 = Date.now();
    await a.js(`(async () => { await refreshLib(); ${askOriginal(id)} return true; })()`);
    const got = await stored(a, id);
    T[`${MB} MB original fetched`] = Date.now() - t0;
    T[`${MB} MB original: finished (copied into the file, checked, recorded) in`] = ((await lastFinish(a)) || {}).stored || 0;
    // (when it did not: is the peer still there, what did it say last, what does the tab's engine see)
    check(got, `the ${MB} MB original arrived (${((Date.now() - t0) / 1000).toFixed(1)} s)`, got ? undefined : { peerExit: P.p.exitCode, peerSaid: P.errLog.slice(-3), finish: await lastFinish(a), sync: await syncSt(a) });
    const r = await a.js(`(async () => { const src = await L.store.blobs.source(${JSON.stringify(id)}, "original"); const m = await L.store.blobs.meta(${JSON.stringify(id)}, "original");
      const rd = await HCrypto.openFileReader(${JSON.stringify(fk)}, ${JSON.stringify(id)}, "original", src); const h = HCrypto.sha256(); const t = performance.now(); await rd.copyTo(async (p) => h.update(p));
      const b = await rd.readRange(${n - 5000}, 8); return { where: m.where, size: m.size, ch: HCrypto.b64e(h.digest()), ms: performance.now() - t, tail: Array.from(b) }; })()`);
    T[`${MB} MB stored original read back and hashed`] = Math.round((r && r.ms) || 0);
    check(r && r.where === "opfs" && r.size === sealed.length && r.ch === ch, "stored in OPFS, the same plaintext", r && { where: r.where, size: r.size });
    check(r && JSON.stringify(r.tail) === JSON.stringify(Array.from(plain.subarray(n - 5000, n - 4992))), "a range near the end reads from its segment");

    // 3c. range previews with the real engine: while a large original is still arriving,
    // the end of it (where a video's `moov` may be) is asked for as a `want_range` and read through the service worker
    // long before the download gets there; the buffer is dropped when the download is stored.
    console.log(`3c: the end of a ${MB} MB original, read through the service worker while it is still arriving (want_range)`);
    const id2 = HCrypto.newId(), fk2 = HCrypto.newFileKey();
    plain.writeUInt32LE(7, 8); // another content (the same hash would merge it into the first item)
    const ch2 = crypto.createHash("sha256").update(plain).digest("base64");
    const sealed2 = await HCrypto.sealFile(fk2, id2, "original", plain);
    await P.cmd({ cmd: "blob", id: id2, kind: "original", path: tmpFile(sealed2) });
    await P.cmd({ cmd: "blob", id: id2, kind: "thumb", path: tmpFile(await HCrypto.sealFile(fk2, id2, "thumb", png(64, 48, [30, 60, 90]))) });
    await P.cmd({ cmd: "commit", ops: [await itemOp(id2, "big file 2", { ext: "bin", mime: "application/octet-stream", size: n, added: Date.now(), fk: fk2, ch: ch2, has_thumb: true })] });
    check(await converged(a, P), "the second large original's record reached the browser");
    // Three steps: the range while it is arriving (in the page, so nothing comes between the stream URL and the read),
    // the wait for the download (from here), then what is left once it is stored.
    const early = await a.js(`(async () => {
      await refreshLib();
      const id = ${JSON.stringify(id2)}, it = itemById(id), c0 = { ...RANGE.counters }, sleep = (ms) => new Promise((r) => setTimeout(r, ms));
      const t0 = performance.now();
      ${askOriginal(id2)}
      let st = null;
      while (!st && !window.__dl.done) { st = await originalStreamURL(it); if (!st) await sleep(10); } // the first piece makes it
      if (!st) return { err: "no stream URL", partial: null };
      window.__rg = { st, c0 };
      const out = { partial: st.partial, urlMs: performance.now() - t0 };
      const tR = performance.now();
      const resp = await fetch(st.url, { headers: { Range: "bytes=${n - 5000}-${n - 4993}" } });
      const bytes = new Uint8Array(await resp.arrayBuffer());
      out.status = resp.status; out.ms = performance.now() - tR; out.tail = Array.from(bytes);
      const m = await L.store.blobs.meta(id, "original");
      out.where = m && m.where; out.got = m && m.got; out.sealed = ${sealed2.length};
      out.liveEarly = RANGE.live();
      return out; })()`);
    let rg = early;
    if (early && early.urlMs !== undefined && (await stored(a, id2))) {
      await a.until(`RANGE.live() === 0`, 10000);
      const late = await a.js(`(async () => {
        const { st, c0 } = window.__rg, out = { doneMs: window.__dl.ms, liveAfter: RANGE.live() };
        out.d = Object.fromEntries(Object.entries(RANGE.counters).map(([k, v]) => [k, v - c0[k]]));
        out.again = new Uint8Array(await (await fetch(st.url, { headers: { Range: "bytes=${n - 5000}-${n - 4993}" } })).arrayBuffer()).length;
        st.done();
        return out; })()`);
      rg = typeof late === "object" ? { ...early, ...late } : late;
    }
    console.log("   ", JSON.stringify(rg));
    check(rg && rg.partial === true && rg.status === 206 && JSON.stringify(rg.tail) === JSON.stringify(Array.from(plain.subarray(n - 5000, n - 4992))), "the end of the original is read (authenticated, 206) while the download is still arriving", rg);
    check(rg && rg.where === "part" && rg.got < rg.sealed && rg.liveEarly > 0 && rg.d.asked >= 1 && rg.d.recvBytes > 0 && rg.d.askedBytes <= 32 * 1048576, "it came as a range: the download had not reached the end, the buffer held it, within 32 MiB", rg);
    check(rg && rg.liveAfter === 0 && rg.d.dupBytes > 0 && rg.d.dupAsked === 0 && rg.again === 8, "the buffer is dropped when the download is stored; the same URL reads the stored file; the bytes sent twice are counted", rg);
    T["end of a still-arriving original, by want_range"] = Math.round(rg && rg.ms || 0);
  }

  // ---------------------------------------------------------------- 3d. the video on screen goes first (focus_original)
  // Three videos opened one after the other in the viewer. The
  // holder reads the first two user streams it was asked for and the third waits for one of them to end, unless
  // the viewer tells the engine which video is on screen (`focus_original`: the others go to the background and keep
  // coming). With SYNC_FLOW_NOFOCUS=1 the viewer's call is switched off: this section must then FAIL (checked by hand).
  if (on(3)) {
    const MB = +arg("focus-mb", 40), n = MB * 1048576, J = JSON.stringify;
    console.log(`3d: three ${MB} MB videos opened one after the other: the one on screen goes first (focus_original)`);
    check(await a.until(`SYNC.st && SYNC.st.peers.some((p) => p.path === "direct")`, 30000), "a direct path is up", await syncSt(a));
    const base = Date.now() + 9e6, vids = [];
    for (let k = 0; k < 3; k++) {
      const id = HCrypto.newId(), fk = HCrypto.newFileKey(), plain = Buffer.alloc(n);
      for (let i = 0; i < n; i += 4096) plain.writeUInt32LE((i + k * 7 + 1) >>> 0, i); // each its own content (equal ones would merge)
      plain.writeUInt32LE(0x1000 + k, 0);
      const sealed = await HCrypto.sealFile(fk, id, "original", plain);
      await P.cmd({ cmd: "blob", id, kind: "original", path: tmpFile(sealed) });
      await P.cmd({ cmd: "blob", id, kind: "thumb", path: tmpFile(await HCrypto.sealFile(fk, id, "thumb", png(64, 48, [30 * k, 60, 90]))) });
      await P.cmd({ cmd: "commit", ops: [await itemOp(id, `focus video ${k}`, { ext: "mp4", mime: "video/mp4", size: n, added: base + k, fk, ch: crypto.createHash("sha256").update(plain).digest("base64"), has_thumb: true })] });
      vids.push({ id, head: Array.from(plain.subarray(0, 8)) });
    }
    check(await converged(a, P), "the three videos' records reached the browser");
    await a.js(`refreshLib()`);
    // Every received piece waits a little, so the first one cannot end before the third has been asked for.
    await a.js(`{ const f = L.store.blobs.appendPart.bind(L.store.blobs); L.store.blobs.__appendPart = f; L.store.blobs.appendPart = async (...x) => { await new Promise((r) => setTimeout(r, 8)); return f(...x); }; true }`);
    if (process.env.SYNC_FLOW_NOFOCUS) await a.js(`DS.focusOriginal = () => {}; true`);
    const at = await a.js(`${J(vids.map((v) => v.id))}.map((id) => S.list.findIndex((i) => i.id === id))`);
    const order = vids.map((v, k) => ({ ...v, at: at[k] })).sort((x, y) => x.at - y.at); // as they are in the list: the swipe order
    check(order[0].at >= 0 && order[1].at === order[0].at + 1 && order[2].at === order[1].at + 1, "the three videos are next to each other in the list", at);
    const meta = (id) => a.js(`L.store.blobs.meta(${J(id)}, "original").then((m) => m ? { where: m.where, got: m.got || 0 } : null)`);
    const key = (name) => a.js(`document.dispatchEvent(new KeyboardEvent("keydown", { key: ${J(name)}, bubbles: true })); true`);
    const t0 = Date.now(), first = {}, done = {};
    const watch = async () => { for (const v of order) { const m = await meta(v.id); if (m && m.got > 0 && first[v.id] === undefined) first[v.id] = Date.now() - t0; if (m && m.where !== "part" && done[v.id] === undefined) done[v.id] = Date.now() - t0; } };
    await a.js(`openViewer(${order[0].at})`);
    check(await until(async () => { await watch(); return first[order[0].id] !== undefined; }, 30000, 50), "the first video is arriving", first);
    await wait(700);
    await key("ArrowRight");
    check(await a.until(`document.querySelector(".viewer").dataset.id === ${J(order[1].id)}`, 5000), "swiped to the second video");
    await wait(1200);
    await key("ArrowRight");
    check(await a.until(`document.querySelector(".viewer").dataset.id === ${J(order[2].id)}`, 5000), "swiped to the third video");
    check(await a.js(`SYNC.focus`) === (process.env.SYNC_FLOW_NOFOCUS ? null : order[2].id), "the viewer told the engine which video is on screen (the id the engine is asked for)", await a.js(`SYNC.focus`));
    check(await until(async () => { await watch(); return first[order[2].id] !== undefined; }, 60000, 50), "the third video's first piece came", { first, done });
    const t3 = first[order[2].id];
    check(done[order[0].id] === undefined, `the third began (${t3} ms) before the first ended (${done[order[0].id] === undefined ? "still arriving" : done[order[0].id] + " ms"})`, { first, done });
    // Playable soon: the stream URL of the arriving file answers the first bytes (decrypted, authenticated).
    const play = await a.js(`(async () => {
      const it = itemById(${J(order[2].id)}), sleep = (ms) => new Promise((r) => setTimeout(r, ms));
      let st = null; for (let k = 0; k < 300 && !st; k++) { st = await originalStreamURL(it); if (!st) await sleep(20); }
      if (!st) return { err: "no stream URL" };
      const resp = await fetch(st.url, { headers: { Range: "bytes=0-7" } });
      const out = { partial: st.partial, status: resp.status, head: Array.from(new Uint8Array(await resp.arrayBuffer())) };
      st.done();
      return out; })()`);
    check(play && play.status === 206 && JSON.stringify(play.head) === JSON.stringify(order[2].head), "the third video can be played from the front received", play);
    T["third video: first piece"] = t3;
    // Closing the viewer does not stop the others: all three are stored in the end (background).
    await a.js(`closeAll()`);
    check(await a.until(`SYNC.focus === null`, 5000), "viewer closed: nothing on screen is told to the engine", await a.js(`SYNC.focus`));
    const all = async () => { await watch(); let got = 0; for (const v of order) got += ((await meta(v.id)) || {}).got || 0; return { done: order.every((v) => done[v.id] !== undefined), got, finishing: await a.js(finishingJs()) }; };
    check(await whileArriving(all), "all three videos are stored in the end (the ones left behind keep coming)", { first, done });
    await a.js(`{ L.store.blobs.appendPart = L.store.blobs.__appendPart; true }`);

    // A tab without the engine tells the tab that runs it (BroadcastChannel, like `range`).
    const f2 = await A.tab();
    await f2.go("/");
    check(await f2.until(`!!S.lib && !L.store.leader && !SYNC.engine`, 20000), "a second tab: follower, no engine of its own");
    await a.js(`SYNC.__seen = []; { const f = SYNC.engine.input.bind(SYNC.engine); SYNC.engine.input = (i, ...rest) => { if (i && i.in === "focus_original") SYNC.__seen.push(i.id); return f(i, ...rest); }; } true`);
    await f2.js(`syncFocusOriginal(${J(order[0].id)})`);
    check(await a.until(`SYNC.__seen.includes(${J(order[0].id)})`, 5000), "the follower's viewer reaches the engine tab", await a.js(`SYNC.__seen`));
    await f2.js(`syncFocusOriginal(null)`);
    check(await a.until(`SYNC.__seen[SYNC.__seen.length - 1] === null`, 5000), "and its close too", await a.js(`SYNC.__seen`));
    await A.send("Target.closeTarget", { targetId: f2.targetId });
    await wait(300);

    // 3e. an idle direct connection: nothing is moving and the status is not being
    // published any more. The engine says nothing when a stream starts or moves, so the page must keep looking while an
    // original is wanted; before that it was told of the video only once the whole file was stored, and never played early.
    console.log("3e: a video opened on an idle direct connection is told its progress and played from the front received");
    const id = HCrypto.newId(), fk = HCrypto.newFileKey(), plain = Buffer.alloc(n);
    for (let i = 0; i < n; i += 4096) plain.writeUInt32LE((i + 99) >>> 0, i);
    await P.cmd({ cmd: "blob", id, kind: "original", path: tmpFile(await HCrypto.sealFile(fk, id, "original", plain)) });
    await P.cmd({ cmd: "blob", id, kind: "thumb", path: tmpFile(await HCrypto.sealFile(fk, id, "thumb", png(64, 48, [90, 90, 30]))) });
    await P.cmd({ cmd: "commit", ops: [await itemOp(id, "idle video", { ext: "mp4", mime: "video/mp4", size: n, added: Date.now() + 8e6, fk, ch: crypto.createHash("sha256").update(plain).digest("base64"), has_thumb: true })] });
    check(await converged(a, P), "its record reached the browser");
    await a.js(`refreshLib()`);
    // Slow pieces (the download takes seconds), and what the viewer gets when it asks for a stream of the arriving file.
    await a.js(`{ const f = L.store.blobs.__appendPart; L.store.blobs.appendPart = async (...x) => { await new Promise((r) => setTimeout(r, 8)); return f.apply(L.store.blobs, x); };
      const s = DS.streamPartial; DS.__streamPartial = s; window.__early = null;
      DS.streamPartial = async (it) => { const o = await s(it); if (o && !window.__early) { const m = await L.store.blobs.meta(it.id, "original"); window.__early = { where: m && m.where, got: m && m.got }; } return o; }; true }`);
    const idle = `SYNC.st && SYNC.st.peers.length > 0 && SYNC.st.peers.every((p) => p.sync === "in_sync" && !p.transfers.length) && !SYNC.stTimer`;
    check(await a.until(idle, 120000), "the connection is idle", await syncSt(a));
    await wait(1500);
    check(await a.js(idle), "and stays idle: no status is being published", await syncSt(a));
    await a.js(`openViewer(S.list.findIndex((i) => i.id === ${J(id)}))`);
    check(await a.until(`window.__early !== null || L.store.blobs.meta(${J(id)}, "original").then((m) => !!m && m.where !== "part")`, 60000), "the video arrives");
    const early = await a.js(`window.__early`);
    check(early && early.where === "part", "the viewer took a stream of the front while the video was still arriving", early);
    // A "waiting for a direct path" said before the path came must not outlive the transfer's start: it would show again
    // while the finished file is checked and stored.
    await a.js(`syncNoteUi({ note: "blob_waiting_direct", id: ${J(id)}, kind: "original" })`);
    const stale = await a.js(`(async () => { for (let k = 0; k < 40 && SYNC.oState.get(${J(id)}) === "direct" && SYNC.oWait.has(${J(id)}); k++) await new Promise((r) => setTimeout(r, 50)); return { state: SYNC.oState.get(${J(id)}) || "", waiting: SYNC.oWait.has(${J(id)}) }; })()`);
    check(stale && stale.state !== "direct", "an arriving original is not shown as waiting for a direct path", stale);
    await a.js(`closeAll()`);
    check(await a.until(`L.store.blobs.meta(${J(id)}, "original").then((m) => !!m && m.where !== "part")`, 120000), "and is stored in the end");
    await a.js(`{ DS.streamPartial = DS.__streamPartial; L.store.blobs.appendPart = L.store.blobs.__appendPart; true }`);

    // 3f. a download being finished (the check and the copy into OPFS, ~13 s for 294 MB on a phone) does not hold the
    // engine: another original asked for meanwhile starts arriving before that
    // finish ends, and the finished one is acknowledged (`blob_have`) only once it is stored. The finish is held at a gate
    // here, so the test does not depend on the machine's speed. Before the fix the engine awaited the finish and the
    // second original's first piece came only after the gate opened (30 s).
    console.log("3f: a download being finished does not hold back the next original; blob_have only once stored");
    const pair = [];
    for (let k = 0; k < 2; k++) {
      const id = HCrypto.newId(), fk = HCrypto.newFileKey(), plain = Buffer.alloc(n);
      for (let i = 0; i < n; i += 4096) plain.writeUInt32LE((i + 7777 + k) >>> 0, i);
      await P.cmd({ cmd: "blob", id, kind: "original", path: tmpFile(await HCrypto.sealFile(fk, id, "original", plain)) });
      await P.cmd({ cmd: "commit", ops: [await itemOp(id, `finish video ${k}`, { ext: "mp4", mime: "video/mp4", size: n, added: Date.now() + 7e6 + k, fk, ch: crypto.createHash("sha256").update(plain).digest("base64"), has_thumb: false })] });
      pair.push(id);
    }
    const [X, Y] = pair;
    check(await converged(a, P), "the two originals' records reached the browser");
    await a.js(`refreshLib()`);
    await a.js(`{ const B = L.store.blobs, f = B.finishPart; B.__finishPart = f; const F = window.__fin = { started: 0, ended: 0, release: null, yFirst: 0, haves: [] };
      B.finishPart = async function (id, ...x) { if (id !== ${J(X)}) return f.call(B, id, ...x); F.started = performance.now(); await new Promise((r) => { F.release = r; setTimeout(r, 30000); }); try { return await f.call(B, id, ...x); } finally { F.ended = performance.now(); } };
      const io = SYNC.engine.io, s = io.send; io.__send = s; io.send = (p, m) => { if (m && m.t === "blob_have") F.haves.push({ id: m.id, t: performance.now() }); return s(p, m); };
      syncFetchOriginal(itemById(${J(X)})); true }`);
    check(await a.until(`window.__fin.started > 0`, 120000), "the first original arrived and is being finished", await a.js(`L.store.blobs.meta(${J(X)}, "original")`));
    await a.js(`{ const F = window.__fin; syncFetchOriginal(itemById(${J(Y)}));
      (async () => { while (!F.yFirst) { const m = await L.store.blobs.meta(${J(Y)}, "original"); if (m && m.got > 0) { F.yFirst = performance.now(); if (F.release) F.release(); break; } await new Promise((r) => setTimeout(r, 20)); } })(); true }`);
    check(await a.until(`window.__fin.yFirst > 0`, 60000), "the second original's first piece came", await a.js(`window.__fin`));
    const fin = await a.js(`window.__fin`);
    check(fin.yFirst > 0 && (fin.ended === 0 || fin.yFirst < fin.ended), `the second original began arriving ${Math.round(fin.yFirst - fin.started)} ms into the first one's finish, before it ended`, fin);
    T["next original's first piece while one is finished"] = Math.round(fin.yFirst - fin.started);
    check(await a.until(`Promise.all([${J(X)}, ${J(Y)}].map((id) => L.store.blobs.meta(id, "original"))).then((ms) => ms.every((m) => m && m.where === "opfs"))`, 120000), "both originals are stored (OPFS) in the end");
    const fin2 = await a.js(`window.__fin`);
    const tooEarly = fin2.haves.filter((h) => h.id === X && h.t < fin2.ended);
    check(fin2.haves.some((h) => h.id === X) && tooEarly.length === 0, "the finished original is acknowledged only once stored (durability gate)", fin2);
    check(await a.js(`(async () => { const r = await HCrypto.verifyFile(itemById(${J(X)}).fk, ${J(X)}, "original", await L.store.blobs.source(${J(X)}, "original")); return r !== null; })()`), "the stored first original opens with its key");
    await a.js(`{ const B = L.store.blobs; B.finishPart = B.__finishPart; const io = SYNC.engine.io; io.send = io.__send; true }`);
  }

  // ---------------------------------------------------------------- 4. pictures added in the browser → archive
  if (on(4)) {
    console.log("4: pictures added in the browser go to the archive");
    const before = (await P.status()).originals;
    // The archive's acknowledgements (`blob_have`) are kept from this tab's engine until the count has been read. The
    // engine offers a new original within a second (sooner when a recount was already due) and the archive fetches and
    // acknowledges it at once, so without the gate "only on this device" may have ended before the test looks, on a fast
    // machine or after a slow answer from the page. Nothing else is held: the archive fetches the files meanwhile.
    await a.js(`{ const e = SYNC.engine, f = e.input, G = window.__acks = { held: [], open: false };
      e.input = function (x, msg, bytes) { if (!G.open && msg && msg.t === "blob_have") { G.held.push([x, msg]); return Promise.resolve(); } return f.call(e, x, msg, bytes); }; true }`);
    const ids = await a.js(`(async () => { const mk = (w, h, c) => new Promise((res) => { const cv = document.createElement("canvas"); cv.width = w; cv.height = h; const g = cv.getContext("2d"); g.fillStyle = c; g.fillRect(0, 0, w, h); cv.toBlob(res, "image/jpeg", 0.9); });
      const files = [new File([await mk(640, 480, "#a33")], "one.jpg", { type: "image/jpeg" }), new File([await mk(320, 480, "#3a3")], "two.jpg", { type: "image/jpeg" })];
      const n0 = new Set(S.lib.items.map((i) => i.id)); await uploadFiles(files, { folders: [], tags: [] }); await new Promise((r) => setTimeout(r, 700)); closeAll(); await new Promise((r) => setTimeout(r, 400));
      return S.lib.items.filter((i) => !n0.has(i.id)).map((i) => i.id); })()`);
    check(Array.isArray(ids) && ids.length === 2, "two pictures added in the browser", ids);
    check(await a.js(`syncLocalOnly().total`) >= 2, "counted as only on this device at first", await a.js(`syncLocalOnly()`));
    const t0 = Date.now();
    check(await until(async () => (await P.status()).originals >= before + 2, 30000), "the archive peer fetched both originals", (await P.status()).originals);
    // The archive holding the files does not end it: its own word does.
    const said = await a.until(`${JSON.stringify(ids)}.every((id) => window.__acks.held.some((h) => h[1].id === id && h[1].kind === "original"))`, 30000);
    check(said && await a.js(`L.localOnly.size >= 2 && syncLocalOnly().pictures >= 2 && TEMP.localOnly >= 2`), "still only on this device until the archive's acknowledgement is heard", await a.js(`({ lo: syncLocalOnly(), set: L.localOnly.size, held: window.__acks.held.map((h) => h[1]) })`));
    await a.js(`{ const e = SYNC.engine, G = window.__acks; G.open = true; delete e.input; for (const [x, msg] of G.held.splice(0)) e.input(x, msg); true }`);
    check(await a.until(`L.localOnly.size === 0 && syncLocalOnly().total === 0 && TEMP.localOnly === 0`, 30000), "acknowledged: the local-only count is 0 (banner, logout warning)", await a.js(`({ lo: syncLocalOnly(), set: L.localOnly.size })`));
    T["back-fill of 2 pictures to the archive"] = Date.now() - t0;
    const same = await a.js(`(async () => HCrypto.b64e(await L.store.blobs.read(${JSON.stringify(ids[0])}, "original")))()`);
    const fp = path.join(tmp, "readback");
    await P.cmd({ cmd: "read", id: ids[0], kind: "original", path: fp });
    check(same === Buffer.from(fs.readFileSync(fp)).toString("base64"), "the peer holds the same sealed bytes");
    check(await a.js(`SYNC.engine.mayEvict([${JSON.stringify(ids[0])}]).length === 1`), "and the browser may evict its copy now");
  }

  // ---------------------------------------------------------------- 5. kill the tab mid-transfer, reopen: resume
  if (on(5)) {
    console.log("5: tab closed mid-transfer, reopened: the download resumes");
    const [big] = await peerPictures(P, 1, { w: 1450, h: 1450, noise: true, name: "big" });
    const size = (await P.status()) && fs.statSync(path.join(tmp, "f" + fileSeq)).size;
    check(await converged(a, P), `a ${(size / 1048576).toFixed(1)} MB original on the peer`);
    // Every received piece waits 15 ms in this tab before it is written (the engine awaits its
    // writes, so the transfer slows to match): the poll below finds the download in progress
    // however fast the machine is. The reopened tab has no such delay.
    await a.js(`{ const f = L.store.blobs.appendPart.bind(L.store.blobs); L.store.blobs.appendPart = async (...x) => { await new Promise((r) => setTimeout(r, 15)); return f(...x); }; true }`);
    await a.js(`openViewer(S.list.findIndex((i) => i.id === ${JSON.stringify(big)}))`);
    const got = await until(() => a.js(`L.store.blobs.meta(${JSON.stringify(big)}, "original").then((m) => m && m.where === "part" && m.got > 1048576 ? m.got : 0)`), 60000, 50);
    check(got > 0, `partially received (${(got / 1048576).toFixed(1)} MB) when the tab is closed`);
    await A.send("Target.closeTarget", { targetId: a.targetId });
    await wait(500);
    a = await A.tab();
    await a.go("/");
    check(await a.until(`!!S.lib && !!SYNC.engine`, 30000), "reopened: library and sync engine back");
    const t0 = Date.now();
    await a.js(`openViewer(S.list.findIndex((i) => i.id === ${JSON.stringify(big)}))`);
    check(await a.until(`(() => { const e = document.querySelector(".viewer .slide:nth-child(2) [data-orig]"); return e && e.dataset.full === "1"; })()`, 90000), "the original completes and shows");
    T["rest of the big original after reopening"] = Date.now() - t0;
    const off = await a.js(`SYNC.engine.counters.wantOffsets.filter((w) => w[0] === ${JSON.stringify(big)} && w[1] === "original").map((w) => w[2])`);
    check(Array.isArray(off) && off.length && off[0] > 0, `asked again from where it stopped (offset ${off && off[0]})`, off);
    await a.js(`closeAll()`); await wait(300);
  }

  // ---------------------------------------------------------------- 6. leader hand-over
  if (on(6)) {
    console.log("6: leader hand-over between two tabs mid-sync");
    const a2 = await A.tab();
    await a2.go("/");
    check(await a2.until(`!!S.lib && !L.store.leader && !SYNC.engine`, 20000), "second tab: follower (no engine of its own)");
    check(await a2.until(`!!(SYNC.st && SYNC.st.peers.length && SYNC.st.relayUp)`, 10000), "follower shows the leader's status (BroadcastChannel)", await a2.js(`SYNC.st`));
    const before = await a2.js(`S.lib.items.length`);
    // The peer writes 300 records; once the leader holds 200 of them it is closed, and only then
    // does the peer write the other 1,200 (while the other tab takes over). Independent of the
    // machine's speed: polling a single 1,500-record stream for "part of it" missed it entirely on
    // a fast machine (all 1,500 arrived within one 20 ms poll).
    await peerRecords(P, 300, 100, "handover");
    const mid = await until(() => a.js(`S.lib.items.length >= ${before} + 200 ? S.lib.items.length - ${before} : 0`), 30000, 20);
    await A.send("Target.closeTarget", { targetId: a.targetId });
    const commits = peerRecords(P, 1200, 100, "handover b");
    await commits;
    check(mid >= 200 && mid <= 300, `leader tab closed mid-sync (${mid} of 1500 records in; the peer wrote the other 1200 after)`, mid);
    const t0 = Date.now();
    check(await a2.until(`L.store.leader && !!SYNC.engine`, 15000), "the other tab took over (leader lock) and runs the engine");
    check(await converged(a2, P, 60000), "and converged with the peer", await syncSt(a2));
    T["hand-over → converged"] = Date.now() - t0;
    check(await a2.until(`S.lib.items.length === ${before} + 1500`, 20000), "all 1500 new records there", await a2.js(`S.lib.items.length`));
    a = a2;
  }

  // ---------------------------------------------------------------- 7. long absence → full reconcile
  if (on(7)) {
    console.log("7: long-absent browser: full reconcile");
    const ids = await a.js(`S.lib.items.filter((i) => !i.has_thumb).slice(0, 12).map((i) => i.id)`);
    await A.send("Target.closeTarget", { targetId: a.targetId });
    await wait(1500);
    // Meanwhile the desktop deletes more than its tomb cap (6) and edits.
    const ops = ids.map((id) => ({ t: "delete", id }));
    await P.cmd({ cmd: "commit", ops });
    await peerEdit(P, [PICS[5]], { name: "edited while away" });
    a = await A.tab();
    await a.go("/");
    check(await a.until(`!!S.lib && !!SYNC.engine`, 30000), "reopened");
    const t0 = Date.now();
    check(await converged(a, P), "converged after a long absence", await syncSt(a));
    T["full reconcile after absence"] = Date.now() - t0;
    // The status the page holds follows the replica a moment later: wait for the counter.
    const st = await until(async () => { const x = await syncSt(a); return x && x.stats.fulls_in >= 1 && x; }, 15000) || await syncSt(a);
    check(st && st.stats.fulls_in >= 1, "by a full reconcile (the peer's horizon passed what this browser had)", st && st.stats);
    check(await a.until(`${JSON.stringify(ids)}.every((id) => !itemById(id)) && itemById(${JSON.stringify(PICS[5])}).name === "edited while away"`, 10000), "deletions and edits made while away are here");
  }

  // ---------------------------------------------------------------- 8. forced tunnel, size limit
  if (on(8)) {
    console.log("8: forced tunnel: the 10 MiB direct-only limit for originals");
    await P.cmd({ cmd: "set_direct", on: false });
    await a.js(`SYNC.direct = false`);
    check(await a.until(`SYNC.st && SYNC.st.peers.length === 1 && SYNC.st.peers[0].path === "tunnel" && SYNC.st.peers[0].sync === "in_sync"`, 30000), "connected through the relay tunnel only", await syncSt(a));
    const ids = await a.js(`(async () => { const mk = (w, h) => new Promise((res) => { const cv = document.createElement("canvas"); cv.width = w; cv.height = h; const g = cv.getContext("2d"); const d = g.createImageData(w, h); crypto.getRandomValues(d.data.subarray(0, 65536)); for (let i = 65536; i < d.data.length; i += 65536) d.data.set(d.data.subarray(0, Math.min(65536, d.data.length - i)), i); g.putImageData(d, 0, 0); cv.toBlob(res, "image/png"); });
      const small = new File([await mk(200, 150)], "small.png", { type: "image/png" }), big = new File([await mk(2000, 2000)], "big.png", { type: "image/png" });
      const n0 = new Set(S.lib.items.map((i) => i.id)); await uploadFiles([small, big], { folders: [], tags: [] }); await new Promise((r) => setTimeout(r, 700)); closeAll(); await new Promise((r) => setTimeout(r, 400));
      return S.lib.items.filter((i) => !n0.has(i.id)).sort((x, y) => x.size - y.size).map((i) => [i.id, i.size]); })()`);
    check(ids.length === 2 && ids[0][1] < 10 * 1048576 && ids[1][1] > 10 * 1048576, "a small (< 10 MiB) and a big (> 10 MiB) picture added in the browser", ids);
    const onPeer = async (id) => (await P.cmd({ cmd: "has_blob", id, kind: "original" })).has === true;
    // The archive also back-fills thousands of previews and originals this browser does not have, so
    // the tunnel is busy answering refusals; the offered original queues behind them. Wait for the
    // condition (it crosses at all, within the policy), not for a fixed speed; the time is reported.
    const tSmall = Date.now();
    const smallCrossed = await until(async () => onPeer(ids[0][0]), 120000);
    T["small original over the tunnel"] = Date.now() - tSmall;
    check(smallCrossed, "the small one crossed the tunnel to the archive", { st: await syncSt(a), lo: await a.js(`syncLocalOnly()`), peer: (({ pending, counters }) => ({ pending, counters }))(await P.status()) });
    await wait(3000);
    check(!(await onPeer(ids[1][0])), "the big one did not (10 MiB hard cap: waits for a direct path)");
    check(await a.until(`syncLocalOnly().pictures === 1`, 15000), "it stays local-only here", await a.js(`syncLocalOnly()`));
    // The engine says it is held back by the tunnel's size limit (one picture, its size), and the device list shows the line.
    check(await a.until(`syncLocalOnly().blocked.n === 1 && syncLocalOnly().blocked.bytes > 10 * 1048576`, 15000), "the big one is counted as blocked by the tunnel (n 1, over 10 MiB)", await a.js(`syncLocalOnly()`));
    check(await a.js(`(openDevices(), true)`) && await a.until(`!!document.querySelector("#dev-local-blocked")`, 5000), "the device list says it moves only on the same Wi-Fi", await a.js(`syncLocalOnly()`));
    await a.js(`closeAll()`);
    // Opening a big original that is only on the peer: waits for a direct path,
    // and there is no "send anyway" button to override that.
    const [far] = await peerPictures(P, 1, { w: 2000, h: 2000, noise: true, name: "far" });
    check(await converged(a, P), "a > 10 MiB original on the peer");
    await a.js(`openViewer(S.list.findIndex((i) => i.id === ${JSON.stringify(far)}))`);
    check(await a.until(`(() => { const s = document.querySelector(".viewer .vstate"); return s && s.dataset.state === "direct" && !s.querySelector("[data-anyway]"); })()`, 10000), "viewer: waiting for a direct connection, with no relay override", await a.js(`(document.querySelector(".viewer .vstate") || {}).outerHTML`));
    await wait(2000);
    check(!(await a.js(`L.store.blobs.has(${JSON.stringify(far)}, "original")`)), "the > 10 MiB original did not cross the tunnel");
    await a.js(`closeAll()`); await wait(300);
    // A direct path again: the big picture goes to the archive.
    await P.cmd({ cmd: "set_direct", on: true });
    await a.js(`SYNC.direct = true`);
    const direct = await until(async () => (await syncSt(a)).peers.some((p) => p.path === "direct"), 30000);
    check(direct, "direct path back (WebRTC in headless Edge ↔ the Rust peer)", await syncSt(a));
    // The archive asks for it again behind everything else it is back-filling (thousands of this test's records have no
    // file anywhere; two requests at a time), so how long that takes is the machine's speed. Wait while it keeps asking,
    // up to far more requests than that backlog holds (about an original and a preview per record).
    const s0 = await P.status(), limit = s0.counters.msgs_out + 4 * s0.items;
    const crossed = await whileArriving(async () => {
      const done = (await onPeer(ids[1][0])) && (await onPeer(far)), k = (await P.status()).counters;
      return { done, got: k.msgs_out > limit ? 0 : k.msgs_out + k.blob_bytes_in };
    });
    check(crossed, "the big pictures reached the archive (direct path)", (({ pending, counters }) => ({ pending, counters, limit }))(await P.status()));
    check(await a.until(`syncLocalOnly().total === 0`, 30000), "nothing local-only any more", await a.js(`syncLocalOnly()`));
    check(await a.js(`syncLocalOnly().blocked.n === 0`), "nothing blocked any more");
  }

  // ---------------------------------------------------------------- 9. fetch_url
  if (on(9)) {
    console.log("9: an address-only item filled by the desktop (fake fetcher)");
    P.onFetch = async (e) => {
      try {
        const snap = (await P.cmd({ cmd: "snapshot" })).snapshot;
        const h = HCore.call("replica.restore", { snapshot: snap }).h;
        const s = new MiniSession(h, DK, "desk-fetcher");
        await s.open();
        const fk = HCrypto.newFileKey(), orig = png(400, 300, [10, 120, 230]);
        const file = { ext: "png", mime: "image/png", size: orig.length, width: 400, height: 300, added: Date.now(), fk, has_thumb: true };
        const out = HCore.call("merge.edit_items", { h, clock: s.clock, now: Date.now(), keys: [], ids: [e.id], patch: { file } });
        const ops = [];
        for (const o of out.ops) ops.push({ t: "put", id: o.id, kind: o.kind, v: await HCrypto.sealRecord(DK, o.kind, o.id, o.doc) });
        HCore.call("obj.free", { h });
        const blobs = [{ kind: "thumb", path: tmpFile(await HCrypto.sealFile(fk, e.id, "thumb", png(64, 48, [10, 120, 230]))) }, { kind: "original", path: tmpFile(await HCrypto.sealFile(fk, e.id, "original", orig)) }];
        P.fetched = (P.fetched || 0) + 1;
        await P.cmd({ cmd: "fetch_reply", n: e.n, ops, blobs });
      } catch (err) { console.log("    fetcher:", err.message); await P.cmd({ cmd: "fetch_reply", n: e.n, error: err.message }).catch(() => {}); }
    };
    const t0 = Date.now();
    const id = await a.js(`(async () => { const id = await addAddress("https://example.com/a/picture.png"); await refreshLib(); return id; })()`);
    check(await a.js(`itemById(${JSON.stringify(id)}).pending`), "address-only item, pending");
    check(await a.until(`(() => { const x = itemById(${JSON.stringify(id)}); return x && !x.pending && x.has_thumb && x.width === 400; })()`, 30000), "filled by the desktop: file record arrived", await a.js(`({ it: itemById(${JSON.stringify(id)}), f: [...SYNC.fetching] })`));
    T["fetch_url → filled"] = Date.now() - t0;
    check(P.fetched === 1, "fetched once", P.fetched);
    check(await a.until(`(() => { const i = S.list.findIndex((x) => x.id === ${JSON.stringify(id)}); if (gridEl && pos[i]) window.scrollTo(0, gridEl.getBoundingClientRect().top + scrollY + pos[i].y - 50); renderVisible(); return true; })() && [...document.querySelectorAll(".card")].some((c) => c.dataset.id === ${JSON.stringify(id)} && c.querySelector("img") && c.querySelector("img").naturalWidth > 0)`, 20000), "its preview shows in the grid", await a.js(`(async () => ({ card: (([...document.querySelectorAll(".card")].find((c) => c.dataset.id === ${JSON.stringify(id)}) || {}).innerHTML || "").slice(0, 200), idx: S.list.findIndex((i) => i.id === ${JSON.stringify(id)}), thumb: await L.store.blobs.has(${JSON.stringify(id)}, "thumb"), pq: [...SYNC.pq.keys()], pOut: [...SYNC.pOut.keys()], view: S.view, sort: S.sort, scrollY, ov: document.body.style.overflow, layers: layers.length, p: pos[S.list.findIndex((i) => i.id === ${JSON.stringify(id)})], grid: !!gridEl, h: document.documentElement.scrollHeight, viewer: !!document.querySelector(".viewer"), sheets: document.querySelectorAll(".sheet").length }))()`));
  }

  // ---------------------------------------------------------------- 10. relay restart
  if (on(10)) {
    console.log("10: relay restart");
    await relay.stop();
    check(await a.until(`SYNC.st && !SYNC.st.relayUp && document.querySelector("#b-sync").dataset.state === "off"`, 30000), "relay gone: shown offline", await syncSt(a));
    await a.js(`patchItem(${JSON.stringify(PICS[6])}, { name: "while the relay was down" })`);
    const t0 = Date.now();
    relay = await startRelay({ port: PORT });
    check(await converged(a, P), "relay back: both reconnected and the edit made meanwhile arrived");
    T["relay restart → converged"] = Date.now() - t0;
  }

  // ---------------------------------------------------------------- 11. offline start
  if (on(11)) {
    console.log("11: offline start");
    await relay.stop();
    await a.s("Page.reload");
    check(await a.until(`!!S.lib && !!SYNC.engine && document.querySelector("#b-sync") && document.querySelector("#b-sync").dataset.state === "off"`, 30000), "the app opens without the relay (offline), all items there", await a.js(`S.lib && S.lib.items.length`));
    await a.js(`patchItem(${JSON.stringify(PICS[7])}, { name: "made offline" })`);
    const t0 = Date.now();
    relay = await startRelay({ port: PORT });
    check(await converged(a, P), "relay up: connected by itself and synced the offline edit");
    T["offline start → synced"] = Date.now() - t0;
    check(await a.until(`document.querySelector("#b-sync").dataset.state === "ok"`, 15000), "indicator: in sync", await a.js(`document.querySelector("#b-sync").dataset.state`));
  }

  // ---------------------------------------------------------------- 13. the same file added again fills in the missing original
  // (placed before 12, which stops the peer.) The browser has the record (it came from the
  // archive) but not the original (the browser cleared its data); the file is added again. No new record, no commit: the file is
  // sealed under the record's id and key, kept as an only-here original, and the engine offers it to the archive like any
  // other. The archive either holds it already (it opens its own copy; the ciphertexts differ by nonce) or fetches it.
  if (on(13)) {
    console.log("13: the same file added again fills in the missing original");
    const J = JSON.stringify;
    const mkPage = (n, k, name) => `(() => { const u = new Uint8Array(${n}); const dv = new DataView(u.buffer); for (let i = 0; i < ${n}; i += 4096) dv.setUint32(i, (i + ${k}) >>> 0, true); return new File([u], ${J(name)}, { type: "image/png" }); })()`;
    const mkNode = (n, k) => { const b = Buffer.alloc(n); for (let i = 0; i < n; i += 4096) b.writeUInt32LE((i + k) >>> 0, i); return b; };
    await a.js(`window.__notes = []; { const f = window.sessionNotice; window.sessionNotice = (x) => { window.__notes.push(x); return f(x); }; } true`);
    const addAgain = async (n, k, name) => {
      await a.js(`window.__add = null; window.__addLocal = []; if (!L.store.__addLocal) { const f = L.store.addLocal.bind(L.store); L.store.__addLocal = f; L.store.addLocal = async (ids) => { window.__addLocal.push(...ids); return f(ids); }; } addLocalFile(${mkPage(n, k, name)}, { folders: [], tags: [] }, null).then(async (id) => { await refreshLib(); window.__add = { id, merged: L.lastAddMerged }; }, (e) => { window.__add = { err: String(e) }; }); true`);
      check(await a.until(`!!window.__add`, 240000), `${name}: added again`);
      return a.js(`window.__add`);
    };
    const origs = () => a.js(`L.store.blobs.all().then((l) => l.filter((m) => m.kind === "original" && m.where !== "part").map((m) => m.id).sort())`);
    const records = () => a.js(`HCore.call("replica.ids", { h: libH(), kind: "i", live: true }).length`);
    const FILLED = await a.js(`t("이미 스크랩북에 있어 합쳤습니다. 없던 원본을 채웠습니다")`);
    const MERGED = await a.js(`t("이미 스크랩북에 있어 합쳤습니다")`);
    // A record the browser has and an original it does not; `peerHas`: the archive holds the original (sealed with other nonces).
    const lost = async (n, k, peerHas, name) => {
      const plain = mkNode(n, k), id = HCrypto.newId(), fk = HCrypto.newFileKey();
      const ch = crypto.createHash("sha256").update(plain).digest("base64");
      if (peerHas) await P.cmd({ cmd: "blob", id, kind: "original", path: tmpFile(await HCrypto.sealFile(fk, id, "original", plain)) });
      await P.cmd({ cmd: "commit", ops: [await itemOp(id, name, { ext: "png", mime: "image/png", size: n, added: Date.now() + 9e6 + k, fk, ch, has_thumb: false })] });
      check(await converged(a, P), `${name}: the record reached the browser`);
      check(await a.until(`!!S.lib.item(${J(id)}) && S.lib.item(${J(id)}).ch === ${J(ch)}`, 30000), `${name}: shown, with its content hash`);
      check(!(await a.js(`L.store.blobs.has(${J(id)}, "original")`)), `${name}: no original on this device`);
      return { id, fk, ch, n };
    };
    const filledChecks = async (x, name, before) => {
      const got = await addAgain(x.n, x.k, name);
      check(got.id === x.id && got.merged === true, `${name}: merged into the entry, no new item`, got);
      check(await a.js(`L.store.blobs.has(${J(x.id)}, "original")`), `${name}: the original is here now`);
      check((await a.js(`window.__addLocal`)).includes(x.id), `${name}: entered the only-here list (localonly)`, await a.js(`window.__addLocal`));
      check((await records()) === before.records && (await a.js(`S.lib.items.length`)) === before.items, `${name}: no new record, the item count did not grow`, { records: await records(), items: await a.js(`S.lib.items.length`), before });
      const after = await origs();
      check(J(after) === J([...before.origs, x.id].sort()), `${name}: the only new original is the record's own (nothing sealed under another id is left)`, { after, before: before.origs });
      check(await a.js(`(async () => { const r = await HCrypto.verifyFile(${J(x.fk)}, ${J(x.id)}, "original", await L.store.blobs.source(${J(x.id)}, "original")); return r !== null; })()`), `${name}: the original opens with the record's key`);
      check(await a.js(`window.__notes[window.__notes.length - 1]`) === FILLED, `${name}: notice says the original was filled in`, await a.js(`window.__notes`));
    };
    const snap = async () => ({ records: await records(), items: await a.js(`S.lib.items.length`), origs: await origs() });

    // 13a. a small file; the archive holds the original already
    {
      const x = { ...(await lost(300000, 11, true, "refill small, archive has it")), k: 11 };
      const before = await snap(), peerBefore = (await P.status()).originals;
      await filledChecks(x, "13a", before);
      // Its (differently sealed) copy is acknowledged by opening it, not by comparing ciphertext: no longer only here, nothing sent.
      check(await a.until(`!L.localOnly.has(${J(x.id)})`, 60000), "13a: the archive acknowledged it: no longer only here", await a.js(`({ lo: [...L.localOnly], st: SYNC.st && SYNC.st.local_only })`));
      check((await P.status()).originals === peerBefore, "13a: the archive did not fetch a second copy");
      check(await a.js(`SYNC.engine.mayEvict([${J(x.id)}], syncFks([${J(x.id)}])).length === 1`), "13a: and the browser may evict its copy");
      // 13c. the original is here now: adding it once more is the old behaviour (merge only)
      const b2 = await snap();
      const got = await addAgain(x.n, 11, "13c");
      check(got.id === x.id && got.merged === true, "13c: merged", got);
      check(J(await snap()) === J(b2) && !(await a.js(`L.localOnly.has(${J(x.id)})`)) && (await a.js(`window.__addLocal`)).length === 0, "13c: nothing stored, no only-here mark: as before", await snap());
      check(await a.js(`window.__notes[window.__notes.length - 1]`) === MERGED, "13c: the plain merged notice", await a.js(`window.__notes`));
    }
    // 13b. a small file; the archive has the record only and fetches the original from the browser
    {
      const x = { ...(await lost(500000, 12, false, "refill small, archive lacks it")), k: 12 };
      const before = await snap(), peerBefore = (await P.status()).originals;
      await filledChecks(x, "13b", before);
      check(await until(async () => (await P.status()).originals === peerBefore + 1, 60000), "13b: the archive fetched it", (await P.status()).originals);
      check(await a.until(`!L.localOnly.has(${J(x.id)})`, 60000), "13b: acknowledged: no longer only here");
      const fp = path.join(tmp, "refill-read");
      await P.cmd({ cmd: "read", id: x.id, kind: "original", path: fp });
      check(await a.js(`(async () => HCrypto.b64e(await L.store.blobs.read(${J(x.id)}, "original")))()`) === Buffer.from(fs.readFileSync(fp)).toString("base64"), "13b: the archive holds the same sealed bytes");
    }
    // 13d. a file over 64 MiB (hashed while sealed under a new id; that copy is dropped and the record's is sealed again)
    {
      const n = 65 * 1048576;
      const x = { ...(await lost(n, 13, true, "refill big, archive has it")), k: 13 };
      const before = await snap(), peerBefore = (await P.status()).originals;
      await filledChecks(x, "13d", before);
      check(await a.until(`!L.localOnly.has(${J(x.id)})`, 120000), "13d: the archive acknowledged it: no longer only here", await a.js(`({ lo: [...L.localOnly] })`));
      check((await P.status()).originals === peerBefore, "13d: the archive did not fetch a second copy");
    }
    check(!a.errors.length, "13: no script errors in the page", a.errors);
  }

  // ---------------------------------------------------------------- 12. browser ↔ browser
  if (on(12)) {
    console.log("12: browser ↔ browser (the desktop peer stopped)");
    await P.stop();
    const mine = await a.js(`(async () => { const mk = () => new Promise((res) => { const cv = document.createElement("canvas"); cv.width = 500; cv.height = 400; const g = cv.getContext("2d"); g.fillStyle = "#36c"; g.fillRect(0, 0, 500, 400); cv.toBlob(res, "image/jpeg", 0.9); });
      const n0 = new Set(S.lib.items.map((i) => i.id)); await uploadFiles([new File([await mk()], "from-a.jpg", { type: "image/jpeg" })], { folders: [], tags: [] }); await new Promise((r) => setTimeout(r, 700)); closeAll(); await new Promise((r) => setTimeout(r, 400));
      return S.lib.items.find((i) => !n0.has(i.id)).id; })()`);
    const B = await newBrowser();
    const b = await B.tab();
    check(await joinTab(b), "second browser (own profile) joined");
    const t0 = Date.now();
    check(await convergedTabs(a, b, 120000), "first sync browser → browser", await syncSt(b));
    T["first sync browser → browser"] = Date.now() - t0;
    await b.js(`patchItem(${JSON.stringify(mine)}, { name: "renamed in B" })`);
    await a.js(`patchItem(${JSON.stringify(PICS[8])}, { name: "renamed in A" })`);
    check(await convergedTabs(a, b, 30000), "edits both ways converge");
    // convergedTabs compares the replicas (L.store.info()). The screen model S.lib follows them
    // asynchronously (journal write, decryption, merge.changes in refreshLib), so wait for it.
    const bothEdits = async () => (await b.js(`(itemById(${JSON.stringify(PICS[8])}) || {}).name`)) === "renamed in A" && (await a.js(`(itemById(${JSON.stringify(mine)}) || {}).name`)) === "renamed in B";
    check(await until(bothEdits, 15000, 100), "both edits on both", { inB: await b.js(`(itemById(${JSON.stringify(PICS[8])}) || {}).name`), inA: await a.js(`(itemById(${JSON.stringify(mine)}) || {}).name`) });
    await b.js(`closeAll()`);
    check(await b.until(`(() => { const c = [...document.querySelectorAll(".card")].find((c) => c.dataset.id === ${JSON.stringify(mine)}); return !c || (c.querySelector("img") && c.querySelector("img").naturalWidth > 0); })()`, 30000), "a preview from the other browser");
    await b.js(`openViewer(S.list.findIndex((i) => i.id === ${JSON.stringify(mine)}))`);
    check(await b.until(`(() => { const e = document.querySelector(".viewer .slide:nth-child(2) [data-orig]"); return e && e.dataset.full === "1"; })()`, 30000), "an original from the other browser");
    const errs = [...a.errors, ...b.errors];
    check(!errs.length, "no script errors", errs);
  }
  const csp = await a.js("JSON.stringify(window.__csp || [])");
  check(csp === "[]", "no CSP violations", csp);
} catch (e) {
  console.log("  FAIL " + (e && e.stack || e));
  fails++;
} finally {
  for (const p of peers) await p.stop().catch(() => {});
  for (const b of browsers) await b.close().catch(() => {});
  srv.close();
  await relay.stop().catch(() => {});
  await rmrf(tmp);
}
console.log("\ntimings (one machine, headless Edge + local relay + syncpeer on the same host):");
for (const [k, v] of Object.entries(T)) console.log(`  ${String(v).padStart(7)} ms  ${k}`);
console.log(fails ? `${fails} FAILED` : "all checks passed");
process.exit(fails ? 1 : 0);
