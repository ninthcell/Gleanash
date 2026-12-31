// MV-HEVC files in the real desktop app (test mode, temporary profile): dropped in, then
// opened in the viewer, which reads them through gl://. Makes two synthetic files (ffmpeg libx265 HEVC with the 52-byte
// lhvC box, web/tests/mvhevc.mjs; moov at the end and in front); more files can be named. Needs a GPU that decodes HEVC
// and a desktop session: the window opens unfocused in the bottom-right corner, driven through CDP only (no input).
//
//   node desktop-tauri/tools/e2e-mvhevc.mjs [file.mp4 ...]      (GL_EXE: another gleanash-desktop.exe)
//
// Each file must play from gl:// (frames decoded, a seek), give a frame to the camera button, and fail as the bytes on disk (a blob URL): without
// that second answer the first one says nothing. Sweep suite: gui:mvhevc_e2e.
import fs from "node:fs"; import os from "node:os"; import path from "node:path";
import { spawn, execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { connect } from "./cdp.mjs";
import { addLhvc } from "../../web/tests/mvhevc.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const exe = process.env.GL_EXE || path.join(HERE, "..", "..", "target", "release", "gleanash-desktop.exe");
const extra = process.argv.slice(2);
try { execFileSync("ffmpeg", ["-version"], { stdio: "ignore" }); } catch (_) { console.log("(no ffmpeg: skipped)"); process.exit(0); }
const TMP = fs.mkdtempSync(path.join(os.tmpdir(), "gl-mvhevc-"));
const IN = path.join(TMP, "in"), PROFILE = path.join(TMP, "app"), LIB = path.join(TMP, "lib");
const PORT = 9660 + (process.pid % 90), J = JSON.stringify, sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let fails = 0;
const check = (ok, what, got) => { console.log(`${ok ? "ok  " : "FAIL"} ${what}  ${J(got)}`); if (!ok) fails++; };
fs.mkdirSync(IN, { recursive: true }); fs.mkdirSync(PROFILE, { recursive: true });
fs.writeFileSync(path.join(PROFILE, "desktop-beta.json"), J({ tray_hint_shown: true }));

const plain = path.join(TMP, "plain.mp4"), end = path.join(IN, "mv_moov_end.mp4"), front = path.join(IN, "mv_moov_front.mp4");
execFileSync("ffmpeg", ["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=30", "-t", "6", "-c:v", "libx265", "-x265-params", "log-level=error", "-pix_fmt", "yuv420p", "-tag:v", "hvc1", plain]);
fs.writeFileSync(end, addLhvc(fs.readFileSync(plain)));
execFileSync("ffmpeg", ["-v", "error", "-y", "-i", end, "-c", "copy", "-tag:v", "hvc1", "-movflags", "+faststart", front]);
const files = [end, front, ...extra];
for (const f of files) check(fs.readFileSync(f).includes("lhvC"), "the file has an lhvC box", path.basename(f));

const screen = () => { try { const [r, b] = execFileSync("powershell", ["-NoProfile", "-Command", 'Add-Type -AssemblyName System.Windows.Forms; $a=[System.Windows.Forms.Screen]::PrimaryScreen.WorkingArea; "$($a.Right),$($a.Bottom)"'], { encoding: "utf8" }).trim().split(",").map(Number); return `${r - 1000},${b - 660},980,640`; } catch { return "40,40,980,640"; } };
// A window Windows thinks is covered (other gui suites use the same corner) never requests its media. The environment
// variable reaches WebView2 beside, or instead of, the shell's own switches, so those are repeated here.
const BROWSER_ARGS = `--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,CalculateNativeWinOcclusion --disable-backgrounding-occluded-windows --disable-renderer-backgrounding --remote-debugging-port=${PORT}`;
const p = spawn(exe, ["--library", LIB, "--cdp", String(PORT), "--pos", screen(), "--no-sync"], { env: { ...process.env, GLEANASH_APPDATA: PROFILE, GLEANASH_TEST_CONTROL: "1", WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: BROWSER_ARGS }, stdio: "ignore" });
try {
  let c;
  for (let i = 0; ; i++) {
    if (i > 100) throw new Error("the app did not show its page");
    c = await connect(PORT, { timeout: 60000 });
    // (DS is a top-level binding of the page, not a property of window.)
    try { if (await c.evaluate(`(async () => { const t = performance.now(); while (!(typeof DS !== "undefined" && window.HMUI && document.querySelector("#w-create")) && performance.now() - t < 20000) await new Promise(r => setTimeout(r, 25)); return !!document.querySelector("#w-create"); })()`)) break; } catch (e) { if (i > 10) throw e; }
    c.close(); await sleep(300);
  }
  console.log("# " + await c.evaluate("navigator.userAgent"));
  // The start screen's create form; the folder named on the command line is granted (a dialog would need a person).
  await c.evaluate(`(async () => {
    const q = (s) => document.querySelector(s), until = async (s) => { const t = performance.now(); while (!q(s)) { if (performance.now() - t > 20000) throw new Error("no " + s); await new Promise((r) => setTimeout(r, 50)); } return q(s); };
    const type = (s, v) => { const e = q(s); e.value = v; e.dispatchEvent(new Event("input", { bubbles: true })); };
    (await until("#w-create")).click(); await until("#lf");
    HMUI.DK.pick = ${J(LIB)}; q("#dir").textContent = ${J(LIB)}; type("#lib-name", "videos"); type("#pw", "mvhevc-e2e-password"); type("#pw2", "mvhevc-e2e-password"); q("#lf").requestSubmit();
    await until("#d-toolbar"); return true; })()`);
  await c.evaluate(`DS.shell("test_drop", ${J({ paths: files })})`);
  const n = await c.evaluate(`(async () => { const t = performance.now(); while ((HMUI.S.list || []).length < ${files.length} && performance.now() - t < 120000) await new Promise(r => setTimeout(r, 200)); return (HMUI.S.list || []).length; })()`);
  check(n === files.length, "added", n);
  // The previews of videos are frames read through gl:// too.
  const thumbs = await c.evaluate(`(async () => { const t = performance.now(); while (HMUI.S.list.some((i) => !i.has_thumb) && performance.now() - t < 60000) await new Promise(r => setTimeout(r, 300)); return HMUI.S.list.filter((i) => i.has_thumb).length; })()`);
  check(thumbs === files.length, "previews made from the videos", thumbs);
  for (const f of files) {
    const name = path.basename(f).replace(/\.[^.]+$/, "");
    const r = await c.evaluate(`(async () => {
      const it = HMUI.S.list.find((i) => i.name === ${J(name)} || i.name === ${J(path.basename(f))});
      if (!it) return { error: "no item", names: HMUI.S.list.map((i) => i.name) };
      HMUI.openViewer(it.id);
      let v; const t0 = performance.now();
      while (!(v = document.querySelector(".viewer .slide:nth-child(2) video")) || !v.src) { if (performance.now() - t0 > 15000) return { error: "no video" }; await new Promise((r) => setTimeout(r, 50)); }
      v.muted = true; v.play().catch(() => {});
      await new Promise((r) => setTimeout(r, 3000));
      const out = { src: v.src.replace(/\\/o\\/.*/, "/o/…"), size: v.videoWidth + "x" + v.videoHeight, t: +v.currentTime.toFixed(2), decoded: v.getVideoPlaybackQuality().totalVideoFrames, err: v.error && v.error.code + " " + v.error.message };
      if (!v.error) { const to = v.duration * 0.8; v.currentTime = to; await new Promise((res) => { v.addEventListener("seeked", res, { once: true }); setTimeout(res, 5000); }); await new Promise((r) => setTimeout(r, 500)); out.seek = [+to.toFixed(2), +v.currentTime.toFixed(2)]; out.err = v.error && v.error.code + " " + v.error.message; }
      // The camera button: the frame is read back from the playing gl:// video and stored as a picture.
      v.pause();
      document.querySelector(".viewer .slide:nth-child(2) .vb-frame").click();
      const t1 = performance.now(), frame = () => HMUI.S.list.find((i) => i.ext === "png" && i.name.startsWith(${J(name)} + " "));
      while (!frame() && performance.now() - t1 < 15000) await new Promise((r) => setTimeout(r, 100));
      const f = frame();
      out.frame = f ? { name: f.name, size: f.width + "x" + f.height, colours: f.palette.length, thumb: f.has_thumb } : (document.querySelector("#toast") || {}).textContent || "none";
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
      await new Promise((r) => setTimeout(r, 500));
      return out; })()`);
    check(r.frame && r.frame.size === r.size && r.frame.colours > 1 && r.frame.thumb, `the camera button saves the frame: ${name}`, r.frame);
    check(!r.error && !r.err && /gl\.localhost\/o\//.test(r.src) && r.decoded > 10 && r.size !== "0x0" && r.seek && r.seek[1] >= r.seek[0] - 0.5, `plays from gl://: ${name}`, r);
    // The same file's bytes as they are.
    const buf = fs.readFileSync(f);
    await c.evaluate("window.__parts = []");
    for (let o = 0; o < buf.length; o += 6 << 20) await c.evaluate(`(() => { const s = atob(${J(buf.subarray(o, o + (6 << 20)).toString("base64"))}); const u = new Uint8Array(s.length); for (let i = 0; i < s.length; i++) u[i] = s.charCodeAt(i); window.__parts.push(u); return 1; })()`);
    const raw = await c.evaluate(`(async () => {
      const url = URL.createObjectURL(new Blob(window.__parts, { type: "video/mp4" })); window.__parts = null;
      const v = document.createElement("video"); v.muted = true; document.body.appendChild(v); v.src = url; v.play().catch(() => {});
      await new Promise((r) => setTimeout(r, 3000));
      const out = { decoded: v.getVideoPlaybackQuality().totalVideoFrames, err: v.error && v.error.code + " " + v.error.message }; v.remove(); URL.revokeObjectURL(url); return out; })()`);
    check(!!raw.err, `the bytes as they are do not: ${name}`, raw);
  }
  c.close();
} finally {
  try { execFileSync("taskkill", ["/T", "/F", "/PID", String(p.pid)], { stdio: "ignore" }); } catch {}
  for (let i = 0; i < 30; i++) { await sleep(500); try { fs.rmSync(TMP, { recursive: true, force: true }); break; } catch {} }
  console.log(fs.existsSync(TMP) ? "left behind: " + TMP : "temporary files removed");
}
console.log(fails ? `${fails} failed` : "e2e-mvhevc: all passed");
process.exit(fails ? 1 : 0);
