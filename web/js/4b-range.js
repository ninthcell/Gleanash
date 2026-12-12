"use strict";
// Range previews for an original that is still arriving (the engine's side is §13).
// A <video> of a file whose `moov` box is at the END asks for the end first, and the download (in order from the
// front) gets there last. While such a stream waits for bytes far past the front, this page asks the sync engine
// for just those bytes (`want_range`: at most 2 MiB, whole segments) and keeps them in MEMORY only: nothing is
// written to IndexedDB or OPFS, and the partial file, `got`, the resume offset and `blob_have` do not know about
// them. The bytes are sealed and not yet checked: they go to the player only through the file reader, which
// opens (decrypts and authenticates) each segment alone, so an unchecked byte never reaches the <video>.
//
// Per stream (one playback, one token of 4a-stream.js) the buffer holds at most RANGE_MAX bytes: what is asked for
// is counted, and past the limit nothing more is asked (the stream then waits for the download, as before).
// The buffer is dropped when the stream closes, the partial file is dropped or made again, or the download is
// stored. A range arrives in the tab that runs the sync engine (`SYNC.engine`); another tab asks that tab
// over the BroadcastChannel "gleanash-sync" and receives the bytes the same way.
const RANGE_MAX = 32 * 1048576;     // sealed bytes asked for by one stream (one playback), in all
const RANGE_REQ = 2 * 1048576;      // one request: whole segments, at most this (the engine's MAX_RANGE_LEN)
const RANGE_NEAR = 4 * 1048576;     // a position this close to the downloaded front is waited for, not asked for
const RANGE_STALL_MS = 15000;       // a range with no byte for this long, while the download makes no progress either, is given up (the engine answers `lost` sooner)

const RANGE = {
  tab: HCrypto.newId(),             // names this tab in the messages of another tab's requests
  routes: [],                       // [{tab, id, kind, a, len}] ranges another tab asked of this tab's engine
  // `dupBytes`: bytes that came twice, once in a range and again in the download (counted when a buffer is dropped:
  // what the download had reached by then);
  // `dupAsked`: requests made for an offset this stream asked before, other than the one retry of a lost range (must stay 0).
  counters: { asked: 0, askedBytes: 0, recvBytes: 0, failed: 0, dupAsked: 0, dupBytes: 0, capped: 0, bad: 0, late: 0, released: 0, routed: 0 },
  /**
   * Ask the engine for {id, kind, offset, length}: here when this tab runs it, else through the tab that does.
   * false when nobody can be asked (then the stream waits for the download).
   */
  send(req) {
    if (typeof SYNC === "undefined") return false;
    if (SYNC.engine) { SYNC.engine.input({ in: "want_range", id: req.id, kind: req.kind, offset: req.offset, length: req.length }); return true; }
    if (SYNC.remote && SYNC.bc) { syncPost({ t: "range", tab: RANGE.tab, id: req.id, kind: req.kind, offset: req.offset, length: req.length }); return true; }
    return false;
  },
  /** Sealed bytes held by all streams of this tab now. */
  live() { let n = 0; for (const s of ORIG_STREAMS.values()) if (s.range) n += s.range.bytes; return n; },

  // ---- the engine's actions (`io.rangeData` / `io.rangeFailed`, 1d-syncapp.js): to the streams here and the tabs that asked
  /** `range_data {id, kind, offset, total, data}`: a chunk of a range. */
  data(a) {
    let used = rangeFeed(a);
    for (const r of RANGE.routes) {
      if (r.id !== a.id || r.kind !== a.kind || a.offset < r.a || a.offset >= r.a + r.len) continue;
      used = true;
      syncPost({ t: "range_data", tab: r.tab, id: a.id, kind: a.kind, offset: a.offset, total: a.total, data: a.data });
      if (a.offset + a.data.length >= Math.min(r.a + r.len, a.total)) RANGE.routes.splice(RANGE.routes.indexOf(r), 1);
    }
    if (!used) RANGE.counters.late++;
  },
  /** `range_failed {id, kind, offset, reason}`: the range asked at `offset` will not (all) come. */
  failed(a) {
    rangeFeedFailed(a);
    for (const r of RANGE.routes.filter((x) => x.id === a.id && x.kind === a.kind && x.a === a.offset)) {
      syncPost({ t: "range_failed", tab: r.tab, id: a.id, kind: a.kind, offset: a.offset, reason: a.reason });
      RANGE.routes.splice(RANGE.routes.indexOf(r), 1);
    }
  },
  /** Another tab's request reached this tab's engine (BroadcastChannel `range`). */
  ask(m) {
    if (!SYNC.engine || typeof m.tab !== "string" || typeof m.id !== "string" || m.kind !== "original" || !(m.length > 0) || !(m.offset >= 0)) return;
    if (!RANGE.routes.some((r) => r.tab === m.tab && r.id === m.id && r.kind === m.kind && r.a === m.offset)) {
      RANGE.routes.push({ tab: m.tab, id: m.id, kind: m.kind, a: m.offset, len: m.length });
      while (RANGE.routes.length > 64) RANGE.routes.shift();
      RANGE.counters.routed++;
    }
    SYNC.engine.input({ in: "want_range", id: m.id, kind: m.kind, offset: m.offset, length: m.length });
  },
  /** The engine's answer relayed by the tab that runs it (BroadcastChannel `range_data` / `range_failed`). */
  fromTab(m) {
    if (m.tab !== RANGE.tab) return;
    if (m.t === "range_data" && m.data instanceof Uint8Array) rangeFeed(m); else if (m.t === "range_failed") rangeFeedFailed(m);
  },
};

