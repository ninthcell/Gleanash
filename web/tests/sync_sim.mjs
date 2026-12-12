// The web app's sync driver (web/js/1c-sync.js) with the WASM machine and
// host (core.wasm `sync.*`) under Node, no browser: 3–4 devices, one or two
// `archive` ("desktop") and the rest `cache` ("web"), each a WASM replica
// behind the gate with a journal "on disk", talking over an in-memory pipe
// with the transport's guarantees (ordered per direction, a window of chunk
// bytes with refusals, receive back-pressure: the next frame of a link is
// delivered only after the engine handled the last one). Every file and
// journal write is an asynchronous operation the simulation completes in
// random order across devices (in order per device) or loses in a crash.
//
// Random events: new items with preview and original (on caches: local-only
// until an archive acknowledged them), edits, deletes, user requests for
// originals and previews, cache devices evicting acknowledged originals,
// links lost and restored, paths flipping tunnel ↔ direct, crashes that lose
// what was not journaled yet (and partial downloads resumed after them), a
// restored backup (rollback → rotation on hello), transport "duplicate"
// (rotation), fetch_url to the desktop; files damaged on arrival (the write
// after the authenticated transfer) and at rest, and items in a "locked
// folder" a device has not opened (its checks say "unknown") until it opens it.
// The host checks files as the app does (`finish` before keeping a download,
// `verify` for a held file, asynchronously).
//
// Checked during the run: no `diverged`, no engine faults, every finished
// download has exactly the bytes that were sent, equal vectors ⇒ equal
// digests, bounded queues, every `blob_have` marked verified is sent for an
// intact copy, no device evicts an original unless another device holds an
// intact copy. After a quiet phase (all links up, direct, every folder open,
// all I/O done): equal vectors and digests everywhere, every archive holds
// every live item's preview and original (intact, unless damaged where
// nothing could notice), local-only sets empty on caches, an intact copy of
// every live original exists, the journal replays to the same replica.
//
// Then the membership scenario of sync/tests/member.rs (see memberRun below).
//
// Deterministic per (seed, salt, steps, mix): every random choice comes from
// the seed (ids too; `--salt` varies only the ids), the clocks are simulated
// (`now` and `wall`), core.wasm has no imports, and the event loop runs only
// promises and setImmediate. A failing seed prints the command that replays
// it and a fingerprint of everything sent (the same fingerprint = the same
// run). `--twice` runs every seed twice and fails if the fingerprints differ.
// `--mix previews` biases the events toward the preview path: preview
// requests racing with edits, deletes, evictions, link flaps, path changes,
// crashes and catch-ups (holds). The membership scenario uses Web Crypto
// (random keys) and is not covered by this.
//
//   node web/tests/sync_sim.mjs [--seeds 200] [--seed0 1] [--steps 800] [--member-seeds 30]
//                               [--salt 0] [--mix previews] [--twice] [--slow MS] [--trace]
import { createRequire } from "node:module";
import { loadCore, HCore } from "./core_harness.mjs";

const require = createRequire(import.meta.url);
const HSync = require("../js/1c-sync.js");
const argv = process.argv.slice(2);
const opt = (k, d) => { const i = argv.indexOf("--" + k); return i >= 0 ? +argv[i + 1] : d; };
const sopt = (k, d) => { const i = argv.indexOf("--" + k); return i >= 0 ? argv[i + 1] : d; };
const SEEDS = opt("seeds", 200), SEED0 = opt("seed0", 1), STEPS = opt("steps", 800), TRACE = argv.includes("--trace");
const SALT = opt("salt", 0), MIX = sopt("mix", ""), TWICE = argv.includes("--twice"), SLOW = opt("slow", 0);
if (MIX && MIX !== "previews") throw new Error("--mix: only 'previews'");
/** The simulated wall clock starts here (2026-12-01): `wall` = WALL0 + now. */
const WALL0 = 1_796_083_200_000;

await loadCore();
globalThis.HCore = HCore; // for web/js/0-crypto.js (signatures and wraps use core.wasm)

// ---------------------------------------------------------------- helpers
function rng(seed) {
  let a = (seed * 2654435761) >>> 0 || 1;
  const next = () => { a |= 0; a = (a + 0x6d2b79f5) | 0; let t = Math.imul(a ^ (a >>> 15), 1 | a); t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t; return ((t ^ (t >>> 14)) >>> 0) / 4294967296; };
  return { next, below: (n) => Math.floor(next() * n), chance: (p) => next() < p, pick: (a) => a[Math.floor(next() * a.length)] };
}
function h32(s) { let h = 0x811c9dc5; for (let i = 0; i < s.length; i++) h = Math.imul(h ^ s.charCodeAt(i), 0x01000193) >>> 0; return h; }
const LIMIT = 160 * 1024;
function blobBytes(id, kind) {
  const h = h32(id + kind);
  const len = kind === "original" ? 1 + (h % (300 * 1024)) : 100 + (h % 3000);
  const b = new Uint8Array(len);
  for (let i = 0; i < len; i++) b[i] = ((h >>> (i % 7)) + ((i / 3) | 0)) & 255;
  return b;
}
const eqBytes = (a, b) => a.length === b.length && a.every((x, i) => x === b[i]);
/** Items in a "locked folder": a device that has not opened it cannot check their files. */
const locked = (id) => h32(id + "lock") % 5 === 0;
const intact = (k, b) => { const [id, kind] = k.split("/"); return !!b && eqBytes(b, blobBytes(id, kind)); };
const tick = () => new Promise((r) => setImmediate(r));
const C = (op, a) => HCore.call(op, a);

// Ids come from the world (`World.newId`): a counter and a stream of their own, so they depend
// on the seed and the salt only (not on earlier seeds of the same process, not on Math.random).
// Like the apps' ids, never a `0`: `<base>0<n>` names a replica id of epoch n (G1: epoch 0 screens tomb tags too).
const ID_ABC = "abcdefghijkmnpqrstuvwxyz23456789";

