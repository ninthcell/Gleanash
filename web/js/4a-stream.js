"use strict";
// Originals played or shown without decrypting them whole (docs/FILE_FORMAT.md §5): the page opens the
// sealed file for ranged reads and gives it a token; the service worker (web/sw.js) answers
// `/__orig/<token>` requests (a <video>'s Range requests, 206) by asking this page for the bytes
// over a MessageChannel. Only the segments a request covers are read and decrypted; nothing is
// kept but the last segment read. Without a controlling service worker (first visit before it
// took over, some private modes) the viewer falls back to the whole file (originalBlob).
// An original still arriving from a peer can be streamed too: the same token, over the
// pieces received so far; a request past them waits here (and tells the worker it is waiting). When it waits for bytes far
// past the front (the `moov` of a video is at the end), those bytes are asked of the sync engine as a range and kept in memory
// (4b-range.js).
// A video's bytes are masked on the way out (4d-lhvc.js): the stored file is not changed.
const ORIG_STREAMS = new Map(); // token → {r, mime, rec, fk, part, range, lhvc}; `part` = the partial source while the file is still arriving, `range` its memory buffer of ranges (4b-range.js)
const ORIG_STREAM_MAX = 4;
const PART_POLL_MS = 200;       // how often a waiting request looks at the downloaded length
const PART_PING_MS = 2000;      // how often it tells the service worker it is still waiting (the worker's limit is 20 s)
const PART_WAIT_MAX_MS = 15 * 60 * 1000; // no request waits forever (a leaked one ends here)

/** The held original of entry `it` as a source: {rec, src}, or null. */
async function heldSource(it, kind) {
  for (const id of recordsOf(it)) {
    const rec = id === it.id ? it : S.lib && S.lib.record(id);
    if (!rec || !rec.fk) continue;
    const src = await L.store.blobs.source(id, kind);
    if (src) return { rec, src };
  }
  return null;
}

/** The front of entry `it`'s original still arriving, as a source: {rec, src} (`Blobs.partSource`), or null (nothing arriving, or its total is not known yet). */
async function partialSource(it, kind) {
  for (const id of recordsOf(it)) {
    const rec = id === it.id ? it : S.lib && S.lib.record(id);
    if (!rec || !rec.fk) continue;
    const src = await L.store.blobs.partSource(id, kind);
    if (src) return { rec, src };
  }
  return null;
}

/**
 * Is entry `it`'s original arriving, with its total known (so it can be streamed now)? {total, got, generation}
 * (sealed bytes: the finished file's length, what is here, which partial file), or null.
 */
async function originalPartial(it) {
  if (!L.store) return null;
  const p = await partialSource(it, "original").catch(() => null);
  if (!p) return null;
  const st = await p.src.state().catch(() => null);
  return st && !st.changed && !st.complete ? { total: p.src.size, got: st.got, generation: p.src.generation } : null;
}

/**
 * A URL that streams entry `it`'s original through the service worker, or null (then use originalBlob):
 * {url, done, partial, videoTrack}. `videoTrack()` (asked once the player has the metadata, so the `moov` went
 * through here) says whether the file has a video track. `partial` is true while the file is still arriving: the URL then answers ranges from
 * the received front, waits for bytes that are not here yet, and ends in an error (the `<video>`'s) when the
 * partial file is dropped or made again, or a received segment does not open (nothing is quarantined: a
 * partial file is not a held one). After the download is stored the same URL answers from the finished file.
 */
async function originalStreamURL(it) {
  if (!("serviceWorker" in navigator) || !navigator.serviceWorker.controller || !L.store) return null;
  let held = await heldSource(it, "original"), part = null;
  if (!held && !(part = await partialSource(it, "original"))) return null;
  const use = held || part;
  // A partial file is read through its range buffer: past the front a read finds the ranges asked for (4b-range.js).
  const rb = part ? new RangeBuf(use.rec.id, "original", use.src.size) : null;
  const src = part ? rangedSource(use.src, rb) : use.src;
  let r = null;
  try { r = await HCrypto.openFileReader(use.rec.fk, use.rec.id, "original", src); } catch (e) {
    if (part && e && e.complete) return originalStreamURL(it); // stored while this opened
    r = null; // header not here yet / dropped (a partial one), damaged (originalBlob reports it)
  }
  if (!r || r.legacy) return null; // a legacy file is decrypted whole anyway: only complete
  const token = HCrypto.newId();
  ORIG_STREAMS.set(token, { r, mime: it.mime || "application/octet-stream", rec: use.rec.id, fk: use.rec.fk, part: part ? src : null, range: rb });
  while (ORIG_STREAMS.size > ORIG_STREAM_MAX) streamDrop(ORIG_STREAMS.keys().next().value);
  const videoTrack = async () => !!ORIG_STREAMS.get(token)?.lhvc?.found?.video;
  return { url: `/__orig/${token}`, done: () => streamDrop(token), partial: !!part, videoTrack };
}

/**
 * Put `free` over the `lhvC` box names in `bytes`, the plaintext [start, …) of video stream `s` (4d-lhvc.js). An
 * answer that reaches into `moov` needs all of it first: of a file still arriving this waits for it as any request
 * past the front does, so an unmasked `moov` byte never leaves.
 */
