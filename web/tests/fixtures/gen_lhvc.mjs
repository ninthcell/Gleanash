// node web/tests/fixtures/gen_lhvc.mjs: writes lhvc.json next to this file.
// Tiny synthetic MP4s (box structure only, nothing in them decodes) and, for each, the file offsets of the
// `lhvC` box types that must be hidden from a player and whether a video track
// was found. The Rust (src/moov.rs) and the JavaScript implementation are both tested against this file.
import fs from "node:fs";

// The 52-byte box of the reported file: the second layer's parameter sets, no picture.
const LHVC = Buffer.from("000000346c68764301f000fccb02a10001000e42090e85b9326bbe802ed0a13404a20001000e4409484a430f09c180c7b48a0140", "hex");

const u32 = (n) => { const b = Buffer.alloc(4); b.writeUInt32BE(n); return b; };
const u64 = (n) => { const b = Buffer.alloc(8); b.writeBigUInt64BE(BigInt(n)); return b; };
const box = (type, ...parts) => { const p = Buffer.concat(parts); return Buffer.concat([u32(8 + p.length), Buffer.from(type, "latin1"), p]); };
/** A box with a 64-bit size. */
const large = (type, ...parts) => { const p = Buffer.concat(parts); return Buffer.concat([u32(1), Buffer.from(type, "latin1"), u64(16 + p.length), p]); };
/** The same box claiming another size. */
const sized = (b, size) => { const c = Buffer.from(b); c.writeUInt32BE(size, 0); return c; };

const ftyp = box("ftyp", Buffer.from("isom\0\0\x02\0isomiso2mp41", "latin1"));
const visual = (type, ...children) => box(type, Buffer.alloc(78, 1), ...children);
const hvcC = box("hvcC", Buffer.alloc(23, 2));
const colr = box("colr", Buffer.from("nclx\0\x01\0\x01\0\x01\0", "latin1"));
const stsd = (...entries) => box("stsd", u32(0), u32(entries.length), ...entries);
const hdlr = (kind) => box("hdlr", u32(0), u32(0), Buffer.from(kind, "latin1"), Buffer.alloc(12), Buffer.from("h\0"));
const trak = (kind, desc) => box("trak", box("tkhd", Buffer.alloc(84)), box("mdia", box("mdhd", Buffer.alloc(24)), hdlr(kind), box("minf", box("vmhd", Buffer.alloc(12)), box("stbl", desc, box("stts", Buffer.alloc(8))))));
const audio = trak("soun", stsd(box("mp4a", Buffer.alloc(28, 3), box("esds", Buffer.alloc(20)))));
const video = (...entries) => trak("vide", stsd(...entries));
const moov = (...traks) => box("moov", box("mvhd", Buffer.alloc(100)), ...traks);
// Media data that happens to spell the box (it must not be found by searching).
const media = Buffer.concat([Buffer.alloc(300, 9), LHVC, Buffer.alloc(100, 9)]);
const mdat = box("mdat", media);

const mv = visual("hvc1", hvcC, colr, LHVC);
const plain = visual("hvc1", hvcC, colr);

/** Offsets of the `lhvC` types inside `moov` (a box among `parts`), found as whole boxes in their order. */
function layout(parts) {
  const f = Buffer.concat(parts);
  let at = 0, from = 0, to = 0;
  for (const p of parts) {
    if (p.toString("latin1", 4, 8) === "moov") { from = at; to = at + p.length; }
    at += p.length;
  }
  const found = [];
  for (let i = f.indexOf(LHVC.subarray(0, 8), from); i >= 0 && i < to; i = f.indexOf(LHVC.subarray(0, 8), i + 8)) found.push(i + 4);
  return { f, found };
}

const cases = [];
/** `offsets`: undefined = every `lhvC` inside the moov. */
const add = (name, parts, { offsets, video: v = true } = {}) => {
  const { f, found } = layout(parts);
  cases.push({ name, offsets: offsets ?? found, video: v, hex: f.toString("hex") });
};

add("moov in front", [ftyp, moov(video(mv), audio), mdat]);
add("moov at the end", [ftyp, mdat, moov(video(mv), audio)]);
add("moov at the end, large mdat", [ftyp, box("free"), large("mdat", media), moov(video(mv), audio)]);
add("hev1 entry, audio track first", [ftyp, mdat, moov(audio, video(visual("hev1", hvcC, LHVC)))]);
add("two video tracks, two entries in one", [ftyp, moov(video(plain, mv), video(mv)), mdat]);
add("moov that runs to the end of the file", [ftyp, mdat, sized(moov(video(mv)), 0)]);
add("moov with a 64-bit size", [ftyp, mdat, large("moov", video(mv))]);
add("QuickTime that starts with wide", [box("wide"), mdat, moov(video(mv))]);

add("no lhvC", [ftyp, mdat, moov(video(plain), audio)], { offsets: [] });
add("lhvC outside an HEVC entry", [ftyp, mdat, moov(video(visual("avc1", LHVC)), LHVC)], { offsets: [] });
add("audio only", [ftyp, moov(audio), mdat], { offsets: [], video: false });
add("no moov", [ftyp, mdat], { offsets: [], video: false });
add("not an mp4", [Buffer.from("1a45dfa3" + "00".repeat(60), "hex")], { offsets: [], video: false });

// Broken sizes: the branch is dropped, nothing past a parent is touched.
add("lhvC larger than its entry", [ftyp, moov(video(visual("hvc1", hvcC, sized(LHVC, 4000))))], { offsets: [] });
add("entry larger than its stsd", [ftyp, moov(video(sized(mv, mv.length + 1)))], { offsets: [] });
add("second trak larger than the moov", [ftyp, moov(video(mv), sized(video(mv), 100000))], { offsets: [layout([ftyp, moov(video(mv))]).found[0]] });
add("child smaller than a header", [ftyp, moov(video(visual("hvc1", sized(hvcC, 3), LHVC)))], { offsets: [] });
add("moov cut off", [ftyp, mdat, moov(video(mv)).subarray(0, 200)], { offsets: [], video: false });
add("mdat size past the end", [ftyp, sized(mdat, 0xfffffff0), moov(video(mv))], { offsets: [], video: false });
add("mdat 64-bit size that overflows", [ftyp, Buffer.concat([u32(1), Buffer.from("mdat"), Buffer.from("ffffffffffffffff", "hex")]), moov(video(mv))], { offsets: [], video: false });

const out = { lhvC: LHVC.toString("hex"), cases };
fs.writeFileSync(new URL("lhvc.json", import.meta.url), JSON.stringify(out, null, 1) + "\n");
for (const c of cases) console.log(c.name, JSON.stringify(c.offsets), c.video);
