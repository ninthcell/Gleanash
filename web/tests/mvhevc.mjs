// A synthetic MV-HEVC file for the playback tests: plain HEVC with the 52-byte `lhvC` box of
// the reported phone video put into its `hvc1` entry. Chromium on Windows decodes none of it until the box is hidden.
import fs from "node:fs";

const LHVC = Buffer.from(JSON.parse(fs.readFileSync(new URL("fixtures/lhvc.json", import.meta.url), "utf8")).lhvC, "hex");

/** `mp4` (an HEVC `hvc1` MP4 with `moov` at the end, as ffmpeg writes it) with the box added: a new Buffer. */
export function addLhvc(mp4) {
  const find = (path, from, to) => {
    for (let o = from; o + 8 <= to;) {
      let size = mp4.readUInt32BE(o);
      const type = mp4.toString("latin1", o + 4, o + 8);
      if (size === 1) size = Number(mp4.readBigUInt64BE(o + 8));
      if (size === 0) size = to - o;
      if (size < 8) break;
      if (type === path[0]) {
        if (path.length === 1) return [{ o, size }];
        const inner = find(path.slice(1), o + (type === "stsd" ? 16 : 8), o + size);
        if (inner) return [{ o, size }, ...inner];
      }
      o += size;
    }
    return null;
  };
  const chain = find(["moov", "trak", "mdia", "minf", "stbl", "stsd", "hvc1"], 0, mp4.length);
  if (!chain) throw new Error("addLhvc: no hvc1 entry");
  // Chunk offsets are not rewritten, so the media must lie before the box that grows.
  if (chain[0].o + chain[0].size !== mp4.length) throw new Error("addLhvc: moov must be at the end");
  const entry = chain[chain.length - 1], at = entry.o + entry.size;
  const out = Buffer.concat([mp4.subarray(0, at), LHVC, mp4.subarray(at)]);
  for (const { o } of chain) out.writeUInt32BE(out.readUInt32BE(o) + LHVC.length, o);
  return out;
}
