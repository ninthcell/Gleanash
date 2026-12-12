// What it costs to make every video's frame right after the files are added: the
// desktop program with a real window (WebView2, CDP only, its own temporary profile and
// library) imports a set of generated files, and a prototype of the "pre-generation" queue
// runs in the page with the page's own functions: for each video without a preview, one at
// a time (or `--conc` at a time), DS.streamOriginal → videoPreviewFrom → DS.setPreview, with
// the same ignoring of nothing but `videoPreviewHeld` (that rule exists to keep the UI free,
// the point here is to see what happens without it).
//
//   node desktop-tauri/tools/videothumb-bench.mjs --scenario mixed|heavy|special|big [--mode none|concurrent|after]
//        [--conc 1] [--window visible|minimized] [--label name] [--limit N]
// mode none: import only (the baseline). concurrent: the queue runs while the import runs
// (each added video joins it when the library event arrives). after: it starts when the
// import has returned. Media: videothumb-media.mjs (VT_MEDIA). Output: one JSON summary on
// stdout and in desktop-tauri/results/videothumb-<label>-<time>.json. GL_EXE: another build.
import { spawn, execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import readline from "node:readline";
import { connect } from "./cdp.mjs";
import * as media from "./videothumb-media.mjs";
import { rxRoot } from "../../tools/rx-root.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const CRATE = path.dirname(HERE), ROOT = path.dirname(CRATE);
const EXE = process.env.GL_EXE || path.join(ROOT, "target", "release", "gleanash-desktop.exe");
const argv = process.argv.slice(2);
const arg = (k, d) => { const i = argv.indexOf("--" + k); return i >= 0 ? argv[i + 1] : d; };
const SCEN = arg("scenario", "mixed"), MODE = arg("mode", "after"), CONC = +arg("conc", 1), WIN = arg("window", "visible");
const LIMIT = +arg("limit", 0);
const LABEL = arg("label", `${SCEN}-${MODE}${CONC > 1 ? "-c" + CONC : ""}${WIN !== "visible" ? "-" + WIN : ""}`);
const TMPROOT = process.env.VT_TMP || `${rxRoot()}/gl61-run`;
const TMP = path.join(TMPROOT, `${LABEL}-${process.pid}`);
const PROFILE = path.join(TMP, "app"), LIB = path.join(TMP, "lib");
const PORT = 9700 + (process.pid % 200);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const J = JSON.stringify;
const R = { label: LABEL, scenario: SCEN, mode: MODE, conc: CONC, window: WIN, exe: EXE };

function dirSize(d) {
  let n = 0;
  for (const e of fs.readdirSync(d, { withFileTypes: true })) { const p = path.join(d, e.name); n += e.isDirectory() ? dirSize(p) : fs.statSync(p).size; }
  return n;
}
const MB = (n) => +(n / 1048576).toFixed(1);
const pct = (a, p) => { if (!a.length) return null; const s = [...a].sort((x, y) => x - y); return Math.round(s[Math.min(s.length - 1, Math.floor(p * s.length))]); };

// ------------------------------------------------------------------ media
function files() {
  const dir = media.mediaRoot();
  if (SCEN === "mixed" || SCEN === "heavy") {
    const s = media.SCENARIOS[SCEN];
    return { all: [...media.photos(path.join(dir, "photos"), s.photos), ...media.videos(path.join(dir, SCEN), s.videos, SCEN)], videos: s.videos };
  }
  if (SCEN === "special") { const sp = media.special(path.join(dir, "special")); R.labels = Object.fromEntries(sp.map(([l, f]) => [path.basename(f), l])); return { all: sp.map((x) => x[1]), videos: sp.length }; }
  if (SCEN === "big") { const f = media.big(path.join(dir, "big"), 1000); return { all: [f], videos: 1 }; }
  throw new Error("scenario?");
}

// ------------------------------------------------------------------ sampler (process tree)
const samples = []; // {at: ms since T0, procs}
let sampler = null;
const T0 = Date.now();
function startSampler(pid) {
  sampler = spawn("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", path.join(HERE, "proc-sample.ps1"), "-Id", String(pid), "-IntervalMs", "1000"], { stdio: ["ignore", "pipe", "ignore"] });
  readline.createInterface({ input: sampler.stdout }).on("line", (l) => { try { const s = JSON.parse(l); samples.push({ at: Date.now() - T0, procs: s.procs }); } catch (_) { /* partial */ } });
}
/** CPU seconds per role between two moments (the last sample at or before each), summed over processes seen. */
function cpuBetween(a, b) {
  const at = (t) => { let s = null; for (const x of samples) { if (x.at <= t) s = x; else break; } return s; };
  const sa = at(a), sb = at(b);
  if (!sa || !sb) return null;
  const out = {};
  const cpuOf = (s) => { const m = new Map(); for (const p of s.procs) m.set(p.pid, p); return m; };
  const ma = cpuOf(sa), mb = cpuOf(sb);
  for (const [pid, p] of mb) out[p.role] = +((out[p.role] || 0) + p.cpu_s - (ma.has(pid) ? ma.get(pid).cpu_s : 0)).toFixed(1);
  return out;
}
function memAt(t) {
  let s = null; for (const x of samples) { if (x.at <= t) s = x; else break; }
  if (!s) return null;
  const o = { total_priv_mb: 0, procs: s.procs.length };
  for (const p of s.procs) { o[p.role + "_priv_mb"] = +((o[p.role + "_priv_mb"] || 0) + p.priv_mb).toFixed(0); o.total_priv_mb += p.priv_mb; }
  o.total_priv_mb = Math.round(o.total_priv_mb);
  return o;
}
function peaks(a, b) {
  const o = {}; let total = 0;
  for (const x of samples) {
    if (x.at < a || x.at > b) continue;
    const by = {}; let t = 0;
    for (const p of x.procs) { by[p.role] = (by[p.role] || 0) + p.priv_mb; t += p.priv_mb; }
    for (const [k, v] of Object.entries(by)) o[k + "_priv_mb"] = Math.max(o[k + "_priv_mb"] || 0, Math.round(v));
    total = Math.max(total, t);
  }
  o.total_priv_mb = Math.round(total);
  return o;
}