// ---------------------------------------------------------------- one device
class Dev {
  constructor(w, i, role) {
    this.w = w; this.i = i; this.name = "d" + i; this.role = role; this.kind = role === "archive" ? "desktop" : "web";
    this.dev0 = ("dev" + i + "-" + w.seed).replace(/0/g, "z");
    this.journal = []; this.state = null; this.blobs = new Map(); this.parts = new Map(); this.localOnly = new Set();
    this.gen = 0; this.netGen = 0; this.h = 0; this.pending = []; this.engine = null; this.faults = 0; this.notes = [];
    this.opened = w.r.chance(0.5); this.src = new Map();
    // Files do not fit: writes of files fail like a browser's quota until `filesFullUntil`
    // (the replica has room). `fullAt`: when the page told the engine (`fileSpace(false)`, as the store's "space" event does); `learnInputs`: the engine's input count then.
    this.filesFull = false; this.filesFullUntil = 0; this.learnInputs = 0; this.refusals = 0;
    this.boot();
  }
  replay(u) {
    const h = this.h;
    if (u.t === "local") { const r = C("replica.commit", { h, ops: u.ops }); if (r.before !== u.n || r.device !== u.dev) throw new Error(`${this.name}: replay ${u.dev}:${u.n} at ${r.device}:${r.before}`); C("replica.mark_durable", { h, n: r.counter }); }
    else if (u.t === "delta") C("replica.apply_delta", { h, delta: u.d });
    else if (u.t === "full") C("replica.apply_full", { h, listing: u.l, fetched: u.f });
    else if (u.t === "rotate") C("replica.rotate", { h, device: u.dev });
  }
  boot() {
    if (this.engine) this.engine.close();
    if (this.h) C("obj.free", { h: this.h });
    this.gen++; this.netGen++;
    this.pending = [];
    this.lockQ = Promise.resolve();
    this.h = C("replica.new", { lib: "L" + this.w.seed, device: this.dev0, tomb_cap: this.w.tombCap }).h;
    for (const u of this.journal) this.replay(u);
    C("replica.set_gated", { h: this.h, on: true });
    const cfg = { role: this.role, tunnel_original_limit: LIMIT, backfill_previews: this.role === "archive", can_fetch: this.kind === "desktop", seed: this.w.seed * 7 + this.i + this.gen * 1000, retry_ms: 2000, retry_max_ms: 20000, stall_ms: 20000 };
    this.engine = new HSync.Engine({ core: HCore, lib: () => this.h, cfg, state: this.state, newId: () => this.w.newId(), now: () => this.w.now, wall: () => WALL0 + this.w.now, io: this.io() });
    this.engine.onRestart = async () => { await this.index(); if (this.filesFull) this.learnFull(); };
    if (this.filesFull) this.learnFull(); // a reopened tab: the store still says so
    this.index();
    this.engine.input({ in: "changed" });
  }
  /** What the app's store event does when a file write was refused for lack of room. */
  learnFull() { if (!this.engine.filesFull) { this.learnInputs = this.engine.counters.inputs; this.engine.fileSpace(false); } }
  /** Room for files again. */
  freeFiles() { this.filesFull = false; this.refusals = 0; this.engine.fileSpace(true); }
  get device() { return C("replica.info", { h: this.h }).device; }
  get peerName() { return this.name + "." + this.netGen; }
  index() {
    const set = [];
    for (const [k, b] of this.blobs) { const [id, kind] = k.split("/"); set.push({ id, kind, len: b.length }); }
    for (const [k, b] of this.parts) { const [id, kind] = k.split("/"); if (b.length) set.push({ id, kind, part: b.length }); }
    this.engine.blobs(set, true);
  }
  lock(fn) { const run = this.lockQ.then(() => fn()); this.lockQ = run.catch(() => {}); return run; }
  /** An I/O operation the world completes later (in order per device), or never (crash). */
  later(fn) {
    const gen = this.gen;
    return new Promise((res, rej) => this.pending.push({ gen, run: () => { try { res(fn()); } catch (e) { rej(e); } } }));
  }
  /** What the app does: open the file with the item's key (1d-syncapp.js syncCheckSrc). */
  verdict(id, kind, bytes) {
    if (!this.live().includes(id) || (locked(id) && !this.opened)) return "unknown";
    return eqBytes(bytes, blobBytes(id, kind)) ? { verdict: "good", fk: "fk-" + id } : "bad"; // one file key per item here
  }
  io() {
    const d = this, w = this.w;
    return {
      locked: (fn) => d.lock(fn),
      journal: (units) => d.later(() => { for (const u of units) { d.journal.push(JSON.parse(JSON.stringify(u))); if (d.engine.filesFull && (u.t === "delta" || u.t === "full")) w.stats.recordsWhileFull++; } }),
      flushed: () => d.lock(() => {}),
      read: (id, kind, off, len) => d.later(() => { const b = d.blobs.get(id + "/" + kind); return b ? b.slice(off, off + len) : null; }),
      write: (id, kind, off, bytes) => d.later(() => {
        if (d.filesFull) {
          // No room for a file: refused as the browser does; the page tells the engine (1a-store.js spaceGuard → "space" event).
          w.stats.fileRefusals++;
          if (++d.refusals > 60) w.fail(`${d.name}: ${d.refusals} file writes refused in one period without room: the engine keeps asking`);
          d.learnFull();
          throw Object.assign(new Error("QuotaExceededError"), { name: "QuotaExceededError" });
        }
        const k = id + "/" + kind, p = d.parts.get(k) || new Uint8Array(0);
        if (d.blobs.has(k)) throw new Error("already here");
        if (off !== p.length) throw new Error(`piece at ${off}, have ${p.length}`);
        const n = new Uint8Array(p.length + bytes.length); n.set(p); n.set(bytes, p.length); d.parts.set(k, n);
      }),
      finish: (id, kind, total) => d.later(() => {
        const k = id + "/" + kind, p = d.parts.get(k);
        d.parts.delete(k);
        if (!p || p.length !== total) throw new Error(`${p ? p.length : 0} of ${total}`);
        // The transport authenticates every chunk: what arrived is what was sent (a sender's copy may be damaged at rest).
        if (!eqBytes(p, blobBytes(id, kind)) && !w.rottenEver.has(k)) w.fail(`${d.name}: ${k} arrived with wrong bytes`);
        // Damaged on its way to disk now and then.
        if (w.r.chance(0.04) && p.length) { p[w.r.below(p.length)] ^= 0x5a; w.stats.corruptArrivals++; }
        const answer = d.verdict(id, kind, p);
        const verdict = typeof answer === "string" ? answer : answer.verdict;
        if (verdict === "bad") return verdict; // not kept
        const s = d.src.get(k);
        if (verdict === "good" && kind === "original" && s && s.role === "archive") w.vouched.add(s.name + "|" + k); // came from an archive and opens: safe there
        if (verdict === "good") w.vouched.add(d.name + "|" + k); // checked now: the acknowledgment that follows relies on it
        if (intact(k, p)) w.rotten.delete(d.name + "|" + k); else { w.rotten.add(d.name + "|" + k); w.rottenEver.add(k); } // kept unverifiable
        d.blobs.set(k, p);
        return answer;
      }),
      verify: (id, kind) => d.later(() => {
        const b = d.blobs.get(id + "/" + kind); w.stats.checks++;
        const v = b ? d.verdict(id, kind, b) : "unknown";
        if (v.verdict === "good") w.vouched.add(d.name + "|" + id + "/" + kind); // checked now: the acknowledgment that follows relies on it
        return v;
      }),
      drop: (id, kind) => d.later(() => { const k = id + "/" + kind; d.blobs.delete(k); w.rotten.delete(d.name + "|" + k); w.vouched.delete(d.name + "|" + k); }),
      abort: (id, kind) => d.later(() => { d.parts.delete(id + "/" + kind); }),
      saveState: (json) => d.later(() => { d.state = json; }),
      send: (peer, msg) => w.send(d, peer, msg),
      trySendBlob: (peer, stream, offset, data) => w.sendBlob(d, peer, stream, offset, data),
      reconnect: () => w.reconnect(d),
      note: (n) => {
        if (n.note === "diverged") w.fail(`${d.name}: diverged from ${n.device}`);
        if (n.note === "error" && w.trace) console.log(`    ${d.name} error: ${n.text}`);
        d.notes.push(n.note);
      },
      fetch: d.kind === "desktop" ? () => d.later(() => null) : undefined,
    };
  }
  async commit(ops) {
    const d = this, gen = this.gen;
    if (this.frozen && this.frozen === this.device) return;
    return this.lock(async () => {
      if (gen !== d.gen) return;
      let r;
      for (;;) {
        try { r = C("replica.commit", { h: d.h, ops }); break; } catch (e) {
          if (e.code !== "NeedRotation") throw e;
          const dev = d.w.newId();
          C("replica.rotate", { h: d.h, device: dev });
          await d.later(() => d.journal.push({ t: "rotate", dev }));
          d.engine.input({ in: "rotated" });
        }
      }
      await d.later(() => d.journal.push({ t: "local", dev: r.device, n: r.before, ops }));
      C("replica.mark_durable", { h: d.h, n: r.counter });
      d.engine.input({ in: "changed" });
    });
  }
  live() { return C("replica.ids", { h: this.h, kind: "i", live: true }); }
  info() { return C("replica.info", { h: this.h }); }
}

