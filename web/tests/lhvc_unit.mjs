// The MV-HEVC mask of Gleanash Go (web/js/4d-lhvc.js) and its use by the stream of an
// original that is still arriving (web/js/4a-stream.js).
//   node web/tests/lhvc_unit.mjs
// The box rules are tested on fixtures/lhvc.json (made by fixtures/gen_lhvc.mjs), which the desktop's twin
// (src/moov.rs) is tested on too; the ranges, the laziness and the arriving stream on the files made here.
import fs from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { fileURLToPath } from "node:url";

const ROOT = path.join(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
let failed = 0;
const check = (name, ok, detail) => { if (!ok) failed++; console.log(`${ok ? "ok  " : "FAIL"} ${name}${!ok && detail !== undefined ? "  " + JSON.stringify(detail).slice(0, 600) : ""}`); };
const same = (a, b) => Buffer.from(a).equals(Buffer.from(b));

// 4d-lhvc.js and 4a-stream.js in one context, as the page's one script has them. The segment geometry and the
// range buffer of an arriving file are stand-ins: one "segment" is 1024 plaintext bytes and nothing is sealed.
const ctx = vm.createContext({ console, Uint8Array, Blob, Map, Set, Math, Date, Promise, String, Object, Error, setTimeout, HCrypto: { SEG_HEADER: 0, SEG_TAG: 0 }, RANGE: { counters: {} }, rangeRelease() {}, rangeServe: async () => null, rangeWant() {} });
for (const f of ["4a-stream.js", "4d-lhvc.js"]) vm.runInContext(fs.readFileSync(path.join(ROOT, "web/js", f), "utf8"), ctx, { filename: f });
const L = vm.runInContext("({ lhvcNew, lhvcScan, lhvcMask, lhvcMoov, lhvcBlob, lhvcBlobVideo, streamMask, ORIG_STREAMS })", ctx);

// ---------------------------------------------------------------- synthetic files
const LHVC = Buffer.from("000000346c68764301f000fccb02a10001000e42090e85b9326bbe802ed0a13404a20001000e4409484a430f09c180c7b48a0140", "hex");
const u32 = (n) => { const b = Buffer.alloc(4); b.writeUInt32BE(n); return b; };
const box = (type, ...parts) => { const body = Buffer.concat(parts); return Buffer.concat([u32(8 + body.length), Buffer.from(type, "latin1"), body]); };
const large = (type, ...parts) => { const body = Buffer.concat(parts), size = Buffer.alloc(8); size.writeBigUInt64BE(BigInt(16 + body.length)); return Buffer.concat([u32(1), Buffer.from(type, "latin1"), size, body]); };
const entry = (type, ...children) => box(type, Buffer.alloc(78), ...children);
const trak = (handler, ...entries) => box("trak", box("tkhd", Buffer.alloc(84)), box("mdia",
  box("hdlr", Buffer.alloc(8), Buffer.from(handler), Buffer.alloc(13)),
  box("minf", box("stbl", box("stsd", u32(0), u32(entries.length), ...entries), box("stts", Buffer.alloc(8))))));
const FTYP = box("ftyp", Buffer.from("isom"), u32(512), Buffer.from("isomiso2mp41"));
const HVCC = box("hvcC", Buffer.alloc(23));
const AUDIO = trak("soun", box("mp4a", Buffer.alloc(28)));
const STEREO = trak("vide", entry("hvc1", HVCC, LHVC, box("pasp", u32(1), u32(1))));
/** Media bytes that hold the words a plain search would trip over. */
const media = Buffer.concat([Buffer.alloc(4000, 7), LHVC, Buffer.from("hvc1lhvC"), Buffer.alloc(4000, 9)]);
/** The offsets a patch must have: every "lhvC" inside the moov at `at` (these moovs hold the word nowhere else). */
const namesIn = (file, at, size) => { const out = []; for (let i = file.indexOf("lhvC", at); i >= 0 && i < at + size; i = file.indexOf("lhvC", i + 4)) out.push(i); return out; };
function make({ front = false, mdat = box } = {}) {
  const moov = box("moov", box("mvhd", Buffer.alloc(100)), STEREO, AUDIO), data = mdat("mdat", media);
  const file = Buffer.concat(front ? [FTYP, moov, data] : [FTYP, data, moov]);
  const at = front ? FTYP.length : FTYP.length + data.length;
  return { file, moovAt: at, moovSize: moov.length, names: namesIn(file, at, moov.length) };
}
const reader = (file, log) => async (off, len) => { if (log) log.push([off, len]); if (off + len > file.length) throw new Error("past the end"); return new Uint8Array(file.subarray(off, off + len)); };
const scan = (file, upTo = file.length) => L.lhvcScan(L.lhvcNew(file.length), upTo, reader(file));
/** What the player must get: the file with `free` at the given offsets. */
const freed = (file, names) => { const out = Buffer.from(file); for (const p of names) out.write("free", p, "latin1"); return out; };

// ---------------------------------------------------------------- the shared cases
{
  const { cases } = JSON.parse(fs.readFileSync(path.join(ROOT, "web/tests/fixtures/lhvc.json"), "utf8"));
  check("fixtures/lhvc.json has cases", cases.length >= 20, cases.length);
  for (const c of cases) {
    const file = Buffer.from(c.hex, "hex");
    const r = await scan(file);
    check(`${c.name}: ${JSON.stringify(c.offsets)}, video ${c.video}`, JSON.stringify(r.patches) === JSON.stringify(c.offsets) && r.video === c.video, r);
    const blob = new Blob([file], { type: "video/mp4" }), out = await L.lhvcBlob(blob);
    check(`${c.name}: the Blob`, same(await out.arrayBuffer(), freed(file, c.offsets)) && out.type === blob.type && (c.offsets.length > 0 || out === blob));
    check(`${c.name}: the video track of the masked Blob (the viewer's "sound only" note)`, (await L.lhvcBlobVideo(out)) === c.video);
  }
}
{
  const size = 16 * 1048576 + 8, head = Buffer.concat([FTYP, u32(size), Buffer.from("moov")]), log = [];
  const r = await L.lhvcScan(L.lhvcNew(FTYP.length + size), FTYP.length + size, async (off, len) => { log.push(len); const out = new Uint8Array(len); out.set(head.subarray(off, off + len)); return out; });
  check("a moov over 16 MiB is not read", r.patches.length === 0 && Math.max(...log) <= 16, log);
}

// ---------------------------------------------------------------- the mask over ranges
{
  const f = make(), p = f.names[0], want = freed(f.file, f.names);
  let bad = null;
  for (let a = p - 6; a <= p + 6 && !bad; a++) for (let b = a; b <= p + 8 && !bad; b++) {
    const out = L.lhvcMask(new Uint8Array(f.file.subarray(a, b)), a, [p]);
    if (!same(out, want.subarray(a, b))) bad = [a - p, b - p];
  }
  check("ranges that start or end inside the name", !bad, bad);
}

// ---------------------------------------------------------------- lazy: only what the answered bytes need
{
  const f = make(), st = L.lhvcNew(f.file.length), log = [];
  let r = await L.lhvcScan(st, 1000, reader(f.file, log));
  check("bytes before a moov at the end: no read of the end", r.patches.length === 0 && log.every(([off]) => off < 1000), log);
  const missing = async (off, len) => { if (off >= f.moovAt && len > 16) throw new Error("not yet"); return reader(f.file)(off, len); };
  const threw = await L.lhvcScan(st, f.file.length, missing).then(() => false, () => true);
  r = await L.lhvcScan(st, f.file.length, reader(f.file));
  check("moov not here yet: nothing is remembered, the next call finds it", threw && String(r.patches) === String(f.names), r);
  log.length = 0;
  await L.lhvcScan(st, f.file.length, reader(f.file, log));
  check("found once: no more reads", log.length === 0, log);
}

// ---------------------------------------------------------------- an original still arriving (4a-stream.js)
for (const front of [true, false]) {
  const f = make({ front, mdat: large }), total = f.file.length, SEG = 1024;
  const name = front ? "arriving, moov in front" : "arriving, moov at the end";
  let got = front ? 0 : 3 * SEG, pings = 0, polls = 0; // a read is answered from whole segments below `got`
  const s = {
    mime: "video/mp4",
    part: { state: async () => { if (++polls % 2 === 0) got = Math.min(total - 1, got + SEG); return { got, total }; } },
    r: { len: total, geometry: { plain: total, segLog: 10, n: Math.ceil(total / SEG) }, readRange: async (o, n) => new Uint8Array(f.file.subarray(o, o + n)) },
  };
  L.ORIG_STREAMS.set("t", s);
  const port = { postMessage: (m) => { if (m.wait) pings++; } };
  if (!front) {
    const b = new Uint8Array(f.file.subarray(0, 2 * SEG));
    await L.streamMask(s, "t", b, 0, port);
    check(`${name}: the front is answered without looking at the end`, s.lhvc.at === f.moovAt && !s.lhvc.moov && same(b, f.file.subarray(0, 2 * SEG)), s.lhvc);
    got = f.moovAt + SEG; // most of the way, the moov not all here
  }
  // The first piece of moov that reaches the player ends just after the name: all of moov is waited for.
  const a = f.moovAt, b = f.names[0] + 2, bytes = new Uint8Array(f.file.subarray(a, b));
  const finish = setTimeout(() => { s.part = null; }, 3000); // the download ends (the last segment is readable only then)
  await L.streamMask(s, "t", bytes, a, port);
  clearTimeout(finish);
  check(`${name}: an answer cut inside the name is masked, after waiting for the whole moov`, same(bytes, freed(f.file, f.names).subarray(a, b)) && polls > 0 && s.lhvc.found, [pings, polls]);
  L.ORIG_STREAMS.delete("t");
}
{
  const f = make();
  const s = { mime: "audio/mp4", part: null, r: { len: f.file.length, readRange: () => { throw new Error("read"); } } };
  const bytes = new Uint8Array(f.file);
  await L.streamMask(s, "t", bytes, 0, null);
  check("a stream that is not a video is not looked at", same(bytes, f.file));
}

console.log(failed ? `${failed} FAILED` : "all ok");
process.exit(failed ? 1 : 0);
