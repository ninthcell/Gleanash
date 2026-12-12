"use strict";
// IndexedDB in memory, only as much of it as the store (web/js/1a-store.js)
// uses: the "memory" mode of the public-PC session. Nothing here touches storage; the data goes when the page does.
//
// What it has: db.transaction(stores, "readonly" | "readwrite"), db.close();
// tx.objectStore(), oncomplete / onerror / onabort, error, abort(); on an
// object store get, getAll, getAllKeys, count, put, add, delete, clear, with
// IDBKeyRange queries (the browser's own objects); requests with onsuccess /
// onerror / addEventListener, result, error. Stores with out-of-line keys, a
// keyPath, or autoIncrement. Keys: numbers, strings, arrays of those.
//
// As in IndexedDB: values and keys are copied when written and again when
// read; requests run later, in order, one task each; a transaction commits by
// itself once a task finds it with nothing left to do (so code awaiting one
// request may make the next); transactions whose scopes overlap run in the
// order they were made unless both only read; an abort (a failed request, a
// handler that throws, abort()) undoes everything, the key generator too.
//
// Not there: indexes, cursors, versions and upgrades, Date and binary keys,
// preventDefault on a failed request, durability (it ignores the option). A
// request made from another task while its transaction still has work is
// accepted (IndexedDB says TransactionInactiveError). A Uint8Array value
// keeps only the bytes it views (IndexedDB copies the whole buffer).
const HMemDb = (() => {
  const fail = (name, message) => new DOMException(message || name, name);

  // One macrotask each, so the microtasks of a success handler run first. Not setTimeout: clamped and throttled.
  const tasks = [];
  let channel = null; // made with the first task: a page in the persistent mode has none
  function later(f) {
    if (!channel) { channel = new MessageChannel(); channel.port1.onmessage = () => tasks.shift()(); }
    tasks.push(f);
    channel.port2.postMessage(0);
  }

  // ---------------------------------------------------------------- keys
  const rank = (k) => (typeof k === "number" && !Number.isNaN(k) ? 1 : typeof k === "string" ? 2 : Array.isArray(k) && k.every(rank) ? 3 : 0);
  const key = (k) => { if (!rank(k)) throw fail("DataError", "not a valid key"); return Array.isArray(k) ? k.map(key) : k; };
  function cmp(a, b) {
    const r = rank(a) - rank(b);
    if (r) return r < 0 ? -1 : 1;
    if (!Array.isArray(a)) return a < b ? -1 : a > b ? 1 : 0;
    for (let i = 0; i < a.length && i < b.length; i++) { const c = cmp(a[i], b[i]); if (c) return c; }
    return Math.sign(a.length - b.length);
  }
  /** The first index whose key is ≥ k, or > k when `after`. */
  function find(keys, k, after) {
    let lo = 0, hi = keys.length;
    while (lo < hi) { const m = (lo + hi) >> 1, c = cmp(keys[m], k); if (c < 0 || (after && c === 0)) lo = m + 1; else hi = m; }
    return lo;
  }
  /** A query (key, IDBKeyRange, or nothing: all) as a function of the store's keys → [from, to). */
  function query(q) {
    if (q === undefined || q === null) return (keys) => [0, keys.length];
    const r = typeof q === "object" && "lowerOpen" in q ? q : { lower: key(q), upper: key(q), lowerOpen: false, upperOpen: false };
    return (keys) => {
      const from = r.lower === undefined ? 0 : find(keys, r.lower, r.lowerOpen);
      const to = r.upper === undefined ? keys.length : find(keys, r.upper, !r.upperOpen);
      return [from, Math.max(from, to)];
    };
  }
  const required = (q) => { if (q === undefined || q === null) throw fail("DataError", "a key or key range is needed"); return query(q); };

  const copy = (v) => (v instanceof Uint8Array ? new Uint8Array(v) : structuredClone(v));

  // ---------------------------------------------------------------- requests and transactions
  function fire(target, type) {
    const e = new Event(type);
    if (target["on" + type]) target["on" + type](e);
    target.dispatchEvent(e);
  }

  class Request extends EventTarget {
    constructor(run) { super(); this.run = run; this.result = undefined; this.error = null; this.onsuccess = null; this.onerror = null; }
  }

  class Transaction extends EventTarget {
    constructor(db, scope, mode) {
      super();
      this.db = db; this.scope = scope; this.mode = mode;
      this.error = null; this.oncomplete = null; this.onerror = null; this.onabort = null;
      this.queue = []; this.undo = []; this.started = false; this.finished = false; // finished: takes no more requests
    }
    objectStore(name) {
      if (this.finished) throw fail("InvalidStateError", "the transaction has finished");
      if (!this.scope.includes(name)) throw fail("NotFoundError", name + " is not in this transaction");
      return new ObjectStore(this, this.db.stores.get(name));
    }
    request(run) {
      if (this.finished) throw fail("TransactionInactiveError", "the transaction has finished");
      const r = new Request(run);
      this.queue.push(r);
      return r;
    }
    start() { this.started = true; later(() => this.step()); }
    /** One request per task; with none left, commit. */
    step() {
      if (this.finished) return; // aborted: abortWith() ends it
      const r = this.queue.shift();
      if (!r) {
        this.finished = true;
        this.undo = [];
        try { fire(this, "complete"); } finally { this.db.done(this); }
        return;
      }
      later(() => this.step()); // posted before the handlers run: after their microtasks all the same
      try { r.result = r.run(); } catch (e) {
        r.error = e;
        try { fire(r, "error"); fire(this, "error"); } finally { if (!this.finished) this.abortWith(e); }
        return;
      }
      try { fire(r, "success"); } catch (e) {
        if (!this.finished) this.abortWith(fail("AbortError", "a success handler threw"));
        throw e;
      }
    }
    abort() {
      if (this.finished) throw fail("InvalidStateError", "the transaction has finished");
      this.abortWith(null);
    }
    abortWith(error) {
      this.finished = true;
      for (let i = this.undo.length - 1; i >= 0; i--) this.undo[i](); // nobody else has seen any of it (the scope is held)
      this.undo = [];
      this.error = error;
      const pending = this.queue.splice(0);
      later(() => {
        try {
          for (const r of pending) { r.error = fail("AbortError", "the transaction was aborted"); fire(r, "error"); }
          fire(this, "abort");
        } finally { this.db.done(this); }
      });
    }
  }

  class ObjectStore {
    constructor(tx, data) { this.tx = tx; this.data = data; }
    get name() { return this.data.name; }
    read(span, f) { return this.tx.request(() => { const [from, to] = span(this.data.keys); return f(from, to); }); }
    get(q) { return this.read(required(q), (from, to) => (from < to ? copy(this.data.values[from]) : undefined)); }
    count(q) { return this.read(query(q), (from, to) => to - from); }
    getAll(q, n) { return this.read(query(q), (from, to) => this.data.values.slice(from, n ? Math.min(to, from + n) : to).map(copy)); }
    getAllKeys(q, n) { return this.read(query(q), (from, to) => this.data.keys.slice(from, n ? Math.min(to, from + n) : to).map(copy)); }

    writing() { if (this.tx.mode !== "readwrite") throw fail("ReadOnlyError", "a readonly transaction"); }
    put(value, k) { return this.write(value, k, false); }
    add(value, k) { return this.write(value, k, true); }
    write(value, k, onlyNew) {
      this.writing();
      const d = this.data;
      if (d.keyPath && k !== undefined) throw fail("DataError", "the store takes its keys from the value");
      const v = copy(value); // now, not when it runs: a later change of `value` is not seen
      if (d.keyPath) k = key(v[d.keyPath]);
      else if (k !== undefined) k = key(k);
      else if (!d.autoIncrement) throw fail("DataError", "a key is needed");
      return this.tx.request(() => {
        const at = k === undefined ? d.next : k, next = d.next;
        const i = find(d.keys, at, false), old = i < d.keys.length && cmp(d.keys[i], at) === 0;
        if (old && onlyNew) throw fail("ConstraintError", "the key is already there");
        if (old) { const was = d.values[i]; d.values[i] = v; this.tx.undo.push(() => { d.values[i] = was; }); }
        else { d.keys.splice(i, 0, at); d.values.splice(i, 0, v); this.tx.undo.push(() => { d.keys.splice(i, 1); d.values.splice(i, 1); }); }
        if (d.autoIncrement && typeof at === "number" && at >= d.next) { d.next = Math.floor(at) + 1; this.tx.undo.push(() => { d.next = next; }); }
        return copy(at);
      });
    }
    delete(q) {
      this.writing();
      const span = required(q), d = this.data;
      return this.tx.request(() => {
        const [from, to] = span(d.keys);
        if (from === to) return undefined;
        const keys = d.keys.splice(from, to - from), values = d.values.splice(from, to - from);
        this.tx.undo.push(() => { d.keys = d.keys.slice(0, from).concat(keys, d.keys.slice(from)); d.values = d.values.slice(0, from).concat(values, d.values.slice(from)); });
        return undefined;
      });
    }
    clear() {
      this.writing();
      const d = this.data;
      return this.tx.request(() => {
        const keys = d.keys, values = d.values;
        d.keys = []; d.values = [];
        this.tx.undo.push(() => { d.keys = keys; d.values = values; });
        return undefined;
      });
    }
  }

  // ---------------------------------------------------------------- the database
  const overlap = (a, b) => a.scope.some((s) => b.scope.includes(s));
  class Database {
    constructor(schema) {
      this.stores = new Map(Object.entries(schema).map(([name, o]) => [name, { name, keyPath: o.keyPath || null, autoIncrement: !!o.autoIncrement, next: 1, keys: [], values: [] }]));
      this.live = []; // transactions not ended yet, in the order they were made
      this.closed = false;
    }
    transaction(names, mode = "readonly") {
      if (this.closed) throw fail("InvalidStateError", "the database is closed");
      const scope = [].concat(names);
      if (!scope.length) throw fail("InvalidAccessError", "no object store named");
      for (const s of scope) if (!this.stores.has(s)) throw fail("NotFoundError", "no object store " + s);
      if (mode !== "readonly" && mode !== "readwrite") throw new TypeError("unknown transaction mode " + mode);
      const tx = new Transaction(this, scope, mode);
      this.live.push(tx);
      this.schedule();
      return tx;
    }
    /** Start what no earlier transaction holds back. */
    schedule() {
      this.live.forEach((tx, i) => {
        if (!tx.started && !this.live.slice(0, i).some((t) => overlap(t, tx) && (t.mode === "readwrite" || tx.mode === "readwrite"))) tx.start();
      });
    }
    done(tx) {
      this.live.splice(this.live.indexOf(tx), 1);
      this.schedule();
      this.drop();
    }
    close() { this.closed = true; this.drop(); }
    /** Closed and idle: nothing can read it again, so let the data go. */
    drop() { if (this.closed && !this.live.length) for (const d of this.stores.values()) { d.keys = []; d.values = []; } }
  }

  /** A new, empty database. `schema`: {store name: {keyPath?, autoIncrement?}}. */
  return { open: (schema) => new Database(schema) };
})();
