// core.wasm through the app's loader (web/js/0-core.js) under Node: the ABI,
// errors, the durability gate, the decryption hand-off, edits, locks,
// snapshot/restore, deltas between two copies, and timings for a big library.
//   node web/tests/core_unit.mjs
import { loadCore, HCore, HCrypto, MiniSession, checker } from "./core_harness.mjs";

const { check, done } = checker();
const t0 = performance.now();
await loadCore();
console.log(`  core.wasm loaded in ${(performance.now() - t0).toFixed(0)} ms (incl. cargo up-to-date check)`);
const C = HCore.call;
const err = (op, a) => { try { C(op, a); return "no error"; } catch (e) { return e instanceof HCore.Error ? e.code : "JS " + e.message; } };

check(C("version").api === 1, "API version");
check(err("nope.x", {}) === "UnknownOp" && err("replica.new", { lib: 5 }) === "BadArgs" && err("replica.info", { h: 999 }) === "NoHandle", "errors have stable names");
check(err("replica.new", { lib: "", device: "d" }) === "BadArgs", "empty ids refused");

const dk = await HCrypto.aesKey(HCrypto.random(32));
const S = new MiniSession(C("replica.new", { lib: "L", device: "devA" }).h, dk, "devA");
const h = S.h;
C("replica.set_gated", { h, on: true });
await S.meta("library", "n", { name: "Lib" }, 1000);
check(err("replica.delta_for", { h, v: {} }) === "NotDurable" && err("replica.listing", { h }) === "NotDurable", "durability gate: nothing leaves before the mark");
check(C("replica.hello", { h }).v.devA === undefined && C("replica.hello", { h }).digest === null, "hello hides non-durable dots and the checksum");
C("replica.mark_durable", { h, n: 1 });
check(C("replica.hello", { h }).v.devA === 1 && typeof C("replica.hello", { h }).digest === "string", "after the mark: advertised");

// decryption hand-off
await S.write(() => C("merge.edit_folders", { h, clock: S.clock, now: 2000, actions: [{ a: "create", id: "F", name: "F" }] }));
const before = C("open.count", { h });
C("open.forget", { h });
check(C("open.count", { h }) === 0 && before > 0, "open.forget clears the cache");
check(err("merge.edit_folders", { h, clock: S.clock, now: 3000, actions: [{ a: "update", id: "F", name: "G" }] }) === "NeedOpen", "edits need the plaintexts: NeedOpen");
const pend = C("open.pending", { h });
check(pend.length === 2 && pend.every((p) => p.v && p.kind && Array.isArray(p.dot) && p.k === null), "open.pending: sealed text, kind, dot, key id", pend);
await S.open();
check(C("open.pending", { h }).length === 0, "after provide nothing is pending");
// a version that cannot be opened stays "cannot", not pending again
await S.write(() => C("merge.new_item", { h, clock: S.clock, now: 3000, id: "x", name: "x", file: { ext: "jpg", fk: "a", added: 1 }, folders: ["F"] }));
C("replica.commit", { h, ops: [{ t: "put", id: "junk", kind: "i", v: "AAAA" }] });
await S.open();
const v1 = C("merge.view", { h });
check(v1.broken.includes("junk") && v1.items.length === 1 && v1.unopened === 0, "undecryptable record reported as broken", v1.broken);
C("replica.commit", { h, ops: [{ t: "delete", id: "junk" }] });

// precondition
const ed = C("merge.edit_items", { h, clock: S.clock, now: 4000, ids: ["x"], patch: { name: "y" } });
await S.write(() => C("merge.edit_items", { h, clock: S.clock, now: 4001, ids: ["x"], patch: { star: 2 } }));
check(err("replica.commit", { h, ops: [{ t: "put", id: "x", kind: "i", v: "AAAA" }], expect: { x: ed.ops[0].base } }) === "Changed", "commit with stale base: Changed (nothing written)");
check((await S.view()).items[0].star === 2, "edit applied");

// lock, hidden, open, forget
const kid = HCrypto.newId();
const { lock, key } = await HCrypto.newLock(kid, "fpw", 1000);
await S.write(() => C("merge.edit_folders", { h, clock: S.clock, now: 5000, actions: [{ a: "lock", id: "F", kid, vault: { folder: "F", ...lock, created: 1 } }] }), new Map([[kid, key]]));
let v = await S.view();
check(v.hidden.includes("x") && v.vaults[kid].folder === "F", "locked folder hides its item");
S.vaults.set(kid, key);
v = await S.view();
check(v.items[0].vault === "F" && Object.keys(v.reseal).length === 0, "opened: visible, sealed with the folder key");
check(C("open.forget", { h, keys: [kid] }) === 1, "forget what one key opened");
S.vaults.delete(kid);

// snapshot / restore, digest check
const snapText = HCore.callText("replica.snapshot", JSON.stringify({ h }));
const r2 = JSON.parse(HCore.callText("replica.restore", `{"snapshot":${snapText}}`)).h;
check(C("replica.info", { h: r2 }).digest === C("replica.info", { h }).digest, "snapshot text restores to the same digest");
check(err("replica.restore", { snapshot: { ...JSON.parse(snapText), digest: "0000000000000000" } }) === "Digest", "a tampered snapshot is refused");