// ------------------------------------------------------------------ the prototype queue (runs in the page)
const PRE = `(() => {
  const P = window.__pre = { q: [], seen: new Set(), recs: [], active: 0, conc: 1, on: false, done: 0, scanned: 0, lag: [], long: [], rafGaps: [], vis: [], heap: 0, off: null };
  const klass = (n) => { const m = /-(phone1080|clip720|phone4k|long1080)-/.exec(n || ""); return m ? m[1] : ""; };
  P.enqueue = (it) => { if (!isVideo(it) || it.has_thumb || it.pending || P.seen.has(it.id)) return; P.seen.add(it.id); P.q.push(it); P.pump(); };
  P.start = (conc) => { P.conc = conc; P.on = true; P.off = DS.on((ev) => { if (ev.t === "library") for (const it of ev.items || []) P.enqueue(it); }); };
  P.scan = async () => {
    for (let off = 0; ; off += 1000) {
      const r = await DS.list({ view: "all" }, off, 1000);
      for (const it of r.items) P.enqueue(it);
      P.scanned = off + r.items.length;
      if (off + 1000 >= r.total) break;
    }
  };
  P.pump = () => { while (P.on && P.active < P.conc && P.q.length) P.one(P.q.shift()); };
  P.one = async (it) => {
    P.active++;
    const rec = { name: it.name, cls: klass(it.name), vis: document.visibilityState };
    const t0 = performance.now();
    try {
      const src = await DS.streamOriginal(it);
      rec.stream_ms = Math.round(performance.now() - t0);
      if (!src) rec.ok = false, rec.why = "not here";
      else {
        const out = {}; let prev = null; const t1 = performance.now();
        try { prev = await videoPreviewFrom(src.url, { out }); } finally { src.done(); }
        rec.frame_ms = Math.round(performance.now() - t1);
        if (prev) { const t2 = performance.now(); rec.wrote = await DS.setPreview(it, prev); rec.set_ms = Math.round(performance.now() - t2); rec.ok = true; rec.bytes = prev.thumb.size; rec.w = prev.width; rec.h = prev.height; }
        else { rec.ok = false; rec.why = out.why || "no frame"; }
      }
    } catch (e) { rec.ok = false; rec.why = String((e && e.message) || e); }
    rec.total_ms = Math.round(performance.now() - t0);
    rec.at = Math.round(performance.now());
    P.recs.push(rec); P.done++; P.active--;
    P.pump();
  };
  // responsiveness: event-loop lag every 50 ms, long tasks, frames
  let last = performance.now();
  setInterval(() => { const n = performance.now(); P.lag.push(Math.round(n - last - 50)); last = n; if (performance.memory) P.heap = Math.max(P.heap, performance.memory.usedJSHeapSize); }, 50);
  try { new PerformanceObserver((l) => { for (const e of l.getEntries()) P.long.push(Math.round(e.duration)); }).observe({ entryTypes: ["longtask"] }); } catch (_) {}
  let lf = 0; const raf = (t) => { if (lf) P.rafGaps.push(Math.round(t - lf)); lf = t; requestAnimationFrame(raf); }; requestAnimationFrame(raf);
  P.reset = () => { P.lag = []; P.long = []; P.rafGaps = []; };
  P.mark = () => ({ vis: document.visibilityState, queued: P.q.length, active: P.active, done: P.done, seen: P.seen.size });
  return true;
})()`;

