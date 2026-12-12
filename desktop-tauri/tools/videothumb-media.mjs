// Test media for tools/videothumb-bench.mjs, made with ffmpeg and kept in a
// directory for the next run (VT_MEDIA, default: next to the temp directory).
//   node desktop-tauri/tools/videothumb-media.mjs <mixed|heavy|special|big> [dir]
// Every file is unique (a metadata comment / a JPEG comment segment), so the library's
// dedupe by content never merges two of them. Videos come in four classes of a phone
// library; half have the moov box at the front (+faststart), half at the end (what a
// camera writes), as both occur in real libraries.
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

export const CLASSES = {
  // name: [width, height, seconds, Mbps, share of a video library]
  phone1080: [1920, 1080, 10, 10, 0.55],
  clip720: [1280, 720, 8, 4, 0.25],
  phone4k: [3840, 2160, 8, 40, 0.13],
  long1080: [1920, 1080, 60, 8, 0.07],
};
export const SCENARIOS = {
  mixed: { photos: 500, videos: 100 },
  heavy: { photos: 0, videos: 600 },
};

const ff = (args) => execFileSync("ffmpeg", ["-v", "error", "-y", ...args], { stdio: ["ignore", "inherit", "inherit"] });

function base(dir, name, [w, h, secs, mbps], k) {
  const f = path.join(dir, `_base-${name}-${k}.mp4`);
  if (fs.existsSync(f)) return f;
  const src = ["testsrc2", "mandelbrot", "life"][k % 3];
  const kb = mbps * 1000;
  const input = src === "testsrc2" ? `testsrc2=size=${w}x${h}:rate=30` : src === "mandelbrot" ? `mandelbrot=size=${w}x${h}:rate=30` : `life=size=${w}x${h}:rate=30:mold=10:ratio=0.1:death_color=#C83232:life_color=#00ff00,scale=${w}:${h}`;
  ff(["-f", "lavfi", "-i", input, "-f", "lavfi", "-i", "sine=frequency=" + (330 + 110 * k) + ":sample_rate=48000", "-t", String(secs),
    "-c:v", "libx264", "-preset", "ultrafast", "-g", "30", "-pix_fmt", "yuv420p", "-b:v", `${kb}k`, "-minrate", `${kb}k`, "-maxrate", `${kb}k`, "-bufsize", `${kb * 2}k`,
    "-x264-params", "nal-hrd=cbr:filler=1", "-c:a", "aac", "-b:a", "128k", f]);
  return f;
}

/** `n` unique videos of the class mix; returns the paths. */
export function videos(dir, n, tag) {
  fs.mkdirSync(dir, { recursive: true });
  const out = [];
  const names = Object.keys(CLASSES);
  const counts = names.map((c) => Math.round(n * CLASSES[c][4]));
  counts[0] += n - counts.reduce((a, b) => a + b, 0);
  names.forEach((c, ci) => {
    const bs = [0, 1, 2].map((k) => base(dir, c, CLASSES[c], k));
    for (let i = 0; i < counts[ci]; i++) {
      const f = path.join(dir, `${tag}-${c}-${String(i).padStart(3, "0")}.mp4`);
      if (!fs.existsSync(f)) ff(["-i", bs[i % 3], "-c", "copy", "-metadata", `comment=${tag}-${c}-${i}`, ...(i % 2 ? [] : ["-movflags", "+faststart"]), f]);
      out.push(f);
    }
  });
  return out;
}

/** `n` unique JPEG photos (4000 × 3000 noise, a few MB each). */
export function photos(dir, n) {
  fs.mkdirSync(dir, { recursive: true });
  const bases = [];
  for (let k = 0; k < 6; k++) {
    const f = path.join(dir, `_base-photo-${k}.jpg`);
    if (!fs.existsSync(f)) ff(["-f", "lavfi", "-i", "testsrc2=size=4000x3000:rate=1", "-vf", `noise=alls=${10 + k * 4}:allf=t+u:all_seed=${k + 1}`, "-frames:v", "1", "-q:v", "3", f]);
    bases.push(fs.readFileSync(f));
  }
  const out = [];
  for (let i = 0; i < n; i++) {
    const f = path.join(dir, `photo-${String(i).padStart(4, "0")}.jpg`);
    if (!fs.existsSync(f)) {
      const b = bases[i % bases.length], text = Buffer.from(`gl61 photo ${i}`);
      const com = Buffer.alloc(4 + text.length);
      com[0] = 0xff; com[1] = 0xfe; com.writeUInt16BE(2 + text.length, 2); text.copy(com, 4);
      fs.writeFileSync(f, Buffer.concat([b.subarray(0, 2), com, b.subarray(2)]));
    }
    out.push(f);
  }
  return out;
}

