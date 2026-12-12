// Layout survey of MP4/MOV files: top-level box headers only. Reads 16 bytes per box (and the
// child headers of `moov`), never the media data, and prints NO file names: files are numbered v1, v2, ... in the
// order of their sorted names, so a report can say "v7: moov last, 4.2 MB" about private files.
//
//   node tools/mp4-survey.mjs <dir-or-files...> [--json]
//
// Per file: size, `ftyp` brand, the order of the top-level boxes (runs of the same type collapsed), `moov` position
// (front = before the first `mdat`, back = after) and size, `mdat` largesize (64-bit size field), fragmented
// (`mvex` in `moov`, `moof` boxes), `sidx` / `mfra` present, number of tracks.
import fs from "node:fs";
import path from "node:path";

const args = process.argv.slice(2);
const json = args.includes("--json");
const inputs = args.filter((a) => !a.startsWith("--"));
const files = [];
for (const p of inputs) {
  if (fs.statSync(p).isDirectory()) for (const f of fs.readdirSync(p).sort()) { if (/\.(mp4|m4v|mov)$/i.test(f)) files.push(path.join(p, f)); } else files.push(p);
}

function head(fd, at, len) { const b = Buffer.alloc(16); const n = fs.readSync(fd, b, 0, 16, at); return n < 8 ? null : b; }
function box(fd, at, end) {
  const b = head(fd, at);
  if (!b) return null;
  let size = b.readUInt32BE(0), hl = 8, large = false;
  if (size === 1) { size = Number(b.readBigUInt64BE(8)); hl = 16; large = true; } else if (size === 0) size = end - at;
  if (size < hl || at + size > end) return { bad: true, at, type: b.toString("latin1", 4, 8), size };
  return { at, size, hl, large, type: b.toString("latin1", 4, 8), b };
}

function survey(file) {
  const fd = fs.openSync(file, "r");
  try {
    const len = fs.fstatSync(fd).size;
    const out = { size: len, boxes: [], counts: {}, brand: null, moovAt: null, moovSize: null, moovPos: null, mdatLarge: false, mdatSizes: [], fragmented: false, sidx: false, mfra: false, tracks: 0, bad: false };
    let seenMdat = false;
    for (let at = 0, n = 0; at + 8 <= len && n < 1e6; n++) {
      const bx = box(fd, at, len);
      if (!bx) break;
      if (bx.bad) { out.bad = true; break; }
      out.counts[bx.type] = (out.counts[bx.type] || 0) + 1;
      const last = out.boxes[out.boxes.length - 1];
      if (last && last.t === bx.type) last.n++; else out.boxes.push({ t: bx.type, n: 1 });
      if (bx.type === "ftyp") out.brand = bx.b.toString("latin1", 8, 12);
      if (bx.type === "mdat") { seenMdat = true; if (bx.large) out.mdatLarge = true; out.mdatSizes.push(bx.size); }
      if (bx.type === "sidx") out.sidx = true;
      if (bx.type === "mfra") out.mfra = true;
      if (bx.type === "moof") out.fragmented = true;
      if (bx.type === "moov") {
        out.moovAt = bx.at; out.moovSize = bx.size; out.moovPos = seenMdat ? "back" : "front";
        for (let c = bx.at + bx.hl; c + 8 <= bx.at + bx.size;) {
          const cb = box(fd, c, bx.at + bx.size);
          if (!cb || cb.bad) break;
          if (cb.type === "mvex") out.fragmented = true;
          if (cb.type === "trak") out.tracks++;
          c += cb.size;
        }
      }
      at += bx.size;
    }
    return out;
  } finally { fs.closeSync(fd); }
}

const rows = files.map((f, i) => ({ v: "v" + (i + 1), ...survey(f) }));
if (json) { console.log(JSON.stringify(rows.map((r) => ({ v: r.v, size: r.size, brand: r.brand, order: r.boxes.map((b) => (b.n > 1 ? `${b.t}x${b.n}` : b.t)).join(","), moov: r.moovPos, moov_at: r.moovAt, moov_bytes: r.moovSize, mdat_large: r.mdatLarge, mdat_bytes: r.mdatSizes.slice(0, 3), fragmented: r.fragmented, sidx: r.sidx, mfra: r.mfra, tracks: r.tracks, bad: r.bad })), null, 1)); process.exit(0); }
for (const r of rows) {
  const order = r.boxes.slice(0, 12).map((b) => (b.n > 1 ? `${b.t}x${b.n}` : b.t)).join(" ") + (r.boxes.length > 12 ? " ..." : "");
  console.log(`${r.v}\t${(r.size / 1e6).toFixed(1)} MB\tbrand=${r.brand}\tmoov=${r.moovPos}${r.moovSize ? ` ${(r.moovSize / 1024).toFixed(0)} KiB` : ""}\tmdat64=${r.mdatLarge}\tfrag=${r.fragmented}\tsidx=${r.sidx}\tmfra=${r.mfra}\ttrk=${r.tracks}${r.bad ? "\tBAD" : ""}\t[${order}]`);
}
const tally = (f) => rows.reduce((m, r) => { const k = f(r); m[k] = (m[k] || 0) + 1; return m; }, {});
console.log("\nfiles:", rows.length, "| moov:", JSON.stringify(tally((r) => r.moovPos || "none")), "| brand:", JSON.stringify(tally((r) => r.brand)), "| mdat64:", JSON.stringify(tally((r) => r.mdatLarge)), "| fragmented:", JSON.stringify(tally((r) => r.fragmented)), "| sidx:", JSON.stringify(tally((r) => r.sidx)), "| mfra:", JSON.stringify(tally((r) => r.mfra)));
const ms = rows.filter((r) => r.moovSize).map((r) => r.moovSize).sort((a, b) => a - b);
if (ms.length) console.log(`moov bytes: min ${ms[0]} median ${ms[ms.length >> 1]} max ${ms[ms.length - 1]}`);
const sz = rows.map((r) => r.size).sort((a, b) => a - b);
if (sz.length) console.log(`size MB: min ${(sz[0] / 1e6).toFixed(0)} median ${(sz[sz.length >> 1] / 1e6).toFixed(0)} max ${(sz[sz.length - 1] / 1e6).toFixed(0)}`);
const shapes = tally((r) => r.boxes.map((b) => b.t + (b.n > 1 ? "*" : "")).join(","));
console.log("layouts:", JSON.stringify(shapes));