// ---------------------------------------------------------------- the world
// Points of `step`'s event scale: new item, edit, delete, previews wanted, eviction, link down/up,
// path flip, crash, rotation (duplicate), damage at rest, a folder opened.
const PREVIEW_MIX = [0.02, 0.08, 0.12, 0.145, 0.145, 0.145, 0.155, 0.18, 0.18, 0.2, 0.207, 0.211, 0.22, 0.226];
class World {
  constructor(seed) {
    this.seed = seed; this.r = rng(seed); this.now = 1000; this.trace = TRACE; this.fails = [];
    this.ids = rng(h32(`ids|${seed}|${SALT}`)); this.idSeq = 0;
    this.fp = 0x811c9dc5; this.sent = 0; // fingerprint of everything sent, in order
    this.tombCap = this.r.chance(0.3) ? 4 : undefined;
    const n = 3 + this.r.below(2);
    const archives = 1 + (n > 3 && this.r.chance(0.4) ? 1 : 0);
    this.devs = [];
    for (let i = 0; i < n; i++) this.devs.push(new Dev(this, i, i < archives ? "archive" : "cache"));
    this.links = [];
    for (let i = 0; i < n; i++) for (let j = i + 1; j < n; j++) this.links.push({ a: this.devs[i], b: this.devs[j], up: false, q: [[], []], busy: [false, false], inflight: [0, 0], path: "tunnel", names: [null, null] });
    this.made = []; this.window = 128 * 1024;
    this.sizes = { serve: 0, held: 0, wants: 0, incoming: 0 };
    this.originals = new Set();
    this.rotten = new Set(); // "dev|id/kind": damaged where no check could notice (allowed to stay)
    this.rottenEver = new Set(); // "id/kind" of which a damaged copy ever existed
    this.vouched = new Set(); // "dev|id/kind": checked good / acknowledged as verified (never damaged afterwards: no protocol undoes that)
    this.stats = { corruptArrivals: 0, corruptAtRest: 0, checks: 0, verifiedHaves: 0, unverifiedHaves: 0, evictions: 0, fileFulls: 0, fileRefusals: 0, recordsWhileFull: 0 };
  }
  /** A copy damaged at rest, where another device holds an intact one and this one never vouched for it. */
  rot(d) {
    const keys = [...d.blobs.keys()];
    if (!keys.length) return;
    const k = this.r.pick(keys);
    if (this.vouched.has(d.name + "|" + k) || !this.devs.some((o) => o !== d && intact(k, o.blobs.get(k)))) return;
    const b = d.blobs.get(k);
    b[this.r.below(b.length)] ^= 0xa5;
    this.rotten.add(d.name + "|" + k);
    this.rottenEver.add(k); // a download may now arrive with these bytes, or resume on a prefix of them
    this.stats.corruptAtRest++;
  }
  fail(what) { if (this.fails.length < 5) this.fails.push(what); }
  newId() { let s = "x" + (++this.idSeq).toString(36).replace(/0/g, "z"); for (let i = 0; i < 6; i++) s += ID_ABC[this.ids.below(ID_ABC.length)]; return s; }
  /** Fold one sent frame into the fingerprint (`h32` over its text, chained). */
  print(text) { this.sent++; this.fp = h32(this.fp.toString(36) + "|" + this.now + "|" + text); }
  dir(l, d) { return l.a === d ? 0 : 1; }
  other(l, d) { return l.a === d ? l.b : l.a; }
  linkTo(d, peer) { return this.links.find((l) => l.up && (l.a === d || l.b === d) && l.names[this.dir(l, d)] === peer); }
  send(d, peer, msg) {
    if (msg.t === "blob_have") {
      if (msg.verified) {
        this.stats.verifiedHaves++;
        // A verified acknowledgment is a promise: this copy is intact.
        const k = msg.id + "/" + msg.kind;
        if (!intact(k, d.blobs.get(k))) this.fail(`${d.name} acknowledged ${k} as verified but its copy is not intact`);
        this.vouched.add(d.name + "|" + k);
      } else this.stats.unverifiedHaves++;
    }
    const l = this.linkTo(d, peer);
    if (process.env.WATCH && d.name + peer === process.env.WATCH2) console.log("      send", msg.t, d.name, "->", peer, !!l, "now", this.now);
    if (!l) throw new Error("NotConnected");
    // No file is requested by an input handled after the engine learned there is no room (the actions of the one that was
    // being carried out then were decided before; the engine handles its inputs one at a time).
    if (msg.t === "blob_want" && d.engine.filesFull && d.engine.counters.inputs > d.learnInputs) this.fail(`${d.name} asked ${peer} for a file while files had no room (${msg.id}/${msg.kind})`);
    const text = JSON.stringify(msg);
    this.print(d.name + ">" + peer + " " + text);
    l.q[this.dir(l, d)].push({ msg: text });
  }
  sendBlob(d, peer, stream, offset, data) {
    const l = this.linkTo(d, peer);
    if (!l) return false;
    const k = this.dir(l, d);
    if (l.inflight[k] > 0 && l.inflight[k] + data.length > this.window) return false;
    if (l.path === "tunnel" && this.originalStream(d, peer, stream) && data.length) l.tunnelOrig = (l.tunnelOrig || 0) + data.length;
    l.inflight[k] += data.length;
    this.print(`${d.name}>${peer} blob ${stream}@${offset}+${data.length}`);
    l.q[k].push({ stream, offset, data: data.slice() });
    return true;
  }
  originalStream() { return false; }
  linkUp(l, path) {
    if (l.up) return;
    l.up = true; l.path = path; l.q = [[], []]; l.inflight = [0, 0]; l.busy = [false, false];
    l.names = [l.b.peerName, l.a.peerName]; // what each side calls the other
    l.epoch = (l.epoch || 0) + 1;
    if (process.env.WATCH) console.log("      up", l.a.name, l.b.name, l.names.join("/"), "now", this.now);
    for (const [d, o, name] of [[l.a, l.b, l.names[0]], [l.b, l.a, l.names[1]]]) d.engine.input({ in: "peer_up", peer: name, device: o.device, kind: o.kind, path });
  }
  linkDown(l) {
    if (!l.up) return;
    l.up = false; l.q = [[], []]; l.inflight = [0, 0];
    l.epoch++;
    if (process.env.WATCH) console.log("      down", l.a.name, l.b.name, l.names.join("/"), "now", this.now);
    l.a.engine.input({ in: "peer_down", peer: l.names[0] });
    l.b.engine.input({ in: "peer_down", peer: l.names[1] });
  }
  reconnect(d) {
    d.netGen++;
    for (const l of this.links) if (l.a === d || l.b === d) this.linkDown(l);
  }
  /** Deliver the head frame of each direction with probability p (all when p = 1). */
  deliver(p) {
    for (const l of this.links) {
      if (!l.up) continue;
      for (const k of [0, 1]) {
        if (l.busy[k] || !l.q[k].length || !this.r.chance(p)) continue;
        const f = l.q[k].shift();
        const to = k === 0 ? l.b : l.a, from = l.names[1 - k], epoch = l.epoch;
        l.busy[k] = true;
        const done = () => { if (l.epoch === epoch) { l.busy[k] = false; if (f.data) l.inflight[k] -= f.data.length; } };
        if (f.msg) { const m = JSON.parse(f.msg); if (m.t === "blob_start") to.src.set(m.id + "/" + m.kind, k === 0 ? l.a : l.b); if (process.env.WATCH && (to.name + from).includes(process.env.WATCH) && ["hello","ack"].includes(m.t)) console.log("      deliver", m.t, from, "->", to.name, "epoch", epoch, "now", this.now); to.engine.input({ in: "message", peer: from, t: m.t }, m).then(done); }
        else to.engine.input({ in: "blob", peer: from, stream: f.stream, offset: f.offset }, null, f.data).then(done);
      }
    }
  }
  /** Run pending I/O: each device's operations in order; `p` the chance to complete the next one now. */
  async settle(p, rounds = 30) {
    for (let r = 0; r < rounds; r++) {
      await tick();
      let any = false;
      for (const d of this.devs) {
        while (d.pending.length && (p >= 1 || this.r.chance(p))) {
          const op = d.pending.shift();
          if (op.gen !== d.gen) continue;
          op.run();
          any = true;
          if (p < 1) break;
        }
      }
      if (!any && this.devs.every((d) => !d.pending.length && !d.engine.running && !d.engine.q.length)) { await tick(); if (this.devs.every((d) => !d.pending.length && !d.engine.running && !d.engine.q.length)) return; }
    }
  }
  newItem(d) {
    const id = this.newId();
    this.made.push(id);
    this.originals.add(id);
    d.blobs.set(id + "/thumb", blobBytes(id, "thumb"));
    d.blobs.set(id + "/original", blobBytes(id, "original"));
    d.engine.blobs([{ id, kind: "thumb", len: d.blobs.get(id + "/thumb").length }, { id, kind: "original", len: d.blobs.get(id + "/original").length }]);
    return d.commit([{ t: "put", id, kind: "i", v: `sealed-${id}-${d.name}-${this.r.below(1e6)}` }]);
  }
  async step(i) {
    const r = this.r;
    this.now += 5;
    for (const dd of this.devs) if (dd.filesFull && this.now >= dd.filesFullUntil) dd.freeFiles();
    const d = r.pick(this.devs);
    let x = r.next();
    // --mix previews: half of the steps are one of the events that race with preview transfers.
    if (MIX === "previews" && r.chance(0.5)) x = r.pick(PREVIEW_MIX);
    if (x < 0.05) this.newItem(d);
    else if (x < 0.11) { const live = d.live(); if (live.length) d.commit([{ t: "put", id: r.pick(live), kind: "i", v: `edit-${d.name}-${i}-${r.below(1e6)}` }]); }
    else if (x < 0.125) { const live = d.live(); if (live.length) d.commit([{ t: "delete", id: r.pick(live) }]); }
    else if (x < 0.14) { const live = d.live(); if (live.length) d.engine.input({ in: "want_original", id: r.pick(live) }); }
    else if (x < 0.15) { const live = d.live(); if (live.length) d.engine.input({ in: "want_previews", ids: [r.pick(live), r.pick(live)] }); }
    else if (x < 0.16 && d.role === "cache") {
      // Evict originals an archive acknowledged.
      const have = [...d.blobs.keys()].filter((k) => k.endsWith("/original")).map((k) => k.split("/")[0]);
      for (const id of d.engine.mayEvict(have, Object.fromEntries(have.map((id) => [id, "fk-" + id])))) if (r.chance(0.5)) {
        // Never the last intact copy.
        if (!this.devs.some((o) => o !== d && intact(id + "/original", o.blobs.get(id + "/original")))) this.fail(`${d.name} evicts ${id} while no other device holds an intact copy`);
        d.blobs.delete(id + "/original"); this.rotten.delete(d.name + "|" + id + "/original"); this.vouched.delete(d.name + "|" + id + "/original"); d.engine.blobs([{ id, kind: "original" }]); this.stats.evictions++;
      }
    } else if (x < 0.19) { const l = r.pick(this.links); if (l.up) this.linkDown(l); else this.linkUp(l, r.chance(0.5) ? "direct" : "tunnel"); }
    else if (x < 0.205) { const l = r.pick(this.links); if (l.up) { l.path = l.path === "direct" ? "tunnel" : "direct"; for (const [dd, k] of [[l.a, 0], [l.b, 1]]) dd.engine.input({ in: "path", peer: l.names[k], path: l.path }); } }
    else if (x < 0.209) {
      // Crash: what was not on disk is gone; restart from the journal.
      if (this.trace) console.log(`    ${i}: crash ${d.name}`);
      for (const l of this.links) if (l.a === d || l.b === d) this.linkDown(l);
      d.boot();
    } else if (x < 0.2105 && d.journal.length > 4) {
      // A restored backup (rolls the counter back: peers' hellos make it rotate).
      if (this.trace) console.log(`    ${i}: rollback ${d.name}`);
      for (const l of this.links) if (l.a === d || l.b === d) this.linkDown(l);
      d.journal = d.journal.slice(0, d.journal.length - 1 - r.below(3));
      if (r.chance(0.5)) d.journal.push({ t: "rotate", dev: this.newId() }); // as the desktop store on open (§11 marker)
      d.boot();
      // Otherwise the rotation must come from a peer (§2.6-2); until then this device must not write (the known limit; a PWA store is never restored from a backup).
      d.frozen = d.device;
    } else if (x < 0.212) d.engine.input({ in: "duplicate" });
    else if (x < 0.215 && d.kind === "web") d.engine.input({ in: "fetch_url", req: i, url: "https://example.com/" + i, id: this.newId() });
    else if (x < 0.225) this.rot(d);
    else if (x < 0.228 && !d.opened) { d.opened = true; d.engine.input({ in: "recheck" }); } // a folder password entered
    else if (x < 0.229) d.opened = false;
    else if (x < 0.234) { if (!d.filesFull) { d.filesFull = true; d.filesFullUntil = this.now + 100 + r.below(700); this.stats.fileFulls++; } } // the quota is hit by a file; records still fit
    if (i % 40 === 0) for (const dd of this.devs) dd.engine.input({ in: "recheck" }); // records arrive (the app: after every re-merge)
    this.deliver(0.6);
    for (const dd of this.devs) dd.engine.tick();
    await this.settle(0.5, 6);
    if (i % 50 === 0) this.check(false);
  }
  check(final) {
    const infos = this.devs.map((d) => d.info());
    for (let a = 0; a < infos.length; a++) for (let b = a + 1; b < infos.length; b++) {
      if (JSON.stringify(infos[a].v) === JSON.stringify(infos[b].v) && infos[a].digest !== infos[b].digest) this.fail(`equal vectors, different digests: ${this.devs[a].name} ${this.devs[b].name}`);
    }
    for (const d of this.devs) {
      if (d.engine.counters.faults) this.fail(`${d.name}: engine faults ${d.engine.counters.faults}`);
      const st = d.engine.status();
      this.sizes.serve = Math.max(this.sizes.serve, st.sizes.serve);
      this.sizes.held = Math.max(this.sizes.held, st.sizes.held);
      this.sizes.wants = Math.max(this.sizes.wants, st.sizes.wants);
      this.sizes.incoming = Math.max(this.sizes.incoming, st.sizes.incoming);
    }
    if (this.sizes.held > 8 || this.sizes.serve > 80 || this.sizes.wants > 8) this.fail(`queues grew: ${JSON.stringify(this.sizes)}`);
    return infos;
  }
  converged() {
    const infos = this.devs.map((d) => d.info());
    const v0 = JSON.stringify(infos[0].v);
    if (!infos.every((x) => JSON.stringify(x.v) === v0 && x.digest === infos[0].digest)) return "vectors/digests differ";
    const live = this.devs[0].live();
    for (const d of this.devs) {
      if (d.role === "archive") for (const id of live) for (const k of ["thumb", "original"]) { const key = id + "/" + k; if (!d.blobs.has(key) || !(intact(key, d.blobs.get(key)) || this.rotten.has(d.name + "|" + key))) return `${d.name} lacks ${key}`; }
      const st = d.engine.status();
      if (d.role === "cache" && st.local_only.length) return `${d.name} local-only ${st.local_only.length}`;
      if (st.peers.some((p) => p.sync !== "in_sync")) return `${d.name} peers not in sync: ${st.peers.map((p) => p.sync).join(",")}`;
    }
    for (const id of live) if (!this.devs.some((d) => intact(id + "/original", d.blobs.get(id + "/original")))) return `no intact copy of ${id}/original`;
    return "";
  }
}