let proc = null;
async function main() {
  if (!fs.existsSync(EXE)) throw new Error(`no ${EXE}`);
  fs.rmSync(TMP, { recursive: true, force: true });
  fs.mkdirSync(PROFILE, { recursive: true });
  fs.writeFileSync(path.join(PROFILE, "config.json"), J({ lang: "ko", keep_running: false }));
  const t0 = Date.now();
  const F = files();
  if (LIMIT) F.all = F.all.slice(0, LIMIT);
  R.files = F.all.length; R.videos_expected = F.videos;
  R.source_gb = +(F.all.reduce((a, f) => a + fs.statSync(f).size, 0) / 1e9).toFixed(2);
  console.log(`${LABEL}: ${F.all.length} files (${F.videos} videos), ${R.source_gb} GB, media ready in ${((Date.now() - t0) / 1000).toFixed(0)} s`);

  proc = spawn(EXE, ["--library", LIB, "--cdp", String(PORT), "--pos", corner(), "--no-sync"], { env: { ...process.env, GLEANASH_APPDATA: PROFILE, GLEANASH_TEST_CONTROL: "1" }, stdio: ["ignore", "ignore", "ignore"] });
  startSampler(proc.pid);
  let c;
  for (let i = 0; ; i++) { try { c = await connect(PORT, { timeout: 30000 }); if (await c.evaluate(`typeof DS !== "undefined" && !!DS.caps`)) break; c.close(); } catch (e) { if (i > 60) throw e; } await sleep(500); }
  await c.evaluate(`DS.createLib({ dir: ${J(LIB)}, name: "videothumb", password: "videothumb-password-1" })`);
  await c.evaluate(PRE);
  if (WIN === "minimized") { winState(proc.pid, 6); await sleep(1500); }
  R.visibility = await c.evaluate(`document.visibilityState`);
  await sleep(3000);
  const tIdle = Date.now() - T0;
  R.mem_idle = memAt(tIdle);
  R.lib_bytes_empty = dirSize(LIB);

  await c.evaluate(`DS.shell("test_grant", { paths: ${J(F.all)} })`);
  if (MODE === "concurrent") await c.evaluate(`__pre.start(${CONC})`);
  await c.evaluate(`__pre.reset()`);
  const tImp0 = Date.now() - T0;
  const msg = await c.evaluate(`DS.upload(${J(F.all)}, "")`);
  const tImp1 = Date.now() - T0;
  R.import_s = +((tImp1 - tImp0) / 1000).toFixed(1);
  R.import_message = msg;
  const total = await c.evaluate(`DS.call("counts").then((c) => c.all)`);
  R.items_after_import = total;
  R.lib_bytes_after_import = dirSize(LIB);
  R.mem_after_import = memAt(tImp1);
  R.import_peaks = peaks(tImp0, tImp1);
  R.import_cpu_s = cpuBetween(tImp0, tImp1);
  R.after_import_library = await c.evaluate(`(async () => { let n = 0, v = 0, t = 0; for (let off = 0; ; off += 1000) { const r = await DS.list({ view: "all" }, off, 1000); for (const it of r.items) { if (isVideo(it)) { v++; if (it.has_thumb) t++; } n++; } if (off + 1000 >= r.total) break; } return { items: n, videos: v, with_preview: t }; })()`);
  R.import_page = await c.evaluate(`({ long: __pre.long, lag: __pre.lag, raf: __pre.rafGaps, mark: __pre.mark() })`).then(respSummary);

  let tDone = tImp1;
  if (MODE !== "none") {
    if (MODE === "after") { await c.evaluate(`__pre.reset()`); await c.evaluate(`__pre.start(${CONC})`); await c.evaluate(`__pre.scan()`); }
    else await c.evaluate(`__pre.scan()`); // the events have been seen; the scan only makes sure nothing was missed
    const tQ0 = MODE === "after" ? Date.now() - T0 : tImp1;
    const end = Date.now() + 40 * 60 * 1000;
    let lastLog = 0;
    for (;;) {
      const m = await c.evaluate(`__pre.mark()`);
      if (Date.now() - lastLog > 30000) { lastLog = Date.now(); console.log(`  … done ${m.done}/${m.seen}, queued ${m.queued}, active ${m.active}, ${m.vis}`); }
      if (m.queued === 0 && m.active === 0 && m.done >= m.seen) break;
      if (Date.now() > end) { R.timeout = true; break; }
      await sleep(1000);
    }
    tDone = Date.now() - T0;
    R.queue_s = +((tDone - tQ0) / 1000).toFixed(1);
    R.queue_peaks = peaks(tQ0, tDone);
    R.queue_cpu_s = cpuBetween(tQ0, tDone);
    R.queue_page = await c.evaluate(`({ long: __pre.long, lag: __pre.lag, raf: __pre.rafGaps, mark: __pre.mark(), heap: __pre.heap })`).then(respSummary);
    const recs = await c.evaluate(`__pre.recs`);
    R.recs = summarizeRecs(recs);
    R.recs_raw_file = `videothumb-${LABEL}-recs.json`;
    R._recs = recs;
    const has = await c.evaluate(`(async () => { let n = 0, v = 0, t = 0; for (let off = 0; ; off += 1000) { const r = await DS.list({ view: "all" }, off, 1000); for (const it of r.items) { if (isVideo(it)) { v++; if (it.has_thumb) t++; } n++; } if (off + 1000 >= r.total) break; } return { items: n, videos: v, with_preview: t }; })()`);
    R.after_queue_library = has;
    R.lib_bytes_after_queue = dirSize(LIB);
    R.mem_after_queue = memAt(tDone);
  }
  // Settle, then memory again (what a leak would leave).
  await sleep(10000);
  R.mem_settled = memAt(Date.now() - T0);
  R.settled_page_heap_mb = await c.evaluate(`performance.memory ? Math.round(performance.memory.usedJSHeapSize / 1048576) : null`);
  R.total_cpu_s = cpuBetween(tImp0, Date.now() - T0);
  R.wall_s = +((Date.now() - T0 - tImp0) / 1000).toFixed(1);
  try { R.shell_stats = await c.evaluate(`DS.shell("stats")`); } catch (_) { /* no stats */ }
  // memory series (every ~10 s) for the leak look
  R.mem_series = samples.filter((_, i) => i % 10 === 0).map((s) => [Math.round((s.at - tImp0) / 1000), Math.round(s.procs.reduce((a, p) => a + p.priv_mb, 0)), Math.round(s.procs.filter((p) => p.role === "renderer").reduce((a, p) => a + p.priv_mb, 0))]);
  try { await c.evaluate(`DS.quit()`); } catch (_) { /* gone */ }
  c.close();
}

