// §13 (연결 끊기) in core.wasm under Node, with Web Crypto doing the keys:
// identities, certificates, rekey drafting / signing / validation, branch
// choice (concurrent and mutual removals), cascade, the epoch guard, the key
// chain plan, and following: an own-edit log replayed onto a fresh replica.
//   node web/tests/member_unit.mjs
import { loadCore, HCore, HCrypto, MiniSession, checker } from "./core_harness.mjs";

const { check, done } = checker();
await loadCore();
globalThis.HCore = HCore;
const C = HCore.call;
const err = (op, a) => { try { C(op, a); return "no error"; } catch (e) { return e instanceof HCore.Error ? e.code : "JS " + e.message; } };
const LIB = "legacylib0001";
const G = { n: 0 };

// Four devices: root R introduces A and B, A introduces D.
const ids = {};
for (const n of ["R", "A", "B", "D"]) {
  const k = await HCrypto.newIdentity();
  ids[n] = { k, id: C("member.id", { sign: k.signPub }) };
}
async function card(who, by, epoch, at) {
  const w = ids[who], b = ids[by];
  const input = C("member.cert_input", { lib: LIB, sign: w.k.signPub, rk: w.k.rkPub, by: b.id, epoch, at });
  return { sign: w.k.signPub, rk: w.k.rkPub, cert: { by: b.id, epoch, at, sig: await HCrypto.signText(b.k, input) } };
}
const cR = await card("R", "R", G, 1), cA = await card("A", "R", G, 2), cB = await card("B", "R", G, 3), cD = await card("D", "A", G, 4);
const chains = { R: [cR], A: [cR, cA], B: [cR, cB], D: [cR, cA, cD] };
const all = Object.fromEntries(Object.entries(chains).map(([n, c]) => [ids[n].id, c]));
check(ids.R.id.length === 64 && err("member.id", { sign: "AAAA" }) === "BadArgs", "member ids (256 bits)");
const mchecks = C("member.checks", { lib: LIB, chains: Object.values(chains) });
check((await HCrypto.verifyChecks(mchecks)).length === mchecks.length, "every certificate verifies");

const dks = {};
async function issue(by, from, removed, at, members = all) {
  const d = C("rekey.draft", { lib: LIB, from, issuer: ids[by].id, at, cut: { [by]: at }, members, removed: removed.map((n) => ids[n].id) });
  const dk = HCrypto.random(32);
  for (const w of d.wraps) d.doc.wraps[w.member] = await HCrypto.wrapTo(w.rk, w.aad, dk);
  const s = C("rekey.signing_input", { doc: d.doc });
  d.doc.sig = await HCrypto.signText(ids[by].k, s.input);
  dks[s.id] = dk;
  return { doc: d.doc, epoch: s.epoch, id: s.id, wraps: d.wraps };
}
const tree = async (docs, admits = []) => {
  const ok = await HCrypto.verifyChecks(C("rekey.checks", { docs, admits }));
  return { ok, t: C("rekey.tree", { lib: LIB, docs, admits, ok }) };
};
check(err("rekey.draft", { lib: LIB, from: G, issuer: ids.A.id, at: 1, cut: {}, members: all, removed: [ids.A.id] }) === "BadArgs", "an issuer cannot remove itself");
check(JSON.stringify(C("member.cascade", { members: all, targets: [ids.A.id] }).sort()) === JSON.stringify([ids.A.id, ids.D.id].sort()), "cascade: removing A also removes D (A introduced it)");

