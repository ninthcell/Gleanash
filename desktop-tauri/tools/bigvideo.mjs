// A large video in the Tauri shell with a real window, through WebView2
// remote debugging (as tools/e2e.mjs): a generated MP4 of BIG_MB (default
// 1500 MB, ffmpeg: 1080p test pattern, constant bitrate with filler) is
// dropped in, then played: time to the first frame, seeks to ten places, and
// the memory of the shell process (Rust: decryption happens there) and of
// the whole process tree sampled throughout. With segmented files a range
// decrypts only its segments, so the shell should grow by a few segments and
// the answers in flight, not by the file.
//
//   node desktop-tauri/tools/bigvideo.mjs                 (GL_EXE: another gleanash-desktop.exe)
//   BIG_MB=1500 GL_EXE=…\old\gleanash-desktop.exe node desktop-tauri/tools/bigvideo.mjs   (before)
// Results: desktop-tauri/results/bigvideo-<time>.json. Large files are deleted afterwards
// (BIG_KEEP=path keeps the generated video at that path for the next run).
import { spawn, execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { connect } from "./cdp.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const CRATE = path.dirname(HERE), ROOT = path.dirname(CRATE);
const EXE = process.env.GL_EXE || path.join(ROOT, "target", "release", "gleanash-desktop.exe");
const BIG_MB = Number(process.env.BIG_MB || 1500);
const TMP = path.join(process.env.BIG_TMP || os.tmpdir(), `gl-bigvideo-${process.pid}`);
const PROFILE = path.join(TMP, "app"), LIB = path.join(TMP, "lib");
const VIDEO = process.env.BIG_KEEP || path.join(TMP, "big.mp4");
const PW = "bigvideo-password-1";
const PORT = 9700 + (process.pid % 200);
const env = { ...process.env, GLEANASH_APPDATA: PROFILE, GLEANASH_TEST_CONTROL: "1" };
const R = { exe: EXE, big_mb: BIG_MB, checks: [] };
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const J = (x) => JSON.stringify(x);
function check(name, ok, detail) { R.checks.push({ name, ok: !!ok, detail }); console.log(`${ok ? "ok  " : "FAIL"} ${name}${detail !== undefined ? "  " + J(detail) : ""}`); }
const mem = (pid) => JSON.parse(execFileSync("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", path.join(HERE, "mem.ps1"), "-Id", String(pid)], { encoding: "utf8" }).trim());
/** Private MB of the shell process alone (decryption happens there) and of its tree. */
function sample(pid) {
  const m = mem(pid);
  const own = m.each.map((e) => e.split(":")).find((e) => Number(e[1]) === pid);
  return { shell_mb: own ? Number(own[2]) : -1, tree_mb: m.private_mb };
}

function corner() {
  try {
    const o = execFileSync("powershell", ["-NoProfile", "-Command", "Add-Type -AssemblyName System.Windows.Forms; $a=[System.Windows.Forms.Screen]::PrimaryScreen.WorkingArea; \"$($a.Right),$($a.Bottom)\""], { encoding: "utf8" }).trim().split(",").map(Number);
    return `${o[0] - 1000},${o[1] - 660},980,640`;
  } catch { return "40,40,980,640"; }
}

function makeVideo() {
  if (fs.existsSync(VIDEO) && Math.abs(fs.statSync(VIDEO).size / 1e6 - BIG_MB) < BIG_MB * 0.2) return;
  const secs = 120, kbps = Math.round((BIG_MB * 8000) / secs);
  execFileSync("ffmpeg", ["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=1920x1080:rate=30", "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000", "-t", String(secs),
    "-c:v", "libx264", "-preset", "ultrafast", "-g", "30", "-pix_fmt", "yuv420p", "-b:v", `${kbps}k`, "-minrate", `${kbps}k`, "-maxrate", `${kbps}k`, "-bufsize", `${kbps * 2}k`, "-x264-params", "nal-hrd=cbr:filler=1",
    "-c:a", "aac", "-movflags", "+faststart", VIDEO], { stdio: "inherit" });
}

async function page(timeout = 30000) {
  for (let i = 0; ; i++) {
    const c = await connect(PORT, { timeout });
    try {
      if (await c.evaluate(`(async () => { const t = performance.now(); while (!window.HM && performance.now() - t < 20000) await new Promise(r => setTimeout(r, 25)); return !!window.HM; })()`)) return c;
    } catch (e) { if (i >= 10) throw e; }
    c.close();
    await sleep(300);
  }
}