async function run(seed) {
  const w = new World(seed);
  for (const l of w.links) if (w.r.chance(0.7)) w.linkUp(l, w.r.chance(0.5) ? "direct" : "tunnel");
  await w.settle(1);
  for (let i = 1; i <= STEPS && !w.fails.length; i++) await w.step(i);
  // Quiet phase: everything up and direct, every folder open, all I/O completes.
  for (const d of w.devs) { d.opened = true; d.engine.input({ in: "recheck" }); if (d.filesFull) d.freeFiles(); }
  for (const l of w.links) { if (!l.up) w.linkUp(l, "direct"); else if (l.path !== "direct") { l.path = "direct"; for (const [d, k] of [[l.a, 0], [l.b, 1]]) d.engine.input({ in: "path", peer: l.names[k], path: "direct" }); } }
  let why = "not run", q = 0, lastWhy = "";
  for (; q < 60000 && !w.fails.length; q++) {
    w.now += 5;
    w.deliver(1);
    if (q % 4 === 0) for (const d of w.devs) d.engine.tick();
    if (q % 60 === 0) for (const d of w.devs) d.engine.input({ in: "recheck" }); // records arrived (the app: after every re-merge)
    await w.settle(1, 4);
    // Lost links come back (a rotation reconnects).
    if (q % 200 === 0) for (const l of w.links) if (!l.up) w.linkUp(l, "direct");
    if (q % 100 === 0) { if (!(why = w.converged())) break; lastWhy = why; }
  }
  if (why) {
    w.fail(`not converged after ${(q * 5 / 1000).toFixed(0)} s quiet: ${why}`);
    if (TRACE) {
      const m = /lacks (\S+)\/(\w+)/.exec(why);
      if (m) console.log("    holders:", w.devs.filter((d) => d.blobs.has(m[1] + "/" + m[2])).map((d) => d.name).join(",") || "none", "parts:", w.devs.filter((d) => d.parts.has(m[1] + "/" + m[2])).map((d) => d.name + ":" + d.parts.get(m[1] + "/" + m[2]).length).join(","), "live on:", w.devs.filter((d) => d.live().includes(m[1])).map((d) => d.name).join(","));
      for (const d of w.devs) { const st = d.engine.status(); console.log("    " + d.name, d.role, "wanted", st.wanted, "parked", st.parked, "pending", st.pending, "peers", st.peers.map((p) => p.peer + ":" + p.sync + ":" + p.path).join(" "), "lo", st.local_only.length, "err", st.last_error, "running", d.engine.running, "q", d.engine.q.length, "io", d.pending.length); }
      for (const l of w.links) console.log("    link", l.a.name, l.b.name, l.up, l.names.join("/"), "busy", l.busy.join(","), "q", l.q[0].length, l.q[1].length, "inflight", l.inflight.join(","));
    }
  }
  // --slow MS: report slow quiet phases (near misses) and what was still missing just before.
  if (!why && SLOW && q * 5 >= SLOW) console.log(`  slow seed ${seed}: quiet ${q * 5} ms, last waiting for: ${lastWhy}`);
  const stats = w.devs.map((d) => ({ ...d.engine.counters }));
  w.check(true);
  // The journal replays to the same state (what a reopened tab sees).
  for (const d of w.devs) {
    const before = d.info();
    d.boot();
    const after = d.info();
    if (before.digest !== after.digest || JSON.stringify(before.v) !== JSON.stringify(after.v)) w.fail(`${d.name}: journal does not replay to the same replica`);
  }
  for (const d of w.devs) { d.engine.close(); C("obj.free", { h: d.h }); }
  return { w, quietMs: q * 5, stats };
}

