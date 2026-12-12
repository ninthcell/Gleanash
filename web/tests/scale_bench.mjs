// Scale bench of the web app (P5), headless Edge, one machine: a desktop-side
// peer (sync/examples/syncpeer.rs, built by the test) holds a library of N
// sealed item records plus a few hundred pictures with previews (it holds every
// file, so it is told not to back-fill: `records_only`); the browser
// joins it and the timings the person would feel are taken in the page:
//
//  - join + first sync of the whole library from the native peer (time until
//    equal vectors and checksums, and until every item is on screen); memory
//    (JS heap, core.wasm linear memory);
//  - a re-merge with nothing changed (`refreshLib()`), and a one-item edit in
//    the browser (`patchItem`, sealed, committed, merged, drawn);
//  - one edit made on the peer: time until the browser shows it;
//  - open from IndexedDB (reload: replay, decrypt, merge, first screen);
//  - scrolling the grid over the pictures: time spent laying out the visible
//    cards per scroll step, longest frame, previews fetched on demand.
//
//   node web/tests/scale_bench.mjs [browser.exe] [--port 8881] [--items 5000] [--pictures 300]
//
// Nothing is asserted beyond "it got there"; it prints a table.
import { spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import readline from "node:readline";
import zlib from "node:zlib";
import { startRelay } from "../../relay/test/dev.mjs";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, killTree, EDGE } from "./cdp.mjs";
import { loadCore, HCore, HCrypto } from "./core_harness.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const arg = (k, d) => { const i = argv.indexOf("--" + k); return i >= 0 ? argv[i + 1] : d; };
const PORT = +arg("port", 8881);
const N = +arg("items", 5000);
const NP = +arg("pictures", 300);
const PW = "scale bench password";
const R = [];
const row = (what, v) => { R.push([what, v]); console.log(`  ${what}: ${v}`); };
const until = async (fn, ms = 30000, step = 100) => { const end = Date.now() + ms; for (;;) { let v; try { v = await fn(); } catch (_) { v = false; } if (v) return v; if (Date.now() > end) return false; await wait(step); } };
const mb = (b) => (b / 1048576).toFixed(1) + " MB";

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-scale-"));
const OUT = path.join(tmp, "dist");
const relayUrl = `ws://127.0.0.1:${PORT}`;
let r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${OUT}`, `--relay=${relayUrl}`], { encoding: "utf8" });
if (r.status !== 0) { console.error(r.stderr); process.exit(1); }
r = spawnSync("cargo", ["build", "-p", "gleanash-sync", "--features", "native", "--release", "--example", "syncpeer"], { cwd: ROOT, encoding: "utf8" });
if (r.status !== 0) { console.error(r.stderr); process.exit(1); }
const SYNCPEER = path.join(ROOT, "target", "release", "examples", process.platform === "win32" ? "syncpeer.exe" : "syncpeer");

await loadCore();
const raw = HCrypto.random(32);
const DK_HEX = Buffer.from(raw).toString("hex");
const DK = await HCrypto.aesKey(raw.slice());
const LIB = HCrypto.newId();
const BUNDLE = { lib: LIB, relay: relayUrl, ...(await HCrypto.newBundle(PW, raw.slice(), 2000)) };
const scratch = HCore.call("replica.new", { lib: LIB, device: "scratch" }).h;
const sclock = HCore.call("clock.new", { device: "scratch" }).h;
let fileSeq = 0;
const tmpFile = (bytes) => { const p = path.join(tmp, "f" + ++fileSeq); fs.writeFileSync(p, bytes); return p; };

const CRC = new Uint32Array(256).map((_, n) => { let c = n; for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1; return c >>> 0; });
const crc32 = (b) => { let c = 0xffffffff; for (const x of b) c = CRC[(c ^ x) & 255] ^ (c >>> 8); return (c ^ 0xffffffff) >>> 0; };
function png(w, h, rgb) {
  const rw = w * 3 + 1, rawb = Buffer.alloc(rw * h);
  for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) rawb.set([(rgb[0] + x) & 255, (rgb[1] + y) & 255, rgb[2]], y * rw + 1 + x * 3);
  const chunk = (type, data) => { const len = Buffer.alloc(4); len.writeUInt32BE(data.length); const td = Buffer.concat([Buffer.from(type), data]); const c = Buffer.alloc(4); c.writeUInt32BE(crc32(td)); return Buffer.concat([len, td, c]); };
  const ihdr = Buffer.alloc(13); ihdr.writeUInt32BE(w, 0); ihdr.writeUInt32BE(h, 4); ihdr[8] = 8; ihdr[9] = 2;
  return new Uint8Array(Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk("IHDR", ihdr), chunk("IDAT", zlib.deflateSync(rawb)), chunk("IEND", Buffer.alloc(0))]));
}
const docs = new Map();
async function itemOp(id, name, file, tags = []) {
  const o = HCore.call("merge.new_item", { h: scratch, clock: sclock, now: Date.now(), id, name, file, tags });
  docs.set(id, o.doc);
  return { t: "put", id, kind: "i", v: await HCrypto.sealRecord(DK, "i", id, o.doc) };
}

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
  cmd(c, ms = 300000) {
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

let relay, srv, B, P, a;
try {
  relay = await startRelay({ port: PORT });
  srv = await serveDist(OUT);
  console.log(`scale bench: ${N} records + ${NP} pictures with previews (one machine, headless Edge)`);
  P = new Peer("desk");
  const dir = path.join(tmp, "desk");
  await P.cmd({ cmd: "open", dir: path.join(dir, "lib"), app: path.join(dir, "app"), lib: LIB, bundle: { salt: BUNDLE.salt, iter: BUNDLE.iter, wrapped_dk: BUNDLE.wrapped_dk }, dk: DK_HEX, relay: relayUrl, role: "archive", instance: "inst-desk", records_only: true });
  let t0 = Date.now();
  const ids = [];
  for (let i = 0; i < N; i += 500) {
    const ops = [];
    for (let j = i; j < Math.min(N, i + 500); j++) {
      const id = HCrypto.newId(); ids.push(id);
      ops.push(await itemOp(id, `record ${j}`, { added: Date.now() - 1e9 + j, ext: "jpg", mime: "image/jpeg", size: 100000 + j, width: 1200, height: 800 + (j % 7) * 50 }, [`tag${j % 300}`, `t${j % 7}`]));
    }
    await P.cmd({ cmd: "commit", ops });
  }
  const pics = [];
  for (let i = 0; i < NP; i++) {
    const id = HCrypto.newId(), fk = HCrypto.newFileKey();
    await P.cmd({ cmd: "blob", id, kind: "thumb", path: tmpFile(await HCrypto.sealFile(fk, id, "thumb", png(96, 72, [i * 37, 200, i * 5]))) });
    pics.push(await itemOp(id, `picture ${i}`, { ext: "png", mime: "image/png", size: 5000, width: 400, height: 300, added: Date.now() + 1e6 + i, fk, has_thumb: true }));
  }
  await P.cmd({ cmd: "commit", ops: pics });
  const total = N + NP;
  row("peer: seal + commit (Node)", `${((Date.now() - t0) / 1000).toFixed(1)} s`);

  const prof = fs.mkdtempSync(path.join(tmp, "profile-"));
  B = await browser({ exe: EXE, profile: prof, base: srv.base });
  a = await B.tab();
  const st = async () => a.js(`(() => { const i = L.store.info(); return { v: JSON.stringify(i.v), digest: i.digest }; })()`);
  const converged = (ms) => until(async () => { const [x, y] = [await st(), await P.status()]; return x && x.v === JSON.stringify(y.v) && x.digest === y.digest; }, ms, 200);
  const memNow = async () => {
    const m = (await a.s("Performance.getMetrics")).result.metrics;
    const heap = m.find((x) => x.name === "JSHeapUsedSize").value;
    const wasm = await a.js(`HCore.memoryBytes || 0`);
    return `JS heap ${mb(heap)}, core.wasm memory ${mb(wasm)}`;
  };
  await a.s("Performance.enable");

  // ---- join + first sync
  await a.go("/");
  t0 = Date.now();
  const joined = await a.js(`(async () => { if (!(await joinLibrary(${JSON.stringify(BUNDLE)}, ${JSON.stringify(PW)}))) return "wrong password"; enterLibrary(); return true; })()`);
  if (joined !== true) throw new Error("join failed: " + joined);
  const ok = await converged(30 * 60000);
  const tConv = Date.now() - t0;
  const shown = await a.until(`S.lib && S.lib.items.length === ${total}`, 10 * 60000);
  row(`join + first sync of ${total} records (vectors and checksums equal)`, ok ? `${(tConv / 1000).toFixed(1)} s` : "did not converge");
  row("… and every item merged and on screen", shown ? `${((Date.now() - t0) / 1000).toFixed(1)} s` : "not all shown: " + (await a.js("S.lib && S.lib.items.length")));
  await wait(2000);
  row("memory after the first sync", await memNow());

  // ---- re-merge with nothing changed, one-item edit in the browser
  const timesOf = async (expr, n) => { const v = []; for (let i = 0; i < n; i++) v.push(await a.js(expr)); v.sort((x, y) => x - y); return v; };
  const med = (v) => v[v.length >> 1];
  let v = await timesOf(`(async () => { const t = performance.now(); await refreshLib(); return performance.now() - t; })()`, 5);
  row("refreshLib() with nothing changed (merge + draw)", `median ${med(v).toFixed(0)} ms, max ${v[v.length - 1].toFixed(0)} ms`);
  v = [];
  for (let k = 0; k < 10; k++) {
    const id = ids[(k * 7919) % N];
    v.push(await a.js(`(async () => { const t = performance.now(); await patchItem(${JSON.stringify(id)}, { star: ${(k % 5) + 1} }); return performance.now() - t; })()`));
  }
  v.sort((x, y) => x - y);
  row("one-item edit in the browser (seal, commit, merge, draw)", `median ${med(v).toFixed(0)} ms, max ${v[v.length - 1].toFixed(0)} ms`);
  await converged(60000);

  // ---- one edit on the peer → shown in the browser
  // Where the page's time goes meanwhile: core calls by name, a few app
  // functions, long tasks.
  await a.js(`(() => {
    const P = window.__prof = { calls: {}, fns: {}, long: [] };
    const add = (m, k, t) => { const e = m[k] || (m[k] = [0, 0]); e[0] += t; e[1]++; };
    for (const f of ["call", "callText"]) { const o = HCore[f]; HCore[f] = function (op, a) { const t = performance.now(); try { return o.apply(this, arguments); } finally { add(P.calls, op, performance.now() - t); } }; }
    const wrapAsync = (obj, name, label) => { const o = obj[name]; obj[name] = async function () { const t = performance.now(); try { return await o.apply(this, arguments); } finally { add(P.fns, label, performance.now() - t); } }; };
    wrapAsync(L.store, "journalUnits", "store.journalUnits (IndexedDB)");
    wrapAsync(L.store, "compact", "store.compact");
    for (const g of ["refresh", "updateLocalOnly", "syncAfterRefresh", "syncPublish"]) { const o = window[g]; if (typeof o === "function") window[g] = function () { const t = performance.now(); try { return o.apply(this, arguments); } finally { add(P.fns, g + "()", performance.now() - t); } }; }
    try { new PerformanceObserver((l) => { for (const e of l.getEntries()) P.long.push(Math.round(e.duration)); }).observe({ type: "longtask", buffered: false }); } catch (_) {}
  })()`);
  v = [];
  for (let k = 0; k < 6; k++) {
    const id = ids[(k * 104729 + 3) % N];
    const doc = JSON.parse(docs.get(id));
    doc.name = `edited on the peer ${k}`;
    const op = { t: "put", id, kind: "i", v: await HCrypto.sealRecord(DK, "i", id, JSON.stringify(doc)) };
    // The browser's own edits replaced some versions; the peer's put replaces every sibling.
    // The page watches every 5 ms from just before the commit is sent.
    await a.js(`window.__seen = null; { const t0 = performance.now(); const iv = setInterval(() => { if ((itemById(${JSON.stringify(id)}) || {}).name === ${JSON.stringify(doc.name)}) { clearInterval(iv); window.__seen = performance.now() - t0; } }, 5); }`);
    await P.cmd({ cmd: "commit", ops: [op] });
    const seen = await a.until(`window.__seen !== null`, 60000);
    v.push(seen ? await a.js(`window.__seen`) : NaN);
  }
  v.sort((x, y) => x - y);
  row("one edit on the peer → shown in the browser", `median ${med(v).toFixed(0)} ms, max ${v[v.length - 1].toFixed(0)} ms (watched in the page every 5 ms from before the commit)`);
  await converged(60000);
  const profJ = await a.js(`JSON.stringify(window.__prof)`);
  if (profJ) {
    const p = JSON.parse(profJ);
    const top = (m) => Object.entries(m).sort((x, y) => y[1][0] - x[1][0]).slice(0, 6).map(([k, [t, n]]) => `${k} ${t.toFixed(0)} ms/${n}`).join(", ");
    row("page time during those 6 peer edits", `core calls: ${top(p.calls)}; app: ${top(p.fns)}; long tasks: ${p.long.length ? p.long.join(", ") + " ms" : "none"}`);
  }

  // ---- open from IndexedDB
  t0 = Date.now();
  await a.s("Page.navigate", { url: srv.base + "/" });
  const reopened = await a.until(`!!(typeof S !== "undefined" && S.lib && S.lib.items.length === ${total} && document.querySelector("#grid .card"))`, 10 * 60000);
  row("open from IndexedDB (reload until the grid shows)", reopened ? `${((Date.now() - t0) / 1000).toFixed(1)} s` : "did not open");
  await wait(2000);
  row("memory after reopening", await memNow());

  // ---- scroll over the pictures (previews on demand)
  await a.until(`!!SYNC.engine && SYNC.st && SYNC.st.peers.length === 1`, 30000);
  const sc = await a.js(`(async () => {
    let spent = 0, calls = 0, thumbT = 0, made = 0;
    const tu = window.thumbURL; window.thumbURL = function (it) { const t = performance.now(); made++; try { return tu.apply(this, arguments); } finally { thumbT += performance.now() - t; } };
    let worst = 0, last = performance.now(), on = true;
    const frame = (t) => { worst = Math.max(worst, t - last); last = t; if (on) requestAnimationFrame(frame); };
    requestAnimationFrame(frame);
    const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
    window.scrollTo(0, 0); await sleep(300); worst = 0; spent = 0; calls = 0; thumbT = 0; made = 0;
    for (let i = 1; i <= 25; i++) { window.scrollTo(0, i * innerHeight); const t = performance.now(); renderVisible(); spent += performance.now() - t; calls++; await sleep(120); }
    await sleep(3000);
    on = false; window.thumbURL = tu;
    const imgs = [...document.querySelectorAll(".card img")];
    return { spent, calls, worst, thumbT, made, shown: imgs.length, loaded: imgs.filter((i) => i.src.startsWith("blob:") && i.naturalWidth > 0).length, list: S.list.length };
  })()`);
  row("scroll 25 screens over the pictures", sc && sc.calls ? `layout of visible cards ${(sc.spent / sc.calls).toFixed(1)} ms per scroll event (${sc.calls} events; ${sc.made} cards made, ${sc.thumbT.toFixed(0)} ms in thumbURL), longest frame ${sc.worst.toFixed(0)} ms, previews on screen ${sc.loaded}/${sc.shown} after 3 s` : JSON.stringify(sc));
} catch (e) {
  console.error("bench failed:", e);
  process.exitCode = 1;
} finally {
  try { if (B) await B.close(); } catch (_) { /* gone */ }
  try { if (P) await P.stop(); } catch (_) { /* gone */ }
  try { if (relay) await relay.stop(); } catch (_) { /* gone */ }
  try { if (srv) srv.close(); } catch (_) { /* gone */ }
  await rmrf(tmp);
}
console.log("\n| measurement | value |\n|---|---|\n" + R.map(([k, x]) => `| ${k} | ${x} |`).join("\n"));
process.exit(process.exitCode || 0);
