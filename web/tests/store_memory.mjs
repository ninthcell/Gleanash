// The store's "memory" mode (web/js/1a-store.js over web/js/1a-memdb.js, the
// public-PC session: docs), in real headless Edge/Chrome:
//   1. the memory database does what the browser's IndexedDB does: one script of
//      operations (ranges, key order, copies, atomicity, order of transactions,
//      errors) run on both gives the same answers;
//   2. the store layer alone, the same script in both modes, gives the same
//      results; in "memory" it calls no indexedDB, OPFS, localStorage,
//      sessionStorage, Web Locks or BroadcastChannel (also in a browser without
//      Web Locks), is opened only once, and another tab's lock or "wipe" does
//      not reach it;
//   3. the app on a memory store: commits through several compactions, the
//      store checks of store_crash.mjs (web/tests/store_checks.mjs), a follow
//      of a rekey; nothing of it on disk, and a reload has no library.
//   node web/tests/store_memory.mjs [browser.exe]
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, rmrf, EDGE } from "./cdp.mjs";
import { data, state, storeChecks, rekeyMe, fstate } from "./store_checks.mjs";

const EXE = process.argv.slice(2).find((a) => a.endsWith(".exe")) || EDGE;
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 900))); if (!ok) fails++; return ok; };

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-mem-"));
const OUT = path.join(tmp, "dist");
const built = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${OUT}`], { encoding: "utf8" });
if (built.status !== 0) { console.error(built.stderr); process.exit(1); }
const srv = await serveDist(OUT);
const profile = path.join(tmp, "profile");
fs.mkdirSync(profile);
let br = null;

// ---------------------------------------------------------------- 1. the database, next to IndexedDB
/** Runs in the page: the same operations on `db`, every answer written down. */
const SCRIPT = `async (db) => {
  const log = [];
  const say = (what, v) => log.push([what, v === undefined ? "undefined" : v]);
  const req = (r) => new Promise((res) => { r.onsuccess = () => res(r.result); r.onerror = () => res("error " + r.error.name); });
  const end = (tx) => new Promise((res) => { tx.oncomplete = () => res("complete"); tx.onabort = () => res("abort " + (tx.error && tx.error.name)); });
  const q = (s, f) => req(f(db.transaction(s, "readonly").objectStore(s)));
  const thrown = (f) => { try { f(); return "no error"; } catch (e) { return e.name; } };
  const bytes = (v) => (v instanceof Uint8Array ? [...v] : v);
  const max = Number.MAX_SAFE_INTEGER;

  let tx = db.transaction(["chunks", "meta"], "readwrite", { durability: "strict" });
  for (const k of [["b", 0], ["a", 10], ["a", 2], ["a", 0], ["ab", 0]]) tx.objectStore("chunks").put(Uint8Array.of(k[1], 7), k);
  tx.objectStore("meta").put({ n: 1 }, "x");
  tx.objectStore("meta").put(2, 5);
  tx.objectStore("meta").put(3, "5");
  say("fill", await end(tx));
  say("key order", await q("chunks", (s) => s.getAllKeys()));
  say("mixed keys", await q("meta", (s) => s.getAllKeys()));
  say("bound", await q("chunks", (s) => s.getAllKeys(IDBKeyRange.bound(["a", 0], ["a", max]))));
  say("bound open above, 1", await q("chunks", (s) => s.getAllKeys(IDBKeyRange.bound(["a", 0], ["a", 10], false, true), 1)));
  say("lower open", (await q("chunks", (s) => s.getAll(IDBKeyRange.lowerBound(["a", 2], true)))).map(bytes));
  say("upper", await q("chunks", (s) => s.getAllKeys(IDBKeyRange.upperBound(["a", 10]))));
  say("upper open", await q("chunks", (s) => s.count(IDBKeyRange.upperBound(["a", 10], true))));
  say("count", await q("chunks", (s) => s.count()));
  say("missing", await q("chunks", (s) => s.get(["a", 5])));
  say("get of a range", bytes(await q("chunks", (s) => s.get(IDBKeyRange.lowerBound(["a", 1])))));

  // copies: of what is written (at the call), of what is read
  const obj = { list: [1], u: Uint8Array.of(1, 2) };
  tx = db.transaction("meta", "readwrite");
  tx.objectStore("meta").put(obj, "copy");
  obj.list.push(2); obj.u[0] = 9;
  await end(tx);
  const first = await q("meta", (s) => s.get("copy"));
  say("written copy", [first.list, [...first.u]]);
  first.list.push(3);
  say("read copy", (await q("meta", (s) => s.get("copy"))).list);
  tx = db.transaction("chunks", "readwrite");
  tx.objectStore("chunks").put(Uint8Array.of(1, 2, 3, 4).subarray(1, 3), ["v", 0]);
  await end(tx);
  say("a view", bytes(await q("chunks", (s) => s.get(["v", 0]))));
  const aes = await crypto.subtle.generateKey({ name: "AES-GCM", length: 256 }, false, ["encrypt", "decrypt"]);
  tx = db.transaction("meta", "readwrite");
  tx.objectStore("meta").put({ dk: aes }, "key");
  await end(tx);
  const dk = (await q("meta", (s) => s.get("key"))).dk, iv = new Uint8Array(12);
  const ct = await crypto.subtle.encrypt({ name: "AES-GCM", iv }, aes, Uint8Array.of(42));
  say("a CryptoKey", [dk.extractable, [...new Uint8Array(await crypto.subtle.decrypt({ name: "AES-GCM", iv }, dk, ct))]]);

  // keyPath
  tx = db.transaction("blobs", "readwrite");
  tx.objectStore("blobs").put({ k: "b/thumb", size: 1 });
  tx.objectStore("blobs").put({ k: "a/thumb", size: 2 });
  tx.objectStore("blobs").put({ k: "b/thumb", size: 3 });
  await end(tx);
  say("keyPath", await q("blobs", (s) => s.getAll()));

  // the key generator
  const add = async (v) => { const t = db.transaction("journal", "readwrite"); const k = req(t.objectStore("journal").add(v)); await end(t); return k; };
  say("auto", [await add("1"), await add("2"), await add("3")]);
  tx = db.transaction("journal", "readwrite"); tx.objectStore("journal").delete(IDBKeyRange.upperBound(2)); await end(tx);
  say("after delete", [await add("4"), await q("journal", (s) => s.getAllKeys())]);
  tx = db.transaction("journal", "readwrite"); tx.objectStore("journal").clear(); await end(tx);
  say("after clear", await add("5"));

  // abort(): everything undone, the generator too; the pending request fails
  tx = db.transaction(["journal", "meta", "chunks"], "readwrite");
  const events = [];
  const added = tx.objectStore("journal").add("gone");
  added.onsuccess = () => {
    events.push("added " + added.result);
    tx.objectStore("meta").put("gone", "x");
    tx.objectStore("meta").delete(5);
    tx.objectStore("chunks").delete(IDBKeyRange.bound(["a", 0], ["a", max]));
    const c = tx.objectStore("chunks").count();
    c.onsuccess = () => {
      events.push("inside " + c.result);
      tx.objectStore("chunks").clear();
      const left = tx.objectStore("meta").count();
      left.onerror = () => events.push("pending " + left.error.name);
      tx.abort();
    };
  };
  events.push(await end(tx));
  say("abort", events);
  say("undone", [await q("meta", (s) => s.get("x")), await q("meta", (s) => s.get(5)), await q("chunks", (s) => s.getAllKeys()), await q("journal", (s) => s.getAllKeys())]);
  say("the generator too", await add("6"));

  // a failed request aborts the whole transaction
  tx = db.transaction(["meta", "journal"], "readwrite");
  const order = [];
  tx.objectStore("meta").put("gone", "z");
  const dup = tx.objectStore("journal").add("dup", 6);
  dup.onerror = () => order.push("request " + dup.error.name);
  tx.onerror = () => order.push("tx error");
  order.push(await end(tx));
  say("constraint", [order, await q("meta", (s) => s.get("z")), await q("journal", (s) => s.getAll())]);

  // a handler that throws aborts it
  tx = db.transaction("meta", "readwrite");
  tx.objectStore("meta").put("gone", "z").onsuccess = () => { throw new Error("on purpose"); };
  say("throwing handler", [await end(tx), await q("meta", (s) => s.get("z"))]);

  // order: a later transaction waits for a writer of its stores and sees what it wrote
  const seen = [];
  const w = db.transaction("meta", "readwrite");
  const r = db.transaction("meta", "readonly");
  const w2 = db.transaction("meta", "readwrite");
  w.objectStore("meta").put(1, "order").onsuccess = () => seen.push("w1 put");
  const rg = r.objectStore("meta").get("order"); rg.onsuccess = () => seen.push("read " + rg.result);
  w2.objectStore("meta").put(2, "order").onsuccess = () => seen.push("w2 put");
  await Promise.all([end(w).then(() => seen.push("w1 done")), end(r).then(() => seen.push("read done")), end(w2).then(() => seen.push("w2 done"))]);
  say("order", seen);

  // the next request from the continuation of the one before; none after another task
  tx = db.transaction("meta", "readwrite");
  let st = tx.objectStore("meta");
  const v = await req(st.get("order"));
  const v2 = await req(st.put(v + 1, "order"));
  say("chained", [v, v2, await end(tx), await q("meta", (s) => s.get("order"))]);
  tx = db.transaction("meta", "readwrite");
  st = tx.objectStore("meta");
  await new Promise((res) => setTimeout(res, 30));
  say("inactive", thrown(() => st.put(1, "late")));

  const ro = db.transaction("meta", "readonly");
  const rw = db.transaction(["meta", "blobs"], "readwrite");
  say("errors", [
    thrown(() => ro.objectStore("meta").put(1, "k")),
    thrown(() => ro.objectStore("snap")),
    thrown(() => rw.objectStore("meta").put(1)),
    thrown(() => rw.objectStore("meta").put(1, {})),
    thrown(() => rw.objectStore("meta").put(() => 1, "f")),
    thrown(() => rw.objectStore("blobs").put({ k: "a" }, "a")),
    thrown(() => rw.objectStore("blobs").put({ size: 1 })),
    thrown(() => rw.objectStore("meta").get(undefined)),
    thrown(() => rw.objectStore("meta").delete(undefined)),
    thrown(() => db.transaction("nope")),
  ]);
  db.close();
  say("closed", thrown(() => db.transaction("meta")));
  return log;
}`;

// ---------------------------------------------------------------- 2. the store layer in a mode
/** Runs in the page: the store used directly (no screens), in `mode`. */
const LAYER = `async (mode) => {
  const o = { mode }, out = {};
  await loadCore();
  const mk = ${data};
  const same = (a, b) => !!a && a.length === b.length && a.every((x, i) => x === b[i]);
  const ids = (st) => HCore.call("replica.ids", { h: st.h, kind: "i", live: true }).length;
  const dk = await crypto.subtle.generateKey({ name: "AES-GCM", length: 256 }, false, ["encrypt", "decrypt"]);
  const make = () => HStore.create({ lib: "layer", keys: { dk }, relay: "ws://relay", extra: { member: { m: 1 } }, ...o });
  out.before = await HStore.exists(o);
  await make();
  out.created = await HStore.exists(o);
  const st = await HStore.open(o);
  const events = [];
  st.on((e) => events.push(e.t));
  out.keys = !(await st.meta("keys")).dk.extractable && (await st.meta("relay")) === "ws://relay";
  // commits through a compaction
  for (let i = 0; i < 320; i++) await st.write(() => st.commit([{ t: "put", id: "i" + i, kind: "i", v: "AAAA" }], {}, i < 3 ? ["i" + i] : undefined));
  out.commits = [ids(st), st.units, st.log.length, st.info().counter];
  out.local = [...(await st.localOnly())].sort();
  await st.write(() => st.commit([{ t: "delete", id: "i5" }]));
  out.deleted = st.recentlyDeleted().map((e) => e.id);
  await st.write(() => st.forgetDeleted(["i5"]));
  const dev0 = st.device;
  await st.write(() => st.rotate());
  await st.write(() => st.compact());
  await st.setMetas({ a: 1, b: 2 });
  await st.write(() => st.setEpoch(1, {}, { ring: 1 }, {}));
  out.epoch = [st.epoch, st.device !== dev0, await st.meta("ring"), await st.meta("a"), ids(st)];
  await st.write(() => st.resetReplica({ epoch: 1, cuts: {}, fps: {}, log: st.ownLog(), meta: { after: 1 } }));
  out.reset = [ids(st), st.units, st.log.length > 300, await st.meta("after")];

  // files: written the way a large original is sealed (4 MiB blocks), read by range
  const n = 9 * 1048576 + 123, all = mk(n, 5), blockLen = 4 * 1048576 + 1024;
  const produce = async (sink) => { for (let at = 0; at < n; at += blockLen) await sink(all.subarray(at, at + blockLen)); };
  const offsets = [0, 100, 1048575, 1048576, 1500000, 3 * 1048576 + 7, 4 * 1048576, 5000000, n - 70001, n - 1];
  const ranges = async (B, id) => {
    const src = await B.source(id, "original"), bad = [];
    for (const off of offsets) {
      const want = all.subarray(off, off + 70000);
      if (!same(await src.read(off, 70000), want)) bad.push("source " + off);
      if (!same(await B.readRange(id, "original", off, 70000), want)) bad.push("readRange " + off);
    }
    if (!same(await B.read(id, "original"), all)) bad.push("whole");
    return bad;
  };
  const B = st.blobs;
  await B.putSealed("big", "original", produce);
  out.big = await ranges(B, "big");
  const inDb = new HStore.Blobs(st); // not initialised: the files in the database (a browser without OPFS)
  await inDb.putSealed("big2", "original", produce);
  await inDb.put("big3", "original", all);
  out.bigInDb = [await ranges(inDb, "big2"), await ranges(inDb, "big3")];
  await B.appendPart("part", "original", 0, all.subarray(0, 65536), 200000);
  const ps = await B.partSource("part", "original");
  let early = null;
  try { await ps.read(60000, 10000); } catch (e) { early = !!e.notYet; }
  out.part = [same(await ps.read(10, 20), all.subarray(10, 30)), early];
  await B.appendPart("part", "original", 65536, all.subarray(65536, 131072), 200000);
  await B.appendPart("part", "original", 131072, all.subarray(131072, 196608), 200000);
  await B.appendPart("part", "original", 196608, all.subarray(196608, 200000), 200000);
  out.finish = await B.finishPart("part", "original", 200000, async (src) => (same(await src.read(0, src.size), all.subarray(0, 200000)) ? "good" : "bad"));
  await B.quarantine("part", "original");
  out.quarantine = [(await B.quarantined()).length, await B.has("part", "original")];
  await B.put("i0", "thumb", mk(100, 1));
  out.usage = await B.usage(await st.localOnly()).then((u) => [u.thumb, u.original > n, u.files]);
  await st.housekeeping(Date.now(), (x) => x);
  await st.budgets();
  await st.checkSpace();
  await st.freeSpace((x) => x);
  await st.makeRoom(1, (x) => x);
  out.cleared = (await st.clearOriginals((x) => x)).count;
  await B.remove("i0", "thumb");
  out.leader = st.leader;
  out.mode = st.mode;
  out.backend = B.backend;
  out.events = [...new Set(events)].sort();
  st.close();
  try { st.db.transaction("meta"); out.closed = "open"; } catch (e) { out.closed = e.name; }
  if (mode === "memory") {
    out.again = [await HStore.exists(o), await HStore.open(o)];
    // always new: nothing of the one before; a second open of it gets nothing
    await make();
    await make();
    const [a, b] = await Promise.all([HStore.open(o), HStore.open(o)]);
    out.fresh = [ids(a), await a.meta("after"), a.info().counter, b];
    a.close();
    await make();
  }
  await HStore.wipe(o);
  out.wiped = await HStore.exists(o);
  return out;
}`;

/** Record every use of the browser's storage and of what tabs share. */
const SPIES = `(() => {
  const calls = window.__calls = [];
  const spy = (obj, name, label) => { if (!obj || !obj[name]) return; const f = obj[name]; obj[name] = function (...a) { calls.push(label); return f.apply(this, a); }; };
  for (const n of ["open", "deleteDatabase", "databases"]) spy(IDBFactory.prototype, n, "indexedDB." + n);
  for (const n of ["getDirectory", "estimate", "persist"]) spy(StorageManager.prototype, n, "navigator.storage." + n);
  if (window.LockManager) spy(LockManager.prototype, "request", "navigator.locks.request");
  for (const n of ["localStorage", "sessionStorage"]) {
    const d = Object.getOwnPropertyDescriptor(window, n);
    Object.defineProperty(window, n, { configurable: true, get() { calls.push(n); return d.get.call(window); } });
  }
  const BC = BroadcastChannel;
  window.BroadcastChannel = class extends BC { constructor(name) { calls.push("BroadcastChannel " + name); super(name); } };
  return true;
})()`;
/** What of the library is on disk in this tab's context. */
const DISK = `(async () => {
  const files = [];
  for await (const name of (await navigator.storage.getDirectory()).keys()) files.push(name);
  const dbs = (await indexedDB.databases()).map((d) => d.name);
  let records = 0;
  if (dbs.includes("gleanash-p2p")) {
    const db = await new Promise((res) => { const r = indexedDB.open("gleanash-p2p"); r.onsuccess = () => res(r.result); });
    for (const s of db.objectStoreNames) records += await new Promise((res) => { const c = db.transaction(s).objectStore(s).count(); c.onsuccess = () => res(c.result); });
    db.close();
  }
  return { files, records, other: dbs.filter((n) => n !== "gleanash-p2p") };
})()`;

try {
  br = await browser({ exe: EXE, profile, base: srv.base });
  const newTab = async ({ context, noLocks } = {}) => {
    const t = await br.tab({ context });
    if (noLocks) await t.s("Page.addScriptToEvaluateOnNewDocument", { source: "delete Navigator.prototype.locks; delete navigator.locks;" });
    await t.go("/");
    await t.until(`!!document.querySelector("#w-create")`, 20000);
    return t;
  };

  console.log("the memory database next to IndexedDB");
  {
    const t = await newTab({ context: await br.newContext() });
    const real = await t.js(`(async () => {
      const SCHEMA = { meta: {}, snap: {}, journal: { autoIncrement: true }, blobs: { keyPath: "k" }, chunks: {}, localonly: {} };
      const db = await new Promise((res, rej) => { const r = indexedDB.open("memdb-compare", 1); r.onupgradeneeded = () => { for (const [n, o] of Object.entries(SCHEMA)) r.result.createObjectStore(n, o); }; r.onsuccess = () => res(r.result); r.onerror = () => rej(r.error); });
      return (${SCRIPT})(db);
    })()`);
    const mem = await t.js(`(${SCRIPT})(HMemDb.open({ meta: {}, snap: {}, journal: { autoIncrement: true }, blobs: { keyPath: "k" }, chunks: {}, localonly: {} }))`);
    if (check(Array.isArray(real) && Array.isArray(mem) && real.length === 29 && real[28][0] === "closed", "the script ran to its end on both", { real, mem })) {
      const differ = real.map((x, i) => [x, mem[i]]).filter(([a, b]) => JSON.stringify(a) !== JSON.stringify(b));
      check(real.length === mem.length && !differ.length, `the same ${real.length} answers`, differ);
    }
    await t.close();
  }

  console.log("the store layer in both modes");
  let persistent = null;
  for (const noLocks of [false, true]) {
    const where = noLocks ? "without Web Locks" : "with Web Locks";
    for (const mode of noLocks ? ["memory"] : ["persistent", "memory"]) {
      const t = await newTab({ context: await br.newContext(), noLocks });
      const disk = await t.js(DISK);
      await t.js(SPIES);
      const out = await t.js(`(${LAYER})(${JSON.stringify(mode)})`);
      const calls = await t.js(`[...new Set(window.__calls)].sort()`);
      if (!check(out && typeof out === "object", `${mode}, ${where}: the script ran`, out)) { await t.close(); continue; }
      check(out.big.length === 0 && out.bigInDb.every((x) => !x.length), `${mode}, ${where}: large files read back by any range, in the database too`, [out.big, out.bigInDb]);
      if (mode === "persistent") {
        persistent = out;
        check(["indexedDB.open", "navigator.storage.getDirectory", "navigator.locks.request", "BroadcastChannel gleanash-store"].every((c) => calls.includes(c)), "persistent: the spies see its storage calls", calls);
      } else {
        check(calls.length === 0, `memory, ${where}: no indexedDB, OPFS, localStorage, sessionStorage, lock or channel`, calls);
        check(out.mode === "memory" && out.backend === "idb" && out.leader === true && out.closed === "InvalidStateError", `memory, ${where}: leads at once, files in its database, closed for good`, out);
        check(out.again[0] === false && out.again[1] === null && out.fresh[0] === 0 && !out.fresh[1] && out.fresh[2] === 0 && out.fresh[3] === null, `memory, ${where}: opened once; create() makes a new empty one`, [out.again, out.fresh]);
        const keys = ["before", "created", "keys", "commits", "local", "deleted", "epoch", "reset", "part", "finish", "quarantine", "usage", "cleared", "wiped"];
        const differ = keys.filter((k) => JSON.stringify(out[k]) !== JSON.stringify(persistent[k]));
        check(!differ.length, `memory, ${where}: the same results as the persistent store`, differ.map((k) => [k, persistent[k], out[k]]));
        check(JSON.stringify(await t.js(DISK)) === JSON.stringify(disk), `memory, ${where}: the disk is as before`, [disk, await t.js(DISK)]);
      }
      await t.close();
    }
  }
  {
    const t = await newTab({ context: await br.newContext() });
    const r = await t.js(`(async () => {
      await loadCore();
      const sleep = (ms) => new Promise((res) => setTimeout(res, ms));
      await HStore.create({ lib: "layer", keys: {}, mode: "memory" });
      const st = await HStore.open({ mode: "memory" });
      const events = [];
      st.on((e) => events.push(e.t));
      // Another tab holds the persistent store's locks, and logs out.
      navigator.locks.request("gleanash-store", () => new Promise(() => {}));
      navigator.locks.request("gleanash-leader", () => new Promise(() => {}));
      const wrote = await Promise.race([st.write(() => st.commit([{ t: "put", id: "x", kind: "i", v: "AAAA" }])).then(() => true), sleep(5000).then(() => false)]);
      new BroadcastChannel("gleanash-store").postMessage({ t: "wipe", tab: "other" });
      await sleep(300);
      const bad = [];
      for (const f of [() => HStore.create({ lib: "layer", keys: {}, mode: "Memory" }), () => HStore.open({ mode: "mem" }), () => HStore.wipe({ mode: "" }), () => HStore.exists({ mode: 1 })]) bad.push(await f().then(() => "accepted", (e) => e.message.startsWith("unknown store mode")));
      return { wrote, events, bad };
    })()`);
    check(r.wrote === true && !r.events.includes("wipe"), "memory: another tab's locks and its \"wipe\" do not reach it", r);
    check(r.bad && r.bad.every((x) => x === true), "a mode that is neither \"persistent\" nor \"memory\" is refused", r.bad);
    await t.close();
  }

  console.log("the app on a memory store");
  let t = await newTab();
  const asMemory = `(() => { const create = HStore.create, open = HStore.open; HStore.create = (a) => create({ ...a, mode: "memory" }); HStore.open = () => open({ mode: "memory" }); })()`;
  await t.js(asMemory);
  await t.js(`createLibrary("memory test", "memory password 1")`);
  check(await t.until(`!!L.store && !!S.lib && L.store.mode === "memory" && L.store.leader`), "library created in memory");
  const base = (await state(t)).info.counter; // library + device records
  const N = 700; // two compactions
  await t.js(`(async () => { for (let k = 0; k < ${N}; k++) await writeOps(() => HCore.call("merge.new_item", { h: libH(), clock: L.clock, now: Date.now(), id: "c" + k, name: "c" + k, file: { added: 1 } })); })()`);
  const s = await state(t);
  const dot = (k) => `${s.info.device}:${base + k + 1}`;
  check(s.ks.length === N && s.ks.every((k, i) => k === i && s.dots[k] === dot(k) && s.logged[k] === dot(k)) && s.info.counter === base + N && s.units < 300, `${N} commits: every one there with its dot and its own-edit log entry, journal compacted`, { n: s.ks.length, counter: s.info.counter, units: s.units });

  t = await storeChecks(t, check, {
    reopen: async (x) => x, // a memory store is not opened again
    partialDownload: async (x, TOTAL) => {
      const got = await x.js(`(async () => { const mk = ${data}; const all = mk(${TOTAL}, 3), B = L.store.blobs; let off = 0;
        while (off < ${TOTAL} * 0.4) { const n = Math.min(65536, ${TOTAL} - off); await B.appendPart("pc1", "original", off, all.subarray(off, off + n)); off += n; }
        const bad = await B.checkParts(); const m = await B.meta("pc1", "original");
        return { bad, ok: m.where === "part" && m.got === off }; })()`);
      check(got.ok && got.bad.length === 0, "a partial download adds up", got);
      return x;
    },
  });

  console.log("a follow of a rekey in memory");
  const items = (await fstate(t)).items;
  await t.js(`L.store.blobs.put("c0", "thumb", new Uint8Array([1, 2, 3, 4, 5]))`);
  for (let fr = 1; fr <= 2; fr++) {
    const want = await t.js(rekeyMe);
    const ok = await t.until(`memberDebug().epoch.n === ${want} && !memberDebug().follow && HCore.call("replica.ids", { h: L.store.h, kind: "i", live: true }).filter((i) => /^c\\d+$/.test(i)).length === ${items}`, 60000);
    const f = await fstate(t);
    check(ok && f.items === items && f.log >= items && new RegExp(`0${want}_[a-km-np-z2-9]{16}$`).test(f.dev), `follow ${fr}: in epoch ${want}, all ${items} items there, log kept`, f);
  }
  check(await t.js(`L.store.blobs.has("c0", "thumb")`), "the files stayed through the follows");

  const disk = await t.js(DISK);
  check(disk.records === 0 && disk.files.length === 0 && disk.other.length === 0, "nothing of the library on disk", disk);
  await t.s("Page.reload");
  check((await t.until(`!!document.querySelector("#w-create") && !L.store`, 20000)) && (await t.js(`HStore.open({ mode: "memory" })`)) === null, "after a reload there is no library");
  const csp = await t.js("JSON.stringify(window.__csp || [])");
  check(csp === "[]", "no CSP violations", csp);
} catch (e) {
  console.log("  FAIL exception: " + (e.stack || e));
  fails++;
} finally {
  if (br) await br.close();
  srv.close();
  await rmrf(tmp);
}
console.log(fails ? `${fails} FAILED` : "all checks passed");
process.exit(fails ? 1 : 0);