// ================================================================ membership (§13, 연결 끊기)
// The scenario of sync/tests/member.rs, driven the way the web app drives it
// (web/js/1e-member.js): HSync.Engine per room (the device's epoch, and a
// lingering engine without replica per older room), documents signed and
// wrapped with Web Crypto (0-crypto.js) and verified there, own-edit log from
// replica.commit `plains`, a follow = fresh replica under an id of the new
// epoch + base_cut + carry.replay, admissions on admit_wanted.
// A (root), B, C, D in epoch 0. C is away. A removes D: B follows through A
// lingering in room 0. D, removed, keeps writing and meets C in room 0 before
// C hears of it; C pairs W there. C then meets a lingering member, gets the
// rekey, follows: its own edits survive (also an edit of an entry merged by
// equal content), D's post-cut writes do not. W, unknown to the rekey, is
// admitted by a member it meets in room 0 and follows. D learns it was
// removed, by A. At the end A, B, C, W hold one state in epoch 1, no replay
// is left over, and nothing D wrote after the cut is in it.
const HCryptoM = require("../js/0-crypto.js");
const MSEEDS = opt("member-seeds", 30);
const ekey = (e) => (e && e.id) || "";
/** The label part of a replica id of epoch `e` (core `epoch_device_id`, G4): `0<n>_<fp>`, "" in epoch 0. */
const labelTag = (e) => (e && e.n ? `0${e.n}_${C("member.path_fps", { path: [e] })[e.n]}` : "");

class MDev {
  constructor(mw, name) {
    this.mw = mw; this.name = name; this.online = true; this.rooms = new Map(); this.log = []; this.removed = null; this.waiting = false;
    this.rekeys = []; this.admits = []; this.ok = []; this.at = { n: 0 }; this.follow = null; this.post = new Set(); this.marks = [];
  }
  async init(lib, chainOf) {
    this.k = await HCryptoM.newIdentity();
    this.id = C("member.id", { sign: this.k.signPub });
    this.chain = await chainOf(this);
    this.h = C("replica.new", { lib, device: this.mw.newBase() }).h;
    C("replica.set_gated", { h: this.h, on: true });
  }
  get device() { return C("replica.info", { h: this.h }).device; }
  engine(room, linger) {
    const d = this, mw = this.mw, key = ekey(room);
    const io = {
      locked: (fn) => fn(), journal: async () => {}, flushed: async () => {},
      read: async () => null, write: async () => {}, finish: async () => "unknown", abort: async () => {}, drop: async () => {},
      saveState: async () => {}, trySendBlob: () => true, reconnect: () => {},
      send: (peer, msg) => mw.send(d, key, peer, msg),
      note: (n) => d.note(n, key),
    };
    const cfg = { role: "archive", seed: mw.seed * 13 + mw.devs.indexOf(d), room, retry_ms: 2000, stall_ms: 20000 };
    const eng = linger ? new HSync.Engine({ core: HCore, lib: () => 0, linger: { lib: mw.lib, device: d.device }, cfg, state: null, newId: () => mw.newBase(), now: () => mw.now, io })
      : new HSync.Engine({ core: HCore, lib: () => d.h, cfg, state: null, newId: () => mw.newBase() + labelTag(d.at), now: () => mw.now, io });
    return eng;
  }
  async enter(room, linger) {
    const eng = this.engine(room, linger);
    this.rooms.set(ekey(room), { eng, room, linger });
    await this.feed(eng);
    if (!linger && this.follow && !this.follow.based) eng.input({ in: "base_cut" }, { cut: this.follow.cut });
    if (!linger) await this.pending(eng);
    this.mw.relink();
  }
  /** G6: log entries not replayed yet count in local_writes (as 1e-member.js feeds them). */
  async pending(eng) {
    const n = this.follow ? this.follow.todo.length : 0;
    await eng.input({ in: "pending_edits" }, { n });
    const lw = eng.status().local_writes || 0;
    if (lw < n) this.mw.fail(`${this.name}: local_writes ${lw} with ${n} log entries waiting (G6)`);
    if (n) this.mw.stats.pendingCounted = (this.mw.stats.pendingCounted || 0) + 1;
  }
  leave(key) {
    const r = this.rooms.get(key);
    if (!r) return;
    this.mw.unlink(this, key);
    r.eng.close();
    this.rooms.delete(key);
  }
  async feed(eng) {
    eng.input({ in: "identity" }, { member: this.id, chain: this.chain, epoch: this.at });
    eng.input({ in: "docs" }, { rekeys: this.rekeys, admits: this.admits, ok: this.ok });
  }
  async feedAll() { for (const r of this.rooms.values()) await this.feed(r.eng); }
  async verify() { this.ok = await HCryptoM.verifyChecks(C("rekey.checks", { docs: this.rekeys, admits: this.admits })); }
  open() {
    for (;;) {
      const list = C("open.pending", { h: this.h, keys: [], limit: 2000 });
      if (!list.length) return;
      C("open.provide", { h: this.h, items: list.map((x) => ({ dot: x.dot, plain: x.v.startsWith("P|") ? x.v.slice(2) : null })) });
    }
  }
  /** One logged commit, as web/js/1b-session.js writeOps (the `plains` hand the log what it needs). */
  commitOps(list) {
    const ops = [], expect = {}, plains = [];
    for (const o of list) {
      expect[o.id] = o.base || [];
      const lg = {};
      if (o.before != null) lg.before = o.before;
      if (o.instead) lg.instead = o.instead;
      plains.push(lg);
      if (o.delete) { ops.push({ t: "delete", id: o.id }); continue; }
      lg.after = o.doc;
      ops.push({ t: "put", id: o.id, kind: o.kind, v: "P|" + o.doc });
    }
    if (!ops.length) return null;
    const r = C("replica.commit", { h: this.h, ops, expect, plains });
    C("replica.mark_durable", { h: this.h, n: r.counter });
    for (const e of r.log || []) this.log.push(e);
    for (const r2 of this.rooms.values()) if (!r2.linger) r2.eng.input({ in: "changed" });
    return r;
  }
  write(prepare) {
    this.open();
    const out = prepare();
    const list = (out == null ? [] : Array.isArray(out) ? out : out.ops ? out.ops : [out]).filter(Boolean);
    return this.commitOps(list);
  }
  clock() { if (!this.clk || this.clkDev !== this.device) { this.clk = C("clock.new", { device: this.device }).h; this.clkDev = this.device; } return this.clk; }
  newItem(id, name, ch) { return this.write(() => C("merge.new_item", { h: this.h, clock: this.clock(), now: this.mw.now, id, name, file: { ext: "jpg", added: 1, fk: "fk" + id, ch: ch || "" } })); }
  edit(ids, patch) { this.open(); C("merge.changes", { h: this.h, keys: [] }); return this.write(() => C("merge.edit_items", { h: this.h, clock: this.clock(), now: this.mw.now, keys: [], ids, patch })); }
  live() { return C("replica.ids", { h: this.h, kind: "i", live: true }); }
  doc(id) { this.open(); return C("merge.doc", { h: this.h, id }); }