function respSummary(r) {
  const lag = r.lag || [], raf = r.raf || [], long = r.long || [];
  return {
    longtasks: long.length, longtask_max_ms: long.length ? Math.max(...long) : 0, longtask_total_ms: long.reduce((a, b) => a + b, 0),
    loop_lag_p99_ms: pct(lag, 0.99), loop_lag_max_ms: lag.length ? Math.max(...lag) : 0, loop_ticks: lag.length,
    frames: raf.length, frame_gap_p99_ms: pct(raf, 0.99), frame_gap_max_ms: raf.length ? Math.max(...raf) : 0, frames_over_50ms: raf.filter((g) => g > 50).length,
    heap_peak_mb: r.heap ? Math.round(r.heap / 1048576) : undefined, mark: r.mark,
  };
}
function summarizeRecs(recs) {
  const ok = recs.filter((r) => r.ok), bad = recs.filter((r) => !r.ok);
  const f = (a, k) => a.map((r) => r[k]).filter((x) => typeof x === "number");
  const by = {};
  for (const r of recs) { const k = r.cls || "?"; (by[k] ||= []).push(r); }
  const whys = {};
  for (const r of bad) { const k = (r.why || "").replace(/\d+(\.\d+)?/g, "N").slice(0, 80); whys[k] = (whys[k] || 0) + 1; }
  return {
    n: recs.length, ok: ok.length, failed: bad.length, failed_whys: whys,
    frame_ms: { p50: pct(f(ok, "frame_ms"), 0.5), p90: pct(f(ok, "frame_ms"), 0.9), p99: pct(f(ok, "frame_ms"), 0.99), max: pct(f(ok, "frame_ms"), 1) },
    total_ms: { p50: pct(f(recs, "total_ms"), 0.5), p90: pct(f(recs, "total_ms"), 0.9), max: pct(f(recs, "total_ms"), 1), sum_s: +(f(recs, "total_ms").reduce((a, b) => a + b, 0) / 1000).toFixed(0) },
    stream_ms_p50: pct(f(recs, "stream_ms"), 0.5), set_ms_p50: pct(f(ok, "set_ms"), 0.5), set_ms_p99: pct(f(ok, "set_ms"), 0.99),
    thumb_bytes: { p50: pct(f(ok, "bytes"), 0.5), max: pct(f(ok, "bytes"), 1), total_mb: +(f(ok, "bytes").reduce((a, b) => a + b, 0) / 1048576).toFixed(1) },
    by_class: Object.fromEntries(Object.entries(by).map(([k, v]) => [k, { n: v.length, ok: v.filter((r) => r.ok).length, frame_ms_p50: pct(f(v.filter((r) => r.ok), "frame_ms"), 0.5), frame_ms_p90: pct(f(v.filter((r) => r.ok), "frame_ms"), 0.9), total_ms_max: pct(f(v, "total_ms"), 1) }])),
    visibility_seen: [...new Set(recs.map((r) => r.vis))],
    first_half_total_ms_p50: pct(f(recs.slice(0, Math.floor(recs.length / 2)), "total_ms"), 0.5), second_half_total_ms_p50: pct(f(recs.slice(Math.floor(recs.length / 2)), "total_ms"), 0.5),
  };
}

