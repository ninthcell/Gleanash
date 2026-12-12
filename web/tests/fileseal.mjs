// The sealed file format in Web Crypto (docs/FILE_FORMAT.md), against the
// vectors the Rust implementation pins (fileseal/tests/vectors.json):
//   node web/tests/fileseal.mjs
// Known answers (byte for byte from the same headers), negative cases (a bit
// flipped in each region, swapped / duplicated / dropped / appended / spliced
// segments, cuts at every byte), random ranges against the reference, the
// incremental SHA-256 against crypto.subtle, and the legacy vector (read only).
import fs from "node:fs";
import path from "node:path";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";

const require = createRequire(import.meta.url);
const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const C = require(path.join(ROOT, "web", "js", "0-crypto.js"));
const V = JSON.parse(fs.readFileSync(path.join(ROOT, "fileseal", "tests", "vectors.json"), "utf8"));

let fails = 0, passes = 0;
const check = (ok, what, extra) => { if (ok) passes++; else { fails++; console.log("FAIL", what, extra === undefined ? "" : extra); } };
const unhex = (s) => Uint8Array.from(s.match(/../g) || [], (x) => parseInt(x, 16));
const hex = (u) => Array.from(u, (b) => b.toString(16).padStart(2, "0")).join("");
const pattern = (n) => Uint8Array.from({ length: n }, (_, i) => (i * 31 + 7) % 256);
const eq = (a, b) => a && b && a.length === b.length && a.every((x, i) => x === b[i]);
const fk = C.b64e(unhex(V.fk));
const sha = async (u) => hex(new Uint8Array(await crypto.subtle.digest("SHA-256", u)));

console.log("vectors (fileseal/tests/vectors.json)");
check(hex(Uint8Array.from([0x89, 0x47, 0x4c, 0x53, 0x45, 0x47, 0x0d, 0x0a])) === V.magic, "magic");
for (const c of V.segmented) {
  const [, kind, id] = c.aad.split(":");
  const h = { segLog: c.seg_log, salt: unhex(c.salt), prefix: unhex(c.prefix) };
  const sealed = await C.sealFile(fk, id, kind, pattern(c.plain_len), h);
  check(sealed.length === c.sealed_len && (await sha(sealed)) === c.sealed_sha256, `seal ${c.aad} L=${c.seg_log} n=${c.plain_len}: same bytes as Rust`);
  if (c.sealed) check(hex(sealed) === c.sealed, `seal ${c.plain_len}: spelled out`);
  check(eq(await C.openFile(fk, id, kind, sealed), pattern(c.plain_len)), `open ${c.plain_len}`);
  check(C.sealedLength(c.plain_len, c.seg_log) === c.sealed_len && C.segGeometry(c.seg_log, c.sealed_len).plain === c.plain_len, "geometry");
}
for (const c of V.legacy) {
  const [, kind, id] = c.aad.split(":");
  check(eq(await C.openFile(fk, id, kind, unhex(c.sealed)), pattern(c.plain_len)), "legacy vector opens (read only)");
  check((await C.openFile(fk, id, "thumb", unhex(c.sealed))) === null, "legacy: the AAD is bound");
}

