// Time to the first frame of a video that is still arriving, in the web app (see
// PERF_NOTES.md). Real headless Edge with the app as deployed (its service worker, IndexedDB, OPFS), the viewer
// opening the video, a real <video> in it: the time from `openViewer` to the first decoded frame
// (`readyState >= 2` with a picture).
//
// There is no peer: as in seg_flow.mjs 4d, `DS.fetchOriginal` is replaced by a stand-in that says "fetching"
// as the harness writes the sealed bytes into the partial file (`Blobs.appendPart`, in 1 MiB pieces at a fixed
// rate, as the engine does), and ends with `finishPart` (the whole-file check and the move into OPFS) when the last
// piece is in. What this measures is the web side's own work and the player's real requests; the transfer is
// the stand-in's rate (`--rate`, MB/s: the native loopback rate measured in sync/tests/first_frame.rs), not a network.
// The same script runs on the code before the change (6ac805e: no early play, the viewer waits for the whole file).
//
// `--range` also stands in for the sync engine's `want_range`: the page's own range path
// runs for real (the buffer in memory, the segment check by the file reader, the requests the player makes), but the
// transfer is the stand-in's: a request is answered from the sealed bytes after `--rtt` ms, 64 KiB at a time at the same
// `--rate`, and the bytes it used of that one link delay the download by as much (the link is shared, not doubled). The
// engine, `blob_range` and the direct path are not exercised here (sync/tests/range.rs covers them).
//
//   node web/tests/first_frame.mjs --video <plain mp4> [--rate 50] [--trials 3] [--label name] [--port 8931] [--range] [--rtt 10]
// Prints one `FFW {json}` line per trial.
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { startRelay } from "../../relay/test/dev.mjs";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const opt = (k, d) => { const i = argv.indexOf(k); return i >= 0 ? argv[i + 1] : d; };
const VIDEO = opt("--video");
const RATE = +opt("--rate", 50);
const TRIALS = +opt("--trials", 3);
const PORT = +opt("--port", 8931);
const LABEL = opt("--label", "run");
const RANGE_ON = argv.includes("--range");
const RTT = +opt("--rtt", 10);
if (!VIDEO) { console.error("usage: node web/tests/first_frame.mjs --video <plain mp4> [--rate 50] [--trials 3]"); process.exit(2); }
const PW = "first frame password";

const tmp = fs.mkdtempSync(path.join(process.env.FF_TMP || os.tmpdir(), "gleanash-ffw-"));
const OUT = path.join(tmp, "dist");
const b = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${OUT}`, `--relay=ws://127.0.0.1:${PORT}`], { encoding: "utf8" });
if (b.status !== 0) { console.error(b.stderr); process.exit(1); }
const served = path.join(OUT, "test-video.mp4");
try { fs.linkSync(VIDEO, served); } catch { fs.copyFileSync(VIDEO, served); }