  note(n, key) {
    const mw = this.mw;
    if (n.note === "docs_arrived") mw.jobs.push(() => this.docsArrived(n.rekeys || [], n.admits || []));
    else if (n.note === "membership") mw.jobs.push(() => this.decided(n.decision));
    else if (n.note === "admit_wanted") mw.jobs.push(() => this.admit(n.chain));
    else if (n.note === "base_ready") mw.jobs.push(() => this.baseReady());
    else if (n.note === "error" && TRACE) console.log(`    ${this.name}[${key}] ${n.text}`);
    else if (n.note === "diverged") mw.fail(`${this.name}: diverged`);
  }
  async docsArrived(rekeys, admits) {
    let changed = false;
    const ids = new Set(this.rekeys.map((d) => C("rekey.signing_input", { doc: d }).id));
    for (const r of rekeys) { const id = C("rekey.signing_input", { doc: r }).id; if (!ids.has(id)) { ids.add(id); this.rekeys.push(r); changed = true; } }
    for (const a of admits) if (!this.admits.some((x) => x.sig === a.sig)) { this.admits.push(a); changed = true; }
    if (!changed) return;
    await this.verify();
    await this.feedAll();
  }
  async decided(d) {
    this.decision = d;
    if (d.do === "follow") await this.doFollow(d);
    else if (d.do === "removed") this.removed = d;
    else if (d.do === "waiting") this.waiting = true;
    else this.waiting = false;
  }
  /** My key of an epoch, from my wrap or an admission of me (checked: it must open). */
  async myKey(ep) {
    const doc = this.rekeys.find((r) => C("rekey.signing_input", { doc: r }).id === ep.id);
    if (doc && doc.wraps[this.id]) return HCryptoM.unwrapFrom(this.k, doc.wraps[this.id], C("rekey.wrap_aad", { doc, member: this.id }));
    for (const a of this.admits) {
      if ((a.epoch.id || "") !== ep.id || C("member.id", { sign: a.member[a.member.length - 1].sign }) !== this.id) continue;
      const ring = await HCryptoM.unwrapFrom(this.k, a.wrap, C("admit.signing_input", { admit: a }).aad);
      if (ring) return ring.slice(32 * ep.n, 32 * ep.n + 32);
    }
    return null;
  }
  async doFollow(d) {
    if (ekey(this.at) === ekey(d.to) && this.at.n === d.to.n) return;
    for (const ep of d.path.slice(1)) {
      const k = await this.myKey(ep);
      if (!k || !this.mw.keys.has(ep.id) || HCryptoM.b64e(k) !== this.mw.keys.get(ep.id)) { this.mw.fail(`${this.name}: no key for epoch ${ep.n}`); return; }
    }
    // The chain the new epoch lists for me (or my admission) is the one I go by.
    for (const a of this.admits) if (C("member.id", { sign: a.member[a.member.length - 1].sign }) === this.id) this.chain = a.member;
    const doc = this.rekeys.find((r) => C("rekey.signing_input", { doc: r }).id === d.to.id);
    const listed = doc && doc.members.find((c) => C("member.id", { sign: c[c.length - 1].sign }) === this.id);
    if (listed) this.chain = listed;
    const old = this.at, oldKey = ekey(old);
    const todo = C("carry.compact", { log: this.log });
    // Fresh replica under an id of the new epoch; files would stay.
    for (const k of [...this.rooms.keys()]) this.leave(k);
    C("obj.free", { h: this.h });
    this.h = C("replica.new", { lib: this.mw.lib, device: this.mw.newBase() + labelTag(d.to) }).h;
    C("replica.set_epoch", { h: this.h, epoch: d.to.n, cuts: d.cuts, fps: d.fps });
    C("replica.set_gated", { h: this.h, on: true });
    this.log = todo.slice();
    this.at = d.to;
    this.removed = null; this.waiting = false;
    this.follow = { cut: d.cut, path: d.path, todo, based: false };
    this.mw.stats.follows++;
    await this.enter(d.to, false);
    await this.enter(old, true);
    this.lingerKey = oldKey;
  }
  async baseReady() {
    if (!this.follow) return;
    this.follow.based = true;
    await this.replay();
  }
  async replay() {
    const fo = this.follow;
    if (!fo || !fo.based) return;
    this.open();
    let res;
    try { res = C("carry.replay", { h: this.h, entries: fo.todo, cut: fo.cut, keys: [], path: fo.path }); } catch (e) { if (e.code === "NeedOpen") { this.open(); return this.replay(); } if (e.code === "NotReady") return; throw e; }
    this.commitOps(res.writes.map((w) => (w.t === "delete" ? { id: w.id, delete: true, base: w.base } : { id: w.id, kind: w.kind, doc: w.doc, base: w.base })));
    this.mw.stats.replayed += res.writes.length;
    this.follow = res.pending.length ? { ...fo, todo: res.pending } : null;
    const main = this.rooms.get(ekey(this.at));
    if (main && !main.linger) await this.pending(main.eng);
  }
  async admit(chain) {
    const ok = await HCryptoM.verifyChecks(C("member.checks", { lib: this.mw.lib, chains: [chain] }));
    if (!C("member.chain_ok", { lib: this.mw.lib, chain, ok })) return;
    const last = chain[chain.length - 1], now = this.mw.now;
    const sig = await HCryptoM.signText(this.k, C("member.cert_input", { lib: this.mw.lib, sign: last.sign, rk: last.rk, by: this.id, epoch: this.at, at: now }));
    const a = { lib: this.mw.lib, epoch: this.at, member: [...this.chain, { sign: last.sign, rk: last.rk, cert: { by: this.id, epoch: this.at, at: now, sig } }], wrap: "" };
    const { aad } = C("admit.signing_input", { admit: a });
    const ring = this.mw.ring(this.at);
    a.wrap = await HCryptoM.wrapTo(last.rk, aad, ring);
    a.sig = await HCryptoM.signText(this.k, C("admit.signing_input", { admit: a }).input);
    this.admits.push(a);
    this.mw.stats.admits++;
    await this.verify();
    await this.feedAll();
  }
  /** Remove `targets` (as memberDisconnect / issueNow): the rekey, then this replica moves into the new epoch. */
  async issue(targets) {
    const members = C("rekey.members", { lib: this.mw.lib, docs: this.rekeys, admits: this.admits, ok: this.ok, epoch: this.at, chains: this.mw.chains(), chain_ok: await HCryptoM.verifyChecks(C("member.checks", { lib: this.mw.lib, chains: this.mw.chains() })) });
    const left = C("rekey.intent_left", { targets, members });
    const cut = C("replica.info", { h: this.h }).v;
    const d = C("rekey.draft", { lib: this.mw.lib, from: this.at, issuer: this.id, at: this.mw.now, cut, members, removed: left });
    const raw = HCryptoM.random(32);
    for (const w of d.wraps) d.doc.wraps[w.member] = await HCryptoM.wrapTo(w.rk, w.aad, raw);
    const s = C("rekey.signing_input", { doc: d.doc });
    d.doc.sig = await HCryptoM.signText(this.k, s.input);
    this.mw.keys.set(s.id, HCryptoM.b64e(raw));
    this.rekeys.push(d.doc);
    await this.verify();
    const { cuts, fps } = C("rekey.cuts", { lib: this.mw.lib, docs: this.rekeys, admits: this.admits, ok: this.ok, epoch: s.epoch });
    const old = this.at;
    for (const k of [...this.rooms.keys()]) this.leave(k);
    C("replica.set_epoch", { h: this.h, epoch: s.epoch.n, cuts, fps });
    C("replica.rotate", { h: this.h, device: this.mw.newBase() + labelTag(s.epoch) });
    this.at = s.epoch;
    this.follow = { cut: {}, path: C("rekey.cuts", { lib: this.mw.lib, docs: this.rekeys, admits: this.admits, ok: this.ok, epoch: s.epoch }).path, todo: C("carry.compact", { log: this.log }), based: true };
    await this.replay();
    await this.enter(s.epoch, false);
    await this.enter(old, true);
    return s;
  }
}