/** The sealed bytes of one stream's ranges: flights (one request each, filled in order) in memory. */
class RangeBuf {
  constructor(id, kind, total) {
    this.id = id; this.kind = kind; this.total = total;
    this.flights = [];      // {a, len, end, next, chunks: [{o, b}], state: "flight" | "done" | "failed", reason, tries, at}
    this.bytes = 0;         // held now
    this.requested = 0;     // asked for in all (the limit counts this)
    this.got = 0;           // the download's front when last seen (sealed bytes)
    this.gotAt = Date.now(); // when the front last moved (a range waits behind the download's queued chunks: while that moves it is not lost)
    this.off = false;       // nobody could be asked: no more asks for this stream
    this.released = false;
    this.sig = null;
    this.sentAt = new Set(); // offsets asked for
  }
  /** Is [a, b) all here (across flights; a failed flight's bytes that came are still sealed bytes of the file)? */
  covers(a, b) {
    for (let pos = a; pos < b;) {
      const f = this.flights.find((x) => x.a <= pos && pos < x.next);
      if (!f) return false;
      pos = Math.min(b, f.next);
    }
    return true;
  }
  /** Sealed bytes [off, off + len) or null when they are not all here. */
  read(off, len) {
    if (this.released || len <= 0 || !this.covers(off, off + len)) return null;
    const out = new Uint8Array(len);
    for (const f of this.flights) {
      for (const c of f.chunks) {
        const a = Math.max(off, c.o), b = Math.min(off + len, c.o + c.b.length);
        if (a < b) out.set(c.b.subarray(a - c.o, b - c.o), a - off);
      }
    }
    return out;
  }
  /** A chunk of a range (`range_data`): to the flight it continues. */
  chunk(a) {
    if (this.released || a.total !== this.total) return false;
    const f = this.flights.find((x) => x.state === "flight" && x.a <= a.offset && a.offset < x.end);
    if (!f) return false;
    if (a.offset !== f.next || a.offset + a.data.length > f.end) { this.fail(f, "gap"); return true; }
    f.chunks.push({ o: a.offset, b: a.data });
    f.next += a.data.length; f.at = Date.now();
    this.bytes += a.data.length;
    RANGE.counters.recvBytes += a.data.length;
    if (f.next >= f.end) f.state = "done";
    this.wake();
    return true;
  }
  fail(f, reason) {
    if (f.state !== "flight") return;
    f.state = "failed"; f.reason = reason;
    RANGE.counters.failed++;
    this.wake();
  }
  /** A range given up for want of bytes. */
  expire(now) { for (const f of this.flights) if (f.state === "flight" && now - Math.max(f.at, this.gotAt) > RANGE_STALL_MS) this.fail(f, "stall"); }
  /** Settles when a chunk or a failure arrives (a waiting read looks again at once instead of at its next poll). */
  arrival() { return this.sig || (this.sig = new Promise((res) => { this.wake_ = res; })); }
  wake() { if (this.sig) { const r = this.wake_; this.sig = null; r(); } }
  /** Bytes of this buffer below the download's front: sent twice (here and by the download). */
  overlap(got) {
    let n = 0;
    for (const f of this.flights) for (const c of f.chunks) n += Math.max(0, Math.min(c.o + c.b.length, got) - c.o);
    return n;
  }
}

/** A source for `openFileReader` over a partial file: its front, else (a read past it) the range buffer. */
function rangedSource(part, rb) {
  return {
    size: part.size, generation: part.generation,
    state: () => part.state(),
    async read(off, len) {
      try { return await part.read(off, len); } catch (e) {
        if (e && e.notYet) { const b = rb.read(off, Math.min(len, part.size - off)); if (b) return b; }
        throw e;
      }
    },
  };
}