const relay = fs.existsSync(path.join(ROOT, "relay", "node_modules")) ? await startRelay({ port: PORT }) : null;
const srv = await serveDist(OUT);
const profile = fs.mkdtempSync(path.join(tmp, "profile-"));
const br = await browser({ exe: EDGE, profile, base: srv.base });
let code = 0;
try {
  const a = await br.tab();
  await a.go("/");
  if (!(await a.until(`!!document.querySelector("#w-create")`))) throw new Error("no first screen");
  await a.js(`document.querySelector("#w-create").click()`);
  await a.js(`document.querySelector("#lib-name").value = "ff"; document.querySelector("#pw").value = ${JSON.stringify(PW)}; document.querySelector("#pw2").value = ${JSON.stringify(PW)}; document.querySelector("#lb").click()`);
  if (!(await a.until(`!!document.querySelector("#fab")`, 60000))) throw new Error("library not created");
  if (!(await a.until(`!!navigator.serviceWorker.controller`, 30000))) throw new Error("no service worker control");
  // Add the video (sealed into OPFS), then copy its sealed bytes to a scratch OPFS file to replay the arrival from.
  const prep = await a.js(`(async () => {
    const blob = await (await fetch("/test-video.mp4")).blob();
    const id = await addLocalFile(new File([blob], "ff.mp4", { type: "video/mp4" }), {}, null);
    await refreshLib();
    const B = L.store.blobs, m = await B.meta(id, "original");
    const root = await navigator.storage.getDirectory();
    const fh = await root.getFileHandle("scratch.sealed", { create: true });
    const w = await fh.createWritable();
    const STEP = 4 << 20;
    for (let at = 0; at < m.size; at += STEP) await w.write(await B.readRange(id, "original", at, Math.min(STEP, m.size - at)));
    await w.close();
    window.__ff = { id, total: m.size };
    return { id, total: m.size }; })()`);
  console.error(`added: sealed ${(prep.total / 1e6).toFixed(1)} MB`);

  for (let k = 0; k < TRIALS; k++) {
    const r = await a.js(`(async () => {
      const { id, total } = window.__ff, B = L.store.blobs, RATE = ${RATE} * 1e6, STEP = 1 << 20;
      const RANGE_ON = ${RANGE_ON}, RTT = ${RTT};
      const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
      await B.remove(id, "original"); await B.abortPart(id, "original");
      const root = await navigator.storage.getDirectory();
      const file = await (await root.getFileHandle("scratch.sealed")).getFile();
      if (typeof render === "function") render();
      const idx = S.list.findIndex((x) => x.id === id);
      let at = 0, fin = () => {}, on = () => {};
      const origFetch = DS.fetchOriginal;
      DS.fetchOriginal = (it, cb) => { on = cb; const p = new Promise((r) => { fin = r; }); p.cancel = () => {}; cb("fetching", { done: 0, total }); return p; };
      const out = { total };
      // The stand-in for want_range: from the sealed bytes, after one round trip, at the link's rate; what it uses of the link is time the download loses.
      let extra = 0;
      const origSend = typeof RANGE !== "undefined" ? RANGE.send : null, c0 = typeof RANGE !== "undefined" ? { ...RANGE.counters } : null;
      if (RANGE_ON) RANGE.send = (req) => {
        (async () => {
          await sleep(RTT);
          const end = Math.min(req.offset + req.length, total);
          for (let o = req.offset; o < end; o += 65536) {
            const e = Math.min(o + 65536, end);
            const data = new Uint8Array(await file.slice(o, e).arrayBuffer());
            await sleep(((e - o) / RATE) * 1000); extra += e - o;
            RANGE.data({ id: req.id, kind: req.kind, offset: o, total, data });
          }
        })();
        return true;
      };
      const t0 = performance.now();
      openViewer(idx);
      // The first frame: a <video> of the viewer with a picture.
      const first = (async () => { for (;;) { const v = document.querySelector(".viewer video[data-orig]"); if (v && v.readyState >= 2 && v.videoWidth > 0) return { ms: performance.now() - t0, src: v.src.includes("/__orig/") ? "stream" : v.src.slice(0, 5), got: at }; if (performance.now() - t0 > 600000) return null; await sleep(5); } })();
      // The arrival: sealed bytes at RATE, then the whole-file check and the move into place.
      const writer = (async () => {
        while (at < total) {
          const due = t0 + ((at + extra) / RATE) * 1000, now = performance.now();
          if (due > now) await sleep(due - now);
          const e = Math.min(total, at + STEP);
          await B.appendPart(id, "original", at, new Uint8Array(await file.slice(at, e).arrayBuffer()), total);
          at = e; on("fetching", { done: at, total });
        }
        out.written_ms = performance.now() - t0;
        // The engine's own check of the whole file (the authority) before it is put in place.
        const it = S.lib.record(id);
        out.verdict = await B.finishPart(id, "original", total, async (src) => { await HCrypto.verifyFile(it.fk, id, "original", src); return "good"; });
        out.stored_ms = performance.now() - t0;
        if (typeof rangeReleaseFor === "function") rangeReleaseFor(id, "original", true); // what the engines blob_ready note does
        fin(true);
      })();
      out.first = await first;
      await writer;
      document.querySelector("#v-back").click(); await sleep(500);
      DS.fetchOriginal = origFetch;
      if (RANGE_ON) { RANGE.send = origSend; out.range = Object.fromEntries(Object.entries(RANGE.counters).map(([k, v]) => [k, v - c0[k]])); out.range_mb = +(extra / 1e6).toFixed(2); }
      return out; })()`);
    const f = r && r.first;
    console.log("FFW " + JSON.stringify({ label: LABEL, trial: k, rate_mb_s: RATE, first_frame_s: f ? +(f.ms / 1000).toFixed(3) : null, src: f && f.src, got_at_first_mb: f ? +(f.got / 1e6).toFixed(1) : null, total_mb: +(r.total / 1e6).toFixed(1), written_s: +(r.written_ms / 1000).toFixed(3), stored_s: +(r.stored_ms / 1000).toFixed(3), verdict: r.verdict, range: r.range ? { asked: r.range.asked, asked_mb: +(r.range.askedBytes / 1e6).toFixed(2), recv_mb: +(r.range.recvBytes / 1e6).toFixed(2), dup_mb: +(r.range.dupBytes / 1e6).toFixed(2), dup_asked: r.range.dupAsked, capped: r.range.capped } : null }));
  }
  const errs = await a.js("JSON.stringify(window.__csp || [])");
  if (errs !== "[]" || a.errors.length) { console.error("page errors", errs, a.errors); code = 1; }
} catch (e) {
  console.error("FAIL", e && e.stack);
  code = 1;
} finally {
  await br.close();
  srv.close();
  if (relay) await relay.stop();
  await rmrf(tmp);
}
process.exit(code);