class MWorld {
  constructor(seed) { this.seed = seed; this.r = rng(seed + 7777); this.now = 1000; this.devs = []; this.q = []; this.links = new Map(); this.jobs = []; this.fails = []; this.keys = new Map(); this.nb = 0; this.lib = "lib" + seed + "m"; this.stats = { follows: 0, admits: 0, replayed: 0, docs: 0 }; }
  fail(m) { this.fails.push(m); }
  newBase() { const A = "abcdefghijkmnpqrstuvwxyz"; let s = ""; let n = ++this.nb * 7919 + this.seed; for (let i = 0; i < 10; i++) { s += A[n % A.length]; n = Math.floor(n / A.length) + i * 31 + this.r.below(1000); } return s; }
  ring(at) { const out = new Uint8Array(32 * (at.n + 1)); const path = at.n ? [{ id: "" }, at] : [at]; path.forEach((e, i) => { const k = e.id ? HCryptoM.b64d(this.keys.get(e.id)) : new Uint8Array(32).fill(7); out.set(k, 32 * i); }); return out; }
  chains() { const out = []; for (const d of this.devs) out.push(d.chain); return out; }
  peerId(d, key) { return d.name + "@" + key; }
  /** Bring up sessions between every two online devices in the same room (and down the others). */
  relink() {
    const want = new Map();
    for (const a of this.devs) for (const b of this.devs) {
      if (a === b || !a.online || !b.online) continue;
      for (const [key, ra] of a.rooms) { const rb = b.rooms.get(key); if (rb && !(ra.linger && rb.linger)) want.set(`${a.name}|${b.name}|${key}`, [a, b, key]); }
    }
    for (const [k, [a, b, key]] of want) if (!this.links.has(k)) { this.links.set(k, true); a.rooms.get(key).eng.input({ in: "peer_up", peer: this.peerId(b, key), device: b.device, kind: "web", path: "direct" }); }
    for (const k of [...this.links.keys()]) if (!want.has(k)) {
      this.links.delete(k);
      const [an, bn, key] = k.split("|");
      const a = this.devs.find((x) => x.name === an), b = this.devs.find((x) => x.name === bn);
      const r = a.rooms.get(key);
      if (r) r.eng.input({ in: "peer_down", peer: this.peerId(b, key) });
    }
  }
  unlink(d, key) { for (const k of [...this.links.keys()]) { const [an, bn, kk] = k.split("|"); if (kk === key && (an === d.name || bn === d.name)) { this.links.delete(k); const o = this.devs.find((x) => x.name === (an === d.name ? bn : an)); const r = o.rooms.get(key); if (r) r.eng.input({ in: "peer_down", peer: this.peerId(d, key) }); } } }
  send(d, key, peer, msg) {
    const [bn] = peer.split("@");
    const linked = this.links.has(`${d.name}|${bn}|${key}`);
    if (linked) this.q.push({ to: bn, key, from: this.peerId(d, key), msg: JSON.parse(JSON.stringify(msg)) });
  }
  async step(n = 1) {
    for (let i = 0; i < n; i++) {
      this.now += 40;
      const batch = this.q.splice(0, 400);
      for (const m of batch) {
        const b = this.devs.find((x) => x.name === m.to);
        const r = b && b.rooms.get(m.key);
        if (r && this.links.has(`${m.to}|${m.from.split("@")[0]}|${m.key}`)) await r.eng.input({ in: "message", peer: m.from, t: m.msg.t }, m.msg);
      }
      for (const d of this.devs) for (const r of d.rooms.values()) r.eng.tick();
      while (this.jobs.length) await this.jobs.shift()();
      for (const d of this.devs) for (const r of d.rooms.values()) await r.eng.input({ in: "tick" });
      this.relink();
    }
  }
  async quiet(max = 400) { for (let i = 0; i < max; i++) { await this.step(1); if (!this.q.length && !this.jobs.length && i > 40) return true; } return false; }
  set(onl) { for (const d of this.devs) d.online = onl.includes(d.name); this.relink(); }
}

