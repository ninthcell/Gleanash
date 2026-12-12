// QR encoder (web/js/0-qr.js) against the standard's numbers, and a reader
// written from the standard that takes the matrix apart again.
//   node web/tests/qr_unit.mjs
import { createRequire } from "node:module";
const require = createRequire(import.meta.url);
const Q = require("../js/0-qr.js");
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got))); if (!ok) fails++; };

// ISO 18004 table 7, byte mode, level M.
const CAP = [0, 14, 26, 42, 62, 84, 106, 122, 152, 180, 213, 251, 287, 331, 362, 412];
check(CAP.slice(1).every((c, i) => Q.capacity(i + 1) === c), "byte capacities at level M, versions 1–15", CAP.map((_, i) => i && Q.capacity(i)));
check(Q.formatBits(0) === 0b101010000010010, "format bits M / mask 0 = 101010000010010");
check(Q.formatBits(5) === 0b100000011001110, "format bits M / mask 5 = 100000011001110", Q.formatBits(5).toString(2));
check(Q.versionBits(7) === 0b000111110010010100, "version 7 information = 000111110010010100");
check(JSON.stringify(Q._.alignment(7)) === "[6,22,38]" && JSON.stringify(Q._.alignment(14)) === "[6,26,46,66]" && JSON.stringify(Q._.alignment(2)) === "[6,18]", "alignment pattern centres");

// Reed–Solomon: every codeword block evaluates to zero at α^0 … α^(ecc-1).
const pow = (k) => { let r = 1; for (let i = 0; i < k; i++) r = Q._.mul(r, 2); return r; };
function syndromesZero(block, ecl) {
  for (let i = 0; i < ecl; i++) {
    const a = pow(i);
    let s = 0;
    for (const b of block) s = Q._.mul(s, a) ^ b;
    if (s) return false;
  }
  return true;
}
const data = Array.from({ length: 30 }, (_, i) => (i * 37 + 11) & 255);
check(syndromesZero(data.concat(Q._.rsRemainder(data, Q._.rsDivisor(16))), 16), "Reed–Solomon codewords have zero syndromes");

// Read a code back: format → mask, unmask, zigzag, de-interleave, RS check, byte-mode payload.
const ECC = [0, 10, 16, 26, 18, 24, 16, 18, 22, 22, 26, 30, 22, 22, 24, 24], BLOCKS = [0, 1, 1, 1, 2, 2, 4, 4, 4, 5, 5, 5, 8, 9, 9, 10];
function read(q) {
  const n = q.size, m = q.modules, ver = (n - 17) / 4;
  let fmt = 0;
  for (let i = 0; i <= 5; i++) fmt |= (m[i][8] ? 1 : 0) << i;
  fmt |= (m[7][8] ? 1 : 0) << 6; fmt |= (m[8][8] ? 1 : 0) << 7; fmt |= (m[8][7] ? 1 : 0) << 8;
  for (let i = 9; i < 15; i++) fmt |= (m[8][14 - i] ? 1 : 0) << i;
  const mask = [...Array(8).keys()].find((k) => Q.formatBits(k) === fmt);
  if (mask === undefined) return { error: "format" };
  // function modules, as the standard defines them
  const fn = Array.from({ length: n }, () => new Array(n).fill(false));
  const mark = (x, y) => { if (x >= 0 && y >= 0 && x < n && y < n) fn[y][x] = true; };
  for (let i = 0; i < n; i++) { mark(6, i); mark(i, 6); }
  for (const [cx, cy] of [[3, 3], [n - 4, 3], [3, n - 4]]) for (let dy = -4; dy <= 4; dy++) for (let dx = -4; dx <= 4; dx++) mark(cx + dx, cy + dy);
  const al = Q._.alignment(ver);
  for (let i = 0; i < al.length; i++) for (let j = 0; j < al.length; j++) {
    if ((i === 0 && j === 0) || (i === 0 && j === al.length - 1) || (i === al.length - 1 && j === 0)) continue;
    for (let dy = -2; dy <= 2; dy++) for (let dx = -2; dx <= 2; dx++) mark(al[i] + dx, al[j] + dy);
  }
  for (let i = 0; i < 9; i++) { mark(8, i); mark(i, 8); }
  for (let i = 0; i < 8; i++) { mark(n - 1 - i, 8); mark(8, n - 1 - i); }
  if (ver >= 7) for (let i = 0; i < 18; i++) { mark(n - 11 + (i % 3), Math.floor(i / 3)); mark(Math.floor(i / 3), n - 11 + (i % 3)); }
  const MASKS = [(x, y) => (x + y) % 2 === 0, (x, y) => y % 2 === 0, (x) => x % 3 === 0, (x, y) => (x + y) % 3 === 0, (x, y) => (Math.floor(x / 3) + Math.floor(y / 2)) % 2 === 0, (x, y) => ((x * y) % 2) + ((x * y) % 3) === 0, (x, y) => (((x * y) % 2) + ((x * y) % 3)) % 2 === 0, (x, y) => (((x + y) % 2) + ((x * y) % 3)) % 2 === 0];
  const bits = [];
  for (let right = n - 1; right >= 1; right -= 2) {
    if (right === 6) right = 5;
    for (let v = 0; v < n; v++) for (let j = 0; j < 2; j++) {
      const x = right - j, y = ((right + 1) & 2) === 0 ? n - 1 - v : v;
      if (!fn[y][x]) bits.push(m[y][x] !== MASKS[mask](x, y) ? 1 : 0);
    }
  }
  const raw = Math.floor(Q._.rawModules(ver) / 8);
  if (bits.length < raw * 8) return { error: "too few data modules" };
  const cw = [];
  for (let i = 0; i < raw; i++) cw.push(bits.slice(i * 8, i * 8 + 8).reduce((a, b) => (a << 1) | b, 0));
  const nb = BLOCKS[ver], ecl = ECC[ver], short = nb - (raw % nb), shortLen = Math.floor(raw / nb);
  const padded = Array.from({ length: nb }, () => new Array(shortLen + 1).fill(0));
  let k = 0;
  for (let i = 0; i < shortLen + 1; i++) for (let j = 0; j < nb; j++) {
    if (i === shortLen - ecl && j < short) continue; // short blocks have one data byte less
    padded[j][i] = cw[k++];
  }
  const blocks = padded.map((b, j) => (j < short ? b.slice(0, shortLen - ecl).concat(b.slice(shortLen - ecl + 1)) : b));
  for (const b of blocks) if (!syndromesZero(b, ecl)) return { error: "rs" };
  const dataBytes = blocks.flatMap((b) => b.slice(0, b.length - ecl));
  const db = dataBytes.flatMap((b) => [7, 6, 5, 4, 3, 2, 1, 0].map((s) => (b >>> s) & 1));
  const num = (o, c) => db.slice(o, o + c).reduce((a, b) => (a << 1) | b, 0);
  if (num(0, 4) !== 4) return { error: "mode" };
  const lenBits = ver < 10 ? 8 : 16, len = num(4, lenBits);
  const out = [];
  for (let i = 0; i < len; i++) out.push(num(4 + lenBits + i * 8, 8));
  return { text: new TextDecoder().decode(new Uint8Array(out)), mask, ver };
}

