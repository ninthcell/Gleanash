// Time to the first frame of a video that is still arriving, with the REAL pieces end to end (
// docs): the web app in headless Edge (its service worker, IndexedDB, OPFS, a real <video> in the
// viewer), the real sync engine (core.wasm) in the page, a local relay, and a desktop-side peer
// (sync/examples/syncpeer.rs: the desktop's own store and `native::Node`) that holds the file; the two meet over a direct
// path (WebRTC loopback). `web/tests/first_frame.mjs --range` stands in for the engine (`RANGE.send`), sync_flow.mjs 3c reads
// bytes with a `fetch`; this one opens the video in the viewer, as a person does, and times the first decoded frame.
//
//   node web/tests/ff_engine.mjs --video <plain video file> [--label name] [--trials 2] [--port 8941]
//        [--slow-ms 0]      each received piece waits this long (a slower link: appendPart is delayed)
//        [--keep-going]     measure on after a slow first frame (default: stop waiting at --limit s)
//        [--limit 60]       seconds to wait for the first frame
//        [--dist dir]       a build made before (web/build.mjs --relay=ws://127.0.0.1:<port>), to compare two builds
//        [--no-finish]      leave when the first frame is out (default: also wait until the download is stored, to count the bytes sent twice)
//        [--during-finish]  open each next video the moment the one before has all its bytes in, i.e. while it is being
//                           finished (checked, copied into OPFS). Prints `FFF {json}`
//                           per video: how long its finish took (last byte in → stored)
// Prints one `FFE {json}` line per trial and, with FF_TIMELINE=1, `FFT` lines with the events of the trial.
import { spawn, spawnSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import readline from "node:readline";
import { startRelay } from "../../relay/test/dev.mjs";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, killTree, EDGE } from "./cdp.mjs";
import { loadCore, HCore, HCrypto } from "./core_harness.mjs";

const argv = process.argv.slice(2);
const arg = (k, d) => { const i = argv.indexOf("--" + k); return i >= 0 ? argv[i + 1] : d; };
const VIDEO = arg("video");
const LABEL = arg("label", path.basename(VIDEO || "video"));
const TRIALS = +arg("trials", 2);
const PORT = +arg("port", 8941);
const SLOW = +arg("slow-ms", 0);
const LIMIT = +arg("limit", 60) * 1000;
const NOFINISH = argv.includes("--no-finish");
const DURING = argv.includes("--during-finish"); // do not wait for the download to be stored after the first frame (the next trial then runs while it goes on)
if (!VIDEO) { console.error("usage: node web/tests/ff_engine.mjs --video <file> [--label x] [--trials 2]"); process.exit(2); }
const PW = "ff engine password";
const J = JSON.stringify;
const until = async (fn, ms = 30000, step = 100) => { const end = Date.now() + ms; for (;;) { let v; try { v = await fn(); } catch (_) { v = false; } if (v) return v; if (Date.now() > end) return false; await wait(step); } };