console.log("negative cases");
const L = 10, S = 1024, T = S + 16, H = 33;
const mk = (n, seed = 1) => Uint8Array.from({ length: n }, (_, i) => ((i * 2654435761 + seed) >>> 13) & 255);
const sealL = (p, id = "item0001", kind = "original", h) => C.sealFile(fk, id, kind, p, h || { segLog: L, salt: C.random(16), prefix: C.random(7) });
const failsAt = async (b, id = "item0001", kind = "original") => {
  try {
    const r = await C.openFileReader(fk, id, kind, b);
    if (!r) return "malformed";
    await r.verify();
    return "opened";
  } catch (e) { return e.segment === undefined ? String(e) : e.segment; }
};
const p4 = mk(4 * S, 3), s4 = await sealL(p4);
const seg = (b, i) => b.slice(H + i * T, H + (i + 1) * T);
let d = s4.slice(); d.set(seg(s4, 2), H + T); d.set(seg(s4, 1), H + 2 * T);
check((await failsAt(d)) === 1, "swapped segments fail at 1");
d = s4.slice(); d.set(seg(s4, 0), H + T);
check((await failsAt(d)) === 1, "duplicated segment fails at 1");
check((await failsAt(s4.slice(0, H + 3 * T))) === 2, "dropped last segment fails at the new last");
const r3 = await C.openFileReader(fk, "item0001", "original", s4.slice(0, H + 3 * T));
check(eq(await r3.readRange(0, 2 * S), p4.subarray(0, 2 * S)), "…its authentic segments still read");
d = new Uint8Array(s4.length + T); d.set(s4); d.set(seg(s4, 1), s4.length);
check((await failsAt(d)) === 3, "appended segment fails at the old final one");
const other = await sealL(mk(4 * S, 4));
d = s4.slice(); d.set(seg(other, 2), H + 2 * T);
check((await failsAt(d)) === 2, "segment spliced from another file (same key, same id) fails at 2");
const hdr = C.isSegmented(s4) && { segLog: L, salt: s4.slice(10, 26), prefix: s4.slice(26, 33) };
const thumb = await sealL(p4, "item0001", "thumb", hdr);
check((await failsAt(thumb)) === 0, "the preview does not open as the original (same key, same header)");
d = s4.slice(); d.set(seg(thumb, 1), H + T);
check((await failsAt(d)) === 1, "a segment of the preview fails");
check((await failsAt(s4, "item0002")) === 0, "another id fails");
const p = mk(3 * S + 100, 2), s = await sealL(p);
for (const at of [...Array(H).keys(), ...[0, 1, 2, 3].flatMap((i) => { const a = H + i * T, e = Math.min(a + T, s.length); return [a, a + ((e - a) >> 1), e - 1]; })]) {
  d = s.slice(); d[at] ^= 0x10;
  const f = await failsAt(d);
  if (at < 9) check(f === "malformed", `byte ${at}: read as legacy, does not open`, f);
  else if (at < H) check(f === 0 || f === "malformed", `header byte ${at}`, f);
  else {
    const want = Math.floor((at - H) / T);
    check(f === want, `byte ${at} fails at segment ${want}`, f);
    const r = await C.openFileReader(fk, "item0001", "original", d);
    const got = [];
    try { await r.copyTo(async (x) => got.push(x)); } catch (_) { /* expected */ }
    check(got.reduce((n, x) => n + x.length, 0) === want * S, `byte ${at}: only authentic segments come out`);
  }
}
let opened = 0;
for (let cut = 0; cut < s.length; cut++) if ((await failsAt(s.subarray(0, cut))) === "opened") opened++;
check(opened === 0, "a cut at any byte never opens", opened);

console.log("random ranges");
let seed = 12345;
const rnd = (n) => { seed = (seed * 1103515245 + 12345) % 2 ** 31; return n ? seed % n : 0; };
for (const n of [0, 1, S - 3, S, 5 * S + 17]) {
  const q = mk(n, 5), r = await C.openFileReader(fk, "item0001", "original", await sealL(q));
  let bad = 0;
  for (let k = 0; k < 300; k++) {
    const off = rnd(n + 1), len = rnd(3 * S);
    if (!eq(await r.readRange(off, len), q.subarray(off, Math.min(off + len, n)))) bad++;
  }
  check(bad === 0, `ranges of ${n} bytes`, bad);
}

console.log("blob source and default segment size");
const big = mk(300000, 9), sb = await C.sealFile(fk, "x1234", "original", big);
check(sb[9] === C.SEG_LOG && sb.length === C.sealedLength(big.length), "64 KiB segments by default");
check((await C.verifyFile(fk, "x1234", "original", new Blob([sb]))) === big.length, "verify from a Blob");

console.log("incremental SHA-256");
for (const n of [0, 1, 55, 56, 63, 64, 65, 1000, 100000]) {
  const u = mk(n, 7), h = C.sha256();
  for (let i = 0; i < n; i += 37) h.update(u.subarray(i, i + 37));
  check(hex(h.digest()) === (await sha(u)), `sha256 of ${n} bytes`);
}

console.log(`${passes} passed, ${fails} failed`);
process.exit(fails ? 1 : 0);
