// A zoo of video formats against the video preview (web/js/5-upload.js makePreview), in real
// Edge with the app as deployed (web/build.mjs). ffmpeg makes one short clip per
// container/codec pair (the rows of docs); each is handed to makePreview as a File
// with NO type (what a browser gives some files, and what fileType() in 1-core.js must fill in from
// the extension). A preview is a frame of the picture; sound is not checked.
//
// Two modes. Headless (`--headless --disable-gpu`, the default) has no HEVC decoder. `--gpu` runs a
// real window with the GPU (renderpc: it needs a desktop session and a GPU that decodes HEVC), which
// is what a person's browser and the desktop's WebView2 do.
//
// Each row says what this browser can do:
//   ok:  a 640-pixel-wide-or-less JPEG frame, the video's own shape, a palette
//   hw:  needs the GPU's decoder (HEVC): `ok` with --gpu, `gap` without
//   gap: a known gap (no demuxer or decoder: AVI, WMV, ProRes, HEVC 4:2:2, ...): the card keeps its
//        badge. The test checks that makePreview answers without hanging, and that a preview, if this
//        machine happens to decode the codec, is as good as an `ok` one. When a software decoder is
//        added, move the rows to `ok`.
// The MV-HEVC row (synthetic: mvhevc.mjs) plays only because the page hides its `lhvC` box (4d-lhvc.js);
// with --gpu the test also checks that the bytes as they are do not.
//
//   node web/tests/video_zoo.mjs [browser.exe] [--gpu]
// Needs ffmpeg (a format whose encoder this ffmpeg lacks is skipped and listed). Results in
// target/video_zoo.json (--gpu: target/video_zoo_gpu.json).
import { spawnSync, execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, rmrf, EDGE } from "./cdp.mjs";
import { addLhvc } from "./mvhevc.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const GPU = argv.includes("--gpu");
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 400))); if (!ok) fails++; return ok; };