for (const s of ["https://gleanash.pages.dev/#j=K7QM2XPA9RTD", "K7QM-2XPA-9RTD", "x", "https://example.com/" + "a".repeat(150), "한글 링크 https://h.example/#j=ABCDEFGHJKMN", "z".repeat(400)]) {
  const q = Q.encode(s);
  const r = read(q);
  check(r.text === s, `round trip (${s.length} chars → version ${q.version}, mask ${q.mask})`, r);
}
// Pairing links that carry a relay.
{
  const base = "https://gleanash.pages.dev/#j=K7QM2XPA9RTD", m = "mQxhg9zphjUM";
  const link = (host) => `${base}&r=${host}&m=${m}`;
  const cases = [
    [link("gleanash-relay.myname.workers.dev"), 6, "a workers.dev relay"],
    [link("gleanash.tail1234a.ts.net"), 6, "a ts.net relay"],
    // a long own domain (65 characters), which makes the whole link 125 bytes (the doc's longest example)
    [link("relay." + "x".repeat(65 - "relay.".length - ".example.com".length) + ".example.com"), 8, "a 65-character own domain"],
  ];
  for (const [text, ver, what] of cases) {
    const q = Q.encode(text), r = read(q);
    check(r.text === text && q.version === ver, `pairing link with a relay, ${what}: ${new TextEncoder().encode(text).length} bytes → QR version ${q.version} (want ${ver})`, { ver: q.version, read: r.text === text });
  }
  check(new TextEncoder().encode(cases[2][0]).length === 125, "the long link is 125 bytes");
}
const svg = Q.svg("https://gleanash.pages.dev/#j=K7QM2XPA9RTD");
check(svg.startsWith("<svg") && svg.includes('viewBox="0 0 37 37"') && !/https?:\/\/(?!www\.w3\.org)/.test(svg.replace(/xmlns="[^"]*"/, "")), "SVG: version 3 + quiet zone, no external references");
let threw = false;
try { Q.encode("z".repeat(500)); } catch (_) { threw = true; }
check(threw, "too long → error");
console.log(fails ? `${fails} FAILED` : "all checks passed");
process.exit(fails ? 1 : 0);