async function main() {
  if (!fs.existsSync(EXE)) throw new Error(`no ${EXE}`);
  fs.rmSync(path.join(TMP, "app"), { recursive: true, force: true });
  fs.rmSync(LIB, { recursive: true, force: true });
  fs.mkdirSync(PROFILE, { recursive: true });
  const t0 = Date.now();
  makeVideo();
  R.video_mb = fs.statSync(VIDEO).size / 1e6;
  console.log(`video ${R.video_mb.toFixed(0)} MB (${((Date.now() - t0) / 1000).toFixed(0)} s to make); exe ${EXE}`);
  const p = spawn(EXE, ["--library", LIB, "--cdp", String(PORT), "--pos", corner(), "--no-sync"], { env, stdio: ["ignore", "ignore", "pipe"] });
  let err = "";
  p.stderr.on("data", (d) => { err += d; });
  try {
    const c = await page();
    await c.evaluate(`HM.call("create", ${J({ dir: LIB, name: "큰 동영상", password: PW })})`);
    const ta = Date.now();
    await c.evaluate(`HM.shell("test_drop", ${J({ paths: [VIDEO] })})`);
    const total = await c.evaluate(`(async () => { const t = performance.now(); while (HM.S.total < 1 && performance.now() - t < 600000) await new Promise(r => setTimeout(r, 100)); return HM.S.total; })()`);
    R.import_s = (Date.now() - ta) / 1000;
    check("the video was imported", total === 1, { import_s: R.import_s });
    await sleep(3000);
    const before = sample(p.pid);
    R.memory_before = before;
    // Playback with memory sampled every 200 ms meanwhile.
    let peak = { ...before }, stop = false;
    const loop = (async () => { while (!stop) { try { const m = sample(p.pid); peak = { shell_mb: Math.max(peak.shell_mb, m.shell_mb), tree_mb: Math.max(peak.tree_mb, m.tree_mb) }; } catch {} await sleep(200); } })();
    const list = await c.evaluate(`HM.call("list", {offset: 0, limit: 10})`);
    const id = list.items[0].id;
    const play = await c.evaluate(`(async () => {
      const it = await HM.call("item", { id: ${J(id)} });
      const ev = (v, name, ms) => new Promise((res, rej) => { v.addEventListener(name, res, { once: true }); v.addEventListener("error", () => rej(new Error("video error " + (v.error && v.error.code))), { once: true }); setTimeout(() => rej(new Error("no " + name)), ms); });
      const t0 = performance.now(); const v = HM.openViewer(it);
      await ev(v, "loadeddata", 60000);
      const first = performance.now() - t0;
      await v.play().catch(() => {}); await new Promise((r) => setTimeout(r, 1500));
      const seeks = [];
      for (const f of [0.9, 0.1, 0.5, 0.75, 0.25, 0.95, 0.05, 0.6, 0.4, 0.85]) {
        const t1 = performance.now(); v.currentTime = v.duration * f; await ev(v, "seeked", 30000);
        seeks.push(Math.round(performance.now() - t1)); await new Promise((r) => setTimeout(r, 500));
      }
      const r = { first_frame_ms: Math.round(first), seeks_ms: seeks, duration: v.duration, w: v.videoWidth };
      HM.closeViewer(); return r; })()`);
    stop = true;
    await loop;
    await sleep(2000);
    R.play = play;
    R.memory_peak = peak;
    R.memory_after = sample(p.pid);
    check("plays and seeks", play && play.w === 1920 && play.duration > 100, play);
    console.log("memory before", J(before), "peak", J(peak), "after", J(R.memory_after));
    R.shell_growth_mb = peak.shell_mb - before.shell_mb;
    check("the shell process grew by less than 64 MB while playing and seeking", R.shell_growth_mb < 64, { growth_mb: R.shell_growth_mb });
    try { R.stats = await c.evaluate(`HM.shell("stats")`); } catch {}
    c.close();
  } finally {
    try { execFileSync("taskkill", ["/T", "/F", "/PID", String(p.pid)], { stdio: "ignore" }); } catch {}
    await sleep(1500);
    try { execFileSync("powershell", ["-NoProfile", "-Command", `Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" | Where-Object { $_.CommandLine -like '*${PROFILE.replace(/'/g, "''")}*' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }`]); } catch {}
    if (err && process.env.GL_LOG) console.log(err.slice(-2000));
  }
}

let code = 0;
try { await main(); } catch (e) { console.log("FAIL", e.stack || e); code = 1; }
for (let i = 0; i < 20; i++) { try { fs.rmSync(TMP, { recursive: true, force: true }); break; } catch { await sleep(500); } }
fs.mkdirSync(path.join(CRATE, "results"), { recursive: true });
fs.writeFileSync(path.join(CRATE, "results", `bigvideo-${new Date().toISOString().replace(/[:.]/g, "-")}.json`), J(R));
if (R.checks.some((c) => !c.ok)) code = 1;
process.exit(code);
