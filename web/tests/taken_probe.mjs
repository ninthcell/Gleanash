// The date-taken explorer (core/src/taken.rs) in core.wasm through `taken.probe`, and the
// page's File.slice loop (`probeTaken`, web/js/1b-session.js) over the shared fixture
// core/tests/fixtures/taken_vectors.json: every format, offsets, discarded values, the
// read budget (at most 16 reads / 1 MiB), never reading a large file whole, and the same
// answers when the bytes are already in memory (no File.slice call).
//   node web/tests/taken_probe.mjs
import fs from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { Blob } from "node:buffer";
import { ROOT } from "../wasm.mjs";
import { loadCore, HCore, HCrypto, checker } from "./core_harness.mjs";

const { check, done } = checker();
await loadCore();

// `probeTaken` from the page's session script, in its own realm with the loaded
// core and crypto (1b-session.js defines functions at load; nothing runs).
const ctx = vm.createContext({
  console, HCore, HCrypto, TextEncoder, TextDecoder, btoa, atob,
  crypto: globalThis.crypto,
  navigator: { userAgent: "", platform: "", maxTouchPoints: 0 },
  matchMedia: () => ({ matches: false }),
  addEventListener: () => {},
  document: { querySelector: () => null },
  t: (s) => s,
});
ctx.window = ctx;
ctx.GLEANASH_VERSION = "";
vm.runInContext(fs.readFileSync(path.join(ROOT, "web", "js", "1b-session.js"), "utf8"), ctx, { filename: "js/1b-session.js" });
const probeTaken = vm.runInContext("probeTaken", ctx);

const fixture = JSON.parse(fs.readFileSync(path.join(ROOT, "core", "tests", "fixtures", "taken_vectors.json"), "utf8"));
const now = fixture.now_ms;
const vectors = fixture.vectors;
check(Array.isArray(vectors) && vectors.length > 0, "the fixture has vectors");

function sliced(bytes) {
  const blob = new Blob([bytes]);
  const stats = { slices: 0, bytes: 0, ranges: [] };
  const file = {
    size: blob.size,
    slice(a, b) {
      const end = Math.min(b == null ? blob.size : b, blob.size);
      const start = Math.max(0, a || 0);
      stats.slices++;
      stats.bytes += Math.max(0, end - start);
      stats.ranges.push([start, end]);
      return blob.slice(start, end);
    },
  };
  return { file, stats };
}

for (const v of vectors) {
  const data = Buffer.from(v.b64, "base64");
  const offsetMin = v.offset_min ?? 0;
  const { file, stats } = sliced(data);
  const asked = [];
  const got = await probeTaken(file, now, (ms) => { asked.push(ms); return offsetMin; });
  const want = v.expect == null ? null : (v.expect.taken_off == null ? { taken: v.expect.taken } : { taken: v.expect.taken, taken_off: v.expect.taken_off });
  check(JSON.stringify(got) === JSON.stringify(want), `${v.name}: taken`, { got, want });
  check(JSON.stringify(asked) === JSON.stringify(v.need_offset_ms == null ? [] : [v.need_offset_ms]), `${v.name}: mvhd offset instant`, asked);
  const inFile = stats.ranges.every(([a, b]) => a >= 0 && b <= data.length && a <= b);
  // The prefix is the first read; the core allows at most 16 reads and 1 MiB in all.
  check(stats.slices <= 16 && stats.bytes <= 1 << 20 && inFile, `${v.name}: reads within bounds (${stats.slices} slices, ${stats.bytes} bytes)`, stats.ranges.slice(0, 4));
  // The same vector from bytes already in memory (the add path's small files): no File read at all.
  const askedMem = [];
  const gotMem = await probeTaken(new Uint8Array(data), now, (ms) => { askedMem.push(ms); return offsetMin; });
  check(JSON.stringify(gotMem) === JSON.stringify(want), `${v.name}: taken from bytes in memory`, { got: gotMem, want });
  check(JSON.stringify(askedMem) === JSON.stringify(v.need_offset_ms == null ? [] : [v.need_offset_ms]), `${v.name}: mvhd offset instant from bytes`, askedMem);
}

// A large file is never read whole: a valid JPEG with 4 MiB of zeros appended.
{
  const v = vectors.find((x) => x.name === "jpeg-exif-original-offset-subsec");
  const data = Buffer.concat([Buffer.from(v.b64, "base64"), Buffer.alloc(4 << 20)]);
  const { file, stats } = sliced(data);
  const got = await probeTaken(file, now, () => 0);
  check(got && got.taken === v.expect.taken && got.taken_off === v.expect.taken_off, "big file: the date taken is found", got);
  check(stats.bytes <= 64 << 10 && stats.slices === 1 && stats.bytes < data.length, "big file: only the 64 KiB prefix is sliced", { slices: stats.slices, bytes: stats.bytes });
}

// The call is stateless: sending the same arguments twice gives the same next step.
{
  const v = vectors.find((x) => x.name === "png-exif-beyond-prefix");
  const data = Buffer.from(v.b64, "base64");
  const prefix = data.subarray(0, Math.min(data.length, 64 << 10));
  const a = { len: data.length, now, b64: HCrypto.b64e(prefix), reads: [] };
  const r1 = HCore.call("taken.probe", a);
  const r2 = HCore.call("taken.probe", a);
  check(r1.need && JSON.stringify(r1) === JSON.stringify(r2), "a repeated call returns the same need", r1);
}

done();