// A removes B, B removes R (concurrently, from epoch 0): A is more senior than B.
const x = await issue("A", G, ["B"], 10);
const y = await issue("B", G, ["R"], 11);
let { ok, t } = await tree([x.doc, y.doc]);
check(Object.keys(t.rejected).length === 0 && t.nodes.length === 3, "both rekeys valid", t.rejected);
check(t.main_line[1].id === x.id, "the more senior issuer wins");
const choose = (me) => C("rekey.choose", { lib: LIB, docs: [x.doc, y.doc], admits: [], ok, me: ids[me].id, chain: chains[me] });
check(choose("D").path[1].id === x.id && choose("A").path[1].id === x.id, "members of both follow the winner");
check(choose("R").path[1].id === x.id, "R (removed only by the loser) follows the winner");
const cb = choose("B");
check(cb.path.length === 1 && cb.stop === "removed" && cb.removed_by[0] === x.id, "B is out: A's removal of B bars B's own rekey, so R is not removed by it", cb);
// B unwraps its key of y, not of x.
const bAad = y.wraps.find((w) => w.member === ids.B.id).aad;
const got = await HCrypto.unwrapFrom(ids.B.k, y.doc.wraps[ids.B.id], bAad);
check(got && HCrypto.b64e(got) === HCrypto.b64e(dks[y.id]) && !x.doc.wraps[ids.B.id], "B has a wrap only in its own branch");
// Tampering is refused.
const bad = structuredClone(x.doc);
bad.removed = [];
check(Object.values((await tree([bad])).t.rejected)[0] === "signature", "a tampered rekey is refused");
// Mutual: A removes B and B removes A.
const m1 = await issue("A", G, ["B"], 20), m2 = await issue("B", G, ["A"], 21);
({ ok, t } = await tree([m1.doc, m2.doc]));
const cm = (me, at, stay) => C("rekey.decide", { lib: LIB, docs: [m1.doc, m2.doc], admits: [], ok, me: ids[me].id, chain: chains[me], at: at || G, stay: stay || {} });
check(t.main_line.length === 1, "mutual removal: no winner, whatever the seniority", t.main_line);
check(cm("A", m1.epoch).do === "stay" && cm("B", m2.epoch).do === "stay", "each issuer stays on its own branch");
for (const me of ["R", "D"]) {
  const d = cm(me);
  check(d.do === "contested" && d.sides.length === 2 && d.sides.every((x) => x.open) && d.on === null, `${me} is asked which side to follow`, d);
}
const pick = cm("R", G, { "": m2.id });
check(pick.do === "follow" && pick.to.id === m2.id, "the user's answer is followed", pick);
const over = (to, by) => C("rekey.overruled", { lib: LIB, docs: [m1.doc, m2.doc], admits: [], ok, to, targets: [ids.B.id], by });
check(over(m2.epoch, m1.id).join() === ids.B.id, "a removal made on the other side is overruled by the side that keeps the target", over(m2.epoch, m1.id));
check(over(m1.epoch, m1.id).length === 0 && over(m1.epoch, null).length === 0, "applied on the way, or nothing left to apply: it stays");
const cuts = C("rekey.cuts", { lib: LIB, docs: [x.doc], admits: [], ok: (await tree([x.doc])).ok, epoch: x.epoch });
check(cuts.path.length === 2 && cuts.cuts[0] && cuts.cuts[0].A === 10, "cuts for the epoch guard", cuts);
// G4: the path's fingerprints; the sibling y (also numbered 1) has another one.
const cutsY = C("rekey.cuts", { lib: LIB, docs: [y.doc], admits: [], ok: (await tree([y.doc])).ok, epoch: y.epoch });
check(/^[abcdefghijkmnpqrstuvwxyz2-9]{16}$/.test(cuts.fps[1]) && cutsY.fps[1] && cutsY.fps[1] !== cuts.fps[1] && JSON.stringify(C("member.path_fps", { path: cuts.path })) === JSON.stringify(cuts.fps), "fingerprints of the path, different for a sibling", [cuts.fps, cutsY.fps]);

