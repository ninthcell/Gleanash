// The store (web/js/1a-store.js) checked from a page that has a library open:
// shared by store_crash.mjs (the persistent store, real IndexedDB and OPFS)
// and store_memory.mjs (the memory mode).

export const data = `(n, s) => { const u = new Uint8Array(n); for (let i = 0; i < n; i++) u[i] = (i * 31 + s) & 255; return u; }`;

/** The page's view of the c<k> items: { ks: sorted k, dots: {k: "dev:n"}, info }. */
export const state = (t) => t.js(`(async () => {
  const ids = HCore.call("replica.ids", { h: L.store.h, kind: "i", live: true }).filter((x) => /^c\\d+$/.test(x));
  const dots = {};
  for (const id of ids) { const r = HCore.call("replica.record", { h: L.store.h, id }); dots[id.slice(1)] = r.vers[0].dot.join(":"); }
  // The own-edit log's creations of c<k> (with their dots): exactly the commits that are there.
  const logged = {};
  for (const e of L.store.log) if (e.op === "create" && /^c\\d+$/.test(e.id)) logged[e.id.slice(1)] = e.dot.join(":");
  return { ks: ids.map((x) => +x.slice(1)).sort((a, b) => a - b), dots, logged, info: L.store.info(), units: L.store.units, seq: L.store.seq };
})()`);

// A rekey from my epoch, issued by a second identity this device certifies for it (as a pairing
// would), listing both, cut empty: the fresh replica holds the base at once and the whole log is
// replayed onto it (every c<k> is re-created from the log).
export const rekeyMe = `(async () => {
  const lib = L.store.lib, me = memberDebug().me, at = curEpoch(), now = Date.now();
  // The product's issuing path (1e-member.js issueNow): a synthetic issuer, one recipient wrap per member.
  const x = await newIdent();
  const xid = HCore.call("member.id", { sign: x.signPub });
  const certIn = HCore.call("member.cert_input", { lib, sign: x.signPub, rk: x.rkPub, by: me, epoch: at, at: now });
  const sig = await identSign(MB.m.ident, certIn);
  const members = { [me]: MB.m.chain, [xid]: [...MB.m.chain, { sign: x.signPub, rk: x.rkPub, cert: { by: me, epoch: at, at: now, sig } }] };
  const d = HCore.call("rekey.draft", { lib, from: at, issuer: xid, at: now, cut: {}, members, removed: [] });
  const raw = HCrypto.random(32);
  try {
    for (const w of d.wraps) d.doc.wraps[w.member] = await identWrap(w.rk, w.aad, raw);
    const input = HCore.call("rekey.signing_input", { doc: d.doc }).input;
    d.doc.sig = await identSign(x, input);
  } finally { raw.fill(0); }
  memberRun(() => memberDocsArrived([d.doc], []));
  return at.n + 1;
})()`;
export const fstate = (x) => x.js(`(() => { const s = { e: memberDebug().epoch.n, follow: !!memberDebug().follow, dev: L.store.device, items: HCore.call("replica.ids", { h: L.store.h, kind: "i", live: true }).filter((i) => /^c\\d+$/.test(i)).length, log: L.store.log.filter((e) => e.op === "create" && /^c\\d+$/.test(e.id)).length }; return s; })()`);

/**
 * Journal failure, resumable files, deletion of dead files, LRU budgets, files in the database, a download finished and
 * checked. `reopen(t)`: the library opened again, where the mode can (returns the tab). `partialDownload(t, total)`:
 * leaves download "pc1" partial (returns the tab). Returns the tab.
 */
