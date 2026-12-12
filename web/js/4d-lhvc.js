"use strict";
// MV-HEVC phone videos (Samsung stereo, iPhone spatial) carry an `lhvC` box in their `hvc1` / `hev1` sample entry,
// and Chromium on Windows and Linux then plays none of the video. The box's 4-byte name is
// handed to the player as `free`: the base layer plays. Sizes and offsets stay, and the stored file, its hash and
// what is exported are not touched. The rules are those of the desktop's Rust twin (src/moov.rs, §4.2), and both
// are tested on web/tests/fixtures/lhvc.json: the box structure is followed, never the data searched.
const LHVC_MOOV_MAX = 16 * 1048576; // a larger `moov` is left alone
const LHVC_MAX_BOXES = 256;         // top-level boxes followed (src/moov.rs MAX_BOXES)
const LHVC_FREE = [0x66, 0x72, 0x65, 0x65]; // "free"
// Box types a file may start with (src/moov.rs STARTS): anything else is not MP4 / QuickTime.
const LHVC_STARTS = ["ftyp", "moov", "mdat", "wide", "free", "skip", "pnot", "junk"];

const lhvcU32 = (b, o) => ((b[o] << 24) | (b[o + 1] << 16) | (b[o + 2] << 8) | b[o + 3]) >>> 0;
const lhvcName = (b, o) => String.fromCharCode(b[o], b[o + 1], b[o + 2], b[o + 3]);

/** The header of the box at `at` of `b`, inside a parent that ends at `end`: {type, size, head}, or null when it does not fit. A size of 0 ("to the end of the file") is for top-level boxes only, so it is broken here. */
function lhvcBox(b, at, end) {
  if (at + 8 > end) return null;
  let size = lhvcU32(b, at), head = 8;
  if (size === 1) {
    if (at + 16 > end) return null;
    size = lhvcU32(b, at + 8) * 4294967296 + lhvcU32(b, at + 12);
    head = 16;
  }
  return size >= head && at + size <= end ? { type: lhvcName(b, at + 4), size, head } : null;
}

/** The boxes of [at, end): fn(type, body, boxEnd, boxStart). A box that runs past its parent ends the walk of that parent. */
function lhvcEach(b, at, end, fn) {
  for (let x; (x = lhvcBox(b, at, end)); at += x.size) fn(x.type, at + x.head, at + x.size, at);
}

/**
 * A whole `moov` box (its bytes, header included, as the top-level walk measured it): {names, video}. `names` are the offsets in `b` of the name of every
 * `lhvC` box of an `hvc1` / `hev1` sample entry; `video` is true when a track's handler is `vide`.
 */
function lhvcMoov(b) {
  const out = { names: [], video: false };
  const entries = (at, end) => lhvcEach(b, at, end, (type, body, stop) => {
    if (type !== "hvc1" && type !== "hev1") return;
    // The 78 bytes of a VisualSampleEntry come before its child boxes.
    lhvcEach(b, body + 78, stop, (child, _body, _stop, at2) => { if (child === "lhvC") out.names.push(at2 + 4); });
  });
  const down = (path, at, end) => lhvcEach(b, at, end, (type, body, stop) => {
    if (type === "hdlr" && path[0] === "minf" && body + 12 <= stop && lhvcName(b, body + 8) === "vide") out.video = true;
    if (type !== path[0]) return;
    if (type === "stsd") entries(body + 8, stop); // version, flags, entry count
    else down(path.slice(1), body, stop);
  });
  down(["trak", "mdia", "minf", "stbl", "stsd"], lhvcU32(b, 0) === 1 ? 16 : 8, b.length);
  return out;
}

/** The search of one original of `len` bytes: what is known so far. */
function lhvcNew(len) {
  return { len, at: 0, boxes: 0, moov: null, end: len < 8, found: null };
}

/**
 * What is known about the bytes [0, upTo): {patches, video}, `patches` being the file offsets of the `lhvC` names.
 * Only top-level box headers before `upTo` are read, and `moov` (whole) when it starts before `upTo`: bytes past it
 * cannot need a patch. `read(offset, length)` gives exactly those bytes, or throws (not here yet): nothing is
 * remembered of a step that did not finish, so a later call takes it again.
 */
async function lhvcScan(st, upTo, read) {
  while (!st.end && !st.moov && st.at < upTo) {
    const at = st.at, n = st.boxes;
    if (n >= LHVC_MAX_BOXES || at + 8 > st.len) { st.end = true; break; }
    const h = await read(at, Math.min(16, st.len - at));
    if (st.at !== at) continue; // another request took this step meanwhile
    let size = lhvcU32(h, 0), head = 8;
    if (size === 1 && h.length >= 16) { size = lhvcU32(h, 8) * 4294967296 + lhvcU32(h, 12); head = 16; } else if (size === 0) size = st.len - at;
    const type = lhvcName(h, 4);
    if ((n === 0 && !LHVC_STARTS.includes(type)) || !/^[\x20-\x7e\xa9]{4}$/.test(type) || size < head || at + size > st.len) { st.end = true; break; }
    if (type === "moov") { if (size <= LHVC_MOOV_MAX) st.moov = { at, size }; else st.end = true; break; }
    st.at = at + size; st.boxes = n + 1;
  }
  const m = st.moov;
  if (m && !st.found && m.at < upTo) {
    const info = lhvcMoov(await read(m.at, m.size));
    st.found = { patches: info.names.map((o) => m.at + o), video: info.video };
  }
  return st.found || { patches: [], video: false };
}

/** `bytes` are the file's [start, start + bytes.length): put `free` over the parts of the patched names they hold (in place). */
function lhvcMask(bytes, start, patches) {
  for (const p of patches) {
    for (let k = 0; k < 4; k++) {
      const i = p + k - start;
      if (i >= 0 && i < bytes.length) bytes[i] = LHVC_FREE[k];
    }
  }
  return bytes;
}

/** The bytes of a Blob as `lhvcScan` reads them. */
const lhvcBlobRead = (blob) => async (off, len) => new Uint8Array(await blob.slice(off, off + len).arrayBuffer());

/** Has `blob` a video track? (MP4 / QuickTime only: false for the rest.) */
async function lhvcBlobVideo(blob) {
  try { return (await lhvcScan(lhvcNew(blob.size), blob.size, lhvcBlobRead(blob))).video; } catch (_) { return false; }
}

/** `blob` as a player should get it: itself, or a new Blob with the `lhvC` names replaced (slices of the old one, no copy). */
async function lhvcBlob(blob) {
  let patches = [];
  try { ({ patches } = await lhvcScan(lhvcNew(blob.size), blob.size, lhvcBlobRead(blob))); } catch (e) { console.warn("lhvC:", e); }
  if (!patches.length) return blob;
  const parts = [];
  let at = 0;
  for (const p of patches) {
    parts.push(blob.slice(at, p), "free");
    at = p + 4;
  }
  parts.push(blob.slice(at));
  return new Blob(parts, { type: blob.type });
}