// The key chain.
check(err("keychain.plan", { lib: LIB, bundle: { e: 1, eid: "zz", salt: "s", iter: 1, wrapped_dk: "w" }, path: [G, x.epoch], links: {} }) === "KeyGap", "a bundle set on another branch needs every link of the path");
{
  // K1 (VERIFY_FINDINGS): B set a new password on its branch y, then follows A's branch x. The app's own
  // ringFromPassword (1b-session.js) and adoptBundle, run here with the core and Web Crypto.
  const fs = await import("node:fs");
  const src = fs.readFileSync(new URL("../js/1b-session.js", import.meta.url), "utf8");
  const fn = (name, ...params) => {
    const at = src.indexOf(`async function ${name}(`);
    const end = at + src.slice(at).search(/\r?\n\}\r?\n/);
    if (at < 0 || end <= at) throw new Error(`${name} not found in 1b-session.js`);
    return new Function(...params, src.slice(at, end) + `\n}\nreturn ${name};`);
  };
  const ringFromPassword = fn("ringFromPassword", "HCore", "HCrypto", "t")(HCore, HCrypto, (s) => s);
  const raw = { g: HCrypto.random(32), x: HCrypto.random(32), y: HCrypto.random(32) };
  const k0 = await HCrypto.aesKey(raw.g);
  const link = async (ep, r) => HCrypto.b64e(await HCrypto.seal(k0, C("keychain.aads", { lib: LIB, to: ep }).link, r));
  const links = { [x.id]: await link(x.epoch, raw.x), [y.id]: await link(y.epoch, raw.y) };
  const bY = { ...(await HCrypto.newRingBundle("new-pw", C("keychain.aads", { lib: LIB, base: y.epoch }).ring, new Uint8Array([...raw.g, ...raw.y]), 1000)), e: 1, eid: y.id };
  const bA = await HCrypto.newBundle("old-pw", raw.g, 1000);
  const hex = (u) => (u ? Buffer.from(u).toString("hex") : String(u));
  const want = (...rs) => hex(new Uint8Array(rs.flatMap((r) => [...r])));
  const plan = C("keychain.plan", { lib: LIB, bundle: bY, path: [G, x.epoch], links });
  check(plan.start === 0 && plan.links.length === 1 && plan.links[0].to.id === x.id, "a base off the path: the plan starts at epoch 0", plan);
  check(hex(await ringFromPassword("new-pw", bY, LIB, [G, y.epoch], links)) === want(raw.g, raw.y), "before the follow: B's password, B's ring");
  check(hex(await ringFromPassword("new-pw", bY, LIB, [G, x.epoch], links)) === want(raw.g, raw.x), "after the follow: B's password still opens, with A's ring (no locked window)");
  check((await ringFromPassword("old-pw", bY, LIB, [G, x.epoch], links)) === null, "another password opens nothing");
  check(hex(await ringFromPassword("old-pw", bA, LIB, [G, x.epoch], links)) === want(raw.g, raw.x), "after adoption: A's password, A's ring");
  // adoptBundle: going back to the other branch's password is said as such.
  const toasts = [];
  const L = { keys: { bundle: bY, path: [G, x.epoch], links }, store: { setMeta: async () => {} } };
  const adoptBundle = fn("adoptBundle", "L", "toast", "sessionNotice", "t")(L, (m) => toasts.push(m), (m) => toasts.push(m), (s) => s); // the notice goes through sessionNotice on ui-desktop (the data source's event), toast elsewhere
  await adoptBundle({ meta: { library: { keys: bA } } });
  check(toasts.length === 1 && toasts[0].startsWith("다른 기기의 연결 끊기를 따르면서") && L.keys.bundle.wrapped_dk === bA.wrapped_dk, "adopted, and told it went back", toasts);
  const bA2 = await HCrypto.newBundle("third-pw", raw.g, 1000);
  await adoptBundle({ meta: { library: { keys: bA2 } } });
  check(toasts.length === 2 && toasts[1].startsWith("다른 기기에서 스크랩북 비밀번호를 바꿨습니다"), "a later change on the same branch is a new password", toasts);
  // The backup key: under the password and under the library key of the base epoch.
  const bk = HCrypto.random(32);
  const bA3 = await HCrypto.withBk(bA2, "third-pw", raw.g, bk);
  check(hex(await HCrypto.openBundleBk("third-pw", bA3)) === hex(bk) && hex(await HCrypto.openBk(raw.g, bA3.bk)) === hex(bk) && (await HCrypto.openBundleBk("old-pw", bA3)) === null && (await HCrypto.openBk(raw.x, bA3.bk)) === null, "the password and the library key open the same backup key; another does not");
  check(hex(await HCrypto.openBundleRaw("third-pw", bA3)) === hex(raw.g), "the bundle with a backup key still opens the library key");
  await adoptBundle({ meta: { library: { keys: bA3 } } });
  check(toasts.length === 2 && L.keys.bundle.wrapped_bk === bA3.wrapped_bk && L.keys.bundle.bk === bA3.bk, "only the backup key changed: adopted without a notice", toasts);
  const currentBk = fn("currentBk", "HCrypto")(HCrypto);
  const ring1 = new Uint8Array([...raw.g, ...raw.x]);
  const bk2 = HCrypto.random(32);
  const field = HCrypto.b64e(await HCrypto.seal(await HCrypto.aesKey(raw.x), "gleanash:bk", bk2));
  check(hex(await currentBk({ keys: bA3 }, raw.g, G)) === hex(bk), "epoch 0: the bundle's key");
  check((await currentBk({ keys: bA3 }, ring1, x.epoch)) === null, "a later epoch whose key nobody wrote: none (the bundle's is the old epoch's)");
  check(hex(await currentBk({ keys: bA3, ["bk." + x.id]: field }, ring1, x.epoch)) === hex(bk2), "a later epoch: the issuer's field, sealed under that epoch's library key");
  check((await currentBk({ keys: bA3, ["bk." + x.id]: field }, new Uint8Array([...raw.g, ...raw.y]), x.epoch)) === null, "…not opened by another epoch's key");
  check((await currentBk(undefined, raw.g, G)) === null, "no library record yet: none");
}

