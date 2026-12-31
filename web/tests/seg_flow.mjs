// Large files in the browser with the segmented format (docs/FILE_FORMAT.md),
// in real headless Edge with the app as deployed (web/build.mjs, CSP from
// _headers, its service worker):
//
//  (in this order: after a page has built a 300–500 MB Blob from parts, headless
//  Edge left every <video> at readyState 0, blob: URLs too; not investigated)
//  1. a generated 500 MB file is added: sealed segment by segment from the
//     File into OPFS with its SHA-256 computed in the same pass (= the
//     reference computed here), verified streaming, read at random ranges;
//     the renderer's memory is sampled throughout (it must not hold the file)
//  2. a video (ffmpeg) plays through the service worker (`/__orig/<token>`,
//     Range requests answered from the covering segments) and seeks; the same
//     video decrypted whole (the old way) for comparison: time to first frame
//     and seek
//  3. the viewer uses the stream for a video
//  4. a file still arriving: `Blobs.partSource` at its edges (past the bytes
//     received, the last segment, a new generation, a damaged segment, the finished file); a `<video>` starts
//     playing through the service worker while the pieces are still being written slowly, and goes on after
//     the file is stored; a partial file made again, or with a damaged segment, ends the stream in an error
//     without quarantining anything
//  4d. the same through the viewer (A4): it opens a video that is still arriving (`DS.fetchOriginal` stood in for:
//     no peer here), the <video> plays from /__orig/ before the file is complete under a thin progress strip, goes
//     on with the same URL when the file is stored, closing releases the stream; a partial file made again ends
//     the early stream and the viewer plays the finished file once stored, showing no error
//  4e. range previews: a video whose `moov` is at the END, arriving slowly. The engine's
//     `want_range` is stood in for (`RANGE.send`; no peer here) by a server that answers from the sealed bytes:
//     the viewer's <video> plays before the file is complete from the front plus the tail range, the buffer is within
//     32 MiB per playback and is dropped when the file is stored / the viewer closes; a damaged range ends the stream
//     without quarantine; `range_failed` is the old behaviour (plays once stored); the limit, the duplicate
//     rule, the one retry of a lost range, and the other tab's route are checked on a synthetic stream
//
//   node web/tests/seg_flow.mjs [browser.exe] [--port 8921] [--mb 500] [--video-s 60]
// Results: printed and written to target/seg_flow.json.
import { spawn, spawnSync, execFileSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { startRelay } from "../../relay/test/dev.mjs";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const opt = (k, d) => { const i = argv.indexOf(k); return i >= 0 ? argv[i + 1] : d; };
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const PORT = +opt("--port", 8921);
const MB = +opt("--mb", 500);
const VIDEO_S = +opt("--video-s", 60);
const PW = "segment flow password";
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 500))); if (!ok) fails++; return ok; };
const R = { mb: MB };
// In the page, after `sleep` and `waitFor`. Playback moving on and a layer closing (history.back, then popstate)
// take the browser a moment, a long one on a loaded machine: wait for them, then judge. The times are logged.
const PAGE_WAITS = `
  /** Seconds the video moves on from here (waits for 0.5, at most 20 s) and how long that took. A looping clip wraps. */
  const playsOn = async (v) => {
    const c = v.currentTime, t = performance.now(), moved = () => (((v.currentTime - c) % v.duration) + v.duration) % v.duration;
    await waitFor(() => moved() > 0.5, 20000);
    return { s: moved(), ms: Math.round(performance.now() - t) };
  };
  const closeViewer = async () => {
    const t = performance.now();
    document.querySelector("#v-back").click();
    await waitFor(() => !document.querySelector(".viewer"), 20000);
    const ms = Math.round(performance.now() - t);
    await sleep(400);
    return ms;
  };
`;

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-seg-"));
const OUT = path.join(tmp, "dist");
const b = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${OUT}`, `--relay=ws://127.0.0.1:${PORT}`], { encoding: "utf8" });
if (b.status !== 0) { console.error(b.stderr); process.exit(1); }

// The video, served beside the app (the page fetches it as a user's file).
const VIDEO = path.join(OUT, "test-video.webm");
const MOOV_END = path.join(OUT, "test-moovend.mp4"); // an mp4 with `moov` at its end (tools/ff-video.mjs), 40 MB
let haveVideo = true;
try {
  execFileSync("ffmpeg", ["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=1280x720:rate=30", "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000", "-t", String(VIDEO_S),
    "-c:v", "libvpx", "-deadline", "realtime", "-cpu-used", "8", "-b:v", "8M", "-g", "30", "-c:a", "libopus", VIDEO]);
  execFileSync(process.execPath, [path.join(ROOT, "tools", "ff-video.mjs"), "--mb", "40", "--layout", "back", "--out", MOOV_END], { stdio: "ignore" });
} catch (e) { haveVideo = false; console.log("  (no ffmpeg: the video steps are skipped)"); }

/** Byte i of the generated large file (also built in the page). */
const GEN = `(i) => ((i * 2654435761) >>> 13) & 255 ^ (Math.floor(i / 65536) & 255)`;
const gen = eval(GEN);
function reference(bytes) {
  const h = crypto.createHash("sha256"), chunk = Buffer.alloc(1 << 20);
  for (let at = 0; at < bytes; at += chunk.length) {
    const n = Math.min(chunk.length, bytes - at);
    for (let j = 0; j < n; j++) chunk[j] = gen(at + j);
    h.update(n === chunk.length ? chunk : chunk.subarray(0, n));
  }
  return h.digest("base64");
}