async function streamMask(s, token, bytes, start, port) {
  if (!bytes.length || !s.mime.startsWith("video/")) return;
  if (!s.lhvc) s.lhvc = lhvcNew(s.r.len);
  const read = async (off, len) => {
    if (!s.part) return s.r.readRange(off, len);
    const out = new Uint8Array(len);
    for (let n = 0; n < len;) {
      const b = await readPartial(s, token, off + n, off + len, port);
      out.set(b, n);
      n += b.length;
      if (n < len) port.postMessage({ wait: true }); // each piece is quick, all of them may not be
    }
    return out;
  };
  const { patches } = await lhvcScan(s.lhvc, start + bytes.length, read);
  lhvcMask(bytes, start, patches);
}

/** Close a stream: its token stops answering and its range buffer is dropped. */
function streamDrop(token) {
  const s = ORIG_STREAMS.get(token);
  ORIG_STREAMS.delete(token);
  if (s) rangeRelease(s);
}

/** Plaintext bytes that may be read from the front received: whole segments with a segment after them (the last one only once all is here). */
function partReadable(g, got, total) {
  if (got >= total) return g.plain;
  const k = Math.floor((got - HCrypto.SEG_HEADER) / (2 ** g.segLog + HCrypto.SEG_TAG));
  return Math.max(0, Math.min(k, g.n - 1)) * 2 ** g.segLog;
}
const partError = (what, extra) => Object.assign(new Error(what), extra);
const partSleep = (ms) => new Promise((res) => setTimeout(res, ms));

/** The download finished and was stored: read the finished file from now on. */
async function partSwitch(s, part) {
  if (s.part !== part) return;
  const src = await L.store.blobs.source(s.rec, "original");
  const r = src && await HCrypto.openFileReader(s.fk, s.rec, "original", src);
  if (!r || r.legacy || r.len !== s.r.len) throw partError("the stored file is not the one that was arriving", { changed: true });
  if (s.part === part) { s.r = r; s.part = null; rangeRelease(s, s.range && s.range.total); }
}

/**
 * Plaintext [start, end) of a stream still arriving: what is here of it (maybe less than asked, never an
 * unchecked byte: the reader opens each segment), or, when `start` is not here yet, after it arrives; the
 * worker is told every PART_PING_MS that this request waits. Throws {changed} when the partial file was made
 * again or is gone. Past the front, the range buffer answers what it holds (whole segments, each opened by the
 * reader), and a position far from the front is asked of the sync engine (4b-range.js); until that comes, or when it
 * cannot, the request waits for the download as before.
 */
async function readPartial(s, token, start, end, port) {
  if (end <= start) return new Uint8Array(0); // the worker asking for the total only
  const since = Date.now();
  let pinged = since;
  for (;;) {
    if (ORIG_STREAMS.get(token) !== s) throw partError("the stream was closed", { closed: true });
    if (s.range) s.range.expire(Date.now());
    const part = s.part;
    if (!part) return s.r.readRange(start, end - start); // stored meanwhile
    const st = await part.state();
    if (st.changed) throw partError("the partial file was made again", { changed: true });
    if (st.complete) { await partSwitch(s, part); continue; }
    const avail = partReadable(s.r.geometry, st.got, st.total);
    if (start < avail) {
      try { return await s.r.readRange(start, Math.min(end, avail) - start); } catch (err) {
        if (err && err.complete) { await partSwitch(s, part); continue; }
        throw err;
      }
    }
    if (s.range) {
      try {
        const b = await rangeServe(s, start, end);
        if (b) return b;
      } catch (err) {
        if (err && err.complete) { await partSwitch(s, part); continue; }
        throw err;
      }
      rangeWant(s, start, st.got);
    }
    if (Date.now() - since > PART_WAIT_MAX_MS) throw partError("the bytes did not arrive", { timeout: true });
    if (Date.now() - pinged >= PART_PING_MS) { port.postMessage({ wait: true }); pinged = Date.now(); }
    await (s.range && !s.range.released ? Promise.race([partSleep(PART_POLL_MS), s.range.arrival()]) : partSleep(PART_POLL_MS));
  }
}

if (typeof navigator !== "undefined" && navigator.serviceWorker) {
  navigator.serviceWorker.addEventListener("message", async (e) => {
    const m = e.data || {};
    if (m.type !== "orig" || !e.ports || !e.ports[0]) return;
    const port = e.ports[0];
    const s = ORIG_STREAMS.get(m.token);
    if (!s) { port.postMessage({ ok: false }); return; }
    try {
      const total = s.r.len, start = Math.min(m.start, total), end = Math.min(m.end, total);
      const b = s.part ? await readPartial(s, m.token, start, end, port) : await s.r.readRange(start, Math.max(0, end - start));
      await streamMask(s, m.token, b, start, port);
      const buf = b.byteOffset === 0 && b.byteLength === b.buffer.byteLength ? b.buffer : b.slice().buffer;
      port.postMessage({ ok: true, total, mime: s.mime, bytes: buf }, [buf]);
    } catch (err) {
      port.postMessage({ ok: false });
      if (s.part) { // still arriving: the stream ends in an error, nothing is quarantined (a partial file is not a held one)
        if (err && (err.notAuthentic || err.changed || err.timeout || err.notYet)) { if (err.notAuthentic) RANGE.counters.bad++; streamDrop(m.token); }
      } else if (err && err.notAuthentic) { ORIG_STREAMS.delete(m.token); syncBlobBroken(s.rec, "original"); }
    }
  });
}