// two copies converge
C("replica.mark_durable", { h, n: 100 });
const B = new MiniSession(C("replica.new", { lib: "L", device: "devB" }).h, dk, "devB");
C("replica.apply_delta", { h: B.h, delta: C("replica.delta_for", { h, v: C("replica.hello", { h: B.h }).v }) });
check(C("replica.info", { h: B.h }).digest === C("replica.info", { h }).digest, "delta: same digest on both");
check(err("replica.apply_delta", { h: r2, delta: C("replica.delta_for", { h: B.h, v: { devZ: 3 } }) }) === "Gap", "a delta for a vector the receiver does not cover: Gap");
check(C("replica.peer_saw_more", { h, v: { devA: 999 } }) === true, "rollback detection (peer saw more of my id)");

// big library timings
const BIG = 5000;
const G = new MiniSession(C("replica.new", { lib: "G", device: "devG" }).h, dk, "devG");
let tm = performance.now();
for (let i = 0; i < BIG; i += 250) {
  await G.write(() => Array.from({ length: 250 }, (_, k) => C("merge.new_item", { h: G.h, clock: G.clock, now: 10000 + i + k, id: "i" + (i + k), name: "item " + (i + k), file: { ext: "jpg", fk: "k", size: 1000, added: i + k, has_thumb: true }, tags: ["t" + (k % 7)] })));
}
const tAdd = performance.now() - tm;
C("open.forget", { h: G.h });
tm = performance.now();
await G.open();
const tOpen = performance.now() - tm;
tm = performance.now();
const gv = C("merge.view", { h: G.h });
const tView = performance.now() - tm;
tm = performance.now();
const st = HCore.callText("replica.snapshot", JSON.stringify({ h: G.h }));
const tSnap = performance.now() - tm;
tm = performance.now();
HCore.callText("replica.restore", `{"snapshot":${st}}`);
const tRestore = performance.now() - tm;
check(gv.items.length === BIG, `${BIG} items: seal+commit ${tAdd.toFixed(0)} ms, decrypt all ${tOpen.toFixed(0)} ms, view ${tView.toFixed(0)} ms, snapshot ${(st.length / 1e6).toFixed(1)} MB in ${tSnap.toFixed(0)} ms, restore ${tRestore.toFixed(0)} ms`);
check(tView < 3000, "view of the big library under 3 s");
// merge.changes (P5): the kept view; the first call has everything, then only what moved.
tm = performance.now();
const c0 = C("merge.changes", { h: G.h });
const tCh0 = performance.now() - tm;
check(c0.full && c0.items.length === BIG && JSON.stringify(c0.items) === JSON.stringify(gv.items) && JSON.stringify(c0.folders) === JSON.stringify(gv.folders), "merge.changes: first call = merge.view");
await G.write(() => C("merge.edit_items", { h: G.h, clock: G.clock, now: 99999, keys: [], ids: ["i7"], patch: { name: "seven" } }));
await G.open();
tm = performance.now();
const c1 = C("merge.changes", { h: G.h });
const tCh1 = performance.now() - tm;
check(!c1.full && c1.items.length === 1 && c1.items[0].name === "seven" && !c1.removed.length && !c1.tree, "merge.changes after one edit: just that item", c1.items.length);
check(JSON.stringify(C("merge.view", { h: G.h }).items.find((x) => x.id === "i7")) === JSON.stringify(c1.items[0]), "… equal to the full merge");
await G.write(() => [{ id: "i8", delete: true, base: C("replica.record", { h: G.h, id: "i8" }).vers.map((x) => x.dot) }]);
const c2 = C("merge.changes", { h: G.h });
check(c2.items.length === 0 && c2.removed.length === 1 && c2.removed[0] === "i8", "merge.changes after a deletion: removed", c2);
check(C("merge.changes", { h: G.h, all: true }).items.length === BIG - 1, "merge.changes with all: every item again");
console.log(`  (merge.changes: first ${tCh0.toFixed(0)} ms, after one edit ${tCh1.toFixed(1)} ms)`);

// pure helpers
check(C("merge.access", { vers: [{ dot: ["a", 1], v: "" }], key: "V", keys: ["V"] }).access === "reseal", "access → reseal");
check(C("hlc.parse", { s: "0000000000a0001dev" }).dev === "dev" && C("hlc.ms_of", { s: "x" }) === 0, "hlc helpers");
const ck = C("clock.new", { device: "q" }).h;
const s1 = C("clock.tick", { h: ck, now: 5 }), s2 = C("clock.tick", { h: ck, now: 1 });
check(s2 > s1, "clock ticks forward even when the wall clock goes back");
// "원본은 ○○에 있음 · 오프라인": the rule the desktop uses too (gleanash_sync::where_original)
const devs = [{ id: "me", role: "cache" }, { id: "pc", role: "archive" }, { id: "nas", role: "archive" }, { id: "tab", role: "cache" }];
const where = (online) => C("sync.where_original", { devices: devs, me: "me", online }).join(",");
check(where([]) === "pc,nas" && where(["pc"]) === "nas" && where(["pc", "nas"]) === "tab" && where(["pc", "nas", "tab"]) === "", "where an original is: offline archives, else other offline devices, never a connected one");