function corner() {
  try {
    const o = execFileSync("powershell", ["-NoProfile", "-Command", "Add-Type -AssemblyName System.Windows.Forms; $a=[System.Windows.Forms.Screen]::PrimaryScreen.WorkingArea; \"$($a.Right),$($a.Bottom)\""], { encoding: "utf8" }).trim().split(",").map(Number);
    return `${o[0] - 1000},${o[1] - 660},980,640`;
  } catch { return "40,40,980,640"; }
}
/** A window state change of the shell's own window (no input is sent): 6 minimize, 9 restore. */
function winState(pid, cmd) {
  execFileSync("powershell", ["-NoProfile", "-Command", `Add-Type '[DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int c);' -Name W -Namespace U; $p = Get-Process -Id ${pid}; [void][U.W]::ShowWindow($p.MainWindowHandle, ${cmd})`]);
}

let code = 0;
try { await main(); } catch (e) { console.log("FAIL", e.stack || e); R.error = String(e && e.message || e); code = 1; }
if (sampler) { try { sampler.kill(); } catch (_) { /* gone */ } }
if (proc) {
  for (let i = 0; i < 50 && proc.exitCode === null; i++) await sleep(100);
  if (proc.exitCode === null) { try { execFileSync("taskkill", ["/T", "/F", "/PID", String(proc.pid)], { stdio: "ignore" }); } catch (_) { /* gone */ } }
}
await sleep(1500);
try { execFileSync("powershell", ["-NoProfile", "-Command", `Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" | Where-Object { $_.CommandLine -like '*${PROFILE.replace(/'/g, "''")}*' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }`]); } catch (_) { /* none */ }
for (let i = 0; i < 20; i++) { try { fs.rmSync(TMP, { recursive: true, force: true }); break; } catch { await sleep(500); } }
const raw = R._recs; delete R._recs;
fs.mkdirSync(path.join(CRATE, "results"), { recursive: true });
const stamp = new Date().toISOString().replace(/[:.]/g, "-");
fs.writeFileSync(path.join(CRATE, "results", `videothumb-${LABEL}-${stamp}.json`), J(R, null, 1));
if (raw) fs.writeFileSync(path.join(CRATE, "results", `videothumb-${LABEL}-${stamp}-recs.json`), J(raw));
console.log(J(R, null, 1));
process.exit(code);