/** Feed a chunk to every stream of this tab that asked for it. */
function rangeFeed(a) {
  let used = false;
  for (const s of ORIG_STREAMS.values()) if (s.range && s.range.id === a.id && s.range.kind === a.kind && s.range.chunk(a)) used = true;
  return used;
}
function rangeFeedFailed(a) {
  for (const s of ORIG_STREAMS.values()) {
    if (!s.range || s.range.id !== a.id || s.range.kind !== a.kind) continue;
    for (const f of s.range.flights) if (f.a === a.offset) s.range.fail(f, a.reason || "failed");
  }
}

/** Drop a stream's buffer (counting what the download sent again). `got`: how far the download is (sealed bytes). */
function rangeRelease(s, got) {
  const rb = s && s.range;
  if (!rb || rb.released) return;
  RANGE.counters.dupBytes += rb.overlap(got === undefined ? rb.got : got);
  RANGE.counters.released++;
  rb.released = true; rb.flights = []; rb.bytes = 0;
  rb.wake();
}
/** The download of (id, kind) was stored (`got` = all of it) or dropped: its streams' buffers go. */
function rangeReleaseFor(id, kind, stored) {
  for (const s of ORIG_STREAMS.values()) if (s.range && s.range.id === id && s.range.kind === kind) rangeRelease(s, stored ? s.range.total : undefined);
}

/**
 * Plaintext [start, end) of stream `s` from the range buffer: the whole segments from `start` on that are here (the
 * file reader opens each: a damaged one throws {notAuthentic}); null when the segment of `start` is not here.
 */
async function rangeServe(s, start, end) {
  const rb = s.range;
  if (!rb || rb.released) return null;
  const g = s.r.geometry, sg = 2 ** g.segLog, t = sg + HCrypto.SEG_TAG, i0 = Math.floor(start / sg);
  const sealed = (i) => [HCrypto.SEG_HEADER + i * t, Math.min(HCrypto.SEG_HEADER + (i + 1) * t, rb.total)];
  let j = i0;
  while (j < g.n && j * sg < end && rb.covers(...sealed(j))) j++;
  if (j === i0) return null;
  return s.r.readRange(start, Math.min(end, g.plain, j * sg) - start);
}

/**
 * The stream waits for plaintext at `start`, past the front (`got` sealed bytes are here): ask for the range around
 * it unless it is near the front (the download gets there soon), already asked for or here, or the limit is spent.
 */
function rangeWant(s, start, got) {
  const rb = s.range;
  if (!rb || rb.released || rb.off) return;
  if (got > rb.got) rb.gotAt = Date.now();
  rb.got = got;
  const g = s.r.geometry, sg = 2 ** g.segLog, t = sg + HCrypto.SEG_TAG, i0 = Math.floor(start / sg);
  if (i0 >= g.n) return;
  const a = HCrypto.SEG_HEADER + i0 * t;
  if (a - got <= RANGE_NEAR) return;
  const held = rb.flights.find((f) => f.a <= a && a < f.end);
  let tries = 0;
  if (held) {
    // Asked already (on its way or here): nothing. A range that was lost on the way is asked once more.
    if (held.state !== "failed" || held.reason !== "lost" || held.tries >= 2 || held.a !== a) return;
    tries = held.tries;
    rb.flights.splice(rb.flights.indexOf(held), 1);
    rb.bytes -= held.chunks.reduce((n, c) => n + c.b.length, 0);
  }
  const per = Math.max(1, Math.floor(RANGE_REQ / t));
  const len = Math.min(per * t, rb.total - a);
  if (len <= 0) return;
  if (rb.requested + len > RANGE_MAX) { if (!rb.capped) { rb.capped = true; RANGE.counters.capped++; } return; }
  if (rb.sentAt.has(a) && !tries) RANGE.counters.dupAsked++;
  rb.sentAt.add(a);
  const f = { a, len, end: a + len, next: a, chunks: [], state: "flight", reason: "", tries: tries + 1, at: Date.now() };
  rb.flights.push(f);
  rb.requested += len;
  RANGE.counters.asked++; RANGE.counters.askedBytes += len;
  let ok = false;
  try { ok = RANGE.send({ id: rb.id, kind: rb.kind, offset: a, length: len }); } catch (e) { console.warn("range:", e); }
  if (!ok) { rb.fail(f, "unavailable"); rb.off = true; }
}
