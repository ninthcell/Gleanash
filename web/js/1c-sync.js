"use strict";
// The sync driver: runs the shared Rust
// state machine (crate sync/, `sync.*` in core.wasm) for this tab. No DOM and
// no transport of its own: the page plugs in the store and HNet through `io`
// (web/js/1d-syncapp.js), the Node tests plug in memory (web/tests/sync_sim.mjs).
//
// Rules (the same as the desktop driver, sync/src/native.rs):
// - One input at a time. Each input runs to the end of everything it causes:
//   its actions are carried out strictly in order (file reads and writes are
//   awaited here, so each blob's chunks are written in order), their
//   completions are fed back before the next outside input. `input()`
//   resolves only then, so a transport handler that returns it holds that
//   peer back (receive back-pressure, net.js).
// - Except finishing a download (`finish_blob`: the check and the copy into
//   OPFS, seconds for a large original): it runs beside the inputs, and its
//   answer (`blob_stored`) is fed in as an input of its own when it is done,
//   so the next file, a range or a message is not held back meanwhile
//  The machine already waits for that answer
//   (the want is `Finishing`), and `blob_have` comes only from it, so nothing
//   is acknowledged before it is stored and checked. A restart first lets the
//   finishes in flight answer the machine that asked for them.
// - A chunk the transport does not take goes back to the machine
//   (`blob_refused`) before any other input, and so do later chunks for that
//   peer in the same batch: no chunk overtakes a refused one.
// - Inputs that may change the replica (a hello can rotate, a complete delta
//   or full reconcile applies, a duplicate id rotates) run inside the store's
//   write lock (`io.locked`: every tab's writer waits, the replica is caught
//   up with the journal first). What the machine applied comes back as
//   journal units; they are written (one IndexedDB transaction each) before
//   any action of that call, so no ack, forward or hello shows what is not
//   on disk. `flush` outside the lock waits for this tab's commit in flight.
// - A failed journal write reloads the replica from disk (the store does);
//   the engine then restarts: new machine from the saved state, new sessions.
const HSync = (() => {
  const LOCKED = new Set(["hello", "delta_end", "full_end", "full_data"]);
  const needsLock = (x) => x.in === "duplicate" || (x.in === "message" && LOCKED.has(x.t));

  class Engine {
    /**
     * opts: { core (HCore), lib: () => library handle, cfg (sync Config), state (SyncState JSON or null),
     *         newId: () => fresh device id (of the store's key epoch), now: () => ms (monotonic),
     *         wall?: () => ms since 1970 (this device's clock: when archives were last seen, §4.3), io,
     *         linger?: {lib, device} (an older epoch's room: no library handle, documents only),
     *         frozen?: text (that room over the replica frozen there, §13.4: hands the base out, send only) }
     * io:   { locked(fn), journal(units), flushed(), read(id, kind, offset, len), write(id, kind, offset, bytes),
     *         finish(id, kind, total) → verdict, abort(id, kind), saveState(json), send(peer, msg), trySendBlob(peer, stream, offset, bytes) → bool,
     *         reconnect(device), note(note), fetch?(peer, req, url, id) → Promise<error|null>,
     *         verify?(id, kind) → verdict, drop(id, kind) }
     * A verdict is "good" (the file opens with the item's key), "bad" (it does not: `finish` did not keep it)
     * or "unknown" (cannot tell here: locked folder not opened, record not here yet). Only "good" copies are
     * acknowledged in a way that lets another device drop its own (docs/PROTOCOL.md §12.5).
     */
    constructor(opts) {
      this.o = opts;
      this.c = opts.core;
      this.io = opts.io;
      this.now = opts.now || (() => Math.floor(globalThis.performance ? performance.now() : Date.now()));
      this.wall = opts.wall || (() => Date.now());
      this.q = [];
      this.running = false;
      this.closed = false;
      this.tickQueued = false;
      this.deadline = null;
      this.state = opts.state || null;
      // Complete blobs the host last reported (or `finish` stored): a
      // verified `blob_have` is never sent after the host evicted the copy.
      this.held = new Set();
      // Finishes in flight: "id/kind" → {k, p (settles with the blob_stored input), x, fed}.
      this.finishes = new Map();
      this.log = [];
      this.counters = { inputs: 0, refused: 0, journaled: 0, sentChunks: 0, recvChunks: 0, bytesIn: 0, bytesOut: 0, restarts: 0, faults: 0, finishes: 0, finishMs: [], wantOffsets: [] };
      this.make();
    }
    make() {
      // A lingering engine (§13.5, `opts.linger` = {lib, device}): no replica, documents only.
      if (this.o.frozen) this.s = this.c.call("sync.new", { frozen: this.o.frozen, cfg: this.o.cfg }).s;
      else if (this.o.linger) this.s = this.c.call("sync.new", { linger: this.o.linger, cfg: this.o.cfg }).s;
      else this.s = this.c.call("sync.new", { lib: this.o.lib(), cfg: this.o.cfg, state: this.state, ids: [this.o.newId(), this.o.newId()] }).s;
      if (this.full) this.c.call("sync.space", { s: this.s, ok: false });
      if (this.filesFull) this.c.call("sync.space", { s: this.s, ok: false, files: true });
    }
    /**
     * Out of space (false) or room again (true): while full the machine requests no blob and does
     * not retry a change it could not store; with room it says hello again.
     */
    space(ok) {
      this.full = !ok;
      if (this.closed) return;
      this.c.call("sync.space", { s: this.s, ok });
      if (ok) this.tick();
    }
    /**
     * Only files do not fit (false) or fit again (true): records go on (deltas, full reconciles); the machine
     * requests no file, parks the ones that failed for lack of room and asks again with room.
     * `space(false)` stops files too.
     */
    fileSpace(ok) {
      this.filesFull = !ok;
      if (this.closed) return;
      this.c.call("sync.space", { s: this.s, ok, files: true });
      if (ok) this.tick();
    }

    // ---------------- outside inputs
    /** Feed an input ({in: "...", …}); `msg` for in:"message", `bytes` for in:"blob". Resolves when it has been handled. */
    input(x, msg, bytes) {
      if (this.closed) return Promise.resolve();
      return new Promise((resolve) => {
        this.q.push({ x, msg, bytes, resolve });
        this.pump();
      });
    }
    tick() {
      if (this.closed || this.tickQueued) return;
      this.tickQueued = true;
      this.input({ in: "tick" }).then(() => { this.tickQueued = false; });
    }
    /** The blob index (complete: len; partial: part; neither: gone). */
    blobs(set, reset = false) {
      if (reset) this.held.clear();
      for (const b of set) {
        const k = b.id + "/" + b.kind;
        if (b.len !== undefined && b.len !== null) this.held.add(k);
        else this.held.delete(k);
      }
      return this.c.call("sync.blobs", { s: this.s, reset, set });
    }
    status() { return this.c.call("sync.status", { s: this.s, lib: this.o.lib() }); }
    /**
     * Originals an archive acknowledged for the file key this library's own record has (A11), and
     * that archive was seen alive within 7 days by this device's clock, or two archives did.
     * `fks`: id → that key's identity (`merge.file_key_id`) where the caller knows it; else the
     * module takes it from its merged view.
     */
    mayEvict(ids, fks) { return this.c.call("sync.may_evict", { s: this.s, lib: this.o.lib(), ids, fks: fks || {}, wall: this.wall() }); }
    /** Next time the machine wants a tick (ms, same clock as now()). */
    get next() { return this.deadline; }

    async pump() {
      if (this.running) return;
      this.running = true;
      try {
        while (this.q.length && !this.closed) {
          const it = this.q.shift();
          try {
            if (it.restart) await this.doRestart();
            else if (it.finished) await this.finished(it.finished);
            else if (needsLock(it.x)) await this.io.locked(() => this.run(it, true));
            else await this.run(it, false);
          } catch (e) {
            await this.fault(e);
          } finally { it.resolve(); }
        }
      } finally { this.running = false; }
    }

    /** One outside input and everything it causes. */
    async run(first, inLock) {
      const q = [first];
      while (q.length && !this.closed) {
        const it = q.shift();
        let r;
        try { r = this.feed(it); } catch (e) {
          // Refused by the module before the machine saw it (a malformed message): skip it.
          if (e && e.code) { console.warn("sync: input refused:", e.message); continue; }
          throw e;
        }
        if (r.journal.length) {
          // Applied in memory: on disk before anything of this call goes out.
          if (inLock) await this.io.journal(r.journal);
          else await this.io.locked(() => this.io.journal(r.journal)); // not expected (see needsLock)
          this.counters.journaled += r.journal.length;
        }
        const refusals = [], rest = [], refused = new Set();
        for (const a of r.acts) await this.act(a, refusals, rest, refused, inLock);
        q.unshift(...refusals);
        q.push(...rest);
      }
    }

    /** sync.feed; copies the action bytes out at once. */
    feed(it) {
      const x = { ...it.x };
      if (it.bytes) { const [ptr, len] = this.c.bytesIn(it.bytes); x.ptr = ptr; x.len = len; }
      const head = { s: this.s, lib: this.o.lib(), now: this.now(), wall: this.wall(), in: x };
      if (this.spare !== undefined && this.spare < 2) head.ids = [this.o.newId(), this.o.newId()];
      this.counters.inputs++;
      const text = this.c.callText("sync.feed", JSON.stringify(head) + "\n" + (it.msg ? JSON.stringify(it.msg) : ""));
      const r = JSON.parse(text);
      for (const a of r.acts) if (a.act === "send_blob" || a.act === "write_blob" || a.act === "range_data") a.data = this.c.bytesOut(a.ptr, a.len);
      this.spare = r.spare;
      this.deadline = r.deadline;
      this.device = r.device;
      return r;
    }

    async act(a, refusals, rest, refused, inLock) {
      const io = this.io;
      switch (a.act) {
        case "send":
          if (a.msg.t === "blob_want") { this.counters.wantOffsets.push([a.msg.id, a.msg.kind, a.msg.offset]); if (this.counters.wantOffsets.length > 200) this.counters.wantOffsets.shift(); }
          // A `blob_have` is a statement about the copy this device holds now.
          // The host may have evicted it after the machine queued this action
          // (a cache evicts on an archive's acknowledgement): do not let a
          // peer drop its copy on a stale word.
          if (a.msg.t === "blob_have" && !this.held.has(a.msg.id + "/" + a.msg.kind)) break;
          try { io.send(a.peer, a.msg); } catch (_) { /* the peer is going down; peer_down follows */ }
          break;
        case "send_blob": {
          const back = { in: "blob_refused", peer: a.peer, stream: a.stream, offset: a.offset };
          let ok = false;
          if (!refused.has(a.peer)) { try { ok = io.trySendBlob(a.peer, a.stream, a.offset, a.data); } catch (_) { ok = true; /* gone: dropped */ } }
          if (ok) { this.counters.sentChunks++; this.counters.bytesOut += a.data.length; break; }
          this.counters.refused++;
          refused.add(a.peer);
          refusals.push({ x: back, bytes: a.data });
          break;
        }
        case "read_blob": {
          const x = { in: "blob_read", peer: a.peer, stream: a.stream, offset: a.offset };
          try {
            const bytes = await io.read(a.id, a.kind, a.offset, a.len);
            if (!bytes || !bytes.length) x.error = "no such blob";
            rest.push({ x, bytes: bytes && bytes.length ? bytes : undefined });
          } catch (e) { x.error = String((e && e.message) || e); rest.push({ x }); }
          break;
        }
        case "write_blob":
          try { await io.write(a.id, a.kind, a.offset, a.data, a.total); this.counters.recvChunks++; this.counters.bytesIn += a.data.length; } catch (e) { rest.push({ x: { in: "blob_write_failed", id: a.id, kind: a.kind, error: String((e && e.message) || e) } }); }
          break;
        case "range_data": // B'1: bytes of a `want_range` for the host's memory buffer; never written or counted as a download
          if (io.rangeData) { try { io.rangeData(a); } catch (e) { console.error(e); } }
          break;
        case "range_failed": // the range asked for will not (all) come: the host waits for the whole-file download instead
          if (io.rangeFailed) { try { io.rangeFailed(a); } catch (e) { console.error(e); } }
          break;
        case "finish_blob":
          // Not awaited here: see the rules at the top. The machine hears `blob_stored` once it is done.
          this.finish(a);
          break;
        case "verify_blob": {
          let verdict = "unknown", fk;
          if (io.verify) { try { const v = (await io.verify(a.id, a.kind)) || "unknown"; if (typeof v === "string") verdict = v; else { verdict = v.verdict; fk = v.fk; } } catch (_) { verdict = "unknown"; } }
          rest.push({ x: fk ? { in: "blob_checked", id: a.id, kind: a.kind, verdict, fk } : { in: "blob_checked", id: a.id, kind: a.kind, verdict } });
          break;
        }
        case "drop_blob":
          this.held.delete(a.id + "/" + a.kind);
          try { await io.drop(a.id, a.kind); } catch (_) { /* already gone */ }
          break;
        case "abort_blob":
          try { await io.abort(a.id, a.kind); } catch (_) { /* nothing to drop */ }
          break;
        case "flush":
          // Inside the lock nothing of this tab is half committed; outside, wait for it.
          if (!inLock) await io.flushed();
          rest.push({ x: { in: "durable" } });
          break;
        case "reconnect":
          io.reconnect(a.device);
          break;
        case "fetch":
          if (!io.fetch) { rest.push({ x: { in: "fetch_done", peer: a.peer, req: a.req, error: "this device cannot fetch web addresses" } }); break; }
          io.fetch(a.peer, a.req, a.url, a.id).then((error) => this.input({ in: "fetch_done", peer: a.peer, req: a.req, error: error || undefined }), (e) => this.input({ in: "fetch_done", peer: a.peer, req: a.req, error: String(e && e.message || e) }));
          break;
        case "save_state":
          this.state = a.json;
          try { await io.saveState(a.json); } catch (_) { /* saved again later */ }
          break;
        case "note":
          try { io.note(a.note); } catch (e) { console.error(e); }
          break;
        default:
          console.warn("sync: unknown action", a.act);
      }
    }

    /**
     * Finish a download beside the inputs: made durable, checked with the item's key, put in place unless the
     * check failed. Its answer goes into the queue like an outside input.
     */
    finish(a) {
      const k = a.id + "/" + a.kind, t0 = this.now();
      const e = { k, x: null, fed: false };
      e.p = (async () => {
        const x = { in: "blob_stored", id: a.id, kind: a.kind };
        // A verdict is a string, or {verdict, fk} with the identity of the key it opened with (A11).
        try { const v = (await this.io.finish(a.id, a.kind, a.total)) || "unknown"; if (typeof v === "string") x.verdict = v; else { x.verdict = v.verdict; if (v.fk) x.fk = v.fk; } } catch (err) { x.error = String((err && err.message) || err); }
        if (!x.error && x.verdict !== "bad") this.held.add(k);
        this.counters.finishes++;
        this.counters.finishMs.push(this.now() - t0);
        if (this.counters.finishMs.length > 50) this.counters.finishMs.shift();
        e.x = x;
      })();
      this.finishes.set(k, e);
      e.p.then(() => {
        if (this.closed || e.fed) return;
        this.q.push({ finished: e, resolve: () => {} });
        this.pump();
      });
    }
    /** A finish's answer to the machine (once). */
    async finished(e) {
      if (e.fed || this.closed) return;
      e.fed = true;
      if (this.finishes.get(e.k) === e) this.finishes.delete(e.k);
      await this.run({ x: e.x }, false);
    }
    /** Downloads still being finished ("id/kind"). */
    get finishing() { return [...this.finishes.keys()]; }

    /** Something went wrong under the machine (a journal write failed): start over from the saved state. */
    async fault(e) {
      console.error("sync:", e);
      this.counters.faults++;
      try { this.io.note({ note: "error", text: String((e && e.message) || e) }); } catch (_) { /* ui */ }
      await this.doRestart();
    }
    /** New machine (from the last saved state) and new sessions ("compare again", settings): in turn with the inputs. */
    restart() {
      if (this.closed) return Promise.resolve();
      return new Promise((resolve) => { this.q.push({ restart: true, resolve }); this.pump(); });
    }
    async doRestart() {
      if (this.closed) return;
      // The machine that asked for a finish hears its answer: a new one would not know the file was being stored.
      for (const e of [...this.finishes.values()]) {
        await e.p;
        try { await this.finished(e); } catch (err) { console.error("sync:", err); }
      }
      if (this.closed) return;
      this.counters.restarts++;
      try { this.c.call("sync.free", { s: this.s }); } catch (_) { /* gone */ }
      this.make();
      if (this.onRestart) await this.onRestart();
      this.io.reconnect(null);
    }
    close() {
      this.closed = true;
      for (const it of this.q.splice(0)) it.resolve();
      try { this.c.call("sync.free", { s: this.s }); } catch (_) { /* gone */ }
    }
  }

  return { Engine, needsLock };
})();
if (typeof module !== "undefined" && module.exports) module.exports = HSync;