// Eviction on an archive's word only while it was seen alive within 7 days, by this device's clock
// (`wall`, Date.now() in the app), or when two archives acknowledged it (N2).
{
  const DAY = 864e5, T0 = 1_800_000_000_000;
  const mk = (state) => {
    const lh = C("replica.new", { lib: "LE", device: "phone" }).h;
    C("replica.commit", { h: lh, ops: [{ t: "put", id: "photo1", kind: "i", v: "s1" }, { t: "put", id: "photo2", kind: "i", v: "s2" }] });
    return { lh, s: C("sync.new", { lib: lh, cfg: { role: "cache" }, state }).s, now: 1000, saved: state };
  };
  const feed = (e, wall, input, msg) => {
    e.now += 10;
    const r = JSON.parse(HCore.callText("sync.feed", JSON.stringify({ s: e.s, lib: e.lh, now: e.now, wall, in: input }) + "\n" + (msg ? JSON.stringify(msg) : "")));
    for (const a of r.acts) if (a.act === "save_state") e.saved = a.json;
  };
  const up = (e, wall, peer, device) => {
    feed(e, wall, { in: "peer_up", peer, device, kind: "desktop", path: "direct" });
    feed(e, wall, { in: "message", peer, t: "hello" }, { t: "hello", lib: "LE", device, v: {}, h: {}, digest: "", role: "archive", proto: 1 });
  };
  const have = (e, wall, peer, id, fk) => feed(e, wall, { in: "message", peer, t: "blob_have" }, { t: "blob_have", id, kind: "original", verified: true, fk });
  const may = (e, wall, id = "photo1", fk = "k1") => C("sync.may_evict", { s: e.s, lib: e.lh, ids: [id], fks: { [id]: fk }, wall }).length === 1;
  const e = mk(null);
  up(e, T0, "p1", "pc");
  have(e, T0, "p1", "photo1", "k1");
  check(may(e, T0) && may(e, T0 + 30 * DAY), "an archive connected now counts");
  feed(e, T0, { in: "peer_down", peer: "p1" });
  check(may(e, T0 + 6 * DAY) && !may(e, T0 + 7 * DAY) && !may(e, T0 + 99 * DAY), "seen 7 days ago or more: its word alone no longer drops a copy");
  check(!may(e, T0 - 1) && !may(e, T0 - 3 * DAY), "a clock that went back does not make the old sighting fresh");
  feed(e, T0 + 8 * DAY, { in: "tick" });
  const st = C("sync.status", { s: e.s, lib: e.lh });
  check(st.archives_unseen && st.archives_unseen.length === 1 && st.archives_unseen[0].device === "pc" && st.archives_unseen[0].days === 8, "status names the archive not seen (for the notice)", st.archives_unseen);
  // Restart from the saved state: the sighting is kept.
  feed(e, T0 + 8 * DAY, { in: "tick" });
  e.now += 10_000;
  feed(e, T0 + 8 * DAY, { in: "tick" });
  const e2 = mk(e.saved);
  check(JSON.parse(e.saved).seen["d:pc"].at === T0 && may(e2, T0 + DAY) && !may(e2, T0 + 7 * DAY), "sightings survive a restart (SyncState)");
  // Two archives (member ids) for the same key count without being seen.
  // (model signing keys of the real size: a member id is SHA-384 of a 2592-byte ML-DSA-87 key)
  const card = (n) => ({ sign: Buffer.from(new Array(2592).fill(n)).toString("base64"), rk: "E", cert: { by: "", epoch: { n: 0 }, at: 0, sig: "" } });
  const e3 = mk(null);
  for (const [p, d, n] of [["p1", "pc", 1], ["p2", "nas", 2]]) {
    feed(e3, T0, { in: "peer_up", peer: p, device: d, kind: "desktop", path: "direct" });
    feed(e3, T0, { in: "message", peer: p, t: "hello" }, { t: "hello", lib: "LE", device: d, v: {}, h: {}, digest: "", role: "archive", proto: 1, chain: [card(n)] });
    have(e3, T0, p, "photo1", "k1");
    have(e3, T0, p, "photo2", n === 1 ? "k1" : "k9");
    feed(e3, T0, { in: "peer_down", peer: p });
  }
  check(may(e3, T0 + 60 * DAY) && !may(e3, T0 + 60 * DAY, "photo2"), "two archives for the key: evictable unseen; one for the key: kept");
  for (const x of [e, e2, e3]) { C("sync.free", { s: x.s }); C("obj.free", { h: x.lh }); }
}
const objs = C("obj.count");
for (const x of [h, r2, B.h, G.h, ck, S.clock, B.clock, G.clock]) C("obj.free", { h: x });
check(C("obj.count") === objs - 8, "handles are freed");
done();