/** One-off files for the "what can go wrong" cases: [label, path]. */
export function special(dir) {
  fs.mkdirSync(dir, { recursive: true });
  const L = [];
  const mk = (label, name, args) => { const f = path.join(dir, name); if (!fs.existsSync(f)) { try { ff(args.map((a) => (a === "OUT" ? f : a))); } catch (_) { return; } } L.push([label, f]); };
  const t = (size, secs) => ["-f", "lavfi", "-i", `testsrc2=size=${size}:rate=30`, "-f", "lavfi", "-i", "sine=frequency=500", "-t", String(secs)];
  const h264 = ["-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-c:a", "aac"];
  for (let i = 0; i < 3; i++) {
    mk("h264-1080-faststart", `sp-h264fs-${i}.mp4`, [...t("1920x1080", 10), ...h264, "-b:v", "10M", "-movflags", "+faststart", "-metadata", `comment=a${i}`, "OUT"]);
    mk("h264-1080-moov-at-end", `sp-h264end-${i}.mp4`, [...t("1920x1080", 10), ...h264, "-b:v", "10M", "-metadata", `comment=b${i}`, "OUT"]);
    mk("h264-4k60", `sp-4k60-${i}.mp4`, [...t("3840x2160", 6).map((x) => x.replace("rate=30", "rate=60")), ...h264, "-b:v", "60M", "-metadata", `comment=c${i}`, "OUT"]);
    mk("hevc-1080", `sp-hevc-${i}.mp4`, [...t("1920x1080", 8), "-c:v", "libx265", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-tag:v", "hvc1", "-c:a", "aac", "-b:v", "8M", "-metadata", `comment=d${i}`, "OUT"]);
    mk("vp9-webm-1080", `sp-vp9-${i}.webm`, [...t("1920x1080", 6), "-c:v", "libvpx-vp9", "-deadline", "realtime", "-cpu-used", "8", "-b:v", "4M", "-c:a", "libopus", "-metadata", `comment=e${i}`, "OUT"]);
    mk("av1-mp4-1080", `sp-av1-${i}.mp4`, [...t("1920x1080", 6), "-c:v", "libsvtav1", "-preset", "10", "-b:v", "4M", "-c:a", "aac", "-metadata", `comment=f${i}`, "OUT"]);
    mk("avi-mpeg4", `sp-mpeg4-${i}.avi`, [...t("1280x720", 6), "-c:v", "mpeg4", "-b:v", "4M", "-c:a", "mp3", "-metadata", `comment=g${i}`, "OUT"]);
    mk("mkv-h264", `sp-mkv-${i}.mkv`, [...t("1920x1080", 8), ...h264, "-b:v", "8M", "-metadata", `comment=h${i}`, "OUT"]);
    mk("flv-h264", `sp-flv-${i}.flv`, [...t("1280x720", 6), ...h264, "-b:v", "3M", "-metadata", `comment=i${i}`, "OUT"]);
    mk("mp4-audio-only", `sp-audio-${i}.mp4`, ["-f", "lavfi", "-i", "sine=frequency=440", "-t", "5", "-c:a", "aac", "-metadata", `comment=j${i}`, "OUT"]);
  }
  // Damaged: moov at the end but the file cut in half; random bytes named .mp4.
  for (let i = 0; i < 3; i++) {
    const src = path.join(dir, `sp-h264end-${i}.mp4`);
    const cut = path.join(dir, `sp-cut-${i}.mp4`);
    if (fs.existsSync(src)) { if (!fs.existsSync(cut)) fs.writeFileSync(cut, fs.readFileSync(src).subarray(0, Math.floor(fs.statSync(src).size / 2))); L.push(["mp4-cut-in-half (no moov)", cut]); }
    const junk = path.join(dir, `sp-junk-${i}.mp4`);
    if (!fs.existsSync(junk)) fs.writeFileSync(junk, Buffer.from(Array.from({ length: 300000 }, (_, k) => (k * 2654435761 + i * 97) & 255)));
    L.push(["random-bytes-named-mp4", junk]);
  }
  return L;
}

/** One big file (moov at the end, 4K, `mb` MB). */
export function big(dir, mb) {
  fs.mkdirSync(dir, { recursive: true });
  const f = path.join(dir, `big-${mb}.mp4`);
  if (fs.existsSync(f)) return f;
  const secs = 120, kb = Math.round((mb * 8000) / secs);
  ff(["-f", "lavfi", "-i", "testsrc2=size=3840x2160:rate=30", "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000", "-t", String(secs),
    "-c:v", "libx264", "-preset", "ultrafast", "-g", "60", "-pix_fmt", "yuv420p", "-b:v", `${kb}k`, "-minrate", `${kb}k`, "-maxrate", `${kb}k`, "-bufsize", `${kb * 2}k`, "-x264-params", "nal-hrd=cbr:filler=1", "-c:a", "aac", f]);
  return f;
}

export function mediaRoot() { return process.env.VT_MEDIA || path.join(process.env.BIG_TMP || os.tmpdir(), "gl61-media"); }

if (import.meta.url === `file:///${process.argv[1].replace(/\\/g, "/")}`) {
  const [what, dir = mediaRoot()] = process.argv.slice(2);
  const t0 = Date.now();
  let files = [];
  if (what === "mixed" || what === "heavy") { const s = SCENARIOS[what]; files = [...photos(path.join(dir, "photos"), s.photos), ...videos(path.join(dir, what), s.videos, what)]; }
  else if (what === "special") files = special(path.join(dir, "special")).map((x) => x[1]);
  else if (what === "big") files = [big(path.join(dir, "big"), 1000)];
  const bytes = files.reduce((a, f) => a + fs.statSync(f).size, 0);
  console.log(`${what}: ${files.length} files, ${(bytes / 1e9).toFixed(2)} GB, ${((Date.now() - t0) / 1000).toFixed(0)} s, in ${dir}`);
}
