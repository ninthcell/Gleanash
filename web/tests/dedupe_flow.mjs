// Equal content shown as one in the web app, end to
// end: the app as built, in headless Edge, joined to a library whose other
// device ("B") runs here in Node on the same core.wasm and Web Crypto code
// (web/tests/core_harness.mjs). Deltas are carried by hand between B's
// replica and the page's store (the same apply path the sync engine uses), so
// "offline" is simply not carrying them yet. No relay.
//
//  1. both add the same file while offline → one entry with both sides'
//     tags and folders, on both devices (E4b, G2/G3)
//  2. an edit of the merged entry shows on B and survives a reload (G6)
//  3. a smaller id with the same content arrives while the entry is selected
//     and open in the viewer: selection and viewer follow; a stale-id edit
//     still reaches the entry
//  4. two old duplicates without a hash, one trashed: both devices back-fill
//     the hash at once → they converge on one entry, not in the trash (G5);
//     trashing the merged entry trashes it
//  5. a copy inside a locked folder stays apart from the one outside; B,
//     without the folder key, sees nothing different (G7)
//  6. adding a file already in the library (in the trash): no new record,
//     restored, the add's folder applied
//  7. 정리: one record left, everything in it, on both devices
//
//   node web/tests/dedupe_flow.mjs [browser.exe]
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";
import { loadCore, HCore, HCrypto, MiniSession } from "./core_harness.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 500))); if (!ok) fails++; return ok; };
const J = JSON.stringify;
const C = (op, a) => HCore.call(op, a);
const te = new TextEncoder();
const hash = async (bytes) => HCrypto.b64e(new Uint8Array(await crypto.subtle.digest("SHA-256", bytes)));

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-dedupe-"));
const OUT = path.join(tmp, "dist");
const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${OUT}`], { encoding: "utf8" });
if (r.status !== 0) { console.error(r.stderr); process.exit(1); }
const srv = await serveDist(OUT);
const profile = path.join(tmp, "profile");
fs.mkdirSync(profile);
let br = null;

try {
  await loadCore();
  // ---------------------------------------------------------------- device B (Node) makes the library
  const PW = "dedupe library pw";
  const raw = HCrypto.random(32);
  const bundle = await HCrypto.newBundle(PW, raw);
  const dk = await HCrypto.aesKey(raw);
  // A library id of the current format (the app opens no other): bound to a model ML-DSA-87 key.
  const lib = C("member.bound_lib", { sign: Buffer.alloc(2592, 7).toString("base64") });
  const B = new MiniSession(C("replica.new", { lib, device: "devbnode0001" }).h, dk, "devbnode0001");
  const now = () => Date.now();
  await B.meta("library", "n", { name: "중복 테스트", keys: bundle });
  const bAdd = (id, name, file, extra = {}) => B.write(() => C("merge.new_item", { h: B.h, clock: B.clock, now: now(), id, name, file: { ext: "png", mime: "image/png", added: now(), ...file }, ...extra }));
  const bEdit = (ids, patch) => B.write(() => C("merge.edit_items", { h: B.h, clock: B.clock, now: now(), keys: B.keys(), ids, patch }));
  // B's merged view kept like the app keeps it (merge.changes builds the content index).
  const bView = async () => { await B.open(); C("merge.changes", { h: B.h, keys: B.keys(), all: true }); return C("merge.view", { h: B.h, keys: B.keys() }); };

  br = await browser({ exe: EXE, profile, base: srv.base });
  const a = await br.tab();
  await a.go("/");
  check(await a.js(`joinLibrary(${J({ lib, salt: bundle.salt, iter: bundle.iter, wrapped_dk: bundle.wrapped_dk, relay: "" })}, ${J(PW)})`) === true, "the browser joins B's library");
  await a.js(`enterLibrary()`);
  // Carry what each side lacks (both directions), then let the page re-merge.
  const carry = async () => {
    const pv = await a.js(`HCore.call("replica.hello", { h: libH() }).v`);
    const d = C("replica.delta_for", { h: B.h, v: pv });
    const res = await a.js(`(async () => { await L.store.applyDelta(${J(d)}); await refreshLib(); return true; })()`);
    if (res !== true) throw new Error("apply in page: " + res);
    const d2 = await a.js(`HCore.call("replica.delta_for", { h: libH(), v: ${J(C("replica.hello", { h: B.h }).v)} })`);
    C("replica.apply_delta", { h: B.h, delta: d2 });
    await B.open();
  };
  await carry();
  check(await a.until(`!!S.lib && S.lib.name === "중복 테스트"`, 20000), "library record arrived in the page");
  const page = (expr) => a.js(expr);
  const entries = (ch) => page(`S.lib.items.filter((i) => i.ch === ${J(ch)}).map((i) => ({ id: i.id, members: i.members, tags: i.tags, folders: [...i.folders].sort(), name: i.name, deleted: i.deleted, star: i.star, vault: i.vault }))`);
  const records = () => page(`HCore.call("replica.ids", { h: libH(), kind: "i", live: true }).length`);

  // ---------------------------------------------------------------- 1. offline adds of the same file
  console.log("1: the same file added on both devices while offline");
  const FA = await page(`createFolder("From web").then((f) => f.id)`);
  const FB = await page(`createFolder("From B").then((f) => f.id)`);
  await carry();
  const X = te.encode("the very same picture bytes \u0000 1");
  const chX = await hash(X);
  const xa = await page(`addLocalFile(new File([new Uint8Array(${J([...X])})], "same.png", { type: "image/png" }), { folders: [${J(FA)}], tags: ["web"] }, null).then(async (id) => { await refreshLib(); return id; })`);
  const fkB = HCrypto.newFileKey();
  const xb = "zzzz" + HCrypto.newId().slice(4);
  await bAdd(xb, "same", { fk: fkB, ch: chX, size: X.length }, { folders: [FB], tags: ["desk"] });
  check(chX === (await page(`S.lib.item(${J(xa)}).ch`)), "page hash (crypto.subtle in the app) = B's hash", await page(`S.lib.item(${J(xa)})`));
  await carry();
  let e = await entries(chX);
  const rep1 = [xa, xb].sort()[0];
  check(e.length === 1 && e[0].id === rep1 && J(e[0].members) === J([xa, xb].sort()), "page: one entry, the smaller id represents it", e);
  check(e.length === 1 && J(e[0].tags) === J(["desk", "web"]) && J(e[0].folders) === J([FA, FB].sort()), "page: both sides' tags and folders", e);
  let bv = await bView();
  let be = bv.items.filter((i) => i.file.ch === chX);
  check(be.length === 1 && J(be[0].tags) === J(["desk", "web"]) && be[0].members.length === 2, "B: one entry, both tags", be);
  check((await records()) >= 2, "the store keeps both records (merging writes nothing)");

  // ---------------------------------------------------------------- 2. edit of the merged entry
  console.log("2: an edit of the merged entry");
  await page(`editItems([${J(rep1)}], { name: "merged on web", remove_tags: ["desk"], star: 4 })`);
  await carry();
  bv = await bView();
  be = bv.items.filter((i) => i.file.ch === chX);
  check(be.length === 1 && be[0].name === "merged on web" && J(be[0].tags) === J(["web"]) && be[0].star === 4, "B shows the edit", be);
  check(bv.items.length && Object.values(C("merge.view", { h: B.h, keys: [] }).items).length >= 1, "B's view is fine");
  await a.go("/");
  check(await a.until(`!!S.lib && S.lib.items.some((i) => i.ch === ${J(chX)})`, 20000), "page reloaded");
  e = await entries(chX);
  check(e.length === 1 && e[0].name === "merged on web" && J(e[0].tags) === J(["web"]), "the edit survives a reload", e);

  // ---------------------------------------------------------------- 3. representative change under a selection
  console.log("3: a smaller id with the same content while the entry is selected and open");
  await page(`(() => { S.sel = new Set([${J(rep1)}]); refresh(); const i = S.list.findIndex((x) => x.id === ${J(rep1)}); openViewer(i); return i; })()`);
  check(await a.until(`!!document.querySelector(".viewer")`, 5000), "viewer open on the entry");
  const small = "2222" + HCrypto.newId().slice(4);
  await bAdd(small, "smallest", { fk: HCrypto.newFileKey(), ch: chX, size: X.length }, { tags: ["small"] });
  await carry();
  const st3 = await page(`({ sel: [...S.sel], list: S.list.filter((x) => x.ch === ${J(chX)}).map((x) => x.id), replaced: L.replaced.get(${J(rep1)}), title: document.querySelector("#v-title").textContent })`);
  check(J(st3.sel) === J([small]) && st3.replaced === small, "the selection follows the new representative", st3);
  check(J(st3.list) === J([small]), "the viewer's list shows the entry under its new id", st3);
  await page(`closeAll()`);
  // A stale id (the old representative) still edits the whole entry.
  await page(`editItems([${J(rep1)}], { add_tags: ["by-old-id"] })`);
  e = await entries(chX);
  check(e.length === 1 && e[0].id === small && e[0].tags.includes("by-old-id") && e[0].members.length === 3, "an edit by the old id reaches the entry", e);

  // ---------------------------------------------------------------- 4. back-fill by two devices at once, trash rule
  console.log("4: old duplicates without a hash, one trashed; both devices back-fill at once");
  const Y = te.encode("an old picture, imported twice");
  const chY = await hash(Y);
  const [y1, y2] = ["yold" + HCrypto.newId().slice(4), "yold" + HCrypto.newId().slice(4)];
  const fk1 = HCrypto.newFileKey(), fk2 = HCrypto.newFileKey();
  await bAdd(y1, "old one", { fk: fk1, size: Y.length });
  await bAdd(y2, "old two", { fk: fk2, size: Y.length });
  await bEdit([y1], { trash: true });
  // The page holds both originals too (an archive): sealed the app's way.
  const s1 = HCrypto.b64e(await HCrypto.sealFile(fk1, y1, "original", Y)), s2 = HCrypto.b64e(await HCrypto.sealFile(fk2, y2, "original", Y));
  await page(`(async () => { L.noBackfill = true; await L.store.blobs.put(${J(y1)}, "original", HCrypto.b64d(${J(s1)})); await L.store.blobs.put(${J(y2)}, "original", HCrypto.b64d(${J(s2)})); return true; })()`);
  await carry();
  check((await page(`[${J(y1)}, ${J(y2)}].map((id) => !!itemById(id))`)).every(Boolean), "two separate entries before the hashes are known");
  // Both back-fill before seeing each other's.
  const nPage = await page(`backfillHashes(500)`);
  await B.write(() => C("merge.backfill", { h: B.h, clock: B.clock, now: now(), keys: [], fills: [{ id: y1, fk: fk1, ch: chY }, { id: y2, fk: fk2, ch: chY }] }));
  check(nPage === 2, "the page back-filled both", nPage);
  await carry();
  const dig = async () => [await page(`HCore.call("replica.hello", { h: libH() }).digest`), C("replica.hello", { h: B.h }).digest];
  const [d1, d2] = await dig();
  check(d1 === d2, "converged: equal digests after both back-fills", { d1, d2 });
  e = await entries(chY);
  bv = await bView();
  be = bv.items.filter((i) => i.file.ch === chY);
  check(e.length === 1 && !e[0].deleted && be.length === 1 && be[0].deleted === 0, "one entry, not in the trash: trashing one old duplicate does not trash the merged entry", { e, be });
  check((await page(`backfillHashes(500)`)) === 0, "nothing left to back-fill");
  await page(`(async () => { S.sel = new Set([${J(e[0].id)}]); await batch("trash", {}, ""); })()`);
  e = await entries(chY);
  await carry();
  bv = await bView();
  check(e.length === 1 && e[0].deleted && bv.items.filter((i) => i.file.ch === chY)[0].deleted > 0, "trashing the merged entry trashes it (both devices)", e);

  // ---------------------------------------------------------------- 5. locked folder
  console.log("5: a copy inside a locked folder and one outside");
  const Z = te.encode("picture kept in a locked folder too");
  const chZ = await hash(Z);
  const zOut = await page(`addLocalFile(new File([new Uint8Array(${J([...Z])})], "z.png", { type: "image/png" }), { folders: [] }, null).then(async (id) => { await refreshLib(); return id; })`);
  await carry();
  const bBefore = (await bView()).items.find((i) => i.id === zOut);
  const FL = await page(`(async () => { const f = await createFolder("잠금"); await lockFolder(f.id, "folder pw 1"); return f.id; })()`);
  const zIn = await page(`addLocalFile(new File([new Uint8Array(${J([...Z])})], "z.png", { type: "image/png" }), { folders: [${J(FL)}] }, null).then(async (id) => { await refreshLib(); return id; })`);
  e = await entries(chZ);
  check(zIn !== zOut && e.length === 2 && e.every((x) => !x.members.length) && e.some((x) => x.vault === FL), "inside and outside stay two entries (G7)", e);
  await carry();
  const bAfter = (await bView()).items.find((i) => i.id === zOut);
  check(J(bAfter) === J(bBefore) && (await bView()).hidden.includes(zIn), "B without the folder key: the outside entry is exactly as before, the inside one hidden", { bBefore, bAfter });

  // ---------------------------------------------------------------- 6. add-time prevention, from the trash
  console.log("6: adding a file already in the library (its entry in the trash)");
  const nrec = await records();
  const FN = await page(`createFolder("Again").then((f) => f.id)`);
  const got6 = await page(`addLocalFile(new File([new Uint8Array(${J([...Y])})], "again.png", { type: "image/png" }), { folders: [${J(FN)}], tags: ["re-added"] }, null).then(async (id) => { await refreshLib(); return id; }).then((id) => ({ id, merged: L.lastAddMerged }))`);
  e = await entries(chY);
  check(got6.merged && (await records()) === nrec, "no new record", { got6, nrec, now: await records() });
  check(e.length === 1 && !e[0].deleted && e[0].folders.includes(FN) && e[0].tags.includes("re-added") && got6.id === e[0].id, "restored from the trash, the add's folder and tag applied", e);

  // ---------------------------------------------------------------- 7. 정리
  console.log("7: 정리 (tidy)");
  e = await entries(chX);
  const before7 = e[0];
  const n7 = await page(`tidyEntry(${J(before7.id)})`);
  e = await entries(chX);
  // The record kept is the one whose original this device holds (the page's own add).
  check(n7 === 2 && e.length === 1 && e[0].id === xa && !e[0].members.length && J(e[0].tags) === J(before7.tags) && e[0].name === before7.name, "one record left (the one whose original is here) with everything the entry showed", { n7, e, before7 });
  const f7 = await page(`({ f: followId(${J(before7.id)}), r: [...L.replaced] })`);
  check(f7.f === xa || before7.id === xa, "the old entry id now leads to the kept record", { f7, xa, before: before7.id });
  await carry();
  bv = await bView();
  be = bv.items.filter((i) => i.file.ch === chX);
  check(be.length === 1 && !(be[0].members || []).length && J(be[0].tags) === J(before7.tags), "B: the same single record", be);
  check(!a.errors.length, "no script errors in the page", a.errors);
} catch (err) {
  console.error(err);
  fails++;
} finally {
  if (br) await br.close().catch(() => {});
  srv.close();
  await wait(300);
  await rmrf(tmp);
}
console.log(fails ? `${fails} failed` : "all passed");
process.exit(fails ? 1 : 0);
