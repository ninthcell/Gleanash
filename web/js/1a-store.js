"use strict";
// The browser's local store: one
// library per site, sealed data only, in IndexedDB (records) and OPFS
// (files; IndexedDB when OPFS cannot write), with the core's Replica
// (core.wasm) in memory. No DOM; uses HCore and Web Locks / BroadcastChannel
// when present.
//
// IndexedDB "gleanash-p2p":
//   meta       "lib" {lib, created, format}, "keys" {bundle, dk, room, psk, inst}
//              (CryptoKeys stored as such, non-extractable), "relay", "settings",
//              "sync" (the sync engine's SyncState JSON: archive vector, acknowledged originals)
//   meta       also "member" (identity CryptoKeys, chain, documents, intents,
//              a follow in progress: web/js/1e-member.js)
//   meta       "frozen:<epoch id>": the replica frozen in an epoch left, the
//              text of `replica.freeze`, byte for byte the desktop's frozen/<id>.json
//   snap       "s" {seq, text, gen, epoch, cuts, fps, log}: core Snapshot (JSON text)
//              covering journal ≤ seq; the key epoch, cuts and path fingerprints (G4) of the replica
//              (§13, not in the core snapshot: set after every open); the
//              own-edit log (compacted) up to seq; gen: changes when the
//              replica is started afresh (following a rekey)
//   journal    autoIncrement seq → unit: {t:"local", dev, n, ops, log?} | {t:"delta", d}
//              | {t:"full", l, f} | {t:"rotate", dev} | {t:"epoch", e, cuts, fps?, dev}
//              (a local unit carries its own-edit log entries: an entry is on
//              disk iff its commit is; an epoch unit moves the replica into a
//              key epoch and continues under a new id of it, in one unit)
//   blobs      {k:"<id>/<thumb|original|board>", id, kind, size, where:"opfs"|"idb"|"part", total, got, used, dead}
//              ("board": a mood board's card picture drawn here: counted with the previews, never given to the sync engine)
//              ("part": a download in progress, resumable at `got`)
//   chunks     [k, offset] → bytes (IndexedDB file data, and partial incoming files)
//   localonly  item id → {at}: originals added here that no archive device has confirmed
//
// Atomicity: a local commit is applied to the in-memory replica (the core
// issues its dots), then journaled as ONE unit in ONE readwrite transaction
// with durability "strict"; only after that transaction completes is the
// core's durable mark raised (until then nothing exposes the new dots,
// §2.5). The dot counter is not stored separately: it is whatever replaying
// the units gives, so a commit and its dot allocation persist together or
// not at all. A transaction that fails without the page dying reloads the
// replica from disk (state = exactly before). Opening = snapshot + replay of
// the later units (the same core calls), checked unit by unit (a local unit
// must continue the counter exactly) and by the snapshot's digest. Compaction
// writes the snapshot and deletes the units it covers in one transaction.
//
// Several tabs: every write runs under the Web Lock "gleanash-store" after
// catching up with units other tabs journaled (so each tab's replica is the
// journal's state before it writes: no dot can be issued twice), and is
// announced on the BroadcastChannel "gleanash-store" so the other tabs
// follow at once. One tab holds the lock "gleanash-leader" for as long as
// it lives: it does housekeeping (compaction, file eviction, deferred
// deletion) and runs the peer connections (web/js/1d-syncapp.js). A browser
// without Web Locks gets one tab only: a later tab is refused (claimTab).
//
// Two modes: "persistent" (the default) is all of the
// above. "memory" (a public PC) keeps the same stores in an IndexedDB in
// memory (web/js/1a-memdb.js) and the files in its "chunks" (never OPFS): it
// calls no storage of the browser, shares no lock or channel with other tabs
// (the one tab is the leader), and is made anew by create() and opened once.
//
// Events to the page (store.on): "remote" (units of other tabs applied
// here), "committed" (a local commit of this tab), "synced" (the sync engine
// journaled what it applied), "rotated", "blob" {id, kind, len|null} (a
// file stored or removed by this tab), "leader", "wipe".
const HStore = (() => {
  const DB = "gleanash-p2p";
  const COMPACT_UNITS = 300;
  const GRACE_MS = 30 * 24 * 3600 * 1000;
  /**
   * After an open, housekeeping deletes no file of a dead item until the sync caught up with another device
   * (`Store.caughtUp`) or this long has passed: the grace runs from when a delete was first seen here, so a
   * device that was off for longer would otherwise delete the files of an item another device brought back meanwhile,
   * before the sync brings that edit. As the desktop store's `sweep_hold`.
   */
  const SWEEP_HOLD_MS = 3600 * 1000;
  const ROOM = 64 * 1024 * 1024; // free space below the quota that lifts `full`
  const DEFAULTS = { thumbBudget: 500 * 1024 * 1024, originalBudget: 1024 * 1024 * 1024 };
  // Budgets follow the quota, downwards only: of the room the cache could have (the quota less what
  // everything else uses) previews may take 15 % and originals 25 %.
  const THUMB_SHARE = 0.15, ORIGINAL_SHARE = 0.25;
  /** `settings` cut to the quota. `e`: navigator.storage.estimate(); `cached`: bytes of previews and originals held now. */
  function fitBudgets(settings, e, cached) {
    if (!e || !e.quota) return settings;
    const room = Math.max(0, e.quota - (e.usage || 0) + cached);
    return {
      ...settings,
      thumbBudget: Math.min(settings.thumbBudget, Math.floor(room * THUMB_SHARE)),
      originalBudget: Math.min(settings.originalBudget, Math.floor(room * ORIGINAL_SHARE)),
    };
  }
  const LOCK = "gleanash-store", LEADER = "gleanash-leader";
  const FROZEN = "frozen:"; // meta keys of frozen replicas, before the epoch id
  const SCHEMA = { meta: {}, snap: {}, journal: { autoIncrement: true }, blobs: { keyPath: "k" }, chunks: {}, localonly: {} };
  const STORES = Object.keys(SCHEMA);
  const now = () => Date.now();
  const KEPT_MAX = 20000, KEPT_BYTES = 64 * 1024 * 1024; // "recently deleted" caps (as store/src/kept.rs)
  /** Out of space: IndexedDB's QuotaExceededError (also as an abort's cause), OPFS's. */
  const isQuota = (e) => !!e && (e.name === "QuotaExceededError" || /quota|space|disk is full/i.test(String(e.message || "")) || (e.inner && isQuota(e.inner)));
  const quotaError = (e) => { const x = new Error(e && e.message ? e.message : "QuotaExceededError"); x.code = "Full"; x.name = "QuotaExceededError"; x.inner = e; return x; };
  const tabId = HCrypto.newId();
  /** A replica id of key epoch n with fingerprint fp (§13, G4: `<base>0<n>_<fp>`; the random ids never contain 0 or _; core `epoch_device_id`). */
  const epochDevice = (base, n, fp) => (n > 0 ? (fp ? `${base}0${n}_${fp}` : `${base}0${n}`) : base);

  const req = (r) => new Promise((res, rej) => { r.onsuccess = () => res(r.result); r.onerror = () => rej(r.error); });
  const done = (tx) => new Promise((res, rej) => {
    tx.oncomplete = () => res();
    tx.onerror = () => rej(tx.error || new Error("transaction failed"));
    tx.onabort = () => rej(tx.error || new Error("transaction aborted"));
  });
  const STRICT = { durability: "strict" };
  const PIECE = 64 * 1024; // the largest piece of a download (net.js MAX_BLOB): `Blobs.checkParts`
  const CHUNK = 1 << 20; // the largest record of a whole file in "chunks": a range read looks this far back (`chunkSource`)

  function openDb() {
    return new Promise((res, rej) => {
      const r = indexedDB.open(DB, 1);
      r.onupgradeneeded = () => { for (const [name, o] of Object.entries(SCHEMA)) r.result.createObjectStore(name, o); };
      r.onsuccess = () => { r.result.onversionchange = () => r.result.close(); res(r.result); }; // another tab deletes the library
      r.onerror = () => rej(r.error);
      r.onblocked = () => rej(new Error("the store is being deleted in another tab"));
    });
  }
  async function getMeta(db, key) {
    const tx = db.transaction("meta", "readonly");
    return req(tx.objectStore("meta").get(key));
  }

  // ---------------------------------------------------------------- cross-tab mutex
  const hasLocks = () => !!(globalThis.navigator && navigator.locks && navigator.locks.request);
  /** A mutex inside this page: each `fn` after the one before. */
  function chain() {
    let last = Promise.resolve();
    return (fn) => {
      const run = last.then(fn, fn);
      last = run.catch(() => {});
      return run;
    };
  }
  // Without Web Locks only one tab may have the store open (claimTab).
  const localExclusive = chain();
  function exclusive(fn) {
    return hasLocks() ? navigator.locks.request(LOCK, { mode: "exclusive" }, fn) : localExclusive(fn);
  }

  // ---------------------------------------------------------------- one tab only, without Web Locks
  // Web Locks keep tabs from writing at the same time; every current browser
  // has them. In one that lacks them two tabs could each issue the same dot
  // (a permanent divergence), so there the first tab owns the store and a
  // later tab is refused (open() throws OtherTab: "already open in another
  // tab"). A new tab asks "anyone here?" on the BroadcastChannel and through
  // `storage` events; the owner answers from its event handlers (no timers,
  // so a tab in the background answers too). Tabs opening at the same moment
  // compare their claims (time, tab id): the earlier one wins.
  const GUARD = "gleanash-tab", WHO = "gleanash-tab-who", HERE = "gleanash-tab-here";
  const CLAIM_MS = 700;
  let owner = null; // Promise<boolean> once asked
  function claimTab() {
    if (hasLocks()) return Promise.resolve(true);
    if (owner) return owner;
    owner = new Promise((resolve) => {
      const claim = [Date.now(), tabId];
      const earlier = (a, b) => !!a && (a[0] < b[0] || (a[0] === b[0] && a[1] < b[1]));
      let bc = null, lost = false, won = false;
      const answer = (to) => {
        try { if (bc) bc.postMessage({ t: "here", to, tab: tabId }); } catch (_) { /* closed */ }
        try { localStorage.setItem(HERE, JSON.stringify({ to, tab: tabId, n: Math.random() })); } catch (_) { /* no storage */ }
      };
      const onWho = (m) => {
        if (!m || m.tab === tabId) return;
        if (won || earlier(claim, m.claim)) answer(m.tab); // the store is mine, or my claim is earlier
        else lost = true; // theirs is earlier
      };
      const onHere = (m) => { if (m && m.to === tabId && m.tab !== tabId && !won) lost = true; };
      const onStorage = (e) => {
        try {
          if (e.key === WHO && e.newValue) onWho(JSON.parse(e.newValue));
          else if (e.key === HERE && e.newValue) onHere(JSON.parse(e.newValue));
        } catch (_) { /* not ours */ }
      };
      try {
        bc = new BroadcastChannel(GUARD);
        bc.onmessage = (e) => { const m = e.data || {}; if (m.t === "who") onWho(m); else if (m.t === "here") onHere(m); };
      } catch (_) { bc = null; }
      try { addEventListener("storage", onStorage); } catch (_) { /* no window */ }
      try { if (bc) bc.postMessage({ t: "who", tab: tabId, claim }); } catch (_) { /* closed */ }
      try { localStorage.setItem(WHO, JSON.stringify({ tab: tabId, claim, n: Math.random() })); } catch (_) { /* no storage */ }
      setTimeout(() => {
        if (lost) {
          try { if (bc) bc.close(); } catch (_) { /* closed */ }
          try { removeEventListener("storage", onStorage); } catch (_) { /* no window */ }
          return resolve(false);
        }
        won = true; // and keep answering later tabs
        // Back from the back-forward cache another tab may own the store now: start over.
        try { addEventListener("pageshow", (e) => { if (e.persisted) location.reload(); }); } catch (_) { /* no window */ }
        resolve(true);
      }, CLAIM_MS);
    });
    return owner;
  }
  function otherTab() {
    const ko = "이 스크랩북은 다른 탭에서 이미 열려 있습니다. 이 브라우저에서는 한 탭에서만 쓸 수 있습니다. 그 탭을 쓰거나, 닫은 뒤 다시 시도하세요.";
    const e = new Error(typeof t === "function" ? t(ko) : "the library is already open in another tab");
    e.code = "OtherTab";
    return e;
  }

  // ---------------------------------------------------------------- the mode (create, open, exists, wipe take it)
  let fresh = null; // the database create() made in memory and open() has not taken yet
  /** An unknown mode is refused: a misspelled "memory" must not end up on disk. */
  function isMemory(mode = "persistent") {
    if (mode !== "persistent" && mode !== "memory") throw new Error("unknown store mode: " + mode);
    return mode === "memory";
  }

  /** Is there a library on this device? ("memory": one created and not opened yet.) */
  async function exists({ mode } = {}) {
    if (isMemory(mode)) return !!fresh;
    const db = await openDb();
    try { return !!(await getMeta(db, "lib")); } finally { db.close(); }
  }

  /**
   * Make the store of a new or joined library: device id, empty replica, keys. Then open() it with the same `mode`.
   * "memory": always a new empty database, in place of one not opened yet.
   */
  async function create({ lib, keys, relay, extra, epoch = 0, cuts = {}, fps = {}, mode }) {
    const memory = isMemory(mode);
    if (!memory && !(await claimTab())) throw otherTab();
    const device = epochDevice(HCrypto.newId(), epoch, fps[epoch]);
    const { h } = HCore.call("replica.new", { lib, device });
    const text = HCore.callText("replica.snapshot", JSON.stringify({ h }));
    HCore.call("obj.free", { h });
    const db = memory ? HMemDb.open(SCHEMA) : await openDb();
    try {
      if (await getMeta(db, "lib")) throw new Error("a library already exists here");
      const tx = db.transaction(STORES, "readwrite", STRICT);
      for (const s of STORES) tx.objectStore(s).clear();
      tx.objectStore("meta").put({ lib, created: now(), format: 1 }, "lib");
      tx.objectStore("meta").put(keys, "keys");
      if (relay) tx.objectStore("meta").put(relay, "relay");
      tx.objectStore("snap").put({ seq: 0, text, gen: HCrypto.newId(), epoch, cuts, fps }, "s");
      for (const [k, v] of Object.entries(extra || {})) tx.objectStore("meta").put(v, k);
      await done(tx);
    } finally { if (!memory) db.close(); }
    if (memory) { if (fresh) fresh.close(); fresh = db; }
  }

  /** The store of the library, or null when there is none. "memory": the one create() made, once. */
  async function open({ mode } = {}) {
    if (isMemory(mode)) {
      const db = fresh;
      fresh = null; // taken before anything is awaited: never two stores over one database
      return db ? openStore(db, "memory") : null;
    }
    if (!(await claimTab())) throw otherTab(); // not opened at all, so nothing is written
    return openStore(await openDb(), "persistent");
  }
  async function openStore(db, mode) {
    const lib = await getMeta(db, "lib");
    if (!lib) { db.close(); return null; }
    const s = new Store(db, lib.lib, mode);
    await s.load();
    await s.blobs.init();
    s.listen();
    return s;
  }

  /**
   * Delete everything of this site's library (logout). Throws when anything of it may be left.
   * "memory": only a database not opened yet (an open store's goes with close()); the disk and other tabs are not touched.
   */
  async function wipe({ mode } = {}) {
    if (isMemory(mode)) { if (fresh) fresh.close(); fresh = null; return; }
    try { new BroadcastChannel(LOCK).postMessage({ t: "wipe", tab: tabId }); } catch (_) { /* no channel */ }
    await deleteDb();
    const root = await opfsRoot();
    if (root) for (const name of await ourFiles(root)) await root.removeEntry(name, { recursive: true });
    // Look again instead of trusting the calls above.
    if (await holdsLibrary()) throw new Error(`IndexedDB ${DB} is still there`);
    const left = root ? await ourFiles(root) : [];
    if (left.length) throw new Error(`OPFS still has ${left.join(", ")}`);
  }

  const WIPE_WAIT = 5000;
  let deleting = null; // the pending deleteDatabase: it cannot be cancelled, so a retry waits for the same one
  /**
   * `blocked` is not success: the delete happens only once every connection is closed (the other tabs were told to
   * reload above), so wait for `success`, and give up after WIPE_WAIT with the request still queued.
   */
  function deleteDb() {
    if (!deleting) {
      deleting = new Promise((res, rej) => { const r = indexedDB.deleteDatabase(DB); r.onsuccess = () => res(); r.onerror = () => rej(r.error); });
      deleting.catch(() => {}).then(() => { deleting = null; });
    }
    let timer;
    const late = new Promise((_, rej) => { timer = setTimeout(() => rej(new Error(`IndexedDB ${DB} is still open elsewhere`)), WIPE_WAIT); });
    return Promise.race([deleting, late]).finally(() => clearTimeout(timer));
  }
  /**
   * Is data of a library still in the database? Another tab, reloading after "wipe", may have opened a new empty
   * one under the same name by now: that one holds nothing.
   */
  async function holdsLibrary() {
    if (!indexedDB.databases || !(await indexedDB.databases()).some((d) => d.name === DB)) return false;
    const db = await openDb();
    try { return (await req(db.transaction("meta", "readonly").objectStore("meta").count())) > 0; } finally { db.close(); }
  }

  let opfsWorked = false; // getDirectory() has answered in this page: a later failure is not "no OPFS here"
  /** OPFS's root, or null in a browser that has none (no API, or it refuses, as private windows of some do). */
  async function opfsRoot() {
    if (!(globalThis.navigator && navigator.storage && navigator.storage.getDirectory)) return null;
    try {
      const root = await navigator.storage.getDirectory();
      opfsWorked = true;
      return root;
    } catch (e) {
      if (opfsWorked) throw e;
      return null;
    }
  }
  /** The names first, then the removals: a directory is not changed while it is listed. */
  async function ourFiles(root) {
    const names = [];
    for await (const name of root.keys()) if (name.startsWith("gleanash-")) names.push(name);
    return names;
  }

  class Store {
    constructor(db, lib, mode = "persistent") {
      this.db = db;
      this.lib = lib;
      this.mode = mode;
      this.lock = mode === "memory" ? chain() : exclusive; // the single writer: of this store, or of all tabs
      this.h = 0;
      this.seq = 0;
      this.units = 0; // journal units since the snapshot
      this.epoch = 0; // key epoch of the replica
      this.cuts = {};
      this.fps = {}; // fingerprints of the epochs of the path (G4; {} in a store from before them)
      this.log = []; // own-edit log, as journaled (compacted at snapshots)
      this.kept = new Map(); // "recently deleted": id → {id, kind, vers, at}
      // Out of space: {what, at, need} of the last failed write, kept apart for the records
      // (journal, snapshot: receiving stops) and for the files (original, preview, download: only files are not
      // requested).
      this.recFull = null;
      this.fileFull = null;
      this.gen = "";
      this.blobs = new Blobs(this);
      this.listeners = new Set();
      this.leader = false;
      this.openedAt = performance.now();
      this.caughtUp = false; // set by the sync (its status `caught_up`): SWEEP_HOLD_MS
    }

    /** May housekeeping delete the files of items dead past the grace now (SWEEP_HOLD_MS)? */
    sweepReleased() { return this.caughtUp || performance.now() - this.openedAt >= SWEEP_HOLD_MS; }

    // ---------------- loading
    async load() {
      const tx = this.db.transaction(["snap", "journal"], "readonly");
      const snap = await req(tx.objectStore("snap").get("s"));
      const range = IDBKeyRange.lowerBound(snap.seq, true);
      const [units, keys] = await Promise.all([req(tx.objectStore("journal").getAll(range)), req(tx.objectStore("journal").getAllKeys(range))]);
      if (this.h) HCore.call("obj.free", { h: this.h });
      this.h = 0;
      const { h } = JSON.parse(HCore.callText("replica.restore", `{"snapshot":${snap.text}}`));
      this.h = h;
      this.seq = snap.seq;
      this.gen = snap.gen || "";
      this.log = (snap.log || []).slice();
      this.kept = new Map((snap.kept || []).map((e) => [e.id, e]));
      HCore.call("replica.track_deaths", { h: this.h, on: true });
      this.setEpochMem(snap.epoch || 0, snap.cuts || {}, snap.fps || {});
      const t0 = now();
      for (let i = 0; i < units.length; i++) { this.replay(units[i]); this.capture(units[i].at || t0); this.seq = keys[i]; }
      this.pruneKept(t0);
      HCore.call("replica.drop_inadmissible_tombs", { h: this.h }); // G1: legacy forged-tag tombs
      this.units = units.length;
      HCore.call("replica.set_gated", { h: this.h, on: true }); // everything read from disk is durable
      this.device = this.info().device;
    }
    /** Re-run one journaled unit (the same core call as when it was made). */
    replay(u) {
      const h = this.h;
      if (u.t === "local") {
        const r = HCore.call("replica.commit", { h, ops: u.ops });
        if (r.before !== u.n || r.device !== u.dev) throw new Error(`store damaged: unit ${u.dev}:${u.n} replayed at ${r.device}:${r.before}`);
        HCore.call("replica.mark_durable", { h, n: r.counter });
        if (u.log) for (const e of u.log) this.log.push(e);
      } else if (u.t === "epoch") {
        this.setEpochMem(u.e, u.cuts || {}, u.fps || {});
        HCore.call("replica.rotate", { h, device: u.dev });
      // Applied once already, after the epoch guard of that time: not screened again
      // (a unit from before G1 may hold a tomb today's guard refuses; load drops those).
      } else if (u.t === "delta") HCore.call("replica.apply_delta", { h, delta: u.d, replay: true });
      else if (u.t === "full") HCore.call("replica.apply_full", { h, listing: u.l, fetched: u.f, replay: true });
      else if (u.t === "restore") HCore.call("replica.restore_lost", { h, listing: u.l, fetched: u.f, replay: true });
      else if (u.t === "rotate") HCore.call("replica.rotate", { h, device: u.dev });
      else if (u.t === "forget") for (const id of u.ids || []) this.kept.delete(id);
      else throw new Error("store damaged: unknown unit " + u.t);
    }

    // ---------------- recently deleted
    /**
     * Records the last change killed go to the keep-list with the change's time (`at`, journaled
     * with the unit: a replay rebuilds the same list). Items and folders only; caps as the desktop.
     */
    capture(at) {
      const d = HCore.call("replica.take_deaths", { h: this.h });
      for (const r of d) { if (r.vers && r.vers.length) { this.kept.delete(r.id); this.kept.set(r.id, { id: r.id, kind: r.kind, vers: r.vers, at }); } }
      if (d.length) this.capKept();
    }
    capKept() {
      const bytes = () => { let n = 0; for (const e of this.kept.values()) for (const v of e.vers) n += (v.v || "").length + 64; return n; };
      if (this.kept.size <= KEPT_MAX && bytes() <= KEPT_BYTES) return;
      const old = [...this.kept.values()].sort((a, b) => a.at - b.at);
      let b = bytes();
      for (const e of old) {
        if (this.kept.size <= KEPT_MAX && b <= KEPT_BYTES) break;
        this.kept.delete(e.id);
        for (const v of e.vers) b -= (v.v || "").length + 64;
      }
    }
    /** Drop entries past the grace period, and (at snapshots) those whose record is alive again. */
    pruneKept(t, alive = null) {
      for (const [id, e] of this.kept) if (t - e.at >= GRACE_MS || (alive && alive(id))) this.kept.delete(id);
    }
    isLive(id) { const r = HCore.call("replica.record", { h: this.h, id }); return !!(r && r.vers && r.vers.length); }
    /** Kept here, within 30 days, still dead; newest first. */
    recentlyDeleted(t = now()) {
      return [...this.kept.values()].filter((e) => t - e.at < GRACE_MS && !this.isLive(e.id)).sort((a, b) => b.at - a.at);
    }
    /** "Delete now" (this device only), journaled (inside write()). */
    async forgetDeleted(ids) {
      const have = ids.filter((id) => this.kept.has(id));
      if (!have.length) return 0;
      await this.persist({ t: "forget", ids: have, at: now() });
      for (const id of have) this.kept.delete(id);
      this.announce();
      return have.length;
    }
    info() { return HCore.call("replica.info", { h: this.h }); }
    /** The replica's key epoch in memory (after every open and every epoch unit). */
    setEpochMem(e, cuts, fps) {
      this.epoch = e;
      this.cuts = cuts || {};
      this.fps = fps || {};
      HCore.call("replica.set_epoch", { h: this.h, epoch: e, cuts: this.cuts, fps: this.fps });
    }
    /** A fresh replica id of this store's key epoch. */
    newDeviceId() { return epochDevice(HCrypto.newId(), this.epoch, this.fps[this.epoch]); }
    /** Past epoch 0 without fingerprints: a store from before G4, to be upgraded (web/js/1e-member.js). */
    needsFps() { return this.epoch > 0 && !Object.keys(this.fps).length; }
    /** The own-edit log, compacted (one entry per field I touched). */
    ownLog() { return HCore.call("carry.compact", { log: this.log }); }
    meta(key) { return getMeta(this.db, key); }
    async setMeta(key, value) {
      const tx = this.db.transaction("meta", "readwrite", STRICT);
      tx.objectStore("meta").put(value, key);
      await done(tx);
    }

    // ---------------- other tabs
    listen() {
      if (this.mode === "memory") { this.leader = true; return; } // no other tab has this database: nothing to share
      try {
        this.bc = new BroadcastChannel(LOCK);
        this.bc.onmessage = (e) => {
          const m = e.data || {};
          if (m.tab === tabId) return;
          if (m.t === "changed") this.follow();
          else if (m.t === "wipe") for (const f of this.listeners) f({ t: "wipe" });
        };
      } catch (_) { /* single tab only */ }
      if (hasLocks()) {
        const ac = new AbortController();
        this.releaseLeader = () => ac.abort();
        navigator.locks.request(LEADER, { signal: ac.signal }, () => {
          if (this.closed) return null;
          this.leader = true;
          for (const f of this.listeners) f({ t: "leader" });
          // Held while this store is open (the tab lives); released by close().
          return new Promise((res) => { this.releaseLeader = res; });
        }).catch(() => {});
      } else this.leader = true; // the only tab (claimTab)
    }
    on(f) { this.listeners.add(f); return () => this.listeners.delete(f); }
    /** Another tab journaled something: catch up and tell the page. */
    follow() {
      clearTimeout(this.followTimer);
      this.followTimer = setTimeout(async () => {
        try { await this.lock(() => this.catchUp()); } catch (e) { console.error(e); }
      }, 30);
    }
    emit(e) { for (const f of this.listeners) { try { f(e); } catch (err) { console.error(err); } } }
    announce() { try { this.bc && this.bc.postMessage({ t: "changed", tab: tabId, seq: this.seq }); } catch (_) { /* closed */ } }

    /** Apply units journaled by other tabs since `seq` (inside the lock); tells the page ("remote") when there were any. */
    async catchUp() {
      const tx = this.db.transaction(["snap", "journal"], "readonly");
      const snap = await req(tx.objectStore("snap").get("s"));
      if (!snap) throw new Error("the library was removed");
      // A compaction by another tab, or a fresh replica (a follow, §13.4): read it all again.
      if (snap.seq > this.seq || (snap.gen || "") !== this.gen) {
        const dev = this.device;
        await this.load();
        if (this.device !== dev) this.emit({ t: "rotated", device: this.device });
        this.emit({ t: "remote" });
        return;
      }
      const range = IDBKeyRange.lowerBound(this.seq, true);
      const [units, keys] = await Promise.all([req(tx.objectStore("journal").getAll(range)), req(tx.objectStore("journal").getAllKeys(range))]);
      for (let i = 0; i < units.length; i++) { this.replay(units[i]); this.capture(units[i].at || now()); this.seq = keys[i]; this.units++; }
      if (units.length) { this.device = this.info().device; this.emit({ t: "remote" }); }
    }

    /** Run `fn` as the only writer of the library (all tabs), up to date with the journal. */
    write(fn) {
      return this.lock(async () => { await this.catchUp(); return fn(); });
    }

    /** One unit; `local`: ids marked only-here in the same transaction (A4). */
    async append(unit, local) {
      const tx = this.db.transaction(local && local.length ? ["journal", "localonly"] : "journal", "readwrite", STRICT);
      const key = req(tx.objectStore("journal").add(unit));
      if (local) for (const id of local) tx.objectStore("localonly").put({ at: now() }, id);
      await done(tx);
      this.seq = await key;
      this.units++;
    }

    /**
     * Journal a change already applied in memory; on failure go back to the disk's state. Out of
     * space (QuotaExceededError): remembered in `full` and reported once ("space"); a later
     * successful write clears it.
     */
    async persist(unit, local) {
      if (unit.at == null) unit.at = now();
      try { await this.append(unit, local); } catch (e) {
        await this.load();
        if (isQuota(e)) this.setFull("journal");
        throw isQuota(e) ? quotaError(e) : e;
      }
      if (this.recFull) this.clearFull(true);
    }
    /** Out of space on either side (the clean-up and the periodic check serve both): the records' failure, else the files'. */
    get full() { return this.recFull || this.fileFull; }
    /**
     * Out of space ("what" failed, `need` bytes if known) or not (null: both sides clear); tells the page on a change
     * ({t: "space", full: the records' state, files: the files'}). The records' failures are `journal` and `snapshot`;
     * any other `what` is a file.
     */
    setFull(what, need) {
      const before = [this.recFull, this.fileFull];
      const mk = (prev) => ({ what, at: now(), need: need || (prev && prev.need) || 0 });
      if (!what) { this.recFull = null; this.fileFull = null; }
      else if (what === "journal" || what === "snapshot") this.recFull = mk(this.recFull);
      else this.fileFull = mk(this.fileFull);
      this.spaceChanged(before);
    }
    /** A successful write clears its own side: `records` (a journal unit) or the files' (one at least as big as the failed one: it fits). */
    clearFull(records, size = Infinity) {
      const before = [this.recFull, this.fileFull];
      if (records) this.recFull = null;
      else if (this.fileFull && size >= (this.fileFull.need || 0)) this.fileFull = null;
      this.spaceChanged(before);
    }
    spaceChanged(before) {
      if (!!before[0] !== !!this.recFull || !!before[1] !== !!this.fileFull) this.emit({ t: "space", full: this.recFull, files: this.fileFull });
    }

    // ---------------- writing (call inside write())
    /**
     * One local commit: core ops [{t:"put", id, kind, v, k?} | {t:"delete", id}], with `expect` (id → base dots).
     * `local`: ids whose original is only here, marked in the same transaction as the commit (A4: a tab
     * killed in between can no longer leave such an original unprotected).
     */
    async commit(ops, expect, local, plains) {
      let r;
      for (;;) {
        try { r = HCore.call("replica.commit", plains ? { h: this.h, ops, expect: expect || {}, plains } : { h: this.h, ops, expect: expect || {} }); break; } catch (e) {
          if (e.code !== "NeedRotation") throw e;
          await this.rotate();
        }
      }
      // The own-edit log entries go in the commit's own unit: on disk iff it is.
      const unit = { t: "local", dev: r.device, n: r.before, ops, at: now() };
      if (r.log && r.log.length) unit.log = r.log;
      await this.persist(unit, local);
      this.capture(unit.at);
      if (unit.log) for (const e of unit.log) this.log.push(e);
      HCore.call("replica.mark_durable", { h: this.h, n: r.counter });
      await this.blobs.revive(ops.filter((o) => o.t === "put").map((o) => o.id));
      this.announce();
      if (this.units >= COMPACT_UNITS) await this.compact();
      this.emit({ t: "committed" });
      return r;
    }
    /**
     * What the sync engine already applied to the replica (inside write()):
     * delta / full / rotate units, journaled one transaction each, before
     * anything of it goes out (web/js/1c-sync.js). On failure the replica is
     * reloaded from disk and the error thrown.
     */
    async journalUnits(units) {
      let rotated = null;
      const at = now();
      for (const u of units) {
        u.at = at;
        await this.persist(u);
        if (u.t === "rotate") { this.device = u.dev; rotated = u.dev; }
        // What the checksum repair took back, with the time (a follow does not carry it past a checkpoint).
        if (u.t === "restore" && u.r && u.r.length) await this.noteRevived(u.r, at);
      }
      this.capture(at);
      // The engine's remote changes come here (not through applyDelta / applyFull): a checkpoint for carry.
      if (units.some((u) => u.t !== "rotate")) await this.noteSeen(this.info().v);
      await this.blobs.revive();
      this.announce();
      if (this.units >= COMPACT_UNITS) await this.compact();
      if (rotated) this.emit({ t: "rotated", device: rotated });
      this.emit({ t: "synced" });
    }
    /** A complete remote delta, journaled as one unit. */
    async applyDelta(d) {
      const before = this.info();
      const r = HCore.call("replica.apply_delta", { h: this.h, delta: d });
      const after = this.info();
      if (d.records.length || JSON.stringify(before.v) !== JSON.stringify(after.v) || JSON.stringify(before.h) !== JSON.stringify(after.h)) {
        const u = { t: "delta", d, at: now() };
        await this.persist(u);
        this.capture(u.at);
        await this.noteSeen(after.v);
      }
      this.announce();
      if (r.rotate) await this.rotate();
      return r;
    }
    async applyFull(listing, fetched) {
      const r = HCore.call("replica.apply_full", { h: this.h, listing, fetched });
      const u = { t: "full", l: listing, f: fetched, at: now() };
      await this.persist(u);
      this.capture(u.at);
      await this.noteSeen(this.info().v);
      this.announce();
      if (r.rotate) await this.rotate();
      return r;
    }
    /**
     * A checkpoint of the replica's vector `v` (read before the time is taken) after remote changes:
     * what a later follow may carry besides my own edits (core `carry::Seen`). Saved at most
     * every 10 s; a lost one only makes a follow carry less.
     */
    async noteSeen(v) {
      const t = now();
      this.seen = HCore.call("carry.seen_record", { seen: await this.seenList(), now: t, v });
      if (t - (this.seenSaved || 0) < 10000) return;
      this.seenSaved = t;
      try { await this.setMeta("seen", this.seen); } catch (_) { /* the next one saves it */ }
    }
    /**
     * Versions the checksum repair took back (`dots`) at time `t` (core `carry::Revived`): a checkpoint's
     * vector covers a dot whether it is held or not, so a follow must not carry what came back after the
     * checkpoint it goes by. Saved at once (rare, and a crash must not lose it); cleared with the replica.
     */
    async noteRevived(dots, t) {
      this.revived = HCore.call("carry.revived_note", { revived: await this.revivedLog(), now: t, dots });
      try { await this.setMeta("revived", this.revived); } catch (_) { /* the follow still has the copy in memory */ }
    }
    /** The log of {@link noteRevived}. */
    async revivedLog() {
      if (!this.revived) this.revived = (await this.meta("revived")) || { floor: 0, dots: [] };
      return this.revived;
    }
    /** The checkpoints of {@link noteSeen}. */
    async seenList() {
      if (!this.seen) this.seen = (await this.meta("seen")) || [];
      return this.seen;
    }
    /** A fresh device id (§2.6: a peer saw more of mine, or the id is taken in the room). */
    async rotate() {
      const dev = this.newDeviceId();
      HCore.call("replica.rotate", { h: this.h, device: dev });
      await this.persist({ t: "rotate", dev });
      this.device = dev;
      this.announce();
      this.emit({ t: "rotated", device: dev });
      return dev;
    }
    /** Snapshot + drop the units it covers, in one transaction (inside write()). */
    async compact() {
      const text = HCore.callText("replica.snapshot", JSON.stringify({ h: this.h }));
      const log = this.ownLog();
      this.pruneKept(now(), (id) => this.isLive(id));
      const kept = [...this.kept.values()];
      const tx = this.db.transaction(["snap", "journal"], "readwrite", STRICT);
      tx.objectStore("snap").put({ seq: this.seq, text, gen: this.gen, epoch: this.epoch, cuts: this.cuts, fps: this.fps, log, kept }, "s");
      tx.objectStore("journal").delete(IDBKeyRange.upperBound(this.seq));
      try { await done(tx); } catch (e) {
        // Nothing changed on disk (one transaction): the units stay; say why when it is space.
        if (isQuota(e)) { this.setFull("snapshot"); throw quotaError(e); }
        throw e;
      }
      this.units = 0;
      this.log = log;
    }

    // ---------------- key epochs (§13; call inside write())
    /**
     * Move the replica into key epoch `e` (the issuer of a rekey, §13.3) and continue under a new id of
     * that epoch: one unit, so a crash leaves either the old epoch and id or both new. `meta`: entries of
     * the meta store written in the same transaction (the key ring, the membership state).
     */
    async setEpoch(e, cuts, meta, fps) {
      const dev = epochDevice(HCrypto.newId(), e, (fps || {})[e]);
      const unit = { t: "epoch", e, cuts: cuts || {}, fps: fps || {}, dev };
      try {
        const tx = this.db.transaction(["journal", "meta"], "readwrite", STRICT);
        const key = req(tx.objectStore("journal").add(unit));
        for (const [k, v] of Object.entries(meta || {})) tx.objectStore("meta").put(v, k);
        await done(tx);
        this.seq = await key;
        this.units++;
      } catch (err) { await this.load(); throw err; }
      this.setEpochMem(e, unit.cuts, unit.fps);
      HCore.call("replica.rotate", { h: this.h, device: dev });
      this.device = dev;
      this.announce();
      this.emit({ t: "rotated", device: dev });
      return dev;
    }
    /**
     * Start the replica afresh in key epoch `epoch` (following a rekey, §13.4): a new empty replica under
     * a new id of that epoch, its cuts, the own-edit log `log` carried over; files (previews, originals,
     * partial downloads) and the local-only marks stay. Crash-safe: the new snapshot claims every unit so
     * far and replaces them in ONE transaction, together with `meta` (key ring, follow state).
     * `thaw`: the epoch id entered; a replica frozen for it comes back (under the new id) instead of an
     * empty one, and its meta entry goes in the same transaction. `meta` may be a function of what was
     * thawed: {was: the id it had, v: its vector}, or null.
     */
    async resetReplica({ epoch, cuts, fps, log, meta, thaw }) {
      const dev = epochDevice(HCrypto.newId(), epoch, (fps || {})[epoch]);
      const frozen = thaw ? await this.frozen(thaw) : null;
      let h = 0, thawed = null;
      if (frozen) {
        try {
          const r = HCore.call("replica.thaw", { frozen, device: dev });
          h = r.h;
          thawed = { was: r.was, v: r.v };
        } catch (e) { console.warn("store: the frozen replica does not read:", e); }
      }
      if (!thawed) h = HCore.call("replica.new", { lib: this.lib, device: dev }).h;
      const entries = typeof meta === "function" ? meta(thawed) : meta;
      const text = HCore.callText("replica.snapshot", JSON.stringify({ h }));
      HCore.call("obj.free", { h });
      const gen = HCrypto.newId();
      const tx = this.db.transaction(["snap", "journal", "meta"], "readwrite", STRICT);
      tx.objectStore("snap").put({ seq: this.seq, text, gen, epoch, cuts: cuts || {}, fps: fps || {}, log: log || [], kept: [...this.kept.values()] }, "s");
      tx.objectStore("journal").delete(IDBKeyRange.upperBound(this.seq));
      for (const [k, v] of Object.entries(entries || {})) tx.objectStore("meta").put(v, k);
      tx.objectStore("meta").delete("revived"); // the log is of the replica left
      if (thaw) tx.objectStore("meta").delete(FROZEN + thaw);
      await done(tx);
      this.revived = null;
      await this.load();
      this.units = 0;
      if (thawed) await this.blobs.revive(); // records alive again keep their files
      this.announce();
      this.emit({ t: "rotated", device: this.device });
      this.emit({ t: "synced" });
      return thawed;
    }

    // ---------------- replicas frozen in epochs left
    /** What to keep of the epoch left (inside write()): the frozen replica's text, or null when it does not hold the base. */
    freezeText() {
      const text = HCore.callText("replica.freeze", JSON.stringify({ h: this.h }));
      return text === "null" ? null : text;
    }
    frozenKey(id) { return FROZEN + id; }
    async frozen(id) { return (await this.meta(FROZEN + id)) || null; }
    async frozenIds() {
      const tx = this.db.transaction("meta", "readonly");
      const keys = await req(tx.objectStore("meta").getAllKeys(IDBKeyRange.bound(FROZEN, FROZEN + "\uffff")));
      return keys.map((k) => k.slice(FROZEN.length));
    }
    /** Delete every frozen replica whose epoch id is not in `keep`. */
    async keepFrozen(keep) {
      const gone = (await this.frozenIds()).filter((id) => !keep.has(id));
      if (!gone.length) return;
      const tx = this.db.transaction("meta", "readwrite", STRICT);
      for (const id of gone) tx.objectStore("meta").delete(FROZEN + id);
      await done(tx);
    }
    /** Several meta entries in one transaction. */
    async setMetas(entries) {
      const tx = this.db.transaction("meta", "readwrite", STRICT);
      for (const [k, v] of Object.entries(entries)) tx.objectStore("meta").put(v, k);
      await done(tx);
    }

    // ---------------- items only on this device
    async localOnly() {
      const tx = this.db.transaction("localonly", "readonly");
      return new Set(await req(tx.objectStore("localonly").getAllKeys()));
    }
    /** The same with the time each was added here (`at`, ms; 0 when unknown): the warning steps read the oldest. */
    async localOnlyAt() {
      const tx = this.db.transaction("localonly", "readonly");
      const os = tx.objectStore("localonly");
      const [keys, vals] = await Promise.all([req(os.getAllKeys()), req(os.getAll())]);
      return new Map(keys.map((k, i) => [k, (vals[i] && +vals[i].at) || 0]));
    }
    async addLocal(ids) {
      const tx = this.db.transaction("localonly", "readwrite", STRICT);
      for (const id of ids) tx.objectStore("localonly").put({ at: now() }, id);
      await done(tx);
    }
    /** An archive device confirmed these (the sync step calls this), or they were deleted. */
    async removeLocal(ids) {
      const tx = this.db.transaction("localonly", "readwrite", STRICT);
      for (const id of ids) tx.objectStore("localonly").delete(id);
      await done(tx);
    }

    async settings() { return { ...DEFAULTS, ...((await this.meta("settings")) || {}) }; }

    /**
     * The cache budgets housekeeping uses: `settings()` cut down to what the browser's quota leaves.
     * Never above the setting; without `estimate()`
     * the setting as it is.
     */
    async budgets() {
      const s = await this.settings();
      if (this.mode === "memory") return s; // the browser's disk quota says nothing about memory
      let e = null;
      try { e = navigator.storage && navigator.storage.estimate ? await navigator.storage.estimate() : null; } catch (_) { /* unknown */ }
      if (!e || !e.quota) return s;
      const u = await this.blobs.usage();
      return fitBudgets(s, e, u.thumb + u.original);
    }

    /**
     * Out of space and the browser now reports room (≥ 64 MB below the quota): clear it so receiving
     * resumes. Called now and then while full.
     */
    async checkSpace() {
      if (!this.full) return true;
      try {
        const e = navigator.storage && navigator.storage.estimate ? await navigator.storage.estimate() : null;
        // The files' failure also needs the file's own size free (a 2 GB original does not fit in 100 MB of room).
        if (e && e.quota) {
          const free = e.quota - (e.usage || 0);
          if (this.recFull && free > ROOM) this.clearFull(true);
          if (this.fileFull && free >= ROOM + (this.fileFull.need || 0)) this.clearFull(false);
          return !this.full;
        }
      } catch (_) { /* unknown: stay paused until a write succeeds */ }
      return false;
    }

    /**
     * Out of space: make room now, whatever the budgets say. Delete
     * cached files in least-recently-used order, previews first, then the originals `mayDrop` allows
     * (A2: never a local-only one, a partial download or a quarantined copy), until the quota has
     * 64 MB plus the failed write's size free. Then the usual check lifts `full` (receiving resumes).
     * Call inside write(). Returns the bytes freed.
     */
    async freeSpace(mayDrop = null) {
      if (!this.full) return 0;
      let e = null;
      try { e = navigator.storage && navigator.storage.estimate ? await navigator.storage.estimate() : null; } catch (_) { /* unknown */ }
      if (!e || !e.quota) return 0;
      const need = Math.max((this.recFull && this.recFull.need) || 0, (this.fileFull && this.fileFull.need) || 0);
      const want = ROOM + need - (e.quota - (e.usage || 0));
      // The browser reports room although a write failed: nothing to free; the periodic check decides.
      if (want <= 0) return 0;
      const freed = await this.blobs.reclaim(await this.localOnly(), mayDrop, want);
      await this.checkSpace();
      return freed;
    }

    /**
     * Make `short` bytes of room before an original is asked for, the
     * way `freeSpace` does but without a failed write: previews first, then the originals `mayDrop` allows.
     * All or nothing: when everything that may go is not enough, nothing is deleted (the caches would be
     * lost for no room). Call inside write(). Returns the bytes freed (0 when it could not make `short`).
     */
    async makeRoom(short, mayDrop = null) {
      const local = await this.localOnly();
      if ((await this.blobs.reclaim(local, mayDrop, short, true)) < short) return 0;
      return this.blobs.reclaim(local, mayDrop, short);
    }

    /**
     * Housekeeping (the leader tab): deferred deletion of dead items' files, then the cache budgets.
     * `mayDrop(ids)`: the originals among `ids` that may be evicted (role `cache` and an archive
     * acknowledged them for this record's key: the engine's `may_evict`, A2). Without it no original
     * is evicted, only previews. `expire` false: dead items' files are only marked, none is deleted (the hold after an
     * open, `sweepReleased`).
     */
    async housekeeping(t = now(), mayDrop = null, expire = true) {
      const live = new Set(HCore.call("replica.ids", { h: this.h, kind: "i", live: true }));
      const local = await this.localOnly();
      const gone = await this.blobs.gc(live, t, expire);
      const drop = [...local].filter((id) => !live.has(id) && gone.includes(id));
      if (drop.length) await this.removeLocal(drop);
      const evicted = await this.blobs.evict(await this.budgets(), local, mayDrop);
      return { deleted: gone, evicted };
    }
    /**
     * "Clear cached originals": delete every original `mayDrop` allows
     * (A2: never a local-only one, a partial download or a quarantined copy), previews stay. If
     * the store was full, the usual check lifts it. Call inside write(). Returns {count, bytes}.
     */
    async clearOriginals(mayDrop) {
      const r = await this.blobs.dropOriginals(await this.localOnly(), mayDrop);
      if (r.count) await this.checkSpace();
      return r;
    }
    close() {
      this.closed = true;
      this.leader = false;
      if (this.releaseLeader) this.releaseLeader();
      try { this.bc && this.bc.close(); } catch (_) { /* closed */ }
      this.db.close();
      if (this.h) HCore.call("obj.free", { h: this.h });
      this.h = 0;
    }
  }

  // ---------------------------------------------------------------- files
  const concat = (parts) => { let n = 0; for (const p of parts) n += p.length; const o = new Uint8Array(n); let i = 0; for (const p of parts) { o.set(p, i); i += p.length; } return o; };

  class Blobs {
    constructor(store) { this.s = store; this.dir = null; this.used = new Map(); this.parts = new Map(); this.dead = new Set(); this.finishing = new Map(); }
    /** A finish of this download in flight ends first (the engine no longer waits for one before its next input). */
    async afterFinish(k) { const f = this.finishing.get(k); if (f) { try { await f; } catch (_) { /* its own caller saw it */ } } }
    get db() { return this.s.db; }
    async init() {
      if (this.s.mode === "memory") return; // the files go to the database in memory, never to OPFS
      try {
        if (typeof FileSystemFileHandle === "undefined" || !("createWritable" in FileSystemFileHandle.prototype)) return;
        const root = await opfsRoot();
        if (!root) return;
        this.dir = await root.getDirectoryHandle("gleanash-" + this.s.lib, { create: true });
      } catch (_) { this.dir = null; }
    }
    /** Where files go: "opfs" or "idb" (the "chunks" store of the database: IndexedDB, or its stand-in in memory). */
    get backend() { return this.dir ? "opfs" : "idb"; }
    static key(id, kind) { return id + "/" + kind; }
    /** The budget and the byte count a file of this kind belongs to. */
    static budgetOf(kind) { return kind === "board" ? "thumb" : kind; }
    async meta(id, kind) {
      const tx = this.db.transaction("blobs", "readonly");
      return req(tx.objectStore("blobs").get(Blobs.key(id, kind)));
    }
    async has(id, kind) { const m = await this.meta(id, kind); return !!m && m.where !== "part"; }
    /** Ids whose file of this kind is complete here (one read of the file index). */
    async heldIds(kind) {
      const tx = this.db.transaction("blobs", "readonly");
      const all = await req(tx.objectStore("blobs").getAll());
      return new Set(all.filter((m) => m.kind === kind && m.where !== "part").map((m) => m.id));
    }
    chunkRange(k) { return IDBKeyRange.bound([k, 0], [k, Number.MAX_SAFE_INTEGER]); }

    async writeFile(name, bytes) {
      const fh = await this.dir.getFileHandle(name, { create: true });
      const w = await fh.createWritable(); // written to a swap file, replaces the file on close()
      try { await w.write(bytes); await w.close(); } catch (e) {
        try { await w.abort(); } catch (_) { /* gone */ } // the swap file goes: no half file, no space kept
        throw e;
      }
    }
    /**
     * A blob write's outcome: out of space remembered ("space" event, receiving pauses), success clears it.
     * `size`: what the write holds (a success of at least the failed need clears the files' state); `need`: what
     * a failure says is wanted before files are tried again (default `size`; a download says what the whole
     * original needs, see `partNeed`).
     */
    async spaceGuard(what, fn, size, need = size) {
      try { const r = await fn(); if (this.s.fileFull) this.s.clearFull(false, size); return r; } catch (e) {
        if (isQuota(e)) { this.s.setFull(what, need); throw quotaError(e); }
        throw e;
      }
    }
    /**
     * Free space a download still needs to finish: the pieces to come
     * plus the copy into OPFS, i.e. 2 × the sealed length minus what is already stored as pieces. A refused
     * write is judged against this, not against its own piece: with room for the piece only, the same big
     * original would be asked for, and fail, again. `least`: at least this (the piece itself); `got`: the bytes
     * stored as pieces when the cached record of the download is not at hand.
     */
    partNeed(id, kind, total, least, got) {
      const m = this.parts.get(Blobs.key(id, kind));
      const tot = total || (m && m.total) || 0;
      return Math.max(least, tot ? 2 * tot - (m ? m.got : got) : 0);
    }
    /** A whole sealed file (written before the commit that refers to it, §6). */
    async put(id, kind, bytes) { return this.spaceGuard(kind === "original" ? "original" : "preview", () => this.putIn(id, kind, bytes), bytes.length); }
    async putIn(id, kind, bytes) {
      const k = Blobs.key(id, kind);
      const m = { k, id, kind, size: bytes.length, total: bytes.length, got: bytes.length, used: now(), dead: 0, where: this.backend };
      if (this.dir) await this.writeFile(`${id}.${kind}`, bytes);
      const tx = this.db.transaction(["blobs", "chunks"], "readwrite", STRICT);
      tx.objectStore("chunks").delete(this.chunkRange(k));
      if (!this.dir) {
        if (bytes.length <= CHUNK) tx.objectStore("chunks").put(bytes, [k, 0]);
        else for (let i = 0; i < bytes.length; i += CHUNK) tx.objectStore("chunks").put(bytes.slice(i, i + CHUNK), [k, i]); // slice: IndexedDB copies a view's whole buffer
      }
      tx.objectStore("blobs").put(m);
      await done(tx);
      this.parts.delete(k);
      this.s.emit({ t: "blob", id, kind, len: bytes.length });
    }
    /**
     * A sealed file written as it is produced (docs/FILE_FORMAT.md: segment by segment, never whole in memory
     * on OPFS): `produce(sink)` calls `await sink(bytes)` in order. Written before the commit that refers to it.
     */
    async putSealed(id, kind, produce) {
      const k = Blobs.key(id, kind);
      let size = 0;
      if (this.dir) {
        const fh = await this.dir.getFileHandle(`${id}.${kind}`, { create: true });
        const w = await fh.createWritable(); // a swap file, replaces the file on close()
        try { await produce(async (b) => { await w.write(b); size += b.length; }); } catch (e) { try { await w.abort(); } catch (_) { /* gone */ } throw e; }
        await w.close();
      }
      const parts = [];
      // The producer's blocks are 4 MiB (0-crypto.js sealFileTo): cut, so a range read finds the record that holds its offset.
      if (!this.dir) await produce(async (b) => { for (let i = 0; i < b.length; i += CHUNK) parts.push([size + i, b.slice(i, i + CHUNK)]); size += b.length; });
      const tx = this.db.transaction(["blobs", "chunks"], "readwrite", STRICT);
      tx.objectStore("chunks").delete(this.chunkRange(k));
      for (const [off, b] of parts) tx.objectStore("chunks").put(b, [k, off]);
      tx.objectStore("blobs").put({ k, id, kind, size, total: size, got: size, used: now(), dead: 0, where: this.backend });
      await done(tx);
      this.parts.delete(k);
      this.s.emit({ t: "blob", id, kind, len: size });
      return size;
    }
    /** A source {size, read(off, len)} over chunk records (pieces of a download, or files kept in IndexedDB). */
    chunkSource(k, size) {
      const db = this.db;
      return {
        size,
        async read(off, len) {
          const tx = db.transaction("chunks", "readonly");
          const st = tx.objectStore("chunks");
          const r = IDBKeyRange.bound([k, Math.max(0, off - CHUNK)], [k, off + len], false, true);
          const keys = await req(st.getAllKeys(r)), vals = await req(st.getAll(r));
          const out = new Uint8Array(Math.max(0, Math.min(len, size - off)));
          for (let i = 0; i < keys.length; i++) {
            const o = keys[i][1], v = vals[i];
            const a = Math.max(off, o), b = Math.min(off + out.length, o + v.length);
            if (a < b) out.set(v.subarray(a - o, b - o), a - off);
          }
          return out;
        },
      };
    }
    /** A complete held file as a source {size, read(off, len)} (streaming reads), or null. */
    async source(id, kind) {
      const m = await this.meta(id, kind);
      if (!m || m.where === "part") return null;
      this.used.set(m.k, now());
      if (m.where === "opfs") {
        if (!this.dir) return null;
        try { return HCrypto.blobSource(await (await this.dir.getFileHandle(`${id}.${kind}`)).getFile()); } catch (_) { return null; }
      }
      return this.chunkSource(m.k, m.size);
    }
    /** `len` bytes from `offset` of a complete file (serving a peer), or null. */
    async readRange(id, kind, offset, len) {
      const m = await this.meta(id, kind);
      if (!m || m.where === "part") return null;
      this.used.set(m.k, now());
      if (m.where === "opfs") {
        if (!this.dir) return null;
        const f = await (await this.dir.getFileHandle(`${id}.${kind}`)).getFile();
        return new Uint8Array(await f.slice(offset, offset + len).arrayBuffer());
      }
      // In memory this is the usual way to serve a file: only the records of the range, not a copy of the whole file per piece.
      if (this.s.mode === "memory") return this.chunkSource(m.k, m.size).read(offset, len);
      const tx = this.db.transaction("chunks", "readonly");
      return concat(await req(tx.objectStore("chunks").getAll(this.chunkRange(m.k)))).slice(offset, offset + len);
    }
    // A download from a peer, driven by the sync engine: appended in order
    // (each piece one transaction, so it resumes after a reload at what is
    // on disk), then finished (moved to OPFS) or dropped.
    async partMeta(id, kind) {
      const k = Blobs.key(id, kind);
      if (!this.parts.has(k)) this.parts.set(k, (await this.meta(id, kind)) || null);
      return this.parts.get(k);
    }
    /** `total`: the sealed length of the finished file (the sync engine's `write_blob` carries it); 0 / absent = not known. */
    async appendPart(id, kind, offset, bytes, total = 0) { return this.spaceGuard("download", () => this.appendPartIn(id, kind, offset, bytes, total), bytes.length, this.partNeed(id, kind, total, bytes.length, offset)); }
    async appendPartIn(id, kind, offset, bytes, total = 0) {
      const k = Blobs.key(id, kind);
      await this.afterFinish(k);
      let m = await this.partMeta(id, kind);
      if (m && m.where !== "part") throw new Error(`${k} is already here`);
      if (!m) m = { k, id, kind, size: 0, total: 0, got: 0, used: now(), dead: 0, where: "part", gen: HCrypto.newId() };
      if (offset !== m.got) throw new Error(`${k}: piece at ${offset}, have ${m.got}`);
      // The generation names this partial file: it changes whenever the record is made again (a download
      // dropped and started over, or one that now says another total), so a reader of the old one finds out.
      const reset = !!total && !!m.total && m.total !== total;
      const next = { ...m, got: m.got + bytes.length, total: total || m.total || 0, gen: reset || !m.gen ? HCrypto.newId() : m.gen };
      const tx = this.db.transaction(["blobs", "chunks"], "readwrite", STRICT);
      tx.objectStore("chunks").put(bytes, [k, offset]);
      tx.objectStore("blobs").put(next);
      try { await done(tx); } catch (e) { this.parts.delete(k); throw e; }
      this.parts.set(k, next);
    }
    /**
     * The front of a file still arriving as a source {size: total, generation, read(off, len), state()} for
     * `HCrypto.openFileReader`: `read` returns only bytes of the pieces received so far, and
     * every read is one IndexedDB transaction that also checks the record, so another tab's reader sees what this
     * tab's downloader wrote. It throws, instead of returning anything else:
     *  - `{notYet: true, got}` when the range reaches past the bytes received (the last segment is only readable
     *    once all `total` bytes are in, since a segment is opened whole);
     *  - `{changed: true}` when the partial file was dropped or made again (another generation) or the stored
     *    file is not this download's;
     *  - `{complete: true}` when the download was finished and stored: read the file with `source()` now.
     * The bytes are sealed and unchecked here: the reader above decrypts and authenticates them per segment.
     * Null when no partial file with a known total (and a generation) is held.
     */
    async partSource(id, kind) {
      const m = await this.meta(id, kind);
      if (!m || m.where !== "part" || !m.total || !m.gen) return null;
      const k = m.k, gen = m.gen, db = this.db;
      const verdict = (cur) => {
        if (!cur || cur.gen !== gen) return { changed: true };
        if (cur.where !== "part") return cur.total === m.total ? { complete: true } : { changed: true };
        return null;
      };
      const fail = (what, extra) => Object.assign(new Error(what), extra);
      return {
        size: m.total, generation: gen,
        /** {got, total, complete, changed}: the record now. */
        async state() {
          const cur = await req(db.transaction("blobs", "readonly").objectStore("blobs").get(k));
          const v = verdict(cur);
          return { got: cur && cur.gen === gen ? cur.got : 0, total: m.total, complete: !!(v && v.complete), changed: !!(v && v.changed) };
        },
        async read(off, len) {
          const tx = db.transaction(["blobs", "chunks"], "readonly");
          const cur = await req(tx.objectStore("blobs").get(k));
          const v = verdict(cur);
          if (v && v.changed) throw fail("the partial file was made again", v);
          if (v) throw fail("the file is complete", v);
          const n = Math.max(0, Math.min(len, m.total - off));
          if (off + n > cur.got) throw fail(`not received yet: ${off + n} of ${cur.got}`, { notYet: true, got: cur.got });
          const st = tx.objectStore("chunks");
          const r = IDBKeyRange.bound([k, Math.max(0, off - CHUNK)], [k, off + n], false, true);
          const keys = await req(st.getAllKeys(r)), vals = await req(st.getAll(r));
          const out = new Uint8Array(n);
          let have = 0;
          for (let i = 0; i < keys.length; i++) {
            const o = keys[i][1], x = vals[i];
            const a = Math.max(off, o), b = Math.min(off + n, o + x.length);
            if (a < b) { out.set(x.subarray(a - o, b - o), a - off); have += b - a; }
          }
          if (have !== n) throw fail("the pieces of the partial file do not cover the range", { changed: true }); // damaged: not served
          return out;
        },
      };
    }
    /**
     * All `total` bytes are in: check them (`check(source)` → "good" | "bad" | "unknown", the sync engine's
     * check with the item's key, reading a source {size, read}: streaming, never the whole file) and keep the
     * file unless the check said "bad" (then it is dropped). Returns the verdict ("unknown" without a check).
     *
     * With OPFS the pieces are copied into the file first and the check reads the file: it reads in OPFS in
     * 0.7 s what took 4–5 s from the pieces (294 MB on a phone). Until the record
     * says "opfs" (the last transaction) the file is not held: nothing reads or serves it, a reload resumes the
     * download at its end and finishes it again (the file is written anew), and a failed check removes it.
     * The sync engine runs this beside its other inputs; a write or drop of the same download waits for it.
     */
    async finishPart(id, kind, total, check) {
      const k = Blobs.key(id, kind);
      const prev = this.finishing.get(k);
      if (prev) { try { return await prev; } catch (_) { /* finish again: it says what is left */ } }
      const run = this.spaceGuard("download", () => this.finishPartIn(id, kind, total, check), 0, this.partNeed(id, kind, total, 0, total));
      this.finishing.set(k, run);
      try { return await run; } finally { if (this.finishing.get(k) === run) this.finishing.delete(k); }
    }
    async finishPartIn(id, kind, total, check) {
      const k = Blobs.key(id, kind);
      const m = await this.partMeta(id, kind);
      if (!m || m.where !== "part" || m.got !== total) { await this.dropPart(id, kind); throw new Error(`${k}: ${m ? m.got : 0} of ${total} bytes`); }
      let verdict = "unknown";
      // How long each step took (the last finish; diagnostics: tools/phone-trace.mjs, web/tests/ff_engine.mjs).
      const T = { k, total, t0: performance.now() }, lap = (what) => { T[what] = Math.round(performance.now() - T.t0); };
      this.lastFinish = T;
      if (this.dir) {
        const name = `${id}.${kind}`;
        const fh = await this.dir.getFileHandle(name, { create: true });
        const w = await fh.createWritable(); // a swap file, replaces the file on close()
        try {
          const off = await this.copyPieces(k, (b) => w.write(b));
          if (off !== total) throw new Error(`${k}: pieces hold ${off} of ${total} bytes`);
        } catch (e) { try { await w.abort(); } catch (_) { /* gone */ } await this.dropPart(id, kind); throw e; }
        await w.close();
        lap("copied");
        const unfile = async () => { try { await this.dir.removeEntry(name); } catch (_) { /* gone */ } };
        try {
          if (check) verdict = (await check(HCrypto.blobSource(await fh.getFile()))) || "unknown";
        } catch (e) { await unfile(); throw e; }
        lap("checked");
        if (verdict === "bad") { await unfile(); await this.dropPart(id, kind); return verdict; }
      } else {
        if (check) verdict = (await check(this.chunkSource(k, total))) || "unknown";
        if (verdict === "bad") { await this.dropPart(id, kind); return verdict; }
      }
      // The pieces go after the record (`sweep`, below): deleting all of them in this transaction (11,000 for 725 MB)
      // held every other download's writes and reads back for ~2 s.
      const tx = this.db.transaction(["blobs", "chunks"], "readwrite", STRICT);
      tx.objectStore("blobs").put({ ...m, size: total, total, where: this.backend, used: now(), ...(this.dir ? { sweep: 1 } : {}) });
      await done(tx);
      lap("stored");
      this.parts.delete(k);
      if (this.dir) this.sweepPieces(k).catch((e) => console.warn("store: dropping the pieces of", k, e));
      return verdict;
    }
    /**
     * The pieces of download `k` in order to `write(bytes)`, joined into blocks of up to COPY_PIECES pieces
     * (4 MiB): an OPFS write per 64 KiB piece ran at about half the speed of 1 MiB ones on a phone. The next
     * block is read while this one is written; two blocks in memory. Returns the bytes written.
     */
    async copyPieces(k, write) {
      const COPY_PIECES = 64;
      const readFrom = (off) => req(this.db.transaction("chunks", "readonly").objectStore("chunks").getAll(IDBKeyRange.bound([k, off], [k, Number.MAX_SAFE_INTEGER]), COPY_PIECES));
      let off = 0, next = readFrom(0);
      for (;;) {
        const batch = await next;
        if (!batch.length) break;
        const block = batch.length === 1 ? batch[0] : concat(batch);
        next = batch.length === COPY_PIECES ? readFrom(off + block.length) : Promise.resolve([]);
        next.catch(() => {}); // awaited on the next turn; not unhandled meanwhile
        await write(block);
        off += block.length;
      }
      return off;
    }
    /**
     * Delete the pieces of a finished download, now in OPFS, a slice per transaction so the other downloads' writes and
     * reads go on in between; then the record loses its `sweep` mark. A slice is deleted only while the record still
     * says the file is held (it may be removed and asked for again meanwhile: those pieces are the new download's).
     * Left over after a reload: `checkParts` (every engine start) does it again.
     */
    async sweepPieces(k) {
      const SLICE = 512;
      for (;;) {
        const tx = this.db.transaction(["blobs", "chunks"], "readwrite");
        const cur = await req(tx.objectStore("blobs").get(k));
        if (!cur || cur.where === "part" || !cur.sweep) { await done(tx); return; }
        const keys = await req(tx.objectStore("chunks").getAllKeys(this.chunkRange(k), SLICE));
        if (keys.length) tx.objectStore("chunks").delete(IDBKeyRange.bound(keys[0], keys[keys.length - 1]));
        else { const { sweep: _, ...rest } = cur; tx.objectStore("blobs").put(rest); }
        await done(tx);
        if (!keys.length) return;
      }
    }
    /**
     * Partial downloads whose pieces do not add up to what their record says (piece offsets not contiguous,
     * or another total) start over, so a download never resumes on top of a damaged part. Each piece and
     * the record's `got` are written in one transaction, so this only finds damage from outside (a browser
     * that did not keep a transaction whole, storage edited by hand). Returns the keys dropped.
     *
     * The app connects only after this, so it reads the keys, and a piece itself only where the keys do not give its
     * length: the last one, and one whose next key is not a whole piece (`PIECE`) further on. Reading every piece held
     * the connection back 14 s on a phone with 1.4 GB of partial downloads. A piece is one
     * record, never half there, and the end of a download reads and checks every byte.
     */
    async checkParts(active = () => true) {
      const bad = [];
      const chunks = () => this.db.transaction("chunks", "readonly").objectStore("chunks");
      for (const m of await this.all()) {
        if (!active()) break;
        if (m.where !== "part") { if (m.sweep) await this.sweepPieces(m.k); continue; }
        const keys = await req(chunks().getAllKeys(this.chunkRange(m.k)));
        let end = 0, ok = true;
        for (let i = 0; ok && i < keys.length; i++) {
          const off = keys[i][1];
          if (off !== end) ok = false;
          else if (i + 1 < keys.length && keys[i + 1][1] - off === PIECE) end = off + PIECE;
          else {
            const v = await req(chunks().get([m.k, off]));
            ok = !!v && v.length > 0;
            if (ok) end = off + v.length;
          }
        }
        if (!active()) break;
        if (!ok || end !== m.got) { await this.dropPart(m.id, m.kind, active); bad.push(m.k); }
      }
      return bad;
    }
    /** Drop a partial download (after a finish of it in flight: once stored it is no longer partial and stays). */
    async abortPart(id, kind, active = () => true) {
      await this.afterFinish(Blobs.key(id, kind));
      return this.dropPart(id, kind, active);
    }
    async dropPart(id, kind, active = () => true) {
      const k = Blobs.key(id, kind);
      const m = await this.meta(id, kind);
      if (!active()) return;
      this.parts.delete(k);
      if (!m || m.where !== "part") return;
      const tx = this.db.transaction(["blobs", "chunks"], "readwrite", STRICT);
      tx.objectStore("chunks").delete(this.chunkRange(k));
      tx.objectStore("blobs").delete(k);
      await done(tx);
      // A file a finish wrote and did not get to keep (closed before its record said "opfs").
      if (this.dir) { try { await this.dir.removeEntry(`${id}.${kind}`); } catch (_) { /* none */ } }
    }
    async read(id, kind) {
      const m = await this.meta(id, kind);
      if (!m || m.where === "part") return null;
      this.used.set(m.k, now());
      if (m.where === "opfs") {
        if (!this.dir) return null;
        try { return new Uint8Array(await (await (await this.dir.getFileHandle(`${id}.${kind}`)).getFile()).arrayBuffer()); } catch (_) { return null; }
      }
      const tx = this.db.transaction("chunks", "readonly");
      return concat(await req(tx.objectStore("chunks").getAll(this.chunkRange(m.k))));
    }
    /** Receive a file in pieces, resumable after a reload: write at `offset` (must be the end so far), then finish(). */
    async incoming(id, kind, total) {
      const k = Blobs.key(id, kind);
      let m = await this.meta(id, kind);
      if (m && m.where !== "part") return { offset: m.size, total: m.size, complete: true, write: async () => {}, finish: async () => {} };
      if (!m || m.total !== total) {
        m = { k, id, kind, size: 0, total, got: 0, used: now(), dead: 0, where: "part", gen: HCrypto.newId() };
        const tx = this.db.transaction(["blobs", "chunks"], "readwrite", STRICT);
        tx.objectStore("chunks").delete(this.chunkRange(k));
        tx.objectStore("blobs").put(m);
        await done(tx);
      }
      const self = this;
      return {
        get offset() { return m.got; }, total, complete: false,
        async write(offset, bytes) {
          if (offset !== m.got) throw new Error(`incoming ${k}: write at ${offset}, have ${m.got}`);
          if (m.got + bytes.length > total) throw new Error(`incoming ${k}: more than ${total} bytes`);
          const next = { ...m, got: m.got + bytes.length };
          const tx = self.db.transaction(["blobs", "chunks"], "readwrite", STRICT);
          tx.objectStore("chunks").put(bytes.slice(), [k, offset]);
          tx.objectStore("blobs").put(next);
          await done(tx);
          m = next;
        },
        async finish() {
          if (m.got !== total) throw new Error(`incoming ${k}: ${m.got} of ${total} bytes`);
          if (self.dir) {
            const tx0 = self.db.transaction("chunks", "readonly");
            await self.writeFile(`${id}.${kind}`, concat(await req(tx0.objectStore("chunks").getAll(self.chunkRange(k)))));
          }
          const tx = self.db.transaction(["blobs", "chunks"], "readwrite", STRICT);
          if (self.dir) tx.objectStore("chunks").delete(self.chunkRange(k));
          tx.objectStore("blobs").put({ ...m, size: total, where: self.backend, used: now() });
          // A replacement is stored: a copy put aside for it may go (A3). (The engine has
          // checked it with the item's key before this: finish() runs only for kept files.)
          tx.objectStore("chunks").delete(self.chunkRange("q:" + k));
          tx.objectStore("blobs").delete("q:" + k);
          await done(tx);
        },
      };
    }
    async remove(id, kind) {
      const k = Blobs.key(id, kind);
      const m = await this.meta(id, kind);
      const tx = this.db.transaction(["blobs", "chunks"], "readwrite", STRICT);
      tx.objectStore("chunks").delete(this.chunkRange(k));
      tx.objectStore("blobs").delete(k);
      await done(tx);
      if (m && m.where === "opfs" && this.dir) { try { await this.dir.removeEntry(`${id}.${kind}`); } catch (_) { /* already gone */ } }
      this.used.delete(k);
      this.parts.delete(k);
      this.s.emit({ t: "blob", id, kind, len: null });
    }
    /** Every file and partial download (not the quarantined copies). */
    async all() {
      const tx = this.db.transaction("blobs", "readonly");
      const list = (await req(tx.objectStore("blobs").getAll())).filter((m) => m.where !== "quarantine");
      for (const m of list) if (this.used.has(m.k)) m.used = Math.max(m.used, this.used.get(m.k));
      return list;
    }
    /** Copies put aside by quarantine(). */
    async quarantined() {
      const tx = this.db.transaction("blobs", "readonly");
      return (await req(tx.objectStore("blobs").getAll())).filter((m) => m.where === "quarantine");
    }
    /** Files of items that are no longer live: marked, and deleted 30 days later. Returns deleted item ids. */
    async gc(live, t, expire = true) {
      const deleted = [];
      const changed = [];
      for (const m of await this.all()) {
        if (live.has(m.id)) { if (m.dead) changed.push({ ...m, dead: 0 }); continue; }
        if (!m.dead) { changed.push({ ...m, dead: t }); this.dead.add(m.id); }
        else if (expire && t - m.dead >= GRACE_MS) { await this.remove(m.id, m.kind); if (!deleted.includes(m.id)) deleted.push(m.id); }
      }
      // Quarantined copies of dead items go after the same grace.
      for (const m of await this.quarantined()) {
        if (live.has(m.id)) { if (m.dead) changed.push({ ...m, dead: 0 }); continue; }
        if (!m.dead) changed.push({ ...m, dead: t });
        else if (expire && t - m.dead >= GRACE_MS) await this.dropQuarantine(m.id, m.kind);
      }
      if (changed.length) {
        const tx = this.db.transaction("blobs", "readwrite");
        for (const m of changed) tx.objectStore("blobs").put(m);
        await done(tx);
      }
      return deleted;
    }
    /**
     * A record came back to life (another device's concurrent edit): its files lose their dead
     * mark at once, so the 30 days start again from the next sweep that sees it dead (A14).
     * `ids`: records just written here; without, every marked one is checked against the replica.
     */
    async revive(ids) {
      if (!this.dead.size) return;
      const cand = (ids || [...this.dead]).filter((id) => this.dead.has(id));
      if (!cand.length) return;
      const live = new Set(HCore.call("replica.ids", { h: this.s.h, kind: "i", live: true }));
      const back = cand.filter((id) => live.has(id));
      if (!back.length) return;
      const tx = this.db.transaction("blobs", "readwrite", STRICT);
      for (const id of back) {
        this.dead.delete(id);
        for (const kind of ["thumb", "original", "board"]) {
          const m = await req(tx.objectStore("blobs").get(Blobs.key(id, kind)));
          if (m && m.dead && m.where !== "quarantine") tx.objectStore("blobs").put({ ...m, dead: 0 });
        }
      }
      await done(tx);
    }
    /**
     * A held file that does not open with the item's key (A3): put aside, not deleted: no longer
     * served or counted as held, kept until a replacement is stored (it may be the only copy under a
     * key that lost the merge). One quarantined copy per file; an older one is replaced.
     */
    async quarantine(id, kind) {
      const k = Blobs.key(id, kind);
      const m = await this.meta(id, kind);
      if (!m || m.where === "part") return this.remove(id, kind);
      const bytes = await this.read(id, kind);
      const qk = "q:" + k;
      const tx = this.db.transaction(["blobs", "chunks"], "readwrite", STRICT);
      tx.objectStore("chunks").delete(this.chunkRange(qk));
      if (bytes) tx.objectStore("chunks").put(bytes.slice(), [qk, 0]);
      tx.objectStore("blobs").put({ k: qk, id, kind, size: bytes ? bytes.length : 0, where: "quarantine", used: now(), dead: 0 });
      await done(tx);
      await this.remove(id, kind);
    }
    async dropQuarantine(id, kind) {
      const qk = "q:" + Blobs.key(id, kind);
      const tx = this.db.transaction(["blobs", "chunks"], "readwrite", STRICT);
      tx.objectStore("chunks").delete(this.chunkRange(qk));
      tx.objectStore("blobs").delete(qk);
      await done(tx);
    }
    /** Least recently used previews over their budget, and originals over theirs that `mayDrop` allows (A2: role and acknowledgement, never a local-only one). */
    async evict(settings, local, mayDrop) {
      const list = (await this.all()).filter((m) => m.where !== "part" && m.where !== "quarantine");
      const ok = new Set(mayDrop ? mayDrop(list.filter((m) => m.kind === "original" && !local.has(m.id)).map((m) => m.id)) : []);
      const out = [];
      for (const [kind, budget] of [["thumb", settings.thumbBudget], ["original", settings.originalBudget]]) {
        const cand = list.filter((m) => Blobs.budgetOf(m.kind) === kind && !(kind === "original" && (local.has(m.id) || !ok.has(m.id))));
        let total = cand.reduce((n, m) => n + m.size, 0);
        if (total <= budget) continue;
        cand.sort((a, b) => a.used - b.used);
        for (const m of cand) {
          if (total <= budget * 0.9) break;
          await this.remove(m.id, m.kind);
          total -= m.size;
          out.push(m.k);
        }
      }
      // Remember use times (lazily: reading a file does not write).
      if (this.used.size) {
        const tx = this.db.transaction("blobs", "readwrite");
        for (const m of list) if (this.used.has(m.k) && !out.includes(m.k)) tx.objectStore("blobs").put({ ...m, used: this.used.get(m.k) });
        await done(tx).catch(() => {});
        this.used.clear();
      }
      return out;
    }
    /**
     * Out of space: delete least recently used files until `target` bytes are freed, whatever the
     * budgets say. Previews first, then the originals `mayDrop` allows (A2; none without it). Never
     * a local-only original, a partial download (`part`) or a quarantined copy (`q:`). Returns the bytes freed.
     * `dry`: delete nothing; return what would be freed.
     */
    async reclaim(local, mayDrop, target, dry = false) {
      const list = (await this.all()).filter((m) => m.where !== "part" && m.where !== "quarantine");
      const ok = new Set(mayDrop ? mayDrop(list.filter((m) => m.kind === "original" && !local.has(m.id)).map((m) => m.id)) : []);
      const lru = (kind) => list.filter((m) => Blobs.budgetOf(m.kind) === kind && !(kind === "original" && (local.has(m.id) || !ok.has(m.id)))).sort((a, b) => a.used - b.used);
      let freed = 0;
      for (const m of [...lru("thumb"), ...lru("original")]) {
        if (freed >= target) break;
        if (!dry) await this.remove(m.id, m.kind);
        freed += m.size;
      }
      return freed;
    }
    /** Complete originals that may go now: not only here (`local`) and allowed by `mayDrop` (A2). */
    async droppable(local, mayDrop) {
      const list = (await this.all()).filter((m) => m.kind === "original" && m.where !== "part" && m.where !== "quarantine" && !local.has(m.id));
      const ok = new Set(mayDrop && list.length ? mayDrop(list.map((m) => m.id)) : []);
      return list.filter((m) => ok.has(m.id));
    }
    /** Delete them (previews stay). Returns {count, bytes}. */
    async dropOriginals(local, mayDrop) {
      const list = await this.droppable(local, mayDrop);
      let bytes = 0;
      for (const m of list) { await this.remove(m.id, "original"); bytes += m.size; }
      return { count: list.length, bytes };
    }
    /** Bytes held: previews, originals (`onlyHere`: of them the ones in `local`, which no archive has yet), partial downloads excluded. */
    async usage(local) {
      const u = { thumb: 0, original: 0, onlyHere: 0, files: 0, backend: this.backend };
      for (const m of await this.all()) if (m.where !== "part") {
        u[Blobs.budgetOf(m.kind)] += m.size; u.files++;
        if (local && m.kind === "original" && local.has(m.id)) u.onlyHere += m.size;
      }
      return u;
    }
  }

  return { open, create, exists, wipe, exclusive, claimTab, epochDevice, DEFAULTS, GRACE_MS, tabId, fitBudgets, Store, Blobs };
})();