export async function storeChecks(t, check, { reopen, partialDownload }) {
  console.log("store checks");
  const failed = await t.js(`(async () => {
    const before = L.store.info();
    const orig = L.store.append;
    L.store.append = async () => { throw new Error("disk full (simulated)"); };
    let err = "";
    try { await writeOps(() => HCore.call("merge.new_item", { h: libH(), clock: L.clock, now: Date.now(), id: "nope", name: "nope", file: {} })); } catch (e) { err = e.message; }
    L.store.append = orig;
    const mid = L.store.info();
    const r = await writeOps(() => HCore.call("merge.new_item", { h: libH(), clock: L.clock, now: Date.now(), id: "yes", name: "yes", file: {} }));
    return { err, same: mid.counter === before.counter && mid.digest === before.digest, absent: !HCore.call("replica.record", { h: L.store.h, id: "nope" }), next: r.dots[0][1] === before.counter + 1 };
  })()`);
  check(failed.err === "disk full (simulated)" && failed.same && failed.absent && failed.next, "a journal write that fails: error, state exactly as before (reloaded from disk), next commit fine", failed);

  const part1 = await t.js(`(async () => { const mk = ${data}; const inc = await L.store.blobs.incoming("res1", "original", 300000);
    await inc.write(0, mk(300000, 7).subarray(0, 120000));
    let bad = ""; try { await inc.write(200000, mk(10, 1)); } catch (e) { bad = e.message; }
    return { offset: inc.offset, bad: !!bad, has: await L.store.blobs.has("res1", "original") }; })()`);
  check(part1.offset === 120000 && part1.bad && !part1.has, "incoming file: written in part, out-of-order write refused, not readable yet", part1);
  t = await reopen(t);
  const part2 = await t.js(`(async () => { const mk = ${data}; const inc = await L.store.blobs.incoming("res1", "original", 300000);
    const off = inc.offset; await inc.write(off, mk(300000, 7).subarray(off)); await inc.finish();
    const got = await L.store.blobs.read("res1", "original"), want = mk(300000, 7);
    return { off, same: got.length === want.length && got.every((b, i) => b === want[i]), backend: L.store.blobs.backend }; })()`);
  check(part2.off === 120000 && part2.same, `incoming file resumes at its offset when opened again and completes (${part2.backend})`, part2);

  const gc = await t.js(`(async () => {
    const live = "c0", now = Date.now(), day = 86400000;
    await L.store.blobs.put("dead1", "thumb", new Uint8Array(10));
    await L.store.blobs.put(live, "thumb", new Uint8Array(10));
    await L.store.housekeeping(now);
    const marked = (await L.store.blobs.meta("dead1", "thumb")).dead === now;
    const kept = await L.store.blobs.has("dead1", "thumb");
    await L.store.housekeeping(now + 29 * day);
    const kept29 = await L.store.blobs.has("dead1", "thumb");
    await L.store.housekeeping(now + 31 * day);
    return { marked, kept, kept29, gone: !(await L.store.blobs.has("dead1", "thumb")), liveKept: await L.store.blobs.has(live, "thumb"), resKept: await L.store.blobs.has("res1", "original") };
  })()`);
  check(gc.marked && gc.kept && gc.kept29 && gc.gone && gc.liveKept, "files of dead items: marked, kept 30 days, then deleted; live ones kept", gc);

  const lru = await t.js(`(async () => {
    const B = L.store.blobs;
    for (const m of await B.all()) await B.remove(m.id, m.kind);
    for (let i = 1; i <= 5; i++) { await B.put("t" + i, "thumb", new Uint8Array(400)); await new Promise((r) => setTimeout(r, 5)); }
    await B.read("t1", "thumb"); // recently used
    await B.put("loc1", "original", new Uint8Array(2000));
    await B.put("seen1", "original", new Uint8Array(2000));
    await B.put("kept1", "original", new Uint8Array(2000));
    await L.store.addLocal(["loc1"]);
    // Without the engine saying so (role cache, acknowledged for this key: A2) no original goes.
    const none = await B.evict({ thumbBudget: 1000, originalBudget: 1000 }, await L.store.localOnly());
    const keptAll = (await B.all()).filter((m) => m.kind === "original").length === 3;
    // The engine allows seen1 only (and would never allow loc1: it is asked about the others only).
    const asked = [];
    const out = await B.evict({ thumbBudget: 1000, originalBudget: 1000 }, await L.store.localOnly(), (ids) => { asked.push(...ids); return ids.filter((id) => id === "seen1"); });
    const left = (await B.all()).map((m) => m.k).sort();
    return { out: out.sort(), left, none: none.filter((k) => k.endsWith("original")), keptAll, askedLoc: asked.includes("loc1") };
  })()`);
  check(JSON.stringify(lru.left) === JSON.stringify(["kept1/original", "loc1/original", "t1/thumb", "t5/thumb"]) && lru.out.includes("seen1/original") && lru.none.length === 0 && lru.keptAll && !lru.askedLoc, "LRU: oldest previews over budget evicted (recently read kept); originals only those the engine allows (A2: none without it), local-only originals never", lru);

  const idb = await t.js(`(async () => {
    const B = new HStore.Blobs(L.store); // not initialised: no OPFS → IndexedDB
    const u = new Uint8Array(70000).map((_, i) => i & 255);
    await B.put("f1", "original", u);
    const a = await B.read("f1", "original");
    const inc = await B.incoming("f2", "thumb", 1000);
    await inc.write(0, u.subarray(0, 600)); await inc.write(600, u.subarray(600, 1000)); await inc.finish();
    const b = await B.read("f2", "thumb");
    return { backend: B.backend, a: a.length === 70000 && a[69999] === u[69999], b: b.length === 1000 && b[999] === u[999] };
  })()`);
  check(idb.backend === "idb" && idb.a && idb.b, "IndexedDB fallback for files (whole and incoming)", idb);

  const TOTAL = 24000000;
  t = await partialDownload(t, TOTAL);
  const pf = await t.js(`(async () => { const mk = ${data}; const all = mk(${TOTAL}, 3), B = L.store.blobs; let off = (await B.meta("pc1", "original")).got;
    while (off < ${TOTAL}) { const n = Math.min(65536, ${TOTAL} - off); await B.appendPart("pc1", "original", off, all.subarray(off, off + n)); off += n; }
    const v = await B.finishPart("pc1", "original", ${TOTAL}, async (src) => { const b = await src.read(0, src.size); return b.length === all.length && b.every((x, i) => x === all[i]) ? "good" : "bad"; });
    const got = await B.read("pc1", "original");
    // A download that does not pass its check is not kept.
    await B.appendPart("pc2", "original", 0, all.subarray(0, 1000));
    const v2 = await B.finishPart("pc2", "original", 1000, async () => "bad");
    // A part whose record claims more than its pieces hold starts over.
    await B.appendPart("pc3", "original", 0, all.subarray(0, 5000));
    const m3 = await B.meta("pc3", "original");
    await new Promise((res) => { const tx = L.store.db.transaction("blobs", "readwrite"); tx.objectStore("blobs").put({ ...m3, got: 9000 }); tx.oncomplete = res; });
    B.parts.clear();
    const dropped = await B.checkParts();
    return { v, whole: !!got && got.length === all.length && got[12345] === all[12345], v2, kept2: !!(await B.meta("pc2", "original")), dropped, gone3: !(await B.meta("pc3", "original")) }; })()`);
  check(pf.v === "good" && pf.whole && pf.v2 === "bad" && !pf.kept2 && pf.dropped.join() === "pc3/original" && pf.gone3, "resumed download completes and is checked; a failed check is not kept; a part that does not add up starts over", pf);

  // A finished download's pieces are deleted after its record, a slice at a time (`sweep`);
  // pieces left over when the tab closed meanwhile go at the next check (every engine start). The file stays whole.
  const sw = await t.js(`(async () => {
    const B = L.store.blobs, k = "pc1/original", sleep = (ms) => new Promise((r) => setTimeout(r, ms));
    if (!B.dir) return { skip: true };
    const count = () => new Promise((res) => { const q = L.store.db.transaction("chunks", "readonly").objectStore("chunks").count(B.chunkRange(k)); q.onsuccess = () => res(q.result); });
    for (let i = 0; i < 500 && ((await count()) > 0 || (await B.meta("pc1", "original")).sweep); i++) await sleep(20);
    const swept = { left: await count(), mark: !!(await B.meta("pc1", "original")).sweep };
    await new Promise((res) => { const tx = L.store.db.transaction(["blobs", "chunks"], "readwrite"); const st = tx.objectStore("chunks");
      for (let i = 0; i < 1200; i++) st.put(new Uint8Array(10), [k, i * 65536]);
      const bs = tx.objectStore("blobs"); const g = bs.get(k); g.onsuccess = () => bs.put({ ...g.result, sweep: 1 }); tx.oncomplete = res; });
    const before = await count();
    const dropped = await B.checkParts();
    const m = await B.meta("pc1", "original"), got = await B.read("pc1", "original");
    return { swept, before, after: await count(), mark: !!m.sweep, where: m.where, dropped, whole: !!got && got.length === ${TOTAL} }; })()`);
  check(sw.skip || (sw.swept.left === 0 && !sw.swept.mark && sw.before === 1200 && sw.after === 0 && !sw.mark && sw.where === "opfs" && sw.dropped.length === 0 && sw.whole), "a finished download's pieces are deleted after it is stored, and leftovers at the next check; the file stays", sw);

  // The check runs before the app connects, so it reads the keys and only the pieces whose length the keys do not give (reading
  // every piece of 1.4 GB of partial downloads held the connection back 14 s on a phone). What it drops is the same.
  const walk = await t.js(`(async () => {
    const B = L.store.blobs, P = 65536, keep = {};
    const S = Object.getPrototypeOf(L.store.db.transaction("chunks", "readonly").objectStore("chunks")); // IDBObjectStore, or the memory one
    const make = async (id, sizes) => { let off = 0; for (const n of sizes) { await B.appendPart(id, "original", off, new Uint8Array(n)); off += n; } };
    const whole = Array.from({ length: 40 }, () => P);
    await make("pw1", [...whole, 1000]);          // as a download leaves it
    await make("pw2", [1000, P, 500, P, P]);      // odd pieces (a holder that reads otherwise)
    let values = 0;
    for (const name of ["get", "getAll", "openCursor"]) {
      keep[name] = S[name];
      S[name] = function (...a) { const r = keep[name].apply(this, a); if (this.name === "chunks") r.addEventListener("success", () => { const v = r.result; values += !v ? 0 : name === "getAll" ? v.length : 1; }); return r; };
    }
    const intact = await B.checkParts();
    Object.assign(S, keep);
    const cut = (id, off) => new Promise((res) => { const tx = L.store.db.transaction("chunks", "readwrite"); tx.objectStore("chunks").delete([id + "/original", off]); tx.oncomplete = res; });
    await make("pw3", [...whole]); await cut("pw3", 0);          // the first piece is gone
    await make("pw4", [...whole]); await cut("pw4", 20 * P);     // one in the middle
    await make("pw5", [...whole]); await cut("pw5", 39 * P);     // the last one
    await make("pw6", [...whole]); await cut("pw6", 1000);       // (no such key: it stays whole)
    await make("pw7", [1000, 500, P]); await cut("pw7", 1000);   // a short one between others
    B.parts.clear();
    const dropped = (await B.checkParts()).sort();
    for (const id of ["pw1", "pw2", "pw6"]) await B.abortPart(id, "original");
    return { intact, values, dropped };
  })()`);
  check(walk.intact.length === 0 && walk.values <= 8, "the check of intact partial downloads reads only the pieces whose length the keys do not give", walk);
  check(walk.dropped.join() === "pw3/original,pw4/original,pw5/original,pw7/original", "a part with a piece missing (first, middle, last, a short one) starts over", walk);
  return t;
}