async function memberRun(seed) {
  const mw = new MWorld(seed);
  const [A, B, Cd, D] = ["A", "B", "C", "D"].map((n) => new MDev(mw, n));
  mw.devs.push(A, B, Cd, D);
  const lib = mw.lib, G = { n: 0 };
  const card = async (who, by, epoch, at) => ({ sign: who.k.signPub, rk: who.k.rkPub, cert: { by: by.id, epoch, at, sig: await HCryptoM.signText(by.k, C("member.cert_input", { lib, sign: who.k.signPub, rk: who.k.rkPub, by: by.id, epoch, at })) } });
  await A.init(lib, async (d) => { d.id = C("member.id", { sign: d.k.signPub }); return [await card(d, d, G, 1)]; });
  let at = 2;
  for (const d of [B, Cd, D]) await d.init(lib, async (x) => [A.chain[0], await card(x, A, G, at++)]);
  for (const d of mw.devs) await d.enter(G, false);
  const items = [];
  const rnd = mw.r;
  const randomEdits = (devs, n, tag = "") => {
    for (let i = 0; i < n; i++) {
      const d = rnd.pick(devs);
      if (!items.length || rnd.chance(0.3)) {
        const id = "i" + d.name.toLowerCase() + (items.length + 1) + "x" + seed;
        // Equal content now and then: entries merged by content hash (dedupe).
        d.newItem(id, d.name + tag + items.length, rnd.chance(0.3) ? "same" + rnd.below(2) : "");
        items.push(id);
      } else {
        const id = rnd.pick(d.live().length ? d.live() : items);
        if (!d.live().includes(id)) continue;
        d.edit([id], rnd.chance(0.5) ? { name: d.name + tag + "-" + i } : { add_tags: [d.name + tag + i] });
      }
    }
  };
  randomEdits(mw.devs, 12);
  // Two records of equal content (one entry) for C to edit later.
  A.newItem("twa" + seed, "twin", "same0");
  B.newItem("twb" + seed, "twin", "same0");
  await mw.quiet();
  // C goes away; A removes D (cascade would include nobody: D introduced no one).
  mw.set(["A", "B", "D"]);
  randomEdits([A, B, D], 6);
  await mw.quiet(120);
  const s = await A.issue([D.id]);
  const cut = s ? A.rekeys[A.rekeys.length - 1].cut : {};
  // B is online and follows through A lingering in room 0; D is cut off from A and B now.
  mw.set(["A", "B"]);
  await mw.quiet();
  if (!(B.at.n === 1 && ekey(B.at) === ekey(A.at))) mw.fail(`B did not follow (${JSON.stringify(B.decision)})`);
  // D, removed, keeps writing (marked) and meets C (still in epoch 0) before C hears of it.
  const dPost = () => D.edit([rnd.pick(D.live())], { name: "X!" + mw.now });
  for (let i = 0; i < 3; i++) { const r = dPost(); if (r) for (const dot of r.dots) if (dot) D.post.add(dot.join(":")); }
  const dNew = "idd" + seed + "post";
  D.newItem(dNew, "X! new by D");
  const cEdits = [];
  const cEdit = (patch) => { const id = rnd.pick(Cd.live()); const r = Cd.edit([id], patch); if (r) cEdits.push(id); };
  mw.set(["C", "D"]);
  await mw.quiet();
  cEdit({ name: "C-own-1" });
  cEdit({ annotation: "C memo" });
  // An edit of an entry merged by equal content (both records got the merged state).
  const twin = Cd.live().filter((id) => (Cd.doc(id) || {}).ch === "same0");
  if (twin.length > 1) {
    const n0 = Cd.log.length;
    Cd.edit([twin[0]], { star: 4 });
    // Only the user's change is logged, for every record of the entry (never the fields it got from the others).
    const got = Cd.log.slice(n0);
    if (!got.length || got.some((e) => e.op !== "set" || e.field !== "star")) mw.fail(`a merged-entry edit logged more than the change: ${JSON.stringify(got.map((e) => [e.id, e.op, e.field]))}`);
    cEdits.push(twin[0]);
    mw.stats.mergedEdits = (mw.stats.mergedEdits || 0) + 1;
  }
  // C pairs W there (in epoch 0, after the cut).
  const W = new MDev(mw, "W");
  mw.devs.push(W);
  await W.init(lib, async (x) => [...Cd.chain, await card(x, Cd, G, mw.now)]);
  await W.enter(G, false);
  mw.set(["C", "D", "W"]);
  await mw.quiet();
  W.newItem("iw" + seed, "W's own");
  await mw.quiet();
  // C meets A lingering in room 0: gets the rekey and follows. W is waiting until a member admits it.
  mw.set(["A", "B", "C", "W"]);
  await mw.quiet(800);
  await mw.quiet(400);
  // D meets a lingering member and learns it was removed, by A.
  mw.set(["A", "B", "C", "W", "D"]);
  await mw.quiet(400);
  const name = (d) => d.name;
  for (const d of [B, Cd, W]) if (ekey(d.at) !== ekey(A.at) || d.at.n !== 1) mw.fail(`${name(d)} not in A's epoch (${JSON.stringify(d.decision)}, waiting ${d.waiting})`);
  // Left over only for records the new epoch never got (a removed device's post-cut creation, §13.1).
  for (const d of [A, B, Cd, W]) { d.open(); if (d.follow && d.follow.todo.some((e) => C("replica.record", { h: d.h, id: e.id }))) mw.fail(`${name(d)}: replay left over (${d.follow.todo.length})`); }
  const dig = (d) => C("replica.info", { h: d.h }).digest;
  for (const d of [B, Cd, W]) if (dig(d) !== dig(A)) mw.fail(`${name(d)} differs from A`);
  // Nothing D wrote after the cut.
  for (const d of [A, B, Cd, W]) {
    for (const id of C("replica.ids", { h: d.h })) {
      const r = C("replica.record", { h: d.h, id });
      for (const x of r.vers) if (x.v.includes("X!")) mw.fail(`${name(d)}: D's post-cut write in ${id}`);
    }
    if (C("replica.record", { h: d.h, id: dNew })) mw.fail(`${name(d)}: D's new item`);
  }
  // C's own edits survive (the log replayed them onto the base).
  for (const id of cEdits) {
    const doc = A.doc(id);
    if (!doc) continue; // a delete by another device wins
    const mine = Cd.log.filter((e) => e.id === id && e.op === "set");
    for (const e of mine) if (!doc._h || !(doc._h[e.field] >= e.stamp)) mw.fail(`C's edit of ${id} ${e.field} lost`);
  }
  if (!C("replica.record", { h: A.h, id: "iw" + seed })) mw.fail("W's own item is not in the new epoch");
  if (!D.removed || D.removed.outvoted || JSON.stringify(D.removed.by) !== JSON.stringify([A.id])) mw.fail(`D not told it was removed by A (${JSON.stringify(D.decision)})`);
  if (D.at.n !== 0) mw.fail("D moved");
  for (const d of mw.devs) { for (const k of [...d.rooms.keys()]) d.leave(k); C("obj.free", { h: d.h }); }
  return mw;
}

async function memberSim() {
  if (!MSEEDS) return 0;
  const t0 = Date.now();
  let bad = 0;
  const tot = { follows: 0, admits: 0, replayed: 0, mergedEdits: 0, pendingCounted: 0 };
  for (let s = 1; s <= MSEEDS; s++) {
    let mw;
    try { mw = await memberRun(s); } catch (e) { bad++; console.log(`  FAIL member seed ${s}: ${e.stack || e}`); continue; }
    for (const k in tot) tot[k] += mw.stats[k] || 0;
    if (mw.fails.length) { bad++; console.log(`  FAIL member seed ${s}: ${mw.fails.join(" | ")}`); }
    else if (TRACE) console.log(`  ok member seed ${s}`);
  }
  console.log(`membership: ${MSEEDS - bad}/${MSEEDS} seeds (removal, a follower online, a removed device writing and forwarding, a waiting device admitted, lingering rooms; ${tot.follows} follows, ${tot.admits} admissions, ${tot.replayed} replayed writes, ${tot.mergedEdits} edits of merged entries, ${tot.pendingCounted} times waiting log entries counted as local writes) in ${((Date.now() - t0) / 1000).toFixed(1)} s`);
  if (MSEEDS >= 10 && !(tot.admits && tot.replayed && tot.mergedEdits && tot.pendingCounted)) { console.log("  FAIL: admissions, replays, merged-entry edits and pending-entry counts did not all happen"); bad++; }
  return bad;
}

const t0 = Date.now();
let fails = 0, quiet = 0, refused = 0, journaled = 0, chunks = 0, rotations = 0;
const hz = { corruptArrivals: 0, corruptAtRest: 0, checks: 0, verifiedHaves: 0, unverifiedHaves: 0, evictions: 0, fileFulls: 0, fileRefusals: 0, recordsWhileFull: 0 };
const replayCmd = (s) => `node web/tests/sync_sim.mjs --seed0 ${s} --seeds 1 --steps ${STEPS}${SALT ? " --salt " + SALT : ""}${MIX ? " --mix " + MIX : ""} --member-seeds 0 --trace`;
const fingerprint = (w) => `${w.fp.toString(16)}/${w.sent}`;
for (let s = SEED0; s < SEED0 + SEEDS; s++) {
  const { w, quietMs, stats } = await run(s);
  quiet = Math.max(quiet, quietMs);
  for (const c of stats) { refused += c.refused; journaled += c.journaled; chunks += c.sentChunks; }
  for (const k in hz) hz[k] += w.stats[k];
  rotations += w.devs.reduce((n, d) => n + d.journal.filter((u) => u.t === "rotate").length, 0);
  if (TWICE) {
    const again = (await run(s)).w;
    if (fingerprint(again) !== fingerprint(w)) w.fail(`not deterministic: fingerprint ${fingerprint(w)} then ${fingerprint(again)}`);
  }
  if (w.fails.length) { fails++; console.log(`  FAIL seed ${s}: ${w.fails.join(" | ")}\n    fingerprint ${fingerprint(w)}; replay: ${replayCmd(s)}`); }
  else if (TRACE) console.log(`  ok seed ${s} (${w.devs.length} devices, ${w.made.length} items, quiet ${quietMs} ms, fingerprint ${fingerprint(w)})`);
}
const secs = ((Date.now() - t0) / 1000).toFixed(1);
console.log(`${SEEDS - fails}/${SEEDS} seeds converged (${STEPS} steps each; longest quiet phase ${(quiet / 1000).toFixed(1)} s simulated; ${journaled} units journaled, ${chunks} chunks sent, ${refused} refused, ${rotations} rotations) in ${secs} s`);
console.log(`  files: ${hz.corruptArrivals} damaged on arrival, ${hz.corruptAtRest} at rest, ${hz.checks} checks of held files, ${hz.verifiedHaves} verified / ${hz.unverifiedHaves} unverified acknowledgments, ${hz.evictions} evictions; ${hz.fileFulls} periods without room for files (${hz.fileRefusals} writes refused, ${hz.recordsWhileFull} deltas / full reconciles journaled meanwhile)`);
if (SEEDS >= 20 && !(hz.corruptArrivals && hz.corruptAtRest && hz.checks && hz.verifiedHaves && hz.unverifiedHaves && hz.evictions)) { console.log("  FAIL: the damage and eviction cases did not all happen"); fails++; }
if (SEEDS >= 20 && !(hz.fileFulls && hz.fileRefusals && hz.recordsWhileFull)) { console.log("  FAIL: files without room: no refused write, or no records received meanwhile"); fails++; }
fails += await memberSim();
process.exit(fails ? 1 : 0);
