// A synthetic but playable MP4 of a chosen size, with `moov` first or last
// (the files `sync/tests/first_frame.rs` and `web/tests/first_frame.mjs` use).
//
//   node tools/ff-video.mjs --mb 100 --layout front|back --out <file.mp4> [--secs 8]
//
// A short real clip (ffmpeg: 720p test pattern + a tone, H.264/AAC) is written with or without
// `-movflags +faststart`; then the media data box (`mdat`) is made `--mb` MB long by appending
// pseudo-random bytes at its end. The sample tables in `moov` do not change (they point at the clip's
// own bytes at the start of `mdat`), so the file plays like the short clip, while its size and the
// position of `moov` are those of a long recording: a real file of that size also needs only its first
// few MB, plus `moov`, for the first frame. Needs ffmpeg on PATH.
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

const args = process.argv.slice(2);
const opt = (n, d) => { const i = args.indexOf(n); return i >= 0 ? args[i + 1] : d; };
const mb = Number(opt("--mb", 100)), layout = opt("--layout", "front"), out = opt("--out"), secs = Number(opt("--secs", 8));
if (!out || !["front", "back"].includes(layout)) { console.error("usage: node tools/ff-video.mjs --mb N --layout front|back --out file.mp4"); process.exit(2); }

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gl-ffv-"));
const clip = path.join(tmp, "clip.mp4");
execFileSync("ffmpeg", ["-v", "error", "-y", "-f", "lavfi", "-i", `testsrc2=size=1280x720:rate=30`, "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000", "-t", String(secs),
  "-c:v", "libx264", "-preset", "veryfast", "-g", "30", "-pix_fmt", "yuv420p", "-b:v", "6M", "-c:a", "aac", ...(layout === "front" ? ["-movflags", "+faststart"] : []), clip], { stdio: "inherit" });

const src = fs.openSync(clip, "r");
const len = fs.fstatSync(src).size;
const boxes = [];
for (let at = 0; at + 8 <= len;) {
  const h = Buffer.alloc(16);
  fs.readSync(src, h, 0, 16, at);
  let size = h.readUInt32BE(0), hl = 8;
  if (size === 1) { size = Number(h.readBigUInt64BE(8)); hl = 16; } else if (size === 0) size = len - at;
  boxes.push({ at, size, hl, type: h.toString("latin1", 4, 8) });
  at += size;
}
const order = boxes.map((b) => b.type);
const mdatAt = order.indexOf("mdat"), moovAt = order.indexOf("moov");
if (mdatAt < 0 || moovAt < 0 || (layout === "front") !== (moovAt < mdatAt)) throw new Error(`unexpected layout ${order.join(",")}`);
const mdat = boxes[mdatAt];
if (mdat.hl !== 8) throw new Error("64-bit mdat in the clip");
const target = Math.round(mb * 1e6);
const pad = Math.max(0, target - len);
if (mdat.size + pad >= 2 ** 32) throw new Error("mdat would pass 4 GiB");

const fd = fs.openSync(out, "w");
const copy = (from, n) => { const b = Buffer.alloc(Math.min(n, 1 << 22)); for (let o = 0; o < n;) { const k = Math.min(b.length, n - o); fs.readSync(src, b, 0, k, from + o); fs.writeSync(fd, b, 0, k); o += k; } };
for (const b of boxes) {
  if (b !== mdat) { copy(b.at, b.size); continue; }
  const h = Buffer.alloc(8); h.writeUInt32BE(b.size + pad, 0); h.write("mdat", 4, "latin1");
  fs.writeSync(fd, h);
  copy(b.at + 8, b.size - 8);
  // Pseudo-random filler (xorshift32), 4 MiB at a time.
  let x = 0x9e3779b9 >>> 0; const buf = Buffer.alloc(1 << 22);
  for (let left = pad; left > 0;) {
    const k = Math.min(buf.length, left);
    for (let i = 0; i < k; i += 4) { x ^= x << 13; x >>>= 0; x ^= x >>> 17; x ^= x << 5; x >>>= 0; buf.writeUInt32LE(x, i); }
    fs.writeSync(fd, buf, 0, k);
    left -= k;
  }
}
fs.closeSync(fd); fs.closeSync(src);
fs.rmSync(tmp, { recursive: true, force: true });
console.log(`${out}: ${(fs.statSync(out).size / 1e6).toFixed(1)} MB, boxes ${order.join(",")}, moov ${layout === "front" ? "first" : "last"}`);
