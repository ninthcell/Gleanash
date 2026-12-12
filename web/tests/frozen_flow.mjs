// The web side of "a left epoch's base is not thrown away", in
// headless Edge with the real IndexedDB store: leaving an epoch freezes its replica, its room gets an
// engine that serves it, going back thaws it, and it goes once the epoch is closed off. No relay and no
// other device: the page makes the other members' keys and signs their rekeys itself.
//
//   node web/tests/frozen_flow.mjs [browser.exe]
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, rmrf, EDGE } from "./cdp.mjs";

let failed = 0;
const check = (ok, what, more) => {
  if (!ok) failed++;
  console.log(`  ${ok ? "ok  " : "FAIL"} ${what}${ok || more === undefined ? "" : " " + JSON.stringify(more)}`);
  return ok;
};
const EXE = process.argv[2] || EDGE;
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-frozen-"));
const OUT = path.join(tmp, "dist");
const built = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${OUT}`], { encoding: "utf8" });
if (built.status !== 0) { console.error(built.stderr); process.exit(1); }

/** Runs in the page. */
async function scenario() {
  await createLibrary("Frozen", "pass-word-1");
  const m = MB.m, lib = L.store.lib, me = myMemberId(), mine = m.chain, G = { n: 0 };
  // Three more members of epoch 0, introduced by this device: C before A before B (seniority).
  const others = {};
  let when = 10;
  for (const n of ["C", "A", "B"]) {
    const k = await newIdent(), at = ++when;
    const sig = await identSign(m.ident, CM("member.cert_input", { lib, sign: k.signPub, rk: k.rkPub, by: me, epoch: G, at }));
    others[n] = { k, id: CM("member.id", { sign: k.signPub }), chain: [...mine, { sign: k.signPub, rk: k.rkPub, cert: { by: me, epoch: G, at, sig } }] };
  }
  const members = { [me]: mine };
  for (const o of Object.values(others)) members[o.id] = o.chain;
  /** A rekey of epoch 0 by `by`. An empty cut: whoever follows holds its base at once. */
  const issue = async (by, removed) => {
    const d = CM("rekey.draft", { lib, from: G, issuer: others[by].id, at: Date.now(), cut: {}, members, removed: removed.map((n) => others[n].id) });
    const raw = HCrypto.random(32);
    for (const w of d.wraps) d.doc.wraps[w.member] = await identWrap(w.rk, w.aad, raw);
    const s = CM("rekey.signing_input", { doc: d.doc });
    d.doc.sig = await identSign(others[by].k, s.input);
    return { doc: d.doc, id: s.id, epoch: s.epoch };
  };
  const out = {};
  const state = async () => ({ epoch: curEpoch().id, follow: !!MB.m.follow, kept: memberDebug().frozen.map((e) => e.id), files: await L.store.frozenIds(), device: L.store.device });
  const note = () => CM("replica.record", { h: libH(), id: "library" });

  // A removes B and B removes A: this device answers for A's side.
  const a = await issue("A", ["B"]), b = await issue("B", ["A"]);
  await memberRun(() => memberDocsArrived([a.doc, b.doc], []));
  await memberAnswer("", a.id);
  await memberRun(memberBaseReady);
  out.inA = await state();
  await writeOps(() => CM("merge.edit_meta", { h: libH(), clock: L.clock, now: Date.now(), id: "library", kind: "n", set: { note: "written in A" } }));
  const dot = JSON.stringify(note().vers.map((x) => x.dot));

  // Over to B's side: A's replica is kept, and its room served.
  await memberAnswer("", b.id);
  await memberRun(memberBaseReady);
  out.inB = await state();
  out.noteGone = !note() || !JSON.stringify(note().vers).includes(dot);
  const rooms = await memberLingerRooms();
  const room = rooms.find((r) => r.epoch.id === a.id);
  out.served = !!room && typeof room.frozen === "string" && room.k.room !== L.keys.room;
  if (out.served) {
    const noop = async () => {};
    const io = { locked: (fn) => fn(), journal: noop, flushed: noop, read: async () => null, write: noop, finish: async () => "unknown", abort: noop, drop: noop, saveState: noop, trySendBlob: () => true, reconnect: () => {}, send: () => {}, note: () => {} };
    const eng = new HSync.Engine({ core: HCore, lib: () => 0, frozen: room.frozen, cfg: { room: a.epoch }, state: null, newId: () => L.store.newDeviceId(), io });
    await memberFeed([eng]);
    await eng.input({ in: "tick" });
    out.engineServes = eng.status().linger === false;
    eng.close();
  }

  // Back to A's side: the replica as it was, under a new id, and no follow left open.
  await memberAnswer("", a.id);
  out.back = await state();
  out.sameVersion = JSON.stringify(note().vers.map((x) => x.dot)) === dot;

  // C (senior to B) removes A: A's rekey is barred, B's too, and epoch 0 has a winner. B's replica goes.
  const c = await issue("C", ["A"]);
  await memberRun(() => memberDocsArrived([c.doc], []));
  out.closed = await state();
  return { ...out, a: a.id, b: b.id };
}

const srv = await serveDist(OUT);
const profile = path.join(tmp, "profile");
fs.mkdirSync(profile);
const br = await browser({ exe: EXE, profile, base: srv.base });
try {
  const t = await br.tab();
  await t.s("Page.addScriptToEvaluateOnNewDocument", { source: "window.GLEANASH_NOSYNC = true;" });
  await t.go("/");
  const r = await t.js(`(${scenario})()`);
  if (check(r && typeof r === "object", "the scenario runs", [r, t.errors, t.logs.slice(-8)])) {
    const only = (list, id) => list.length === 1 && list[0] === id;
    check(r.inA.epoch === r.a && !r.inA.follow && r.inA.kept.length === 0, "follows A's side (nothing to keep of epoch 0)", r.inA);
    check(r.inB.epoch === r.b && only(r.inB.kept, r.a) && only(r.inB.files, r.a), "leaving A freezes its replica", r.inB);
    check(r.noteGone, "which is not the replica of B's side");
    check(r.served && r.engineServes, "A's room is served from it", r);
    check(r.back.epoch === r.a && !r.back.follow, "back on A's side with nothing to fetch", r.back);
    check(r.sameVersion && r.back.device !== r.inA.device, "the replica as it was, under a new id", r);
    check(only(r.back.kept, r.b) && only(r.back.files, r.b), "and B's replica is kept now", r.back);
    check(r.closed.kept.length === 0 && r.closed.files.length === 0, "closed off: deleted", r.closed);
  }
  check(t.errors.length === 0, "no page errors", t.errors);
} finally {
  await br.close();
  srv.close();
  await rmrf(tmp);
}
console.log(failed ? `frozen_flow: ${failed} FAILED` : "frozen_flow: ok");
process.exit(failed ? 1 : 0);