const H264 = "-c:v libx264 -pix_fmt yuv420p", HEVC = "-c:v libx265 -x265-params log-level=error";
const aac = "-c:a aac", hvc1 = "-tag:v hvc1 -pix_fmt yuv420p", hvc1_10 = "-tag:v hvc1 -pix_fmt yuv420p10le";
const BT2020 = "-color_primaries bt2020 -colorspace bt2020nc";
/** [file name, ffmpeg output options, "ok" | "hw" | "gap", what it is, {src: the test picture's size, out: the video's size when ffmpeg changes it}] */
const ZOO = [
  ["h264.mp4", `${H264} -c:a aac`, "ok", "H.264 in MP4 (phones, most cameras)"],
  ["h264.m4v", `${H264} -c:a aac -f mp4`, "ok", "H.264 in M4V"],
  ["h264.mov", `${H264} -c:a aac`, "ok", "H.264 in QuickTime"],
  ["h264.mkv", `${H264} -c:a aac`, "ok", "H.264 in Matroska"],
  ["h264.3gp", `${H264} -c:a aac`, "ok", "H.264 in 3GP"],
  ["h264_fragmented.mp4", `${H264} ${aac} -movflags frag_keyframe+empty_moov`, "ok", "H.264 in fragmented MP4"],
  ["h264_10bit.mp4", "-c:v libx264 -pix_fmt yuv420p10le -c:a aac", "ok", "H.264 10-bit"],
  ["h264_422.mp4", `-c:v libx264 -pix_fmt yuv422p ${aac}`, "ok", "H.264 4:2:2"],
  ["h264_444.mp4", `-c:v libx264 -pix_fmt yuv444p ${aac}`, "ok", "H.264 4:4:4"],
  ["h264_yuvj.mp4", "-c:v libx264 -pix_fmt yuvj420p -c:a aac", "ok", "H.264, full-range colour (screen recorders)"],
  ["h264_vertical.mp4", `${H264} -vf scale=360:640 -c:a aac`, "ok", "H.264, portrait (shape kept)", { src: "360x640" }],
  ["h264_silent.mp4", `${H264} -an`, "ok", "H.264 without audio"],
  ["h264_4k.mp4", `${H264} ${aac} -t 1`, "ok", "H.264 4K", { src: "3840x2160" }],
  ["h264_8k.mp4", `${H264} ${aac} -t 1`, "ok", "H.264 8K", { src: "7680x4320" }],
  ["h264_2400sq.mp4", `${H264} ${aac} -t 1`, "ok", "H.264 2400x2400", { src: "2400x2400" }],
  ["vp8.webm", "-c:v libvpx -b:v 1M -c:a libvorbis", "ok", "VP8 in WebM"],
  ["vp9.webm", "-c:v libvpx-vp9 -b:v 1M -c:a libopus", "ok", "VP9 in WebM"],
  ["vp9_10bit.webm", "-c:v libvpx-vp9 -pix_fmt yuv420p10le -b:v 1M -c:a libopus", "ok", "VP9 10-bit"],
  ["vp9.mkv", "-c:v libvpx-vp9 -b:v 1M -c:a libopus", "ok", "VP9 in Matroska"],
  ["av1.mp4", "-c:v libsvtav1 -pix_fmt yuv420p -c:a aac", "ok", "AV1 in MP4"],
  ["av1_10bit.mp4", `-c:v libsvtav1 -pix_fmt yuv420p10le ${aac}`, "ok", "AV1 10-bit"],
  ["av1.webm", "-c:v libsvtav1 -pix_fmt yuv420p -c:a libopus", "ok", "AV1 in WebM"],
  // Sound codecs beside an H.264 picture: the picture must still come.
  ["audio_ac3.mp4", `${H264} -c:a ac3`, "ok", "H.264 with AC-3 sound"],
  ["audio_eac3.mp4", `${H264} -c:a eac3`, "ok", "H.264 with E-AC-3 sound"],
  ["audio_opus.mp4", `${H264} -c:a libopus`, "ok", "H.264 with Opus sound"],
  ["audio_flac.mp4", `${H264} -c:a flac -strict -2`, "ok", "H.264 with FLAC sound"],
  ["audio_alac.mov", `${H264} -c:a alac`, "ok", "H.264 with ALAC sound"],
  ["audio_pcm.mov", `${H264} -c:a pcm_s16le`, "ok", "H.264 with PCM sound"],
  ["audio_mp3.mp4", `${H264} -c:a libmp3lame`, "ok", "H.264 with MP3 sound"],
  ["audio_amr.3gp", `${H264} -c:a libopencore_amrnb -ar 8000 -ac 1`, "ok", "H.264 with AMR sound (old phones)"],
  // The reported case: a Windows capture tool's HEVC in MP4, full-range yuvj420p.
  ["hevc_hvc1.mp4", `${HEVC} ${hvc1} ${aac}`, "hw", "HEVC in MP4, hvc1 (iPhone, OBS, Game Bar)"],
  ["hevc_yuvj.mp4", `${HEVC} -tag:v hvc1 -pix_fmt yuvj420p -c:a aac`, "hw", "HEVC, full-range colour: a real-world file's kind"],
  ["hevc_hev1.mp4", `${HEVC} -tag:v hev1 -pix_fmt yuv420p -c:a aac`, "hw", "HEVC in MP4, hev1"],
  ["hevc_hvc1.mov", `${HEVC} ${hvc1} ${aac}`, "hw", "HEVC in QuickTime"],
  ["hevc.mkv", `${HEVC} -c:a aac`, "hw", "HEVC in Matroska"],
  ["hevc_pcm.mov", `${HEVC} ${hvc1} -c:a pcm_s16le`, "hw", "HEVC with PCM sound"],
  ["hevc_10bit.mp4", `${HEVC} ${hvc1_10} ${aac}`, "hw", "HEVC 10-bit (HDR phones)"],
  ["hevc_hlg.mp4", `${HEVC} ${hvc1_10} ${BT2020} -color_trc arib-std-b67 ${aac}`, "hw", "HEVC HDR, HLG"],
  ["hevc_pq.mp4", `-c:v libx265 -x265-params log-level=error:hdr10=1:repeat-headers=1 ${hvc1_10} ${BT2020} -color_trc smpte2084 ${aac}`, "hw", "HEVC HDR10, PQ"],
  ["hevc_nvenc.mp4", `-c:v hevc_nvenc -tag:v hvc1 ${aac}`, "hw", "HEVC from NVENC"],
  ["hevc_4k60.mp4", `${HEVC} ${hvc1} -r 60 ${aac} -t 1`, "hw", "HEVC 4K, 60 fps", { src: "3840x2160" }],
  ["hevc_8k.mp4", `${HEVC} ${hvc1} ${aac} -t 1`, "hw", "HEVC 8K", { src: "7680x4320" }],
  ["hevc_2400sq.mp4", `${HEVC} ${hvc1} ${aac} -t 1`, "hw", "HEVC 2400x2400", { src: "2400x2400" }],
  ["hevc_odd.mp4", `${HEVC} ${hvc1} ${aac}`, "hw", "HEVC, 642x362", { src: "642x362" }],
  // Plain HEVC from ffmpeg; the `lhvC` box is added below.
  ["mvhevc.mp4", `${HEVC} ${hvc1} ${aac}`, "hw", "MV-HEVC (stereo phone video): the lhvC box hidden by the page"],
  // Sound without a picture on the desktop.
  ["hevc_422_10.mp4", `${HEVC} -tag:v hvc1 -pix_fmt yuv422p10le ${aac}`, "gap", "HEVC 4:2:2 10-bit (Sony, Canon cameras)"],
  ["hevc_444.mp4", `${HEVC} -tag:v hvc1 -pix_fmt yuv444p ${aac}`, "gap", "HEVC 4:4:4"],
  ["mpeg4.mp4", "-c:v mpeg4 -c:a aac", "gap", "MPEG-4 part 2 in MP4"],
  ["mjpeg.mov", "-c:v mjpeg -c:a pcm_s16le", "gap", "Motion JPEG in QuickTime (old cameras)"],
  ["prores.mov", "-c:v prores_ks -c:a pcm_s16le", "gap", "ProRes in QuickTime"],
  ["h263.3gp", "-s 352x288 -c:v h263 -c:a aac -ar 8000 -ac 1", "gap", "H.263 in 3GP (old phones)", { out: "352x288" }],
  ["theora.ogv", "-c:v libtheora -q:v 6 -c:a libvorbis", "gap", "Theora in Ogg (dropped by Chromium)"],
  // Containers that do not open.
  ["mpeg4.avi", "-c:v mpeg4 -c:a libmp3lame", "gap", "MPEG-4 part 2 (DivX/Xvid) in AVI"],
  ["h264.avi", `${H264} -c:a libmp3lame`, "gap", "H.264 in AVI (the container is the gap)"],
  ["mjpeg.avi", "-c:v mjpeg -c:a pcm_s16le", "gap", "Motion JPEG in AVI"],
  ["h264.mts", `${H264} -c:a aac -f mpegts`, "gap", "H.264 in MPEG-TS (camcorders, .mts)"],
  ["flv.flv", "-c:v flv -c:a libmp3lame", "gap", "Flash video"],
  ["wmv.wmv", "-c:v msmpeg4 -c:a wmav2", "gap", "Windows Media Video"],
  ["wmv2.wmv", "-c:v wmv2 -c:a wmav2", "gap", "Windows Media Video 8"],
  ["mpeg1.mpg", "-c:v mpeg1video -c:a mp2", "gap", "MPEG-1"],
  ["mpeg2.mpeg", "-c:v mpeg2video -c:a mp2", "gap", "MPEG-2"],
];

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-vzoo-"));
const OUT = path.join(tmp, "dist");
const b = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${OUT}`], { encoding: "utf8" });
if (b.status !== 0) { console.error(b.stderr); process.exit(1); }

const made = [], skipped = [];
try { execFileSync("ffmpeg", ["-version"], { stdio: "ignore" }); } catch (_) { console.log("  (no ffmpeg: the zoo is skipped)"); await rmrf(tmp); process.exit(0); }
for (const [name, opts, expect, what, size = {}] of ZOO) {
  const src = size.src || "640x360";
  const file = path.join(OUT, name);
  try {
    execFileSync("ffmpeg", ["-v", "error", "-y", "-f", "lavfi", "-i", `testsrc2=size=${src}:rate=30`, "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000", "-t", "2", ...opts.split(" "), file], { stdio: ["ignore", "ignore", "pipe"] });
  } catch (_) { skipped.push(name); continue; }
  if (name === "mvhevc.mp4") fs.writeFileSync(file, addLhvc(fs.readFileSync(file)));
  const [w, h] = (size.out || src).split("x").map(Number);
  made.push({ name, expect: expect === "hw" ? (GPU ? "ok" : "gap") : expect, what, w, h });
}
console.log(`zoo: ${made.length} clips made${skipped.length ? `, skipped (no encoder here): ${skipped.join(", ")}` : ""}`);

const srv = await serveDist(OUT);
const profile = fs.mkdtempSync(path.join(tmp, "profile-"));
const br = await browser({ exe: EXE, profile, base: srv.base, gpu: GPU });
const R = { browser: null, gpu: GPU, rows: [] };
try {
  const a = await br.tab();
  await a.go("/");
  R.browser = await a.js("navigator.userAgent");
  console.log(`  ${GPU ? "windowed, with the GPU" : "headless, no GPU"}: ${R.browser}`);
  for (const { name, expect, what, w, h } of made) {
    // The frame is the video's shape; the JPEG is at most 640 px on its longer side.
    const k = Math.min(1, 640 / Math.max(w, h)), tw = Math.round(w * k), th = Math.round(h * k);
    const good = (g) => !!g && g.w === w && g.h === h && g.tw === tw && g.th === th && g.jpeg && g.palette > 0;
    const r = await a.js(`(async () => {
      const blob = await (await fetch("/${name}")).blob();
      const file = new File([blob], ${JSON.stringify(name)}, { type: "" });
      const type = fileType(file);
      const t0 = performance.now();
      const p = await makePreview(file);
      const ms = Math.round(performance.now() - t0);
      if (!p) return { type, ms, got: null };
      const bmp = await createImageBitmap(p.thumb);
      return { type, ms, got: { w: p.width, h: p.height, tw: bmp.width, th: bmp.height, jpeg: p.thumb.type === "image/jpeg", palette: p.palette.length } };
    })()`);
    R.rows.push({ name, expect, ...r });
    console.log(`  ${name.padEnd(18)} ${String(r && r.type).padEnd(20)} ${expect === "ok" ? "ok " : "gap"}  ${r && r.got ? `${r.got.w}x${r.got.h} -> ${r.got.tw}x${r.got.th} (${r.ms} ms)` : `no preview (${r && r.ms} ms)`}   ${what}`);
    check(r && r.type.startsWith("video/"), `${name}: a video type from the extension when the browser gave none`, r);
    if (expect === "ok") {
      check(r && r.got && r.got.w === w && r.got.h === h, `${name}: a frame with the video's shape`, r);
      check(r && good(r.got), `${name}: a JPEG preview with a palette`, r);
    } else {
      check(r && r.ms < 8500 && (r.got === null || good(r.got)), `${name}: a known gap: no preview and no hang, or a good one`, r);
      if (r && r.got) console.log(`    (${name} works on this machine)`);
    }
  }
  if (made.some((m) => m.name === "mvhevc.mp4")) {
    const m = await a.js(`(async () => {
      const blob = await (await fetch("/mvhevc.mp4")).blob();
      const masked = await lhvcBlob(blob);
      const out = {};
      let frame = null;
      if (${GPU}) { const url = URL.createObjectURL(blob); try { frame = !!(await videoPreviewFrom(url, { preload: "auto", out })); } finally { URL.revokeObjectURL(url); } }
      return { masked: masked !== blob && masked.size === blob.size, frame, why: out.why || "" };
    })()`);
    check(m && m.masked, "mvhevc.mp4: the page hides its lhvC box", m);
    // Without this the row would pass with no mask at all (a browser that decodes lhvC itself: look at 4d-lhvc.js again).
    if (GPU) check(m && m.frame === false, "mvhevc.mp4: the bytes as they are give no frame", m);
  }
  const csp = await a.js("JSON.stringify(window.__csp || [])");
  check(csp === "[]" && !a.errors.length, "no script errors or CSP violations", { csp, errors: a.errors });
} catch (e) {
  console.log("  FAIL", e && e.stack);
  fails++;
} finally {
  await br.close();
  srv.close();
  await rmrf(tmp);
}
fs.mkdirSync(path.join(ROOT, "target"), { recursive: true });
fs.writeFileSync(path.join(ROOT, "target", GPU ? "video_zoo_gpu.json" : "video_zoo.json"), JSON.stringify(R, null, 2));
console.log(fails ? `${fails} failed` : `video_zoo${GPU ? " (GPU)" : ""}: all passed`);
process.exit(fails ? 1 : 0);