// Following: the epoch guard and an own-edit log replayed onto the new base.
const dk0 = await HCrypto.aesKey(HCrypto.random(32));
const I = new MiniSession(C("replica.new", { lib: LIB, device: "i0" }).h, dk0, "i0");
const Y = new MiniSession(C("replica.new", { lib: LIB, device: "y0" }).h, dk0, "y0");
await I.write(() => C("merge.new_item", { h: I.h, clock: I.clock, now: 1000, id: "p", name: "P", file: { ext: "jpg", added: 1 } }));
C("replica.apply_delta", { h: Y.h, delta: C("replica.delta_for", { h: I.h, v: C("replica.info", { h: Y.h }).v }) });
// y renames p and logs exactly that.
await Y.open();
const before = C("merge.doc", { h: Y.h, id: "p" });
const r = await Y.write(() => C("merge.edit_items", { h: Y.h, clock: Y.clock, now: 2000, ids: ["p"], patch: { name: "P by y" } }));
await Y.open();
const after = C("merge.doc", { h: Y.h, id: "p" });
const log = C("carry.edits_of", { id: "p", kind: "i", dot: r.dots[0], before: JSON.stringify(before), after: JSON.stringify(after) });
check(log.length === 1 && log[0].op === "set" && log[0].field === "name" && log[0].value === "P by y", "the log holds the rename only", log);
check(C("carry.compact", { log: [...log, ...log] }).length === 1, "compaction");
// The issuer moves to epoch 1 (its replica is the base); y follows with a fresh replica.
const cut = C("replica.info", { h: I.h }).v;
C("replica.set_epoch", { h: I.h, epoch: 1, cuts: { 0: cut }, fps: cuts.fps });
const dk1 = await HCrypto.aesKey(HCrypto.random(32));
// A replica id of epoch 1 is tagged `<base>0<n>_<fp>` (core `epoch_device_id`, G4).
const y1 = `y01_${cuts.fps[1]}`;
const Y2 = new MiniSession(C("replica.new", { lib: LIB, device: y1 }).h, dk1, y1);
C("replica.set_epoch", { h: Y2.h, epoch: 1, cuts: { 0: cut }, fps: cuts.fps });
check(err("carry.replay", { h: Y2.h, entries: log, cut, keys: [], path: [] }) === "NotReady", "replay waits for the base");
C("replica.apply_delta", { h: Y2.h, delta: C("replica.delta_for", { h: I.h, v: {} }) });
// A version y wrote in epoch 0 after the cut: the guard refuses the whole delta.
check(err("replica.apply_delta", { h: Y2.h, delta: C("replica.delta_for", { h: Y.h, v: C("replica.info", { h: Y2.h }).v }) }) === "Screened" && C("replica.record", { h: Y2.h, id: "p" }).vers.every((v) => v.dot[0] === "i0"), "the epoch guard refuses y's post-cut version of p");
check(err("carry.replay", { h: Y2.h, entries: log, cut, keys: [], path: [] }) === "NeedOpen", "replay asks for plaintexts first");
// (the base came in under the old key: open it with dk0)
Y2.dk = dk0;
await Y2.open();
Y2.dk = dk1;
const rp = C("carry.replay", { h: Y2.h, entries: log, cut, keys: [], path: [] });
check(rp.writes.length === 1 && rp.writes[0].t === "put" && JSON.parse(rp.writes[0].doc).name === "P by y", "the rename is replayed onto the base", rp);
// A version the checksum repair brought back after the checkpoint a follow goes by is not carried, and
// a rekey counts from the margin before `at` (core `carry::Revived`, `Seen::safe_time`).
{
  const t0 = 1_000_000_000, at = t0 + 3600e3; // the margin puts the checkpoint's time at t0 + 50 min
  await Y.open();
  const seen = [[t0, C("replica.info", { h: Y.h }).v]], dot = r.dots[0];
  const adopt = (revived) => C("carry.adopt", { h: Y.h, cut: {}, seen, ats: [at], revived, keys: [] });
  check(adopt(undefined).length === 1, "adopt carries what the checkpoint covers");
  const late = C("carry.revived_note", { now: t0 + 55 * 60e3, dots: [dot] });
  check(late.floor === 0 && late.dots.length === 1, "revived_note keeps the dots with the time", late);
  check(adopt(late).length === 0, "a version revived after the checkpoint's time is not carried");
  check(adopt(C("carry.revived_note", { now: t0 + 10 * 60e3, dots: [dot] })).length === 1, "one revived before it is");
  check(adopt({ floor: t0 + 51 * 60e3, dots: [] }).length === 0, "a log that lost entries after the checkpoint's time carries nothing");
  check(adopt({ floor: t0 + 50 * 60e3, dots: [] }).length === 1, "…one that lost only older entries still does");
}
// G1: epoch 0 screens tomb tags like every other epoch: a delete under an id tagged with a
// later epoch is refused; one a journal from before the fix holds replays, and is dropped.
{
  const Z = C("replica.new", { lib: LIB, device: "zz" }).h, X = C("replica.new", { lib: LIB, device: "xx02" }).h;
  C("replica.commit", { h: Z, ops: [{ t: "put", id: "g", kind: "i", v: "v" }, { t: "put", id: "k", kind: "i", v: "w" }] });
  C("replica.apply_delta", { h: X, delta: C("replica.delta_for", { h: Z, v: {} }) });
  C("replica.commit", { h: X, ops: [{ t: "delete", id: "g" }] });
  const d = C("replica.delta_for", { h: X, v: C("replica.info", { h: Z }).v });
  check(err("replica.apply_delta", { h: Z, delta: d }) === "Screened", "an epoch-0 replica refuses a tomb under an id tagged 2");
  C("replica.apply_delta", { h: Z, delta: d, replay: true });
  check(!C("replica.record", { h: Z, id: "g" }).vers.length, "a journaled unit from before the fix replays");
  check(C("replica.drop_inadmissible_tombs", { h: Z }).dropped === 1 && C("replica.record", { h: Z, id: "k" }).vers.length === 1, "and its forged-tag tomb is dropped after the replay; the rest stays");
}
// G4: a write of the sibling branch y (same number 1) is refused by a replica of x's branch.
{
  const S = C("replica.new", { lib: LIB, device: `s01_${cutsY.fps[1]}` }).h;
  C("replica.set_epoch", { h: S, epoch: 1, cuts: { 0: cut }, fps: cutsY.fps });
  C("replica.commit", { h: S, ops: [{ t: "put", id: "q", kind: "i", v: "v" }] });
  check(C("replica.record", { h: S, id: "q" }).vers[0].ef === cutsY.fps[1], "a version carries its epoch's fingerprint");
  check(err("replica.apply_delta", { h: Y2.h, delta: C("replica.delta_for", { h: S, v: C("replica.info", { h: Y2.h }).v }) }) === "Screened" && !C("replica.record", { h: Y2.h, id: "q" }), "a sibling branch's write is refused");
  // A store from before fingerprints (number-only labels) is relabelled by its path once.
  const O = C("replica.new", { lib: LIB, device: "o01" }).h;
  C("replica.set_epoch", { h: O, epoch: 1, cuts: { 0: cut } });
  C("replica.commit", { h: O, ops: [{ t: "put", id: "r", kind: "i", v: "v" }] });
  check(!C("replica.record", { h: O, id: "r" }).vers[0].ef, "no fingerprint before the upgrade");
  const up = C("replica.set_epoch", { h: O, epoch: 1, cuts: { 0: cut }, fps: cuts.fps });
  check(up.fp === cuts.fps[1] && C("replica.record", { h: O, id: "r" }).vers[0].ef === cuts.fps[1] && up.digest === C("replica.recompute_digest", { h: O }), "the upgrade relabels from the path", up);
}
done();