/** Private memory of the browser's renderer processes of this profile (MB). */
function rendererMB(profile) {
  const dir = profile.replace(/'/g, "''");
  const ps = `(Get-CimInstance Win32_Process -Filter "Name='msedge.exe'" | Where-Object { $_.CommandLine -and $_.CommandLine.Contains('${dir}') -and $_.CommandLine.Contains('--type=renderer') } | ForEach-Object { (Get-Process -Id $_.ProcessId -ErrorAction SilentlyContinue).PrivateMemorySize64 } | Measure-Object -Sum).Sum`;
  try { return Math.round(Number(execFileSync("powershell", ["-NoProfile", "-NonInteractive", "-Command", ps], { encoding: "utf8", windowsHide: true }).trim()) / 1e6); } catch (_) { return -1; }
}
/** Sample `rendererMB` every 250 ms while `fn` runs: {result, base, peak}. */
async function sampled(profile, fn) {
  const base = rendererMB(profile);
  let peak = base, stop = false;
  const loop = (async () => { while (!stop) { const m = rendererMB(profile); if (m > peak) peak = m; await wait(250); } })();
  try { return { result: await fn(), base, peak }; } finally { stop = true; await loop; }
}

// The relay only for the app to find (no peers here); without relay/node_modules the app runs offline.
const relay = fs.existsSync(path.join(ROOT, "relay", "node_modules")) ? await startRelay({ port: PORT }) : null;
const srv = await serveDist(OUT);
const profile = fs.mkdtempSync(path.join(tmp, "profile-"));
const br = await browser({ exe: EXE, profile, base: srv.base });
try {
  const a = await br.tab();
  await a.go("/");
  check(await a.until(`!!document.querySelector("#w-create")`), "first screen");
  await a.js(`document.querySelector("#w-create").click()`);
  await a.js(`document.querySelector("#lib-name").value = "큰 파일"; document.querySelector("#pw").value = ${JSON.stringify(PW)}; document.querySelector("#pw2").value = ${JSON.stringify(PW)}; document.querySelector("#lb").click()`);
  check(await a.until(`!!document.querySelector("#fab")`, 60000), "library created");
  check(await a.until(`!!navigator.serviceWorker.controller`, 30000), "the service worker controls the page");

  // ---------------------------------------------------------------- 0. Web Crypto throughput per segment size
  console.log("0: Web Crypto throughput per segment size (64 MiB in memory)");
  R.webcrypto = await a.js(`(async () => {
    const n = 64 * 1048576, data = new Uint8Array(n); for (let i = 0; i < n; i++) data[i] = (i * 2654435761) >>> 13;
    const fk = HCrypto.newFileKey(), out = [];
    for (const log of [12, 14, 16, 18, 20]) {
      const parts = [];
      let t = performance.now();
      await HCrypto.sealFileTo(fk, "benchid", "original", data, async (u) => { parts.push(u); }, { h: { segLog: log, salt: HCrypto.random(16), prefix: HCrypto.random(7) } });
      const seal = performance.now() - t;
      let len = 0; for (const p of parts) len += p.length;
      const sealed = new Uint8Array(len); let at = 0; for (const p of parts) { sealed.set(p, at); at += p.length; }
      t = performance.now();
      const r = await HCrypto.openFileReader(fk, "benchid", "original", sealed);
      await r.verify();
      const open = performance.now() - t;
      t = performance.now();
      for (let k = 0; k < 200; k++) await r.readRange(Math.floor(Math.random() * (n - 65536)), 65536);
      const seek = (performance.now() - t) / 200;
      out.push({ seg_kib: 2 ** (log - 10), seal_mb_s: Math.round(n / 1e6 / (seal / 1000)), open_mb_s: Math.round(n / 1e6 / (open / 1000)), read_64k_ms: +seek.toFixed(3) });
    }
    // The legacy format: one AES-GCM call over the whole file.
    const key = await HCrypto.aesKey(HCrypto.random(32));
    let t = performance.now(); const one = await HCrypto.seal(key, "x", data); const seal = performance.now() - t;
    t = performance.now(); await HCrypto.open(key, "x", one); const open = performance.now() - t;
    out.push({ seg_kib: "whole file (legacy)", seal_mb_s: Math.round(n / 1e6 / (seal / 1000)), open_mb_s: Math.round(n / 1e6 / (open / 1000)), read_64k_ms: +open.toFixed(1) });
    return out; })()`);
  console.log(R.webcrypto);
  check(Array.isArray(R.webcrypto) && R.webcrypto.length === 6, "Web Crypto measured");


  // ---------------------------------------------------------------- 4a. partSource at its edges (a file still arriving)
  console.log("4a: Blobs.partSource at its edges");
  const pu = await a.js(`(async () => {
    const B = L.store.blobs, id = "partunit", kind = "original", out = {};
    const fk = HCrypto.newFileKey();
    const plain = new Uint8Array(300000); for (let i = 0; i < plain.length; i++) plain[i] = ((i * 2654435761) >>> 13) & 255;
    const sealed = await HCrypto.sealFile(fk, id, kind, plain);
    const total = sealed.length, T = 65536 + 16;
    const put = (from, to, buf = sealed) => B.appendPart(id, kind, from, buf.slice(from, to), total);
    const code = async (fn) => { try { await fn(); return "ok"; } catch (e) { return e.notYet ? "notYet" : e.changed ? "changed" : e.complete ? "complete" : e.notAuthentic ? "notAuthentic" : "error: " + e.message; } };
    const same = (x, from, n) => { for (let i = 0; i < n; i++) if (x[i] !== plain[from + i]) return false; return x.length === n; };
    out.nullWithoutPart = (await B.partSource(id, kind)) === null;
    await B.appendPart(id, kind, 0, sealed.slice(0, 10), 0);
    out.nullWithoutTotal = (await B.partSource(id, kind)) === null; // pieces from before the total was recorded
    await B.abortPart(id, kind);
    await put(0, 100000); // the header, segment 0 and a piece of segment 1
    const src = await B.partSource(id, kind);
    out.size = src && src.size === total && typeof src.generation === "string";
    const r = await HCrypto.openFileReader(fk, id, kind, src);
    out.len = r.len === plain.length;
    out.inside = same(await r.readRange(1000, 5000), 1000, 5000);
    out.insideSeg0End = same(await r.readRange(65000, 536), 65000, 536);
    out.pastReceived = await code(() => r.readRange(70000, 10));            // segment 1 is not whole yet
    out.rawPast = await code(() => src.read(99990, 20));                      // raw read across the received end
    out.rawInside = (await src.read(0, 33)).length === 33;
    out.stateMid = await src.state();
    await put(100000, total - 1);
    out.lastNotWhole = await code(() => r.readRange(262144 + 10, 10));        // the last segment needs all total bytes
    out.beforeLastOk = same(await r.readRange(196608 + 10, 100), 196608 + 10, 100);
    await put(total - 1, total);
    out.lastReadable = same(await r.readRange(262144, plain.length - 262144), 262144, plain.length - 262144); // all here, not stored yet
    out.stateFull = await src.state();
    // The download is checked and stored: the source says so, and the stored file reads.
    out.finishVerdict = await B.finishPart(id, kind, total, null);
    out.afterFinish = await code(() => src.read(0, 33));
    out.stateDone = await src.state();
    const held = await HCrypto.openFileReader(fk, id, kind, await B.source(id, kind));
    out.heldReads = same(await held.readRange(262144, 100), 262144, 100);
    await B.remove(id, kind);
    // A new generation: the record made again.
    await put(0, 70000);
    const old = await B.partSource(id, kind);
    await B.abortPart(id, kind);
    out.goneOld = await code(() => old.read(0, 33));
    await put(0, 70000);
    const fresh = await B.partSource(id, kind);
    out.newGeneration = fresh.generation !== old.generation;
    out.changedOld = await code(() => old.read(0, 33));
    out.stateOld = await old.state();
    out.freshOk = (await fresh.read(0, 33)).length === 33;
    // Another total makes it another generation too.
    await B.appendPart(id, kind, 70000, sealed.slice(70000, 71000), total + 5);
    out.otherTotal = await code(() => fresh.read(0, 33));
    await B.abortPart(id, kind);
    // A damaged segment (2): the segments before it read, it does not, and nothing is quarantined or dropped.
    const bad = sealed.slice(); bad[33 + 2 * T + 100] ^= 1;
    await put(0, total, bad);
    const src3 = await B.partSource(id, kind), r3 = await HCrypto.openFileReader(fk, id, kind, src3);
    out.badBefore = same(await r3.readRange(65536 + 5, 100), 65536 + 5, 100);
    out.badSeg = await code(() => r3.readRange(2 * 65536 + 10, 10));
    out.badAcross = await code(() => r3.readRange(2 * 65536 - 10, 30));
    out.quarantined = (await B.quarantined()).length;
    out.stillPartial = ((await B.meta(id, kind)) || {}).where;
    out.brokenSet = SYNC.broken.size;
    await B.abortPart(id, kind);
    out.cleaned = !(await B.meta(id, kind));
    return out; })()`);
  console.log("   ", JSON.stringify(pu));
  check(pu && pu.nullWithoutPart && pu.nullWithoutTotal, "no source without a partial file or without its total", pu);
  check(pu && pu.size && pu.len, "size = the sealed total, a generation, the reader opens on the front", pu);
  check(pu && pu.inside && pu.insideSeg0End && pu.rawInside, "reads inside the received front match the plaintext", pu);
  check(pu && pu.pastReceived === "notYet" && pu.rawPast === "notYet", "a read past the received bytes is NotYet", pu);
  check(pu && pu.stateMid && pu.stateMid.got === 100000 && !pu.stateMid.complete && !pu.stateMid.changed, "state() reports what is here", pu);
  check(pu && pu.lastNotWhole === "notYet" && pu.beforeLastOk && pu.lastReadable, "the last segment reads only once all total bytes are in", pu);
  check(pu && pu.finishVerdict === "unknown" && pu.afterFinish === "complete" && pu.stateDone.complete && pu.heldReads, "after finishPart the source says complete and the stored file reads", pu);
  check(pu && pu.goneOld === "changed" && pu.newGeneration && pu.changedOld === "changed" && pu.stateOld.changed && pu.freshOk, "a partial file made again is another generation: the old source fails", pu);
  check(pu && pu.otherTotal === "changed", "another total is another generation", pu);
  check(pu && pu.badBefore && pu.badSeg === "notAuthentic" && pu.badAcross === "notAuthentic" && pu.quarantined === 0 && pu.stillPartial === "part" && pu.brokenSet === 0 && pu.cleaned, "a damaged segment: before it reads, it never returns bytes, nothing quarantined", pu);

  // ---------------------------------------------------------------- 2. a video through the service worker
  if (haveVideo) {
    console.log(`2: a ${VIDEO_S} s video (${(fs.statSync(VIDEO).size / 1e6).toFixed(1)} MB)`);
    const vid = await a.js(`(async () => { const b = await (await fetch("/test-video.webm")).blob(); const id = await addLocalFile(new File([b], "clip.webm", { type: "video/webm" }), {}, null); await refreshLib(); return id; })()`);
    check(typeof vid === "string", "video added");
    const play = (how) => a.js(`(async () => {
      const it = itemById(${JSON.stringify(vid)});
      const t0 = performance.now();
      let src;
      let release = () => {};
      if (${JSON.stringify(how)} === "stream") { const st = await originalStreamURL(it); src = st && st.url; if (st) release = st.done; }
      else src = URL.createObjectURL(await originalBlob(it));
      const v = document.createElement("video"); v.muted = true; v.preload = "auto"; document.body.appendChild(v);
      const ev = (name) => new Promise((res, rej) => { v.addEventListener(name, res, { once: true }); v.addEventListener("error", () => rej(new Error("video error " + (v.error && v.error.code))), { once: true }); setTimeout(() => rej(new Error("timeout " + name + " ready " + v.readyState + " net " + v.networkState + " err " + (v.error && v.error.message) + " buffered " + v.buffered.length)), 30000); });
      v.src = src;
      await ev("loadeddata");
      const first = performance.now() - t0;
      const t1 = performance.now(); v.currentTime = ${Math.floor(VIDEO_S * 0.75)}; await ev("seeked");
      const seek = performance.now() - t1;
      const r = { src: src.startsWith("/__orig/") ? "stream" : src.startsWith("blob:") ? "blob" : src, first, seek, at: v.currentTime, duration: v.duration, w: v.videoWidth };
      v.remove(); if (src.startsWith("blob:")) URL.revokeObjectURL(src); release();
      return r; })()`);
    const s1 = await sampled(profile, () => play("stream"));
    const s = s1.result;
    check(s && s.src === "stream" && s.w === 1280 && Math.abs(s.duration - VIDEO_S) < 1 && Math.abs(s.at - Math.floor(VIDEO_S * 0.75)) < 0.6, "plays through the service worker and seeks", s);
    const w1 = await sampled(profile, () => play("whole"));
    const w = w1.result;
    check(w && w.src === "blob" && w.w === 1280, "decrypted whole (the old way) also plays", w);
    R.video = { mb: fs.statSync(VIDEO).size / 1e6, stream: { ...s, renderer_peak_over_base: s1.peak - s1.base }, whole: { ...w, renderer_peak_over_base: w1.peak - w1.base } };
    console.log("   ", JSON.stringify(R.video));

    // ---------------------------------------------------------------- 3. the viewer
    console.log("3: the viewer streams a video");
    const vi = await a.js(`(() => { if (typeof render === "function") render(); const i = S.list.findIndex((x) => x.id === ${JSON.stringify(vid)}); openViewer(i); return { i, n: S.list.length }; })()`);
    console.log("    viewer at", JSON.stringify(vi));
    check(await a.until(`(() => { const v = document.querySelector(".viewer video[data-orig]"); return v && v.src.includes("/__orig/") && v.readyState >= 2; })()`, 30000), "the viewer's <video> plays from /__orig/");
    await a.js(`document.querySelector("#v-back").click()`);
    await wait(500);

    // ---------------------------------------------------------------- 4b. a video starts while its pieces are still being written
    // (These scenes write a whole video piece by piece, every piece a durable transaction, inside one page script: `long`,
    // not `js`. With other tests flushing the same drive one of them ran past the 60 s a single call gets.)
    console.log("4b: <video> plays through the service worker while the file is still arriving");
    await a.js(`window.__part = {
      take: async (id) => { const B = L.store.blobs, m = await B.meta(id, "original"); const b = await B.readRange(id, "original", 0, m.size); await B.remove(id, "original"); return b; },
    }; true`);
    const live = await a.long(`(async () => {
      const id = ${JSON.stringify(vid)}, B = L.store.blobs, it = itemById(id);
      const sealed = await __part.take(id), total = sealed.length, STEP = 131072;
      const n = Math.ceil(total / STEP), delay = Math.max(8, Math.min(80, 8000 / n));
      let at = 0;
      const put = async (upto) => { while (at < upto && at < total) { const e = Math.min(total, at + STEP); await B.appendPart(id, "original", at, sealed.slice(at, e), total); at = e; } };
      await put(524288);
      const t0 = performance.now();
      const writer = (async () => { while (at < total) { await put(at + STEP); await new Promise((r) => setTimeout(r, delay)); } return performance.now() - t0; })();
      const info = await originalPartial(it);
      const st = await originalStreamURL(it);
      if (!st) return { err: "no stream URL for a partial original", info };
      const v = document.createElement("video"); v.muted = true; v.preload = "auto"; document.body.appendChild(v);
      const ev = (name) => new Promise((res, rej) => { v.addEventListener(name, res, { once: true }); v.addEventListener("error", () => rej(new Error("video error " + (v.error && v.error.code))), { once: true }); setTimeout(() => rej(new Error("timeout " + name + " ready " + v.readyState + " net " + v.networkState + " got " + at + "/" + total)), 40000); });
      v.src = st.url;
      await ev("loadeddata");
      const first = performance.now() - t0, gotAtFirst = at;
      await v.play();
      const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
      const waitFor = async (fn, ms) => { const t = performance.now(); while (!fn() && performance.now() - t < ms) await sleep(50); };
      ${PAGE_WAITS}
      const moved = await playsOn(v), advanced = moved.s, gotWhilePlaying = at;
      const writeMs = await writer;
      const verdict = await B.finishPart(id, "original", total, null);
      const head = await fetch(st.url, { headers: { Range: "bytes=0-99" } });
      const headBytes = new Uint8Array(await head.arrayBuffer());
      v.currentTime = Math.floor(v.duration * 0.75); await ev("seeked");
      const r = { partial: st.partial, info, total, first, gotAtFirst, advanced, playMs: moved.ms, gotWhilePlaying, writeMs, verdict, headStatus: head.status, headLen: headBytes.length, headRange: head.headers.get("Content-Range"), seekAt: v.currentTime, duration: v.duration, w: v.videoWidth, err: v.error && v.error.code };
      v.remove(); st.done();
      return r; })()`);
    console.log("   ", JSON.stringify(live));
    check(live && !live.err && live.partial === true && live.info && live.info.total === live.total, "a partial original gets a stream URL (partial: true) and originalPartial() knows its total", live);
    check(live && live.gotAtFirst < live.total && live.gotWhilePlaying < live.total && live.w === 1280, "the first frame shows before the file is complete", live);
    check(live && live.advanced > 0.5, "it plays on while the rest is still arriving", live);
    check(live && live.verdict === "unknown" && live.headStatus === 206 && live.headLen === 100 && /^bytes 0-99\/\d+$/.test(live.headRange || "") && Math.abs(live.seekAt - Math.floor(live.duration * 0.75)) < 0.6, "after the file is stored the same URL answers from it (206) and seeks", live);
    R.partial = live;

    // ---------------------------------------------------------------- 4d. the same through the viewer
    // No peer here: `DS.fetchOriginal` is replaced by a stand-in that says "fetching {done, total}" as the
    // test writes the pieces (the real one reports the engine's transfers) and resolves when the file is stored.
    console.log("4d: the viewer opens a video that is still arriving: plays early, goes on when it is stored");
    const viewerSetup = `
      const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
      const waitFor = async (fn, ms = 30000) => { const t = performance.now(); for (;;) { const x = fn(); if (x) return x; if (performance.now() - t > ms) return null; await sleep(50); } };
      const B = L.store.blobs, id = ${JSON.stringify(vid)};
      const sealed = await __part.take(id), total = sealed.length, STEP = 131072;
      let at = 0;
      const put = async (upto) => { while (at < upto && at < total) { const e = Math.min(total, at + STEP); await B.appendPart(id, "original", at, sealed.slice(at, e), total); at = e; } };
      const reput = async (upto) => { at = 0; await put(upto); };
      await put(524288);
      const origFetch = DS.fetchOriginal;
      let fin = () => {}, on = () => {};
      DS.fetchOriginal = (it, cb) => { on = cb; const p = new Promise((r) => { fin = r; }); p.cancel = () => {}; cb("fetching", { done: at, total }); return p; };
      openViewer(S.list.findIndex((x) => x.id === id));
      const video = await waitFor(() => document.querySelector(".viewer video[data-orig]"));
      ${PAGE_WAITS}
    `;
    const vd1 = await a.long(`(async () => { ${viewerSetup}
      const out = { total };
      const n = Math.ceil(total / STEP), delay = Math.max(8, Math.min(80, 8000 / n));
      const writer = (async () => { while (at < total) { await put(at + STEP); on("fetching", { done: at, total }); await sleep(delay); } })();
      const ok = await waitFor(() => video.src.includes("/__orig/") && video.readyState >= 2);
      out.early = !!ok; out.gotAtFirst = at; out.src0 = video.src; out.strip = !!document.querySelector(".vstate.strip");
      await writer;
      out.verdict = await B.finishPart(id, "original", total, null);
      fin(true);
      await sleep(600);
      out.sameSrc = video.src === out.src0; out.barGone = !document.querySelector(".vstate"); out.err = video.error && video.error.code;
      video.muted = true; await video.play(); const on1 = await playsOn(video);
      out.advanced = on1.s; out.playMs = on1.ms; out.w = video.videoWidth;
      const tok = out.src0.split("/").pop();
      out.tokenBefore = ORIG_STREAMS.has(tok);
      out.closeMs = await closeViewer();
      out.tokenAfter = ORIG_STREAMS.has(tok);
      DS.fetchOriginal = origFetch;
      return out; })()`);
    console.log("   ", JSON.stringify(vd1));
    check(vd1 && vd1.early && vd1.gotAtFirst < vd1.total && vd1.w === 1280, "the viewer's <video> plays from /__orig/ before the file is complete", vd1);
    check(vd1 && vd1.strip, "the progress is a thin strip over the video while it plays early", vd1);
    check(vd1 && vd1.verdict === "unknown" && vd1.sameSrc && vd1.barGone && !vd1.err && vd1.advanced > 0.5, "after the file is stored the video goes on with the same URL (no restart, no error)", vd1);
    check(vd1 && vd1.tokenBefore === true && vd1.tokenAfter === false, "closing the viewer releases the stream", vd1);
    R.viewerEarly = vd1;

    // A partial file made again while a request waits: the <video> errors, the viewer goes back to waiting
    // for the whole file (no error shown) and plays it once stored.
    const vd2 = await a.long(`(async () => { ${viewerSetup}
      const out = { total };
      out.early = !!(await waitFor(() => video.src.includes("/__orig/") && video.readyState >= 2));
      out.src0 = video.src;
      video.muted = true; video.pause(); video.currentTime = video.duration * 0.9; // past the front: the request waits
      await sleep(1500);
      await B.abortPart(id, "original"); await reput(524288); // another generation
      out.fellBack = !!(await waitFor(() => !video.hasAttribute("src"), 15000));
      out.barKept = !!document.querySelector(".vstate") && !document.querySelector(".vstate.strip");
      out.tokenGone = !ORIG_STREAMS.has(out.src0.split("/").pop());
      await put(total);
      out.verdict = await B.finishPart(id, "original", total, null);
      fin(true);
      out.replayed = !!(await waitFor(() => video.src.includes("/__orig/") && video.src !== out.src0 && video.readyState >= 2));
      out.w = video.videoWidth; out.err = video.error && video.error.code;
      out.notice = !!document.querySelector(".toast.err, .toast .err");
      await closeViewer();
      DS.fetchOriginal = origFetch;
      return out; })()`);
    console.log("   ", JSON.stringify(vd2));
    check(vd2 && vd2.early && vd2.fellBack && vd2.tokenGone && vd2.barKept, "a partial file made again: the early stream ends, the viewer waits for the whole file again", vd2);
    check(vd2 && vd2.verdict === "unknown" && vd2.replayed && vd2.w === 1280 && !vd2.err && !vd2.notice, "once stored the video plays from the finished file, no error shown", vd2);
    R.viewerFallback = vd2;

    // ---------------------------------------------------------------- 4e. range previews: a `moov`-at-the-end video
    // The same as 4d with an mp4 whose `moov` box is the last thing in the file. The pieces are written at ~9 MB/s, in
    // order; the player asks for the end first. `RANGE.send` (the call that reaches the sync engine's `want_range`) is
    // replaced by a stand-in that answers from the sealed bytes, as `range_data` actions (64 KiB chunks) or `range_failed`.
    console.log("4e: range previews: a video with `moov` at the end plays before it is all here");
    // With a preview: without one the grid makes it from the stored original the next time no viewer is over it
    // (5h-video.js), and that stream of this record, open between two scenes below, counted as one the viewer left.
    const endId = await a.js(`(async () => { const b = await (await fetch("/test-moovend.mp4")).blob(); const c = new OffscreenCanvas(32, 18); c.getContext("2d").fillRect(0, 0, 32, 18);
      const id = await addLocalFile(new File([b], "end.mp4", { type: "video/mp4" }), {}, { thumb: await c.convertToBlob({ type: "image/jpeg" }), width: 1280, height: 720, palette: [] }); await refreshLib(); return id; })()`);
    check(typeof endId === "string", "the moov-at-end mp4 added");
    const rangeSetup = (mode, held = false) => `
      const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
      const waitFor = async (fn, ms = 30000) => { const t = performance.now(); for (;;) { const x = fn(); if (x) return x; if (performance.now() - t > ms) return null; await sleep(50); } };
      const B = L.store.blobs, id = ${JSON.stringify(endId)}, T = 65536 + 16;
      const sealed = await __part.take(id), total = sealed.length, STEP = 262144;
      let at = 0, mode = ${JSON.stringify(mode)}, held = ${held}, stopAt = total; // (the writer waits at stopAt)
      const put = async (upto) => { while (at < upto && at < total) { const e = Math.min(total, at + STEP); await B.appendPart(id, "original", at, sealed.slice(at, e), total); at = e; } };
      await put(524288);
      const origFetch = DS.fetchOriginal, origSend = RANGE.send;
      let fin = () => {}, on = () => {};
      DS.fetchOriginal = (it, cb) => { on = cb; const p = new Promise((r) => { fin = r; }); p.cancel = () => {}; cb("fetching", { done: at, total }); return p; };
      const sends = [];
      RANGE.send = (req) => {
        sends.push(req);
        (async () => {
          await sleep(30);
          if (mode === "fail") { RANGE.failed({ id: req.id, kind: req.kind, offset: req.offset, reason: "no_direct" }); return; }
          const end = Math.min(req.offset + req.length, total);
          for (let o = req.offset; o < end; o += 65536) {
            let d = sealed.slice(o, Math.min(o + 65536, end));
            if (mode === "damage") d[d.length >> 1] ^= 1;
            RANGE.data({ id: req.id, kind: req.kind, offset: o, total, data: d });
            await sleep(2);
          }
        })();
        return true;
      };
      const c0 = { ...RANGE.counters };
      const writer = async () => { while (at < total) { if (!held && at < stopAt) { await put(at + STEP); on("fetching", { done: at, total }); } await sleep(30); } };
      const stored = async () => {
        const v = await B.finishPart(id, "original", total, null);
        syncNoteUi({ note: "blob_ready", id, kind: "original" }); // what the engine reports
        fin(true);
        return v;
      };
      const restore = () => { RANGE.send = origSend; DS.fetchOriginal = origFetch; };
      openViewer(S.list.findIndex((x) => x.id === id));
      const video = await waitFor(() => document.querySelector(".viewer video[data-orig]"));
      ${PAGE_WAITS}
      const delta = () => Object.fromEntries(Object.entries(RANGE.counters).map(([k, v]) => [k, v - c0[k]]));
    `;
    // (1) the range arrives: the first frame shows before the file is complete; after it is stored the video goes on
    const re1 = await a.long(`(async () => { ${rangeSetup("serve")}
      const out = { total };
      stopAt = 8 * 1048576; // the download stops here until playback has moved: it did so on what had arrived, however long it took
      const wr = writer();
      out.early = !!(await waitFor(() => video.src.includes("/__orig/") && video.readyState >= 2 && video.videoWidth > 0));
      out.gotAtFirst = at; out.w = video.videoWidth; out.src0 = video.src; out.sendsAtFirst = sends.length;
      out.liveAtFirst = RANGE.live();
      out.offsetsOk = sends.every((r) => (r.offset - 33) % T === 0 && r.length <= 2 * 1048576 && (r.length % T === 0 || r.offset + r.length === total) && r.kind === "original" && r.id === id);
      out.farFromFront = sends.every((r) => r.offset > 4 * 1048576 + 524288);
      video.muted = true; video.loop = true; await video.play(); const on1 = await playsOn(video); out.advanced = on1.s; out.playMs = on1.ms; out.gotAtPlay = at;
      stopAt = total;
      await wr;
      out.verdict = await stored();
      await sleep(700);
      out.liveAfterStored = RANGE.live();
      out.sameSrc = video.src === out.src0; out.err = video.error && video.error.code; out.barGone = !document.querySelector(".vstate");
      const on2 = await playsOn(video); out.advancedAfter = on2.s; out.playAfterMs = on2.ms;
      const tok = out.src0.split("/").pop();
      out.tokenBefore = ORIG_STREAMS.has(tok);
      out.closeMs = await closeViewer();
      out.tokenAfter = ORIG_STREAMS.has(tok);
      out.d = delta(); out.sendOffsets = sends.length;
      restore();
      return out; })()`);
    console.log("   ", JSON.stringify(re1));
    check(re1 && re1.early && re1.gotAtFirst < re1.total && re1.w === 1280, "the first frame shows before the file is complete (the end came as a range)", re1);
    check(re1 && re1.sendsAtFirst >= 1 && re1.offsetsOk && re1.farFromFront, "ranges asked: whole segments from a segment boundary, ≤ 2 MiB each, far from the front", re1);
    check(re1 && re1.liveAtFirst > 0 && re1.d.askedBytes <= 32 * 1048576 && re1.d.recvBytes <= re1.d.askedBytes && re1.d.dupAsked === 0, "the buffer holds the range and stays within 32 MiB per playback; nothing is asked twice", re1);
    check(re1 && re1.advanced > 0.5 && re1.gotAtPlay < re1.total && re1.verdict === "unknown" && re1.sameSrc && !re1.err && re1.advancedAfter > 0.5 && re1.barGone, "once stored the same URL goes on without a restart or an error", re1);
    check(re1 && re1.liveAfterStored === 0 && re1.d.dupBytes > 0 && re1.d.dupBytes <= re1.d.recvBytes && re1.d.released >= 1, "the buffer is dropped when the download is stored; the bytes sent twice are counted", re1);
    check(re1 && re1.tokenBefore === true && re1.tokenAfter === false, "closing the viewer releases the stream", re1);
    R.rangeEarly = re1;

    // (2) a damaged range: the stream ends in an error, nothing is quarantined, the viewer plays the finished file once stored
    const re2 = await a.long(`(async () => { ${rangeSetup("damage")}
      const out = { total };
      const wr = writer();
      out.started = !!(await waitFor(() => RANGE.counters.asked > c0.asked)); // the early stream asked for its range (then it fails within a few ms)
      out.fellBack = !!(await waitFor(() => !video.hasAttribute("src"), 20000));
      out.tokenGone = !ORIG_STREAMS.size || ![...ORIG_STREAMS.values()].some((x) => x.rec === id);
      out.liveAfterError = RANGE.live();
      out.quarantined = (await B.quarantined()).length; out.broken = SYNC.broken.size; out.stillPart = ((await B.meta(id, "original")) || {}).where;
      out.barKept = !!document.querySelector(".vstate") && !document.querySelector(".vstate.strip");
      await wr;
      out.verdict = await stored();
      out.replayed = !!(await waitFor(() => video.src.includes("/__orig/") && video.readyState >= 2 && video.videoWidth > 0));
      out.w = video.videoWidth; out.err = video.error && video.error.code;
      out.notice = !!document.querySelector(".toast.err, .toast .err");
      out.d = delta();
      await closeViewer();
      restore();
      return out; })()`);
    console.log("   ", JSON.stringify(re2));
    check(re2 && re2.started && re2.fellBack && re2.tokenGone && re2.liveAfterError === 0 && re2.barKept && re2.d.bad >= 1, "a damaged range ends the early stream in an error (no unchecked byte reached the player), the buffer is dropped", re2);
    check(re2 && re2.quarantined === 0 && re2.broken === 0 && re2.stillPart === "part", "nothing is quarantined or put aside for a damaged range", re2);
    check(re2 && re2.verdict === "unknown" && re2.replayed && re2.w === 1280 && !re2.err && !re2.notice, "once stored the video plays from the finished file, no error shown", re2);

    // (3) range_failed: as before the change: the video plays once the file is stored, a failed range is not asked again
    const re3 = await a.long(`(async () => { ${rangeSetup("fail", true)}
      const out = { total };
      const wr = writer();
      await sleep(4000);
      out.firstFrameWhileHeld = video.readyState >= 2 && video.videoWidth > 0;
      out.asked = sends.length; out.distinct = new Set(sends.map((r) => r.offset)).size;
      await sleep(2500);
      out.askedLater = sends.length;
      out.d = delta();
      held = false;
      await wr;
      out.gotAtEnd = at;
      out.verdict = await stored();
      out.played = !!(await waitFor(() => video.src.includes("/__orig/") && video.readyState >= 2 && video.videoWidth > 0));
      out.w = video.videoWidth; out.err = video.error && video.error.code;
      out.live = RANGE.live();
      await closeViewer();
      restore();
      return out; })()`);
    console.log("   ", JSON.stringify(re3));
    check(re3 && re3.firstFrameWhileHeld === false && re3.asked >= 1 && re3.distinct === re3.asked && re3.askedLater === re3.asked, "range_failed: no first frame from the end; the failed range is not asked again", re3);
    check(re3 && re3.verdict === "unknown" && re3.played && re3.w === 1280 && !re3.err && re3.live === 0 && re3.d.failed >= 1, "range_failed: the video plays once the whole file is stored (as without ranges)", re3);

    // (4) the limit, duplicates, the one retry of a lost range, a stalled range, a position near the front: on a synthetic stream
    const re4 = await a.js(`(async () => {
      const n = 3000, total = 33 + n * 65552, id = "rangeunit", T = 65552, MAX = 32 * 1048576;
      const rb = new RangeBuf(id, "original", total);
      const s = { rec: id, r: { geometry: { segLog: 16, n, plain: n * 65536 } }, range: rb };
      ORIG_STREAMS.set("rangeunit", s);
      const origSend = RANGE.send, sent = [];
      let ok = true;
      RANGE.send = (req) => { sent.push(req); return ok; };
      const c0 = { ...RANGE.counters }, out = {};
      try {
        rangeWant(s, 10, 0);                                   // near the front: waited for
        out.near = sent.length;
        const at = (k) => (k + 2) * 31 * 65536;                // the k-th range's first plaintext byte (31 segments each; the first is 6 MB from the front)
        rangeWant(s, at(1), 0); rangeWant(s, at(1) + 5, 0);    // asked once
        out.once = sent.length;
        for (let k = 2; k <= 40; k++) rangeWant(s, at(k), 0);
        out.sentTotal = sent.length;
        out.sentBytes = sent.reduce((x, r) => x + r.length, 0);
        out.each = sent.every((r) => r.length <= 2 * 1048576 && (r.offset - 33) % T === 0 && r.length % T === 0);
        out.requested = rb.requested; out.capped = RANGE.counters.capped - c0.capped;
        out.dupAsked = RANGE.counters.dupAsked - c0.dupAsked;
        // the lost range is asked once more, a second loss is final
        const a0 = sent[0].offset;
        RANGE.failed({ id, kind: "original", offset: a0, reason: "lost" });
        const before = sent.length;
        rb.requested = 0; rb.capped = false;                    // (the limit is not what this step looks at)
        rangeWant(s, at(1), 0);
        out.retried = sent.length - before;
        RANGE.failed({ id, kind: "original", offset: a0, reason: "lost" });
        rangeWant(s, at(1), 0);
        out.retriedTwice = sent.length - before;
        out.dupAsked2 = RANGE.counters.dupAsked - c0.dupAsked;
        // another reason is final at once
        const b0 = sent[1].offset;
        RANGE.failed({ id, kind: "original", offset: b0, reason: "refused" });
        const before2 = sent.length;
        rangeWant(s, at(2), 0);
        out.noRetry = sent.length - before2;
        // a range without a byte for too long is given up
        const f = rb.flights.find((x) => x.state === "flight");
        // (behind the download's queued chunks the first byte of a range can take longer than that on a slow device: while the
        // download's front still moves the range is waited for)
        f.at = Date.now() - 20000; rb.gotAt = Date.now(); rb.expire(Date.now());
        out.waitedWhileMoving = f.state === "flight";
        rb.gotAt = Date.now() - 20000; rb.expire(Date.now());
        out.expired = f.state === "failed" && f.reason === "stall";
        // chunks: in order, a gap fails the range, a total that is not the file's is ignored
        const c = rb.flights.find((x) => x.state === "flight");
        const chunk = (o, l, t = total) => rb.chunk({ id, kind: "original", offset: o, total: t, data: new Uint8Array(l) });
        out.wrongTotal = chunk(c.a, 10, total + 1) === false;
        out.inOrder = chunk(c.a, 65536) === true && c.next === c.a + 65536;
        out.gap = chunk(c.a + 70000, 100) === true && c.state === "failed" && c.reason === "gap";
        out.bytesHeld = rb.bytes;
        rangeRelease(s, 0);
        out.liveReleased = rb.bytes === 0 && rb.released && RANGE.counters.released - c0.released === 1;
        rangeRelease(s, 0);
        out.releasedOnce = RANGE.counters.released - c0.released === 1;
        // nobody to ask: the stream is marked, no more asks for it
        const rb2 = new RangeBuf(id, "original", total), s2 = { rec: id, r: s.r, range: rb2 };
        ok = false; rangeWant(s2, at(1), 0); const k1 = sent.length; ok = true; rangeWant(s2, at(1), 0);
        out.unavailable = rb2.off === true && sent.length === k1;
      } finally { RANGE.send = origSend; ORIG_STREAMS.delete("rangeunit"); }
      out.liveEnd = RANGE.live();
      return out; })()`);
    console.log("   ", JSON.stringify(re4));
    check(re4 && re4.near === 0 && re4.once === 1, "a position near the front is waited for; the same range is asked once", re4);
    check(re4 && re4.sentTotal === 16 && re4.sentBytes <= 32 * 1048576 && re4.requested <= 32 * 1048576 && re4.each && re4.capped === 1 && re4.dupAsked === 0, "at most 32 MiB asked per playback (16 ranges of < 2 MiB), then no more", re4);
    check(re4 && re4.retried === 1 && re4.retriedTwice === 1 && re4.noRetry === 0 && re4.dupAsked2 === 0, "a lost range is asked once more, any other failure is final", re4);
    check(re4 && re4.expired && re4.waitedWhileMoving && re4.wrongTotal && re4.inOrder && re4.gap && re4.bytesHeld === 65536, "a stalled range is given up; chunks must be in order and of this file", re4);
    check(re4 && re4.liveReleased && re4.releasedOnce && re4.unavailable && re4.liveEnd === 0, "release empties the buffer once; with nobody to ask the stream asks no more", re4);

    // (5) the other tab: a request is relayed to the tab that runs the engine and its answers come back over the channel
    const re5 = await a.js(`(() => {
      const out = {}, posts = [], inputs = [];
      const realEngine = SYNC.engine, realBc = SYNC.bc, realRemote = SYNC.remote;
      const bc = { postMessage: (m) => posts.push(m) };
      try {
        // this tab is the leader: another tab's ask goes to the engine and its answer is posted for that tab
        SYNC.engine = { input: (x) => { inputs.push(x); return Promise.resolve(); } }; SYNC.bc = bc;
        RANGE.ask({ t: "range", tab: "tab2", id: "x1", kind: "original", offset: 33, length: 131104 });
        RANGE.ask({ t: "range", tab: "tab2", id: "x1", kind: "original", offset: 33, length: 131104 }); // again: one route
        out.input = inputs.length === 2 && inputs[0].in === "want_range" && inputs[0].id === "x1" && inputs[0].offset === 33 && inputs[0].length === 131104;
        out.route = RANGE.routes.length === 1;
        RANGE.data({ id: "x1", kind: "original", offset: 33, total: 500000, data: new Uint8Array(65552) });
        RANGE.data({ id: "x1", kind: "original", offset: 33 + 65552, total: 500000, data: new Uint8Array(65552) });
        out.posted = posts.length === 2 && posts[0].t === "range_data" && posts[0].tab === "tab2" && posts[0].data.length === 65552 && posts[1].offset === 33 + 65552;
        out.routeDone = RANGE.routes.length === 0; // the last chunk ends the route
        RANGE.ask({ t: "range", tab: "tab3", id: "x2", kind: "original", offset: 33, length: 100 });
        RANGE.failed({ id: "x2", kind: "original", offset: 33, reason: "no_direct" });
        out.failedPosted = posts[2] && posts[2].t === "range_failed" && posts[2].tab === "tab3" && posts[2].reason === "no_direct" && RANGE.routes.length === 0;
        RANGE.ask({ t: "range", tab: 5, id: "x3", kind: "original", offset: 0, length: 10 }); RANGE.ask({ t: "range", tab: "t", id: "x3", kind: "thumb", offset: 0, length: 10 }); RANGE.ask({ t: "range", tab: "t", id: "x3", kind: "original", offset: 0, length: 0 });
        out.malformed = inputs.length === 3 && RANGE.routes.length === 0; // (x2's ask made the third input)
        // this tab is not the leader: it asks over the channel, and takes only the answers named for it
        SYNC.engine = null; SYNC.remote = true;
        out.sentOver = RANGE.send({ id: "y1", kind: "original", offset: 33, length: 100 }) === true && posts[posts.length - 1].t === "range" && posts[posts.length - 1].tab === RANGE.tab && posts[posts.length - 1].length === 100;
        SYNC.remote = false;
        out.nobody = RANGE.send({ id: "y1", kind: "original", offset: 33, length: 100 }) === false;
        const rb = new RangeBuf("y1", "original", 500000); const s = { rec: "y1", range: rb };
        rb.flights.push({ a: 33, len: 1000, end: 1033, next: 33, chunks: [], state: "flight", reason: "", tries: 1, at: Date.now() });
        ORIG_STREAMS.set("remoteunit", s);
        RANGE.fromTab({ t: "range_data", tab: "someone else", id: "y1", kind: "original", offset: 33, total: 500000, data: new Uint8Array(100) });
        out.otherIgnored = rb.bytes === 0;
        RANGE.fromTab({ t: "range_data", tab: RANGE.tab, id: "y1", kind: "original", offset: 33, total: 500000, data: new Uint8Array(100) });
        out.mineTaken = rb.bytes === 100;
        RANGE.fromTab({ t: "range_failed", tab: RANGE.tab, id: "y1", kind: "original", offset: 33, reason: "lost" });
        out.failedTaken = rb.flights[0].state === "failed" && rb.flights[0].reason === "lost";
        ORIG_STREAMS.delete("remoteunit");
      } finally { SYNC.engine = realEngine; SYNC.bc = realBc; SYNC.remote = realRemote; RANGE.routes.length = 0; ORIG_STREAMS.delete("remoteunit"); }
      return out; })()`);
    console.log("   ", JSON.stringify(re5));
    check(re5 && re5.input && re5.route && re5.posted && re5.routeDone && re5.failedPosted && re5.malformed, "another tab's request reaches this tab's engine; its range_data / range_failed are posted back for that tab", re5);
    check(re5 && re5.sentOver && re5.nobody && re5.otherIgnored && re5.mineTaken && re5.failedTaken, "a tab without the engine asks over the channel and takes only the answers named for it; with nobody to ask it asks nothing", re5);
  }

  // ---------------------------------------------------------------- 4c. a partial file made again, and a damaged segment, end the stream
  console.log("4c: a partial file made again, and a damaged segment, end the stream in an error");
  {
    const bad = await a.long(`(async () => {
      const B = L.store.blobs, out = {};
      const plain = new Uint8Array(1500000); for (let i = 0; i < plain.length; i++) plain[i] = ((i * 2654435761) >>> 13) & 255;
      const id = await addLocalFile(new File([plain], "arriving.bin", { type: "application/octet-stream" }), {}, null);
      await refreshLib();
      const it = itemById(id);
      const m = await B.meta(id, "original"), sealed = await B.readRange(id, "original", 0, m.size), total = sealed.length;
      await B.remove(id, "original");
      const put = async (buf, from, to) => { for (let at = from; at < to; at += 65536) await B.appendPart(id, "original", at, buf.slice(at, Math.min(to, at + 65536)), total); };
      const rng = async (url, a, b) => { const r = await fetch(url, { headers: { Range: "bytes=" + a + "-" + b } }); const x = new Uint8Array(await r.arrayBuffer()); return { status: r.status, len: x.length, ok: x.length > 0 && x.every((y, i) => y === plain[a + i]) }; };
      // (1) a short answer: the request reaches past what is here
      await put(sealed, 0, 200000);
      const s1 = await originalStreamURL(it);
      out.partial = s1 && s1.partial;
      const sh = await rng(s1.url, 0, 400000);
      out.short = sh; // segments 0–2 are whole (33 + 3 * 65552 = 196689 <= 200000), segment 3 is not
      // (2) a request past the front waits, and is answered once the bytes arrive
      const t0 = performance.now();
      const waiting = rng(s1.url, 600000, 600099);
      let answered = false; waiting.then(() => { answered = true; });
      await new Promise((r) => setTimeout(r, 25000)); // longer than the worker's own 20 s limit: the page's pings keep it alive
      out.stillWaiting = !answered;
      await put(sealed, 200000, total);
      out.waited = await waiting; out.waitedMs = performance.now() - t0;
      // (3) the record made again while a request waits: an error, the token is gone
      await B.abortPart(id, "original");
      await put(sealed, 0, 150000);
      const s2 = await originalStreamURL(it);
      out.partial2 = s2 && s2.partial;
      const waiting2 = rng(s2.url, 900000, 900099);
      await new Promise((r) => setTimeout(r, 600));
      await B.abortPart(id, "original");
      await put(sealed, 0, 150000); // another generation
      out.changed = await waiting2;
      out.changedAfter = await rng(s2.url, 0, 99);
      out.partialStill = ((await B.meta(id, "original")) || {}).where;
      await B.abortPart(id, "original");
      // (4) a damaged segment inside what is received (segment 5: sealed offset 33 + 5 * 65552 + 100)
      const dmg = sealed.slice(); dmg[33 + 5 * 65552 + 100] ^= 1;
      await put(dmg, 0, total);
      const s3 = await originalStreamURL(it);
      out.good = await rng(s3.url, 0, 99);
      out.damaged = await rng(s3.url, 5 * 65536 + 10, 5 * 65536 + 99);
      out.damagedAfter = await rng(s3.url, 0, 99); // the token is gone
      out.quarantined = (await B.quarantined()).length;
      out.stillPart = ((await B.meta(id, "original")) || {}).where;
      out.broken = SYNC.broken.size;
      await B.abortPart(id, "original");
      return out; })()`);
    console.log("   ", JSON.stringify(bad));
    check(bad && bad.partial === true && bad.short && bad.short.status === 206 && bad.short.ok && bad.short.len === 3 * 65536, "a range reaching past the front gets a short 206 of the segments that are whole", bad);
    check(bad && bad.stillWaiting === true && bad.waited && bad.waited.status === 206 && bad.waited.ok && bad.waitedMs > 24000, "a request past the front waits (past the worker's 20 s limit) and is answered when the bytes arrive", bad);
    check(bad && bad.partial2 === true && bad.changed && bad.changed.status === 404 && bad.changedAfter.status === 404 && bad.partialStill === "part", "a partial file made again ends the stream in an error", bad);
    check(bad && bad.good && bad.good.status === 206 && bad.good.ok && bad.damaged && bad.damaged.status === 404 && bad.damagedAfter.status === 404, "a damaged segment ends the stream in an error; the segments before it were served", bad);
    check(bad && bad.quarantined === 0 && bad.stillPart === "part" && bad.broken === 0, "nothing is quarantined or put aside for a damaged partial file", bad);
  }
  // ---------------------------------------------------------------- 1. a large file
  console.log(`1: a ${MB} MB file`);
  const bytes = MB * 1024 * 1024;
  const want = reference(bytes);
  // The file comes from the server as a Blob (kept by the browser's blob storage, as a picked file
  // is kept on disk), not from the page's heap; garbage is collected before memory is sampled.
  {
    const fd = fs.openSync(path.join(OUT, "big.bin"), "w"), chunk = Buffer.alloc(1 << 20);
    for (let at = 0; at < bytes; at += chunk.length) {
      const n = Math.min(chunk.length, bytes - at);
      for (let j = 0; j < n; j++) chunk[j] = gen(at + j);
      fs.writeSync(fd, chunk, 0, n);
    }
    fs.closeSync(fd);
  }
  await a.js(`(async () => { const b = await (await fetch("/big.bin")).blob(); window.__big = new File([b], "big.bin", { type: "application/octet-stream" }); return __big.size; })()`);
  await a.s("HeapProfiler.collectGarbage");
  await wait(1000);
  const add = await sampled(profile, () => a.js(`(async () => { const t = performance.now(); const id = await addLocalFile(__big, {}, null); const ms = performance.now() - t; await refreshLib(); return { id, ms }; })()`));
  const id = add.result && add.result.id;
  check(typeof id === "string", "added (sealed into OPFS while read)", add.result);
  const info = await a.js(`(async () => { const it = S.lib.record(${JSON.stringify(id)}); const m = await L.store.blobs.meta(${JSON.stringify(id)}, "original"); return { ch: it.ch, size: it.size, sealed: m.size, where: m.where }; })()`);
  check(info.ch === want, "content hash computed in the sealing pass = SHA-256 of the file", { got: info.ch, want });
  check(info.sealed === 33 + bytes + Math.ceil(bytes / 65536) * 16 && info.where === "opfs", "stored segmented in OPFS", info);
  const ver = await sampled(profile, () => a.js(`(async () => { const it = S.lib.record(${JSON.stringify(id)}); const t = performance.now(); const n = await HCrypto.verifyFile(it.fk, it.id, "original", await L.store.blobs.source(it.id, "original")); return { n, ms: performance.now() - t }; })()`));
  check(ver.result && ver.result.n === bytes, "verified streaming", ver.result);
  const ranges = await a.js(`(async () => { const g = ${GEN}; const it = S.lib.record(${JSON.stringify(id)}); const r = await HCrypto.openFileReader(it.fk, it.id, "original", await L.store.blobs.source(it.id, "original"));
    let bad = 0, ms = 0; for (let k = 0; k < 100; k++) { const off = Math.floor(Math.random() * (${bytes} - 70000)); const t = performance.now(); const b = await r.readRange(off, 65536); ms += performance.now() - t; for (let j = 0; j < b.length; j += 997) if (b[j] !== g(off + j)) bad++; }
    return { bad, ms: ms / 100 }; })()`);
  check(ranges && ranges.bad === 0, "100 random 64 KiB ranges match", ranges);
  R.big = { seal_ms: add.result && add.result.ms, seal_mb_s: bytes / 1e6 / (add.result.ms / 1000), verify_mb_s: bytes / 1e6 / (ver.result.ms / 1000), range_ms: ranges.ms, renderer_mb: { before: add.base, peak_seal: add.peak, peak_verify: ver.peak } };
  console.log("   ", JSON.stringify(R.big));
  // The peak includes garbage not collected yet (each 4 MiB block allocates its plaintext, 64 ciphertexts and
  // their concatenation; V8 collects ArrayBuffers lazily); what is held is measured after a collection.
  await a.s("HeapProfiler.collectGarbage");
  await wait(1500);
  R.big.renderer_mb.after_gc = rendererMB(profile);
  console.log("    renderer after GC", R.big.renderer_mb.after_gc, "MB");
  check(R.big.renderer_mb.after_gc - add.base < 100, `the renderer holds nothing of the ${MB} MB file once garbage is collected`, R.big.renderer_mb);
  check(add.peak - add.base < MB * 1.5 && ver.peak - ver.base < MB * 1.5, "peak below what holding the plaintext and the sealed copy needed before (≥ 2 × the file)", R.big.renderer_mb);
  await a.js(`(async () => { delete window.__big; await deleteItems([${JSON.stringify(id)}]); await L.store.blobs.remove(${JSON.stringify(id)}, "original"); })()`);

  const csp = await a.js("JSON.stringify(window.__csp || [])");
  check(csp === "[]" && !a.errors.length, "no script errors or CSP violations", { csp, errors: a.errors });
} catch (e) {
  console.log("  FAIL", e && e.stack);
  fails++;
} finally {
  await br.close();
  srv.close();
  if (relay) await relay.stop();
  await rmrf(tmp);
}
fs.mkdirSync(path.join(ROOT, "target"), { recursive: true });
fs.writeFileSync(path.join(ROOT, "target", "seg_flow.json"), JSON.stringify(R, null, 2));
console.log(fails ? `${fails} failed` : "seg_flow: all passed");
process.exit(fails ? 1 : 0);