const tmp = fs.mkdtempSync(path.join(process.env.FF_TMP || os.tmpdir(), "gleanash-ffe-"));
const OUT = arg("dist") ? path.resolve(arg("dist")) : path.join(tmp, "dist");
const relayUrl = `ws://127.0.0.1:${PORT}`;
let r = arg("dist") ? { status: 0 } : spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${OUT}`, `--relay=${relayUrl}`], { encoding: "utf8" });
if (r.status !== 0) { console.error(r.stderr); process.exit(1); }
r = spawnSync("cargo", ["build", "-p", "gleanash-sync", "--features", "native", "--release", "--example", "syncpeer"], { cwd: ROOT, encoding: "utf8" });
if (r.status !== 0) { console.error(r.stderr); process.exit(1); }
const SYNCPEER = path.join(ROOT, "target", "release", "examples", process.platform === "win32" ? "syncpeer.exe" : "syncpeer");

await loadCore();
const raw = HCrypto.random(32);
const DK_HEX = Buffer.from(raw).toString("hex");
const DK = await HCrypto.aesKey(raw.slice());
const LIB = HCore.call("member.bound_lib", { sign: Buffer.alloc(2592, 7).toString("base64") });
const BUNDLE = { lib: LIB, relay: relayUrl, ...(await HCrypto.newBundle(PW, raw.slice(), 2000)) };
const scratch = HCore.call("replica.new", { lib: LIB, device: "scratch" }).h;
const sclock = HCore.call("clock.new", { device: "scratch" }).h;
let fileSeq = 0;
const tmpFile = (bytes) => { const p = path.join(tmp, "f" + ++fileSeq); fs.writeFileSync(p, bytes); return p; };
async function itemOp(id, name, file) {
  const o = HCore.call("merge.new_item", { h: scratch, clock: sclock, now: Date.now(), id, name, file, url: "" });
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
    readline.createInterface({ input: this.p.stderr }).on("line", () => {});
  }
  cmd(c, ms = 300000) {
    const tag = ++this.seq;
    return new Promise((res, rej) => {
      const timer = setTimeout(() => { this.wait.delete(tag); rej(new Error(`${c.cmd} timed out`)); }, ms);
      this.wait.set(tag, (e) => { clearTimeout(timer); if (e.ev === "error") rej(new Error(`${c.cmd}: ${e.error}`)); else res(e); });
      this.p.stdin.write(JSON.stringify({ ...c, tag }) + "\n");
    });
  }
  async stop() { try { await this.cmd({ cmd: "stop" }, 20000); } catch (_) { /* gone */ } await until(() => this.p.exitCode !== null, 5000); killTree(this.p.pid); }
}

const relay = await startRelay({ port: PORT });
const srv = await serveDist(OUT);
const profile = fs.mkdtempSync(path.join(tmp, "profile-"));
const br = await browser({ exe: EDGE, profile, base: srv.base });
let P = null, code = 0;
try {
  P = new Peer("desk");
  const dir = path.join(tmp, "desk");
  await P.cmd({ cmd: "open", dir: path.join(dir, "lib"), app: path.join(dir, "app"), lib: LIB, bundle: { salt: BUNDLE.salt, iter: BUNDLE.iter, wrapped_dk: BUNDLE.wrapped_dk }, dk: DK_HEX, relay: relayUrl, role: "archive", fetcher: true, tomb_cap: 6, instance: "inst-desk" });

  // One video item per trial: sealed with the web's crypto, held by the peer, its record committed (a fresh id each time, so
  // every trial is "an original this device does not have").
  const plain = fs.readFileSync(VIDEO);
  const ext = path.extname(VIDEO).slice(1).toLowerCase(), mime = { mp4: "video/mp4", mov: "video/quicktime", mkv: "video/x-matroska", webm: "video/webm", m4v: "video/x-m4v" }[ext] || "video/mp4";
  const addVideo = async (k) => {
    const id = HCrypto.newId(), fk = HCrypto.newFileKey();
    plain[15] = (k + 1) & 255; // the minor version of `ftyp`/`ftyp`-like first box: another content each trial (equal ones would merge), plays the same
    const sealed = await HCrypto.sealFile(fk, id, "original", plain);
    const ch = crypto.createHash("sha256").update(plain).digest("base64");
    const fp = tmpFile(sealed);
    await P.cmd({ cmd: "blob", id, kind: "original", path: fp });
    fs.rmSync(fp, { force: true });
    await P.cmd({ cmd: "commit", ops: [await itemOp(id, "ff video " + k, { ext, mime, size: plain.length, width: 1280, height: 720, added: Date.now() + k, fk, ch, has_thumb: false })] });
    return { id, total: sealed.length };
  };

  const a = await br.tab();
  await a.go("/");
  const joined = await a.js(`(async () => { if (!(await joinLibrary(${J(BUNDLE)}, ${J(PW)}))) return "wrong password"; enterLibrary(); return true; })()`);
  if (joined !== true || !(await a.until(`!!document.querySelector("#fab") && !!S.lib && !!SYNC.engine`, 30000))) throw new Error("join failed");
  if (!(await a.until(`!!navigator.serviceWorker.controller`, 30000))) throw new Error("no service worker control");
  if (!(await a.until(`SYNC.st && SYNC.st.peers.some((p) => p.path === "direct" && p.sync !== "hello")`, 30000))) throw new Error("no direct path");
  // The whole-file check of each finish, timed (both builds call it from syncCheckSrc).
  if (DURING) await a.js(`{ const v = HCrypto.verifyFile; window.__checks = []; HCrypto.verifyFile = async (...x) => { const t = performance.now(); try { return await v(...x); } finally { window.__checks.push(Math.round(performance.now() - t)); } }; true }`);
  if (SLOW) await a.js(`{ const f = L.store.blobs.appendPart.bind(L.store.blobs); L.store.blobs.appendPart = async (...x) => { await new Promise((r) => setTimeout(r, ${SLOW})); return f(...x); }; true }`);

  // --during-finish: every video's record is there before the first trial, so the next one is opened the moment the one
  // before has all its bytes in (a record arriving then would wait for the engine too and hide what is measured).
  const pre = [];
  if (DURING) for (let k = 0; k < TRIALS; k++) pre.push(await addVideo(k));
  for (let k = 0; k < TRIALS; k++) {
    const { id, total: TOTAL } = DURING ? pre[k] : await addVideo(k);
    if (!(await a.until(`S.lib.items.some((i) => i.id === ${J(id)})`, 30000))) throw new Error("record did not arrive");
    await a.js(`refreshLib()`);
    await a.js(`window.__r = null; (async () => {
      const id = ${J(id)}, B = L.store.blobs, sleep = (ms) => new Promise((r) => setTimeout(r, ms));
      const T0 = performance.now(), tl = [], mark = (e, x) => tl.push({ t: +(performance.now() - T0).toFixed(1), e, ...x });
      const idx = S.list.findIndex((x) => x.id === id);
      if (idx < 0) return { err: "item not in the list" };
      // --- instrumentation (page side; the engine, the service worker and the player are the real ones)
      const undo = [];
      const wrap = (obj, name, fn) => { const o = obj[name]; obj[name] = fn(o); undo.push(() => { obj[name] = o; }); };
      const c0 = { ...RANGE.counters };
      wrap(RANGE, "send", (o) => (req) => { mark("want_range", { off: req.offset, len: req.length }); const ok = o(req); if (!ok) mark("want_range_unavailable", {}); return ok; });
      const seen = new Set();
      wrap(RANGE, "data", (o) => (a) => { if (!seen.has(a.offset)) { seen.add(a.offset); mark("range_data_first", { off: a.offset }); } return o(a); });
      wrap(RANGE, "failed", (o) => (a) => { mark("range_failed", { off: a.offset, reason: a.reason }); return o(a); });
      const rp = window.readPartial; window.readPartial = async function (s, token, start, end, port) {
        const t = performance.now(); mark("req", { start, end, n: end - start });
        try { const b = await rp.apply(this, arguments); mark("req_done", { start, end, got: b.length, ms: +(performance.now() - t).toFixed(1) }); return b; }
        catch (e) { mark("req_err", { start, end, err: String(e && e.message), ms: +(performance.now() - t).toFixed(1) }); throw e; }
      }; undo.push(() => { window.readPartial = rp; });
      wrap(DS, "streamPartial", (o) => async (it) => { mark("streamPartial_call", {}); const r = await o(it); mark("streamPartial_result", { url: !!r }); return r; });
      wrap(DS, "fetchOriginal", (o) => (it, cb) => o(it, (s, info) => { if (s === "fetching" && !tl.some((x) => x.e === "progress_first")) mark("progress_first", { done: info.done, total: info.total }); cb(s, info); }));
      wrap(B, "abortPart", (o) => (...x) => { mark("abortPart", { id: x[0] === id ? "this" : "other" }); return o(...x); });
      wrap(SYNC.engine, "input", (o) => (i, ...r) => { if (i && (i.in === "blob_write_failed" || i.in === "peer_down" || i.in === "want_original" || i.in === "focus_original" || i.in === "path")) mark("engine_in_" + i.in, { id: i.id === id ? "this" : i.id && "other" }); return o.call(SYNC.engine, i, ...r); });
      const meta0 = await B.meta(id, "original");
      // --- open the video in the viewer, as a person does
      const t0 = performance.now(); mark("open", { had: meta0 ? meta0.where : null, after_all_in: window.__allIn ? +(t0 - window.__allIn).toFixed(1) : null });
      openViewer(idx);
      const out = { tl };
      const bind = () => { const v = document.querySelector(".viewer .slide:nth-child(2) video[data-orig]"); if (!v || v.__ff) return v; v.__ff = 1;
        for (const ev of ["loadstart", "loadedmetadata", "loadeddata", "canplay", "playing", "error", "stalled", "waiting"]) v.addEventListener(ev, () => mark("video_" + ev, { rs: v.readyState, w: v.videoWidth, err: v.error && v.error.code })); return v; };
      let first = null;
      for (;;) {
        const v = bind();
        if (v && v.readyState >= 2 && v.videoWidth > 0) { first = { ms: performance.now() - t0, src: v.src.includes("/__orig/") ? "stream" : v.src.slice(0, 5) }; break; }
        if (performance.now() - t0 > ${LIMIT}) break;
        if (v && v.readyState >= 4 && v.videoWidth === 0 && tl.some((e) => e.e === "video_canplay" && performance.now() - T0 - e.t > 2000)) break; // sound only here
        await sleep(5);
      }
      const m1 = await B.meta(id, "original");
      out.first = first; out.got_at_first = m1 ? (m1.got || 0) : null; out.where_at_first = m1 ? m1.where : null;
      mark("first_frame", { ms: first && first.ms });
      // --- let the download finish (the transfer goes on after the viewer closes), then count
      document.querySelector("#v-back").click();
      if (${DURING}) {
        // All bytes in: the finish starts now. The next trial opens its video at once; this one's finish is timed on the side.
        for (let i = 0; i < 60000; i++) { const m = await B.meta(id, "original"); if (m && (m.where !== "part" || m.got >= ${TOTAL})) break; await sleep(5); }
        const tIn = performance.now(), F = (window.__fff = window.__fff || []), rec = { trial: ${k}, in_ms: null, stored_ms: null };
        F.push(rec);
        (async () => { for (;;) { const m = await B.meta(id, "original"); if (m && m.where !== "part") { rec.stored_ms = Math.round(performance.now() - tIn); const L2 = B.lastFinish; if (L2 && L2.k === id + "/original") rec.steps = { copied: L2.copied, checked: L2.checked, stored: L2.stored }; return; } await sleep(20); } })();
        mark("all_in", {}); window.__allIn = tIn;
      }
      for (let i = 0; i < ${NOFINISH || DURING ? 0 : 1200}; i++) { const m = await B.meta(id, "original"); if (m && m.where !== "part") break; await sleep(100); }
      out.stored = (await B.meta(id, "original") || {}).where;
      out.range = Object.fromEntries(Object.entries(RANGE.counters).map(([k, v]) => [k, v - c0[k]]));
      undo.reverse().forEach((f) => f());
      return out; })().then((r) => { window.__r = r; }, (e) => { window.__r = { err: String(e && e.stack || e) }; }); true`);
    if (!(await a.until(`window.__r !== null`, LIMIT + 400000, 250))) throw new Error("trial did not finish");
    const res = JSON.parse(await a.js(`JSON.stringify(window.__r)`));
    const f = res && res.first;
    // The player's own "ready to play" (a codec this browser cannot draw, HEVC without a GPU, still gets this far).
    const canplay = res && res.tl ? (res.tl.find((e) => e.e === "video_canplay") || {}).t : null;
    const rg = res && res.range;
    const opened = res && res.tl ? res.tl.find((e) => e.e === "open") : null;
    const since = (name) => { const e = res && res.tl ? res.tl.find((x) => x.e === name) : null; return e && opened ? +((e.t - opened.t) / 1000).toFixed(3) : null; };
    console.log("FFE " + J({ label: LABEL, trial: k, open_after_all_in_s: opened && opened.after_all_in != null ? +(opened.after_all_in / 1000).toFixed(3) : null, first_piece_s: since("progress_first"), stream_url_s: since("streamPartial_result"), total_mb: +(TOTAL / 1e6).toFixed(1), first_frame_s: f ? +(f.ms / 1000).toFixed(3) : null, canplay_s: canplay != null ? +(canplay / 1000).toFixed(3) : null, src: f && f.src, got_at_first_mb: res && res.got_at_first != null ? +(res.got_at_first / 1e6).toFixed(1) : null, where: res && res.where_at_first, stored: res && res.stored, range: rg ? { asked: rg.asked, asked_mb: +(rg.askedBytes / 1e6).toFixed(2), recv_mb: +(rg.recvBytes / 1e6).toFixed(2), failed: rg.failed, capped: rg.capped, dup_asked: rg.dupAsked, dup_mb: +(rg.dupBytes / 1e6).toFixed(2) } : null, err: res && res.err }));
    if (process.env.FF_TIMELINE && res && res.tl) for (const e of res.tl) console.log("FFT " + J({ trial: k, ...e }));
    if (!DURING) await wait(500);
  }
  if (DURING) {
    await a.until(`(window.__fff || []).every((r) => r.stored_ms !== null)`, 600000, 250);
    for (const r of JSON.parse(await a.js(`JSON.stringify(window.__fff || [])`))) console.log("FFF " + J({ label: LABEL, trial: r.trial, finish_s: r.stored_ms != null ? +(r.stored_ms / 1000).toFixed(2) : null, steps_ms: r.steps || null }));
    console.log("FFC " + J(await a.js(`({ finishes: SYNC.engine.counters.finishes, finishMs: SYNC.engine.counters.finishMs, checkMs: window.__checks })`)));
  }
  const errs = await a.js("JSON.stringify(window.__csp || [])");
  if (errs !== "[]" || a.errors.length) { console.error("page errors", errs, a.errors); code = 1; }
} catch (e) {
  console.error("FAIL", e && e.stack);
  code = 1;
} finally {
  await br.close();
  if (P) await P.stop();
  srv.close();
  await relay.stop();
  await rmrf(tmp);
}
process.exit(code);
