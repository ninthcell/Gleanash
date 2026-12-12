// ------------------------------------------------------------------ 연결 끊기: membership and key epochs
// The web side of the desktop's src/member.rs, in the same order of operations.
// The core (core.wasm: member.*, rekey.*, admit.*, keychain.*, carry.*) decides
// and builds every signed text and AAD; this file does the Web Crypto and the
// storage, and drives the sync engines (1d-syncapp.js).
//
// Where things live (IndexedDB "gleanash-p2p", web/js/1a-store.js):
// - meta "member" (MB.m): the identity (v4: ML-DSA-87 signing seed and
//   ML-KEM-1024 recipient seed, stored only as bytes sealed under a
//   non-extractable AES-GCM CryptoKey; older formats are not opened),
//   my chain of cards,
//   every rekey and admission known, removal intents, a follow in progress
//   (with the own-edit log entries still to replay), the older rooms to linger
//   in, removed / waiting / keep-my-branch, the answers at contested epochs, and
//   `frozen`: the replicas kept of epochs left ({epoch, until, path, epochs: the
//   ring up to it}; the replica itself in meta "frozen:<id>").
// - meta "keys": besides the password bundle and the current epoch's {dk, room,
//   psk}: `epochs` (per epoch of my path, by number: {n, id, dk, room, psk}, dk
//   a non-extractable AES CryptoKey, psk a non-extractable HMAC CryptoKey),
//   `path` (epoch 0 to the current one), `links` (forward links by epoch id,
//   seal(DK_prev, link_aad, DK)), `ring0` (epoch 0's key sealed under a local
//   non-extractable AES key: the only way back to raw DK₀ without the password).
// - the own-edit log: in the store's journal units and snapshot (1a-store.js).
//
// Raw key bytes exist only inside one function call each, and are wiped
// (Uint8Array.fill(0)) before it returns: a new epoch key while issuing
// (wraps, forward link, room secrets, import: memberIssue), my unwrapped key
// while following (link, room secrets, import: unwrapMine / memberFollow), the
// ring DK₀‖…‖DK_E while admitting (rawRing → wrap: memberAdmit), the ring from
// the password when joining or changing the password (joinLibrary,
// changePassword in 1b-session.js). Non-extractable keys do not hide the ring
// from code running in this page: the forward links open with them, and so
// does ring0. Non-extractable protects against this page's JavaScript only: to
// keep a CryptoKey in IndexedDB the browser serializes its key bytes into its
// database files without OS-level encryption, and they can still be there after
// deleteDatabase succeeded, until the browser cleans up (measured on Edge 158;
// docs).
//
// Crash safety: every step that changes the epoch writes its whole result in
// ONE IndexedDB transaction: issuing = epoch unit + key ring + member state
// (HStore.setEpoch); following = fresh snapshot (own-edit log carried) +
// emptied journal + key ring + member state with the follow (resetReplica),
// which is also where the replica left is frozen and one frozen for the epoch
// entered comes back.
// What follows (sync until the base is in, the replay) is resumed from the
// member state by whichever tab leads next (1d-syncapp.js syncStartEngine).
const LINGER_MS = 180 * 24 * 3600 * 1000, LINGER_ROOMS = 3;
const G0 = { n: 0 };
const MB = { failed: new Set(), m: null, okKey: "", ok: [], ids: new Map(), chains: new Map(), contests: [], decision: null, progress: null, rows: null, chain: Promise.resolve(), replayTimer: 0, rowsTimer: 0 };
// A replay's own refreshLib must not schedule the next held retry (G8): only
// new records, a newly opened folder or another tab's change should.
let replaySelf = false;
const CM = (op, a) => HCore.call(op, a);
const eqE = (a, b) => !!a && !!b && (a.n | 0) === (b.n | 0) && (a.id || "") === (b.id || "");
const cardId = (c) => (c ? CM("member.id", { sign: c.sign }) : "");
const lastOf = (chain) => (chain && chain.length ? chain[chain.length - 1] : null);
const myMemberId = () => (MB.m && MB.m.chain.length ? cardId(lastOf(MB.m.chain)) : "");
/** Tests shorten the linger window (ms) with a global set before the page's script runs. */
const lingerMs = globalThis.GLEANASH_LINGER_MS || LINGER_MS;

/** Run membership steps one at a time (the desktop's busy lock). */
function memberRun(fn) {
  const p = MB.chain.then(fn, fn);
  MB.chain = p.catch((e) => { console.error("member:", e); if (typeof toast === "function") toast(String((e && e.message) || e), "err"); });
  return p;
}

// ------------------------------------------------------------------ keys
/** The current key epoch (the last of my path). */
function curEpoch() { const p = L.keys && L.keys.path; return p && p.length ? p[p.length - 1] : G0; }
/** The library key of epoch number n on my path (a CryptoKey), or null. */
function epochKey(n) {
  const es = L.keys && L.keys.epochs;
  if (!es) return (n | 0) === 0 ? K.dk : null;
  const e = es[n | 0];
  return e ? e.dk : null;
}
/** One epoch of the ring from its raw key (wiped by the caller). */
async function epochEntry(ep, raw) {
  const s = await HNet.secretsFromDk(raw);
  return { n: ep.n | 0, id: ep.id || "", dk: await HCrypto.aesKey(raw), room: s.room, psk: s.psk };
}
const RING0_AAD = "gleanash:local-ring0";
/** Epoch 0's raw key sealed under a fresh local non-extractable key (so admissions can include it later). */
async function makeRing0(raw0) {
  const k = await crypto.subtle.generateKey({ name: "AES-GCM", length: 256 }, false, ["encrypt", "decrypt"]);
  return { k, s: HCrypto.b64e(await HCrypto.seal(k, RING0_AAD, raw0)) };
}
const linkAad = (to) => CM("keychain.aads", { lib: L.store.lib, to }).link;
/** seal(DK_prev, link_aad, DK): the forward link into `to` (base64). */
const sealLink = async (prevKey, to, raw) => HCrypto.b64e(await HCrypto.seal(prevKey, linkAad(to), raw));
/**
 * The raw ring DK₀‖…‖DK_upto of my path. WIPE IT after use. DK₀ from ring0, the
 * later ones by opening the forward links with the previous epoch's CryptoKey.
 */
async function rawRing(upto) {
  const r0 = L.keys.ring0;
  if (!r0) throw new Error(t("이 기기의 열쇠가 이어지지 않습니다. 다른 기기에서 스크랩북 비밀번호를 다시 정해 주세요"));
  const out = new Uint8Array(32 * (upto + 1));
  const dk0 = await HCrypto.open(r0.k, RING0_AAD, HCrypto.b64d(r0.s));
  if (!dk0 || dk0.length !== 32) throw new Error("ring0");
  out.set(dk0, 0);
  dk0.fill(0);
  for (let i = 1; i <= upto; i++) {
    const ep = L.keys.path[i];
    const sealed = L.keys.links[ep.id];
    const raw = sealed && (await HCrypto.open(epochKey(i - 1), linkAad(ep), HCrypto.b64d(sealed)));
    if (!raw || raw.length !== 32) { out.fill(0); throw new Error(t("이 기기의 열쇠가 이어지지 않습니다. 다른 기기에서 스크랩북 비밀번호를 다시 정해 주세요")); }
    out.set(raw, 32 * i);
    raw.fill(0);
  }
  return out;
}
/** Keys of a library from older versions: one epoch (0), no ring0 (until the password is entered). */
function upgradeKeys(k) {
  if (k.epochs && k.path) return false;
  k.epochs = [{ n: 0, id: "", dk: k.dk, room: k.room, psk: k.psk }];
  k.path = [G0];
  k.links = k.links || {};
  return true;
}

// ------------------------------------------------------------------ identity and documents
/** Format v4 identities only: ML-DSA-87 signing key and ML-KEM-1024 recipient key,
 *  the seeds sealed under a non-extractable AES-GCM key (web/js/0-crypto.js). */
const isIdent = (id) => !!(id && id.v === 4 && id.signPub && id.rkPub && id.k && id.s);
const newIdent = () => HCrypto.newIdentity();
const identSign = (id, text) => HCrypto.signText(id, text);
/** One recipient wrap (base64), with `aad` from the core: needs no identity of mine. */
const identWrap = (toRk, aad, data) => HCrypto.wrapTo(toRk, aad, data);
const identUnwrap = (id, wrap, aad) => HCrypto.unwrapFrom(id, wrap, aad);

/** The known documents as core.wasm takes them: one packed set, every card once (memoized per document set). */
function docArgs(rekeys = MB.m.rekeys, admits = MB.m.admits) {
  if (MB.setFor && MB.setFor[0] === rekeys && MB.setFor[1] === admits) return { set: MB.set };
  const set = CM("docs.pack", { rekeys, admits });
  if (MB.m && rekeys === MB.m.rekeys && admits === MB.m.admits) { MB.setFor = [rekeys, admits]; MB.set = set; }
  return { set };
}

/** A self-signed epoch-0 card: the root of a new (bound) library, or a device of a library made before §13. */
async function rootCard(lib, id, at) {
  const me = CM("member.id", { sign: id.signPub });
  const input = CM("member.cert_input", { lib, sign: id.signPub, rk: id.rkPub, by: me, epoch: G0, at });
  return { sign: id.signPub, rk: id.rkPub, cert: { by: me, epoch: G0, at, sig: await identSign(id, input) } };
}
function freshMember(lib, ident, chain) {
  return { lib, ident, chain, rekeys: [], admits: [], intents: [], lingers: [], frozen: [], follow: null, held: null, removed: null, waiting: false, waiting_at: null, unknown: false, connected: [], keep_branch: false, answers: {} };
}
/** The id (= epoch id) of a rekey document. */
function docId(d) {
  let id = MB.ids.get(d.sig);
  if (!id) { id = CM("rekey.signing_input", { doc: d }).id; MB.ids.set(d.sig, id); }
  return id;
}
const admitKey = (a) => `${a.epoch.id || ""}:${cardId(lastOf(a.member))}:${lastOf(a.member).cert.by}`;
/** The signatures of the documents that verify (Web Crypto), cached per document set. */
async function docsOk(rekeys = MB.m.rekeys, admits = MB.m.admits) {
  const key = rekeys.map(docId).join(",") + "|" + admits.map((a) => a.sig).join(",");
  if (key === MB.okKey) return MB.ok;
  const ok = await HCrypto.verifyChecks(CM("rekey.checks", docArgs(rekeys, admits)));
  if (rekeys === MB.m.rekeys && admits === MB.m.admits) { MB.okKey = key; MB.ok = ok; }
  return ok;
}
async function memberSave() {
  await L.store.setMeta("member", MB.m);
  try { SYNC.bc && SYNC.bc.postMessage({ t: "member" }); } catch (_) { /* closed */ }
  await refreshContests();
  memberUi();
  memberRowsSoon();
}

/** At open (every tab): the membership state, created for a library from before §13. */
async function memberAttach() {
  const st = L.store;
  if (upgradeKeys(L.keys)) await st.setMeta("keys", L.keys);
  let m = await st.meta("member");
  if (!m || !m.ident || m.lib !== st.lib) {
    // A device without membership state: a self-signed epoch-0 card (in a bound library it is anchored
    // nowhere: such a device must re-pair).
    const ident = await newIdent();
    m = freshMember(st.lib, ident, [await rootCard(st.lib, ident, Date.now())]);
    await st.setMeta("member", m);
  }
  if (!isIdent(m.ident)) throw new Error(t("이 기기는 이전 형식이라 연결할 수 없습니다. 두 기기를 모두 최신판으로 업데이트해 주세요"));
  MB.m = m;
  MB.m.held = MB.m.held || null; // stores written before G8
  MB.m.answers = MB.m.answers || {}; // and before contests
  MB.m.frozen = MB.m.frozen || []; // and before frozen replicas
  MB.m.connected = MB.m.connected || [];
  MB.okKey = "";
  await upgradeLabels();
  await ensureMemberRecord();
  await ensureLink();
  await refreshContests();
}

/**
 * The one-time upgrade of a store past epoch 0 from before epoch labels carried fingerprints
 * (VERIFY_FINDINGS G4; desktop `member::upgrade_labels`): the key ring's path gives them; an epoch unit
 * with the store's own epoch and cuts relabels its versions from that path (core `Replica::set_epoch`),
 * drops deletes under ids without a fingerprint, and continues under an id with one. A path that does
 * not end at the store's epoch cannot say which epochs they were: left as it is, with a message.
 */
async function upgradeLabels() {
  const st = L.store;
  if (!st.needsFps()) return;
  const path = (L.keys && L.keys.path) || [];
  if (path.length !== st.epoch + 1 || (path[path.length - 1].n | 0) !== st.epoch) {
    console.warn(`member: the store is in epoch ${st.epoch} but the key ring has no path to it; epoch labels stay without fingerprints`);
    return;
  }
  const fps = CM("member.path_fps", { path });
  // Under the store lock, after catching up: another tab may have done it meanwhile.
  await st.write(async () => { if (st.needsFps()) await st.setEpoch(st.epoch, st.cuts, {}, fps); });
}
/** Another tab saved the membership state (or followed): read it again. */
async function memberReload() {
  if (!L.store) return;
  const m = await L.store.meta("member");
  if (m) { MB.m = m; MB.m.held = MB.m.held || null; MB.m.answers = MB.m.answers || {}; MB.m.frozen = MB.m.frozen || []; MB.m.connected = MB.m.connected || []; }
  const k = await L.store.meta("keys");
  // (the last epoch, not the length: a move to a sibling branch keeps the length, §13.6)
  const lastOfPath = (x) => JSON.stringify(((x && x.path) || []).slice(-1));
  const moved = k && lastOfPath(k) !== lastOfPath(L.keys);
  if (k) { L.keys = k; K.dk = k.dk; }
  MB.okKey = "";
  MB.chains.clear();
  // Another tab moved to another epoch: what was opened (or not) with the old ring is read again.
  if (moved) { HCore.call("open.forget", { h: libH() }); await refreshLib(); }
  await refreshContests();
  memberUi();
}

// ------------------------------------------------------------------ records
/** Chains from the member records (kind m) here, opened with the key of each version's epoch. */
async function memberChains() {
  const out = [];
  for (const id of CM("replica.ids", { h: libH(), kind: "m", live: true })) {
    const r = CM("replica.record", { h: libH(), id });
    for (const x of (r && r.vers) || []) {
      const k = x.dot.join(":");
      if (!MB.chains.has(k)) {
        const key = epochKey(x.e || 0);
        const p = key ? await HCrypto.openRecord(key, "m", id, x.v) : null;
        let c = null;
        try { c = p && JSON.parse(p); } catch (_) { c = null; }
        MB.chains.set(k, Array.isArray(c) ? c : null);
      }
      if (MB.chains.get(k)) out.push(MB.chains.get(k));
    }
  }
  return out;
}
/** The members of my epoch with their chains: anchors, the admitted, members admitted since whose records are here. */
async function memberMembers() {
  const chains = await memberChains();
  const chainOk = await HCrypto.verifyChecks(CM("member.checks", { lib: L.store.lib, chains }));
  return CM("rekey.members", { lib: L.store.lib, ...docArgs(), ok: await docsOk(), epoch: curEpoch(), chains, chain_ok: chainOk });
}
/** Write a member record (write-once) for `chain` if missing. */
async function putMemberRecord(chain) {
  const last = lastOf(chain);
  if (!last) return;
  // Named by the card (its hash covers keys, certificate and signature), as on the desktop.
  const rid = "m" + CM("member.card_hash", { card: last }).slice(0, 20);
  await writeOps(() => (CM("replica.record", { h: libH(), id: rid }) ? null : { id: rid, kind: "m", doc: JSON.stringify(chain), key: null, base: [] }));
}
/** My member record, and the device record's `member` / `msig` fields. */
async function ensureMemberRecord() {
  await ensureOpen();
  await putMemberRecord(MB.m.chain);
  const me = myMemberId(), dev = L.store.device;
  const cur = HCore.call("merge.doc", { h: libH(), id: dev });
  if (cur && cur.member !== me) {
    const msig = await identSign(MB.m.ident, CM("member.device_input", { lib: L.store.lib, device: dev, member: me }));
    await writeOps(() => {
      const d = CM("merge.doc", { h: libH(), id: dev });
      if (!d || d.member === me) return null;
      return CM("merge.edit_meta", { h: libH(), clock: L.clock, now: Date.now(), id: dev, kind: "d", set: { member: me, msig } });
    });
  }
  await forgetOldDeviceRecords(me, dev);
}
/** Delete this logical device's old `d` records after a rotation (same member, our msig). */
async function forgetOldDeviceRecords(me, dev) {
  if (!me || !MB.m || !MB.m.ident) return;
  const online = new Set(((SYNC.st && SYNC.st.peers) || []).map((p) => p.device));
  const dels = [];
  for (const id of CM("replica.ids", { h: libH(), kind: "d", live: true }) || []) {
    if (id === dev || online.has(id)) continue;
    const d = CM("merge.doc", { h: libH(), id });
    if (!d || d.member !== me || !d.msig) continue;
    const input = CM("member.device_input", { lib: L.store.lib, device: id, member: me });
    if (!(await HCrypto.verifyText(MB.m.ident.signPub, input, d.msig))) continue;
    const r = CM("replica.record", { h: libH(), id });
    dels.push({ id, kind: "d", delete: true, base: ((r && r.vers) || []).map((v) => v.dot) });
  }
  if (dels.length) await writeOps(() => dels);
}
/** The issuer of my epoch's rekey writes its forward link into the library record (its first commit there). */
async function ensureLink() {
  const cur = curEpoch();
  const link = cur.n > 0 && L.keys.links && L.keys.links[cur.id];
  if (!link) return;
  const doc = MB.m.rekeys.find((d) => docId(d) === cur.id);
  if (!doc || doc.issuer !== myMemberId()) return;
  await ensureOpen();
  const lib = CM("merge.doc", { h: libH(), id: "library" });
  const bk = L.keys.bks && L.keys.bks[cur.id];
  const set = {};
  if (!(lib && lib["link." + cur.id])) set["link." + cur.id] = link;
  if (bk && !(lib && lib[HCrypto.bkField(cur.id)])) set[HCrypto.bkField(cur.id)] = bk; // the new generation's backup key, in the same commit
  if (!Object.keys(set).length) return;
  await writeOps(() => CM("merge.edit_meta", { h: libH(), clock: L.clock, now: Date.now(), id: "library", kind: "n", set }));
}

// ------------------------------------------------------------------ the engines
/** Inputs every engine gets at start and after changes: who I am, the documents (with what verified). */
async function memberInputs() {
  if (!MB.m) return [];
  return [
    // The answers first: the decision after the documents is made with them.
    [{ in: "answers" }, { answers: MB.m.answers }],
    [{ in: "identity" }, { member: myMemberId(), chain: MB.m.chain, epoch: curEpoch() }],
    [{ in: "docs" }, { rekeys: MB.m.rekeys, admits: MB.m.admits, ok: await docsOk() }],
  ];
}
async function memberFeed(engs) {
  const ins = await memberInputs();
  for (const e of engs) for (const [x, body] of ins) e.input(x, body);
}
/** The follow's cut to the main engine (BaseReady once the fresh replica covers it). */
function memberBaseCut(eng) {
  const fo = MB.m && MB.m.follow;
  if (fo && fo.reset && !fo.based) {
    traceSync("base_cut", { epoch: fo.to });
    eng.input({ in: "base_cut" }, { cut: fo.cut });
  }
  memberPendingEdits(eng);
}
/** G6: own-edit log entries not replayed yet count in `local_writes` (they are in no replica of this epoch). */
function memberPendingEdits(eng) {
  const m = MB.m;
  const fo = m && m.follow;
  const n = fo && fo.reset && fo.todo ? fo.todo.length : m && m.held && m.held.todo ? m.held.todo.length : 0;
  if (eng) eng.input({ in: "pending_edits" }, { n });
}
/**
 * Older rooms to be in now (the last left first, at most 3, while their window lasts): [{epoch, k,
 * frozen?}]. `frozen`: the replica to hand out there; its room may be off this device's path.
 */
async function memberLingerRooms() {
  if (!MB.m) return [];
  const now = Date.now(), out = [];
  for (const [ep, until] of [...MB.m.lingers].reverse()) {
    if (until <= now) continue;
    const k = L.keys.epochs && L.keys.epochs[ep.n | 0];
    if (k && (k.id || "") === (ep.id || "")) out.push({ epoch: ep, k, until });
  }
  for (const f of await memberKeptFrozen()) {
    if (!f.serve) continue;
    const e = MB.m.frozen.find((x) => eqE(x.epoch, f.epoch));
    const k = e && e.epochs[f.epoch.n | 0];
    const frozen = k && (await L.store.frozen(f.epoch.id));
    if (!frozen) continue;
    const i = out.findIndex((x) => eqE(x.epoch, f.epoch));
    if (i >= 0) out.splice(i, 1);
    out.push({ epoch: f.epoch, k, until: f.until, frozen });
  }
  return out.sort((a, b) => b.until - a.until).slice(0, LINGER_ROOMS);
}

/** Which of the frozen replicas are kept now, and which served (§13.4, the core's rule). */
async function memberKeptFrozen() {
  const m = MB.m;
  if (!m.frozen.length) return [];
  return CM("rekey.kept_frozen", { lib: L.store.lib, ...docArgs(), ok: await docsOk(), at: curEpoch(), now: Date.now(), frozen: m.frozen.map((f) => [f.epoch, f.until]) });
}
/** Delete the frozen replicas no longer kept: closed off, past their time, or back in their epoch. Inside memberRun. */
async function memberPruneFrozen() {
  if (!MB.m || !L.store) return;
  const keep = new Set((await memberKeptFrozen()).map((f) => f.epoch.id));
  if (MB.m.frozen.some((f) => !keep.has(f.epoch.id))) {
    MB.m.frozen = MB.m.frozen.filter((f) => keep.has(f.epoch.id));
    await memberSave();
  }
  await L.store.keepFrozen(keep);
}

/** Engine notes about membership (from the main engine and the lingering ones). */
function memberNote(n) {
  if (n.note === "docs_arrived") memberRun(() => memberDocsArrived(n.rekeys || [], n.admits || []));
  else if (n.note === "membership") memberRun(() => memberDecided(n.decision));
  else if (n.note === "admit_wanted") memberRun(() => memberAdmitWanted(n.chain));
  else if (n.note === "base_ready") {
    traceSync("base_ready_note");
    memberRun(() => memberBaseReady());
  }
}

async function memberDocsArrived(rekeys, admits) {
  const m = MB.m;
  const have = new Set(m.rekeys.map(docId)), haveA = new Set(m.admits.map(admitKey));
  let changed = false;
  for (const r of rekeys) if (r.lib === m.lib && !have.has(docId(r)) && m.rekeys.length < 1024) {
    m.rekeys = [...m.rekeys, r]; have.add(docId(r)); changed = true;
    // When this device first received it (a follow counts a rekey at the earlier of that and its `at`).
    m.heard = { ...(m.heard || {}), [docId(r)]: Date.now() };
  }
  for (const a of admits) if (a.lib === m.lib && !haveA.has(admitKey(a)) && m.admits.length < 4096) { m.admits = [...m.admits, a]; haveA.add(admitKey(a)); changed = true; }
  if (!changed) return;
  await memberSave();
  await memberFeed(syncEngines());
  await memberPruneFrozen(); // an epoch can be closed off now
}

async function memberDecided(d) {
  MB.decision = d;
  const m = MB.m;
  if (d.do === "follow") {
    // A follow that failed (no key for an epoch, a storage error) is tried once per session and target,
    // so a restarted engine repeating the decision does not loop.
    const k = (d.to && d.to.id) || "";
    if (!m.keep_branch && !MB.failed.has(k)) {
      try { await memberFollow(d); } catch (e) {
        traceSync("follow_failed", { epoch: d.to });
        MB.failed.add(k);
        throw e;
      }
    }
  } else if (d.do === "removed") {
    m.removed = { by: d.by || [], outvoted: !!d.outvoted };
    notWaiting(m);
    await memberSave();
  } else if (d.do === "waiting") {
    await memberWaitAt(d.epoch);
  } else if (d.do === "unknown") {
    // A restored backup's new identity: waits too, but only a code brings it in (the screen says so).
    notWaiting(m);
    m.waiting = m.unknown = true;
    if (!m.keep_branch) m.removed = null;
    await memberSave();
  } else if (d.do === "contested") {
    // Ask the user (memberContests). Until then the device stays in its epoch: the engine syncs no replica
    // there (the room is closed), takes no device and issues nothing. A removal decided before the
    // counter-rekey arrived is not final.
    notWaiting(m);
    if (!m.keep_branch) m.removed = null;
    await memberSave();
  } else {
    const was = m.waiting || (!!m.removed && !m.keep_branch);
    notWaiting(m);
    if (!m.keep_branch) m.removed = null;
    if (was) await memberSave();
    await afterSettle();
  }
}

const notWaiting = (m) => { m.waiting = m.unknown = false; m.waiting_at = null; };
/**
 * `waiting` at `epoch`. Above my own epoch my branch lost and the winner does not know this device: it also
 * goes into the room of `epoch`, where members of the winner linger.
 */
async function memberWaitAt(epoch) {
  const m = MB.m, lost = !eqE(epoch, curEpoch()), now = Date.now();
  m.waiting = true;
  m.waiting_at = lost ? epoch : null;
  m.unknown = false;
  // Said before the winner was known: not final.
  if (!m.keep_branch) m.removed = null;
  const join = lost && !m.lingers.some(([e, until]) => eqE(e, epoch) && until > now);
  if (join) m.lingers = [...m.lingers.filter(([e]) => !eqE(e, epoch)), [epoch, now + lingerMs]];
  await memberSave();
  if (join && SYNC.engine) { syncEnginesStop(); syncStartEngine(); }
}

// ------------------------------------------------------------------ 다툼
/** What this device does about the documents, from epoch `at` with its stored answers (the engine's rule). */
async function decideHere(at = curEpoch()) {
  return CM("rekey.decide", { lib: L.store.lib, ...docArgs(), ok: await docsOk(), me: myMemberId(), chain: MB.m.chain, at, stay: MB.m.answers });
}
/** The contested epochs on this device's way, again (after documents, answers or the epoch changed). */
async function refreshContests() {
  // A contest takes two rekeys.
  if (!MB.m || MB.m.rekeys.length < 2) { MB.contests = []; return; }
  MB.contests = CM("rekey.choose", { lib: L.store.lib, ...docArgs(), ok: await docsOk(), me: myMemberId(), chain: MB.m.chain, at: curEpoch(), stay: MB.m.answers }).contested || [];
}
/** The name of the device of member `m` ("다른 기기" when no device record here names it). */
function memberNameOf(m) {
  const meta = (L.view && L.view.meta) || {}, devs = (L.view && L.view.devices) || {};
  for (const [id, d] of Object.entries(devs)) if (meta[id] && meta[id].member === m) return d.name || deviceKindLabel(d.kind);
  return t("다른 기기");
}
/**
 * The contests for the screen, in the shape of the desktop's `member_state.contested`: ask the user (`on` null)
 * or tell them which side this device is on (`answered`: they said so). A side is chosen with memberAnswer.
 */
function memberContests() {
  if (!MB.m || !MB.contests.length) return [];
  const me = myMemberId();
  return MB.contests.map((c) => ({
    at: c.at, on: c.on || null, answered: !!c.on && MB.m.answers[c.at.id || ""] === c.on,
    sides: c.sides.map((s) => ({ doc: s.doc, member: s.issuer, name: memberNameOf(s.issuer), open: s.open, this: s.issuer === me })),
  }));
}
/** The user's answer at the contested epoch with id `at`: follow the side `doc` (also the current one, "이대로"). */
function memberAnswer(at, doc) {
  return memberRun(async () => {
    await refreshContests();
    if (!MB.contests.some((c) => (c.at.id || "") === at && c.sides.some((s) => s.doc === doc && s.open))) throw new Error("no such side to choose");
    MB.m.answers = { ...MB.m.answers, [at]: doc };
    MB.m.keep_branch = false;
    MB.m.removed = null;
    await memberSave();
    const d = await decideHere();
    await dropOverruled(d);
    await memberFeed(syncEngines());
    await memberDecided(d);
  });
}
/** A side was taken, `d` says what follows: removal intents against devices that side keeps are not issued again there. */
async function dropOverruled(d) {
  const m = MB.m;
  if (!m.intents.length) return;
  const to = d.do === "follow" ? d.to : curEpoch(), ok = await docsOk();
  const lost = new Set();
  const keep = m.intents.filter((i) => {
    const o = CM("rekey.overruled", { lib: L.store.lib, ...docArgs(), ok, to, targets: i.targets, by: i.by });
    for (const x of o) lost.add(x);
    return !o.length;
  });
  if (!lost.size) return;
  m.intents = keep;
  await memberSave();
  sessionNotice(t("고른 쪽에는 {0}이(가) 남아 있어 연결 끊기를 다시 하지 않습니다. 필요하면 기기 목록에서 다시 끊으세요", [...lost].map(memberNameOf).join(", ")));
}
const contested = () => new Error(t("두 기기가 서로의 연결을 끊었습니다. 어느 쪽을 따를지 먼저 골라 주세요"));
/** Stopped at a contest until the user answers: this device takes no device and issues nothing. */
async function memberStopped() {
  return MB.m.rekeys.length >= 2 && (await decideHere()).do === "contested";
}

/** A device the rekeys did not know is here: admit it if its chain holds. */
async function memberAdmitWanted(chain) {
  const lib = L.store.lib;
  const ok = await HCrypto.verifyChecks(CM("member.checks", { lib, chains: [chain] }));
  if (!CM("member.chain_ok", { lib, chain, ok })) return;
  if (!L.keys.ring0) { console.warn("member: cannot admit before the library password was entered on this device"); return; }
  await memberAdmit(chain);
}

const CONNECTED_MAX = 256;
/** A device connected here (admitted, or paired and seen to have opened the library): one entry each, the latest chain. */
function rememberConnected(m, chain, at) {
  const id = cardId(lastOf(chain));
  m.connected = [...m.connected.filter((c) => cardId(lastOf(c.chain)) !== id), { chain, at }].slice(-CONNECTED_MAX);
}
/**
 * Admit again the devices connected here that the rekeys of my branch do not know: after a move to
 * the winning branch, those connected on the one left. Inside memberRun.
 */
async function admitAgain() {
  const m = MB.m, now = Date.now(), at = curEpoch();
  if (m.connected.some((c) => now >= c.at + lingerMs)) {
    m.connected = m.connected.filter((c) => now < c.at + lingerMs);
    await memberSave();
  }
  // In epoch 0 no rekey is behind me: nobody is unknown to one.
  if (!m.connected.length || !(at.n | 0) || m.removed || m.waiting || !L.keys.ring0) return;
  if ((await decideHere()).do !== "stay") return;
  const members = await memberMembers();
  for (const { chain } of m.connected.filter((c) => !members[cardId(lastOf(c.chain))])) {
    if (CM("rekey.may_readmit", { lib: L.store.lib, ...docArgs(), ok: await docsOk(), at, chain })) await memberAdmit(chain);
  }
}

/** Admit `chain`'s device into my epoch: my chain as the epoch records it, a card signed now, my ring wrapped to it. */
async function memberAdmit(chain) {
  const m = MB.m, lib = L.store.lib, me = myMemberId(), at = curEpoch();
  const last = lastOf(chain);
  if (!last) throw new Error("empty chain");
  const mine = (await memberMembers())[me] || m.chain;
  const now = Date.now();
  const sig = await identSign(m.ident, CM("member.cert_input", { lib, sign: last.sign, rk: last.rk, by: me, epoch: at, at: now }));
  const c = [...mine, { sign: last.sign, rk: last.rk, cert: { by: me, epoch: at, at: now, sig } }];
  const a = { lib, epoch: at, member: c, wrap: "" };
  const { aad } = CM("admit.signing_input", { admit: a });
  const ring = await rawRing(at.n | 0);
  try {
    a.wrap = await identWrap(last.rk, aad, ring);
  } finally {
    ring.fill(0);
  }
  a.sig = await identSign(m.ident, CM("admit.signing_input", { admit: a }).input);
  m.admits = [...m.admits, a];
  rememberConnected(m, c, now);
  await memberSave();
  await putMemberRecord(c);
  await memberFeed(syncEngines());
  return a;
}

// ------------------------------------------------------------------ 연결 끊기 (issuing)
/** Who would be disconnected with `target` (cascade: the devices it introduced, directly or not). */
async function removalTargets(target, withCascade) {
  const members = await memberMembers();
  let out = withCascade ? CM("member.cascade", { members, targets: [target] }) : [target];
  return out.filter((x) => x !== myMemberId());
}
/** Disconnect `targets` (the user confirmed): the intent is kept until applied, the rekey issued now. */
function memberDisconnect(targets) {
  return memberRun(async () => {
    if (!targets.length) throw new Error(t("연결을 끊을 기기를 골라 주세요"));
    if (await memberStopped()) throw contested();
    MB.m.intents = [...MB.m.intents, { targets, by: null, at: Date.now() }];
    MB.m.connected = MB.m.connected.filter((c) => !targets.includes(cardId(lastOf(c.chain))));
    await memberSave();
    return issueNow(targets);
  });
}
async function issueNow(targets) {
  if (await memberStopped()) throw contested();
  const m = MB.m, lib = L.store.lib, me = myMemberId();
  const members = await memberMembers();
  const left = CM("rekey.intent_left", { targets, members });
  if (!left.length || left.includes(me) || !members[me]) throw new Error(t("그 기기는 이미 연결이 끊겼습니다"));
  const at = curEpoch();
  MB.progress = { issuing: true };
  memberUi();
  let ne, rid;
  syncEnginesStop();
  try {
    await L.store.write(async () => {
      // The cut is what this device has on disk (every commit and applied unit is durable here).
      const cut = L.store.info().v;
      const d = CM("rekey.draft", { lib, from: at, issuer: me, at: Date.now(), cut, members, removed: left });
      const raw = HCrypto.random(32);
      let entry, link, bkSealed;
      try {
        // One recipient wrap per member, each with its own fresh ephemeral keys.
        for (const w of d.wraps) d.doc.wraps[w.member] = await identWrap(w.rk, w.aad, raw);
        const s = CM("rekey.signing_input", { doc: d.doc });
        d.doc.sig = await identSign(m.ident, s.input);
        ne = s.epoch;
        rid = s.id;
        link = await sealLink(K.dk, ne, raw);
        // A new generation has a new backup key: the disconnected device
        // knows the old one. Sealed under the new library key; written beside the link (ensureLink).
        const nbk = HCrypto.random(32);
        try { bkSealed = HCrypto.b64e(await HCrypto.seal(await HCrypto.aesKey(raw), "gleanash:bk", nbk)); } finally { nbk.fill(0); }
        entry = await epochEntry(ne, raw);
      } finally { raw.fill(0); }
      const doc = d.doc;
      const rekeys = [...m.rekeys, doc];
      const ok = await docsOk(rekeys, m.admits);
      const { path, cuts, fps } = CM("rekey.cuts", { lib, ...docArgs(rekeys, m.admits), ok, epoch: ne });
      const keys = { ...L.keys, dk: entry.dk, room: entry.room, psk: entry.psk, epochs: [...L.keys.epochs.slice(0, ne.n), entry], path, links: { ...L.keys.links, [ne.id]: link }, bks: { ...(L.keys.bks || {}), [ne.id]: bkSealed } };
      const nm = { ...m, rekeys,
        intents: m.intents.map((i) => (i.targets.some((x) => left.includes(x)) ? { ...i, by: rid } : i)),
        lingers: [...m.lingers.filter(([e]) => !eqE(e, at)), [at, Date.now() + lingerMs]],
        // The cut is the issuer's replica, which is the base: a record it erased has its tomb under it, so its
        // entries are dropped and not held for a concurrent edit that cannot come.
        follow: { to: ne, path, cut, cuts, todo: withWaiting(m, L.store.ownLog()), reset: true, based: true, prev: L.store.device }, held: null };
      // One transaction: epoch unit (new tagged id), key ring, membership state.
      await L.store.setEpoch(ne.n, cuts, { keys, member: nm }, fps);
      L.keys = keys;
      K.dk = entry.dk;
      MB.m = nm;
    });
  } catch (e) {
    syncStartEngine(); // nothing changed on disk: sync on as before
    throw e;
  } finally { MB.progress = null; }
  try { SYNC.bc && SYNC.bc.postMessage({ t: "member" }); } catch (_) { /* closed */ }
  await refreshContests();
  await memberPruneFrozen();
  await ensureLink();
  await ensureMemberRecord();
  await replayNow();
  syncStartEngine();
  memberUi();
  return rid;
}

/** Once in my epoch with the base here: re-issue intents not applied on my path, and admit again whom I connected. */
async function afterSettle() {
  const m = MB.m;
  if (m.follow) return;
  if (!m.intents.length) return admitAgain();
  const members = await memberMembers();
  const { path } = CM("rekey.cuts", { lib: L.store.lib, ...docArgs(), ok: await docsOk(), epoch: curEpoch() });
  const onPath = new Set(path.map((e) => e.id || ""));
  const now = Date.now(), keep = [];
  let left = null;
  for (const i of m.intents) {
    const l = CM("rekey.intent_left", { targets: i.targets, members });
    if (i.by && onPath.has(i.by)) { if (now < i.at + lingerMs) keep.push(i); }
    else if (l.length) { left = left || l; keep.push(i); }
    // else: someone else's rekey on my path did it, or it is void
  }
  if (keep.length !== m.intents.length) { m.intents = keep; await memberSave(); }
  // A removal to issue leaves this epoch: admissions wait for the next.
  if (left) await issueNow(left);
  else await admitAgain();
}

// ------------------------------------------------------------------ following
/**
 * My key of epoch `ep`: from the rekey's wrap for me, else from an admission
 * of me on this path (raw; WIPE IT). A device admitted at the end of a path
 * has no wrap in the intermediate rekeys; its admission carries the
 * admitter's whole ring, which covers the path up to that admission (G8).
 */
async function unwrapMine(ep, path) {
  const m = MB.m, me = myMemberId();
  const doc = m.rekeys.find((d) => docId(d) === ep.id);
  if (doc && doc.wraps && doc.wraps[me]) {
    const aad = CM("rekey.wrap_aad", { doc, member: me });
    const raw = await identUnwrap(m.ident, doc.wraps[me], aad);
    if (raw && raw.length === 32) return raw;
  }
  for (const a of m.admits) {
    if (cardId(lastOf(a.member)) !== me) continue;
    if (path && !path.some((e) => (e.id || "") === ((a.epoch && a.epoch.id) || ""))) continue;
    const aad = CM("admit.signing_input", { admit: a }).aad;
    const ring = await identUnwrap(m.ident, a.wrap, aad);
    if (!ring || ring.length < 32 * ((ep.n | 0) + 1)) { if (ring) ring.fill(0); continue; }
    const raw = ring.slice(32 * ep.n, 32 * ep.n + 32);
    ring.fill(0);
    return raw;
  }
  return null;
}

/**
 * `todo` for a follow or an issue that starts now: the entries that wait from an earlier one (a follow whose
 * base has not come, or `held`) go first, unless `todo` has them. The log has what my commits wrote, but the
 * entries a follow carried (`carry.adopt`) are only in the follow's `todo` or in `held` until a replay commits
 * them: starting from the log alone lost a photo a second rekey overtook the first follow with.
 */
function withWaiting(m, todo) {
  const waiting = (m.follow && m.follow.todo) || (m.held && m.held.todo) || [];
  if (!waiting.length) return todo;
  const have = new Set(todo.map((e) => JSON.stringify(e)));
  const out = [];
  for (const e of waiting) { const k = JSON.stringify(e); if (!have.has(k)) { have.add(k); out.push(e); } }
  return [...out, ...todo];
}

/** What a follow carries besides my own edits (`carry.adopt`): `ats` = the `at` of the rekeys on the new path not on mine. */
async function adoptEntries(cut, ats) {
  if (!ats.length) return [];
  const seen = await L.store.seenList();
  if (!seen.length) return [];
  const revived = await L.store.revivedLog();
  for (let i = 0; i < 5; i++) {
    await ensureOpen();
    try {
      const out = CM("carry.adopt", { h: libH(), cut, seen, ats, revived, keys: openKeys() });
      if (out.length) traceSync("follow_adopt", { n: out.length });
      return out;
    } catch (e) {
      if (e.code !== "NeedOpen") { traceSync("follow_adopt_failed"); return []; }
    }
  }
  return [];
}

/**
 * Follow a rekey: keys from my wraps, a fresh replica in the new epoch (files kept), sync until the base
 * is in, then the replay. The replica left is kept frozen if it holds its base; one frozen for the new
 * epoch comes back instead of a fresh one.
 */
async function memberFollow(d) {
  const m = MB.m, me = myMemberId();
  if (eqE(curEpoch(), d.to)) return;
  const path = d.path, oldPath = L.keys.path, old = curEpoch();
  traceSync("follow_begin", { from: old, to: d.to });
  let keep = 0;
  while (keep < path.length && keep < oldPath.length && eqE(path[keep], oldPath[keep]) && L.keys.epochs[keep]) keep++;
  keep = Math.max(1, keep);
  const epochs = L.keys.epochs.slice(0, keep), links = { ...L.keys.links };
  for (let i = keep; i < path.length; i++) {
    const ep = path[i];
    const raw = await unwrapMine(ep, path);
    if (!raw) {
      // A device paired into an epoch it later left has no wrap there: the key kept with the frozen replica.
      const e = m.frozen.map((f) => f.epochs[ep.n | 0]).find((x) => x && (x.id || "") === (ep.id || ""));
      if (!e || !links[ep.id]) throw new Error(`no key for epoch ${ep.n}`);
      epochs.push(e);
      continue;
    }
    try {
      epochs.push(await epochEntry(ep, raw));
      if (!links[ep.id]) links[ep.id] = await sealLink(epochs[i - 1].dk, ep, raw);
    } finally { raw.fill(0); }
  }
  // Admitted on the way: that certificate is mine now; the chain the new epoch lists for me is the one I go by.
  let chain = m.chain;
  for (const ep of path) for (const a of m.admits) if ((a.epoch.id || "") === (ep.id || "") && cardId(lastOf(a.member)) === me) chain = a.member;
  const doc = m.rekeys.find((x) => docId(x) === d.to.id);
  const listed = doc && doc.members.find((c) => cardId(lastOf(c)) === me);
  if (listed) chain = listed;
  const last = epochs[epochs.length - 1];
  const keys = { ...L.keys, epochs, path, links, dk: last.dk, room: last.room, psk: last.psk };
  const back = m.frozen.some((f) => eqE(f.epoch, d.to));
  const freeze = old.n > 0 && !m.removed ? { epoch: old, until: Date.now() + lingerMs, path: oldPath.slice(0, old.n + 1), epochs: L.keys.epochs.slice(0, old.n + 1) } : null;
  let thawed = null;
  // Devices I connected that opened the library (their own member record names me): remembered before the replica
  // goes, to be admitted again where the new branch does not know them.
  const introduced = (await memberChains()).filter((c) => c.length > 1 && cardId(c[c.length - 2]) === me);
  for (const c of introduced) rememberConnected(m, c, Date.now());
  syncEnginesStop();
  MB.progress = { done: 0, total: Object.values(d.cut || {}).reduce((a, b) => a + b, 0) };
  memberUi();
  try { await L.store.write(async () => {
    // Versions this replica held before the rekeys of the new path (by its checkpoints) that the
    // base lacks, e.g. a photo a removed device synced here but not to the issuer: replayed before my own.
    const ats = path.filter((e) => !oldPath.some((o) => eqE(o, e))).map((e) => m.rekeys.find((x) => docId(x) === e.id)).filter(Boolean).map((x) => Math.min(x.at, (m.heard || {})[docId(x)] ?? x.at));
    const own = L.store.ownLog(), todo = withWaiting(m, [...(await adoptEntries(d.cut || {}, ats)), ...own]);
    // `d.to` too: switching sides of a contest can lead back to a room lingered in.
    const lingers = m.lingers.filter(([e]) => !eqE(e, old) && !eqE(e, d.to));
    if (!m.removed) lingers.push([old, Date.now() + lingerMs]);
    const text = freeze && L.store.freezeText();
    const frozen = m.frozen.filter((f) => !eqE(f.epoch, old) && !eqE(f.epoch, d.to));
    if (text) frozen.push(freeze);
    const prev = L.store.device;
    let nm = null;
    // One transaction: fresh snapshot (log carried, files kept), journal emptied, key ring, membership state,
    // the replica left (frozen). One taken back needs no replay of what it has, and has the base.
    // The bundle stays: with a base on the branch left here it opens the new path from epoch 0 through `links`,
    // which hold every epoch of the path (VERIFY_FINDINGS K1), until adoptBundle takes the new branch's.
    thawed = await L.store.resetReplica({ epoch: d.to.n, cuts: d.cuts, fps: d.fps || CM("member.path_fps", { path }), log: own, thaw: back ? d.to.id : null, meta: (th) => {
      const rest = th ? todo.filter((e) => !((th.v[e.dot[0]] || 0) >= e.dot[1])) : todo;
      nm = { ...m, chain, lingers, frozen, removed: null, waiting: false, waiting_at: null, unknown: false, follow: { to: d.to, path, cut: d.cut, cuts: d.cuts, todo: rest, reset: true, based: !!th, prev: th ? th.was : prev }, held: null };
      return text ? { keys, member: nm, [L.store.frozenKey(old.id)]: text } : { keys, member: nm };
    } });
    L.keys = keys;
    K.dk = last.dk;
    MB.m = nm;
  }); } catch (e) {
    traceSync("follow_reset_failed");
    MB.progress = null;
    syncStartEngine(); // the reset is one transaction: nothing changed, the next decision tries again
    throw e;
  }
  traceSync("follow_reset_done", { epoch: curEpoch(), cut: MB.progress.total });
  try { SYNC.bc && SYNC.bc.postMessage({ t: "member" }); } catch (_) { /* closed */ }
  MB.chains.clear();
  await refreshContests();
  await memberPruneFrozen();
  if (thawed) {
    // The base is here already: replay now, before my member record, so my entry in it (under the id it
    // had) moves to the new id with its name.
    MB.progress = null;
    await ensureOpen();
    await replayNow();
  }
  await ensureMemberRecord();
  traceSync("follow_member_record_done");
  syncStartEngine();
  memberUi();
}

/** The fresh replica covers the cut: replay the own-edit log. */
async function memberBaseReady() {
  const fo = MB.m.follow;
  if (!fo || fo.based) return;
  traceSync("base_ready_apply");
  fo.based = true;
  MB.progress = null;
  await memberSave();
  await replayNow();
}

/**
 * Replay what is left of the own-edit log onto the base (the whole compacted log, in log order). The
 * first round after the base is in ends the follow, whatever is left: entries whose record is not here
 * yet, or whose locked folder's key is not open, move to `held` and are retried after later syncs and
 * when a folder is opened (G8: they used to keep the follow open forever, so the screen stayed on
 * "키를 바꾸는 중" and offered no 연결 끊기). The entries also stay in the own-edit log (R3).
 */
async function replayNow() {
  const m = MB.m;
  const fo = m && m.follow;
  const fromFollow = !!(fo && fo.reset && fo.based);
  if (!fromFollow && !(!fo && m.held && m.held.todo && m.held.todo.length)) return;
  traceSync("replay_begin", { fromFollow });
  const src = fromFollow ? { todo: fo.todo, cut: fo.cut, path: fo.path, prev: fo.prev } : { todo: m.held.todo, cut: {}, path: m.held.path, prev: null };
  let res = null, again = new Set();
  try {
    await writeOps(() => {
      res = CM("carry.replay", { h: libH(), entries: src.todo, cut: src.cut, keys: openKeys(), path: src.path });
      // A write whose folder key is not open cannot be sealed now: hold its entry.
      again = new Set(res.writes.filter((w) => w.key && !K.vaults.has(w.key)).map((w) => w.id));
      return res.writes.filter((w) => !w.key || K.vaults.has(w.key)).map((w) => (w.t === "delete" ? { id: w.id, delete: true, base: w.base } : { id: w.id, kind: w.kind, doc: w.doc, key: w.key || null, base: w.base }));
    });
  } catch (e) {
    traceSync(e.code === "NotReady" ? "replay_not_ready" : "replay_failed");
    if (e.code === "NotReady") return;
    throw e;
  }
  if (!res) return;
  const left = [...res.pending];
  for (const e of src.todo) if (again.has(e.id) && !left.some((p) => p.id === e.id)) left.push(e);
  const held = left.length ? { path: src.path, todo: left } : null;
  if (fromFollow) {
    MB.m.follow = null;
    MB.m.held = held;
    await memberSave();
    traceSync("follow_settled", { held: left.length });
    memberPendingEdits(SYNC.engine);
    await moveDevice(src.prev);
    await afterSettle();
  } else {
    MB.m.held = held;
    await memberSave();
    memberPendingEdits(SYNC.engine);
  }
  replaySelf = true;
  try { await refreshLib(); } finally { replaySelf = false; }
}
/** After later syncs while entries wait for their record or key (throttled). */
function replaySoon() {
  if (replaySelf) return;
  const m = MB.m;
  const active = m && m.follow ? m.follow.reset && m.follow.based : !!(m && m.held && m.held.todo && m.held.todo.length);
  if (!active || !L.store || !L.store.leader || MB.replayTimer) return;
  MB.replayTimer = setTimeout(() => { MB.replayTimer = 0; memberRun(replayNow); }, 2000);
}
/** The device entry of my id before the follow moves to the new id (name kept; the role is always cache). */
async function moveDevice(prev) {
  const dev = L.store.device;
  if (!prev || prev === dev) return;
  await writeOps(() => {
    const r = CM("replica.record", { h: libH(), id: prev });
    if (!r || !r.vers.length) return null;
    const old = CM("merge.doc", { h: libH(), id: prev }) || {};
    const cur = CM("merge.doc", { h: libH(), id: dev }) || {};
    const doc = { name: old.name || cur.name || deviceName(), kind: "web", role: "cache", created: old.created || cur.created || Date.now(), temp: old.temp || cur.temp || 0 };
    return [CM("merge.edit_meta", { h: libH(), clock: L.clock, now: Date.now(), id: dev, kind: "d", device: doc }), { id: prev, kind: "d", delete: true, base: r.vers.map((x) => x.dot) }].filter(Boolean);
  });
}

/** "이 기기의 사본으로 계속 쓰기": keep my branch as my own copy. */
function memberKeepBranch() {
  return memberRun(async () => { MB.m.keep_branch = true; MB.m.removed = null; await memberSave(); });
}

// ------------------------------------------------------------------ pairing (§13.7, PROTOCOL §9.4)
/** The hello fields of a device that pairs or re-pairs: its format and keys. */
const helloKeys = (id) => ({ v: 4, sign: id.signPub, rk: id.rkPub });
const repairRefused = () => new Error(t("다시 연결을 거절당했습니다. 코드를 보여 주는 기기의 '기기 추가'에서 '처음 보는 기기 연결'을 켜고 새 코드를 넣어 주세요. 그래도 거절되면 두 기기를 모두 최신판으로 업데이트해 주세요"));
/** A code shown after a 연결 끊기 needs the library password. */
const pairPassword = () => new Error(t("연결을 끊은 뒤에는 기기를 추가할 때 스크랩북 비밀번호가 필요합니다. '기기 추가'를 다시 눌러 주세요"));
/** Does the password bundle `b` end at epoch `e`? */
const bundleAt = (b, e) => (b.e | 0) === (e.n | 0) && (b.eid || "") === (e.id || "");
/** Does the library's password bundle stop short of my epoch? A new device then needs one made for it (no forward link goes with a code). */
const pairNeedsPassword = () => !bundleAt(L.keys.bundle || {}, curEpoch());
/**
 * The options of a code about to be shown: `restored` and, when needed, `ring`, the ring of my epoch under the library
 * password (checked here), made for this code and kept nowhere else.
 */
async function pairOpts(password, restored) {
  if (!pairNeedsPassword()) return { restored };
  if (!password) throw Object.assign(pairPassword(), { code: "password_needed" });
  const lib = L.store.lib, at = curEpoch();
  const raw = await ringFromPassword(password, L.keys.bundle, lib, L.keys.path, L.keys.links || {});
  if (!raw) throw Object.assign(new Error(t("비밀번호가 틀렸습니다")), { code: "wrong_password" });
  try {
    // A library whose bundle ends short of my epoch is past epoch 0.
    const sealed = await HCrypto.newRingBundle(password, CM("keychain.aads", { lib, base: at }).ring, raw.subarray(0, 32 * ((at.n | 0) + 1)));
    return { restored, ring: { ...sealed, e: at.n, eid: at.id } };
  } finally { raw.fill(0); }
}
const repairUnknown = () => new Error(t("처음 보는 기기라 다시 연결을 거절했습니다. 백업에서 복원한 PC처럼 직접 다시 연결하려는 기기가 맞으면 '처음 보는 기기 연결'을 켜고 새 코드를 보여 주세요"));
const repairRemoved = () => new Error(t("연결을 끊은 기기는 다시 연결할 수 없습니다. 그 기기의 데이터를 지운 뒤 '기기 추가'로 새로 연결해 주세요"));
/** The text a re-pair's key proof covers: this pairing session and the keys asking (PROTOCOL §9.4). */
const repairText = (lib, session, sign, rk, chain) => CM("member.repair_input", { lib, room: session.room, offer: session.offer, join: session.join, sign, rk, chain });
/**
 * The chain of a re-pair hello that may be admitted: `proof` is the MAC of this session and these keys under the
 * library's epoch-0 PSK, and the chain's last card binds the keys. The pairing code alone proves nothing here.
 */
async function repairAsker(hello, opts) {
  const lib = L.store.lib, { chain, session, proof } = hello;
  const last = Array.isArray(chain) && lastOf(chain);
  if (!last || last.sign !== hello.sign || last.rk !== hello.rk || !session || typeof proof !== "string") throw repairRefused();
  let ok = false;
  try {
    ok = (await HNet.repairProofOk(L.keys.epochs[0].psk, repairText(lib, session, hello.sign, hello.rk, chain), proof)) &&
      CM("member.repair_chain_ok", { lib, chain, ok: await HCrypto.verifyChecks(CM("member.checks", { lib, chains: [chain] })) });
  } catch (_) { /* not a chain */ }
  if (!ok) throw repairRefused();
  // The old key passes the proof for a disconnected device too.
  const known = (await memberMembers())[cardId(last)];
  if (known) {
    // A member: the ring is wrapped to the recipient key recorded for it, never to another one a card puts under its name.
    if (lastOf(known).rk !== last.rk) throw repairRefused();
    return chain;
  }
  // A disconnected device does not come back with its identity.
  const chains = [chain, ...(await memberChains())];
  if (CM("rekey.repair_removed", { lib, ...docArgs(), ok: await docsOk(), at: curEpoch(), chains })) throw repairRemoved();
  // A new identity cannot be told from a restored backup's: once a device was disconnected, the person has to say so.
  if ((curEpoch().n | 0) > 0 && !opts.restored) throw repairUnknown();
  return chain;
}
/**
 * The offering side: given the new device's hello, its certificate with the documents and the path (and `ring`, the keys under the password,
 * when the library's bundle stops short of it); or, re-pairing, an admission and the documents.
 * `opts` ([`pairOpts`]): `restored` (take the re-pair of a device that is no member known here), `ring`.
 */
async function memberPairOffer(hello, opts = {}) {
  // Which side a new device would join is not settled yet.
  if (await memberStopped()) throw contested();
  const m = MB.m, lib = L.store.lib, me = myMemberId(), at = curEpoch();
  // No forward links: one opens the next epoch to whoever held the key before it, a disconnected device too.
  const out = { path: L.keys.path };
  const b = L.keys.bundle || {};
  if (b.e) { out.e = b.e; out.eid = b.eid; }
  // Only a device of this format joins: an older one would make a chain the tree refuses later.
  let keysOk = false;
  try { keysOk = hello.v === 4 && !!CM("member.id", { sign: hello.sign }) && CM("member.recipient_ok", { rk: hello.rk }); } catch (_) { /* not a key */ }
  if (!keysOk) throw new Error(t("이 기기는 이전 형식이라 연결할 수 없습니다. 두 기기를 모두 최신판으로 업데이트해 주세요"));
  if (hello.repair === true) {
    // No `path`: the admission carries the ring.
    const admit = await memberAdmit(await repairAsker(hello, opts));
    return { admit, docs: CM("docs.pack", { rekeys: MB.m.rekeys, admits: MB.m.admits }) };
  }
  if (pairNeedsPassword()) {
    // Also when the epoch moved after the code was shown.
    if (!opts.ring || !bundleAt(opts.ring, at)) throw pairPassword();
    out.ring = opts.ring;
  }
  const mine = (await memberMembers())[me] || m.chain;
  const now = Date.now();
  const sig = await identSign(m.ident, CM("member.cert_input", { lib, sign: hello.sign, rk: hello.rk, by: me, epoch: at, at: now }));
  // No member record here: the code alone must not make a member (a rekey wraps the next key to every recorded one).
  // The new device writes its own once it has opened the library with the password (ensureMemberRecord).
  out.chain = [...mine, { sign: hello.sign, rk: hello.rk, cert: { by: me, epoch: at, at: now, sig } }];
  out.docs = CM("docs.pack", { rekeys: m.rekeys, admits: m.admits });
  return out;
}
/** The documents a pairing bundle or a repair answer carries (`docs`: every card once). */
function bundleDocs(b) {
  const r = b && b.docs ? CM("docs.unpack", { set: b.docs }) : { rekeys: [], admits: [] };
  return { rekeys: r.rekeys || [], admits: r.admits || [] };
}

/** 다시 연결: pair again through a member's code, keeping this store. */
async function memberRepair(code) {
  if (L.demo) throw new Error("the demo connects to nothing"); // never to a relay
  const m = MB.m;
  const id = m.ident;
  const lib = L.store.lib, psk = L.keys.epochs[0].psk, chain = m.chain;
  const hello = async (session) => ({ ...helloKeys(id), repair: true, chain, proof: await HNet.repairProof(psk, repairText(lib, session, id.signPub, id.rkPub, chain)) });
  let b;
  try {
    b = await HNet.pairJoin({ relay: L.relay || GLEANASH_RELAY, code, kind: "web", name: deviceName(), hello });
  } catch (e) {
    // The other side does not say why: a device that knows it was disconnected can (a restored backup's new identity
    // is "unknown" to the documents, never removed).
    throw /^Protocol: the offering device refused/.test(e && e.message) ? (m.removed ? repairRemoved() : repairRefused()) : e;
  }
  if (b.lib !== L.store.lib) throw new Error(t("다른 스크랩북의 코드입니다"));
  return memberRun(async () => {
    const m = MB.m;
    m.removed = null;
    m.keep_branch = false;
    notWaiting(m);
    // The stored answers go first: one left over would lead back to the side answered before.
    m.answers = {};
    await memberSave();
    const docs = bundleDocs(b);
    await memberDocsArrived(docs.rekeys, [...docs.admits, ...(b.admit ? [b.admit] : [])]);
    // Where the way to the admitting member passes a contest, its side is the answer now.
    const plan = b.admit ? CM("rekey.repaired", { lib: L.store.lib, ...docArgs(), ok: await docsOk(), me: myMemberId(), at: curEpoch(), admitted: b.admit.epoch }) : null;
    if (plan) {
      MB.m.answers = plan.answers || {};
      if (plan.chain) MB.m.chain = plan.chain;
      await memberSave();
      await memberFeed(syncEngines());
    }
    const d = await decideHere(plan ? plan.from : curEpoch());
    if (plan && Object.keys(plan.answers || {}).length) await dropOverruled(d);
    await memberDecided(d);
  });
}

// ------------------------------------------------------------------ the screen's view
/** Device id → {member, member?: in my epoch, by: introducer's name}; refreshed after changes (async). */
function memberRowsSoon() {
  if (MB.rowsTimer || !MB.m || !L.store) return;
  MB.rowsTimer = setTimeout(async () => {
    MB.rowsTimer = 0;
    try {
      const members = await memberMembers();
      const meta = (L.view && L.view.meta) || {};
      const names = {};
      for (const [id, d] of Object.entries((L.view && L.view.devices) || {})) { const mm = meta[id] && meta[id].member; if (mm) names[mm] = d.name || deviceKindLabel(d.kind); }
      const rows = {};
      for (const id of Object.keys((L.view && L.view.devices) || {})) {
        const mm = meta[id] && meta[id].member;
        if (!mm) continue;
        const c = members[mm];
        const by = c && c.length >= 2 ? cardId(c[c.length - 2]) : "";
        rows[id] = { member: mm, in: !!c, by: by ? names[by] || t("다른 기기") : "" };
      }
      // Members a rekey on this device's path removed (a user's 연결 끊기).
      // A device that is not a member but was never removed (a restored PC
      // waiting to be admitted) is not in here and stays in the list.
      let removed = [];
      try {
        const ok = await docsOk();
        const at = curEpoch();
        const gone = new Set();
        // Explicitly removed by a rekey on this device's path.
        const path = (CM("rekey.cuts", { lib: L.store.lib, ...docArgs(), ok, epoch: at }).path || []);
        for (const e of path) {
          const d = MB.m.rekeys.find((x) => x.to === e.n && docId(x) === e.id);
          if (d) for (const m of d.removed || []) gone.add(m);
        }
        // And one the winning rekey did not list whose introducer did not
        // stay (a cascade): decide for every chain we know.
        const chains = new Map();
        const addChain = (c) => { const id = cardId(lastOf(c)); if (id && !chains.has(id)) chains.set(id, c); };
        for (const d of MB.m.rekeys) for (const c of d.members || []) addChain(c);
        for (const a of MB.m.admits) addChain(a.member || []);
        for (const c of await memberChains()) addChain(c);
        for (const [id, chain] of chains) {
          if (gone.has(id)) continue;
          const d = CM("rekey.decide", { lib: L.store.lib, ...docArgs(), ok, me: id, chain, at });
          if (d && d.do === "removed") gone.add(id);
        }
        removed = [...gone];
      } catch (e) { console.warn("removed members", e); }
      MB.rows = { rows, members, names, removed };
      memberUi();
    } catch (e) { console.warn("member rows", e); }
  }, 200);
}
/** What the member state means for the screen: "removed" / "waiting" / "following" / "". */
function memberState() {
  const m = MB.m;
  if (!m) return "";
  if (m.removed && !m.keep_branch) return "removed";
  if (m.follow || MB.progress) return "following";
  if (m.waiting) return "waiting";
  return "";
}
/** "키를 바꾸는 중 · 다시 받는 중 {0}%": dots of the base received so far. */
function memberProgress() {
  const fo = MB.m && MB.m.follow;
  if (!fo || fo.based || !L.store) return null;
  const v = L.store.info().v || {};
  let done = 0, total = 0;
  for (const [d, n] of Object.entries(fo.cut || {})) { total += n; done += Math.min(n, v[d] || 0); }
  return total ? Math.floor((100 * done) / total) : 0;
}
function memberUi() {
  if (typeof onMemberChanged === "function") onMemberChanged();
}
/** Tests: membership internals. */
function memberDebug() {
  return { frozen: MB.m ? MB.m.frozen.map((f) => f.epoch) : [], me: myMemberId(), epoch: curEpoch(), state: memberState(), follow: MB.m && MB.m.follow, removed: MB.m && MB.m.removed, waiting: MB.m && MB.m.waiting, unknown: MB.m && MB.m.unknown, waitingAt: MB.m && MB.m.waiting_at, connected: MB.m ? MB.m.connected : [], rekeys: MB.m ? MB.m.rekeys.length : 0, admits: MB.m ? MB.m.admits.length : 0, log: L.store ? L.store.ownLog().length : 0, lingers: MB.m ? MB.m.lingers : [], decision: MB.decision, contested: memberContests(), answers: MB.m ? MB.m.answers : {}, intents: MB.m ? MB.m.intents : [], chain: MB.m ? MB.m.chain : [] };
}

/** A timeout report without certificates, keys or edits from memberDebug(). */
function memberFollowDebug() {
  const fo = MB.m?.follow, eng = SYNC.engine;
  const status = eng?.status();
  const store = L.store?.info();
  const missing = Object.entries(fo?.cut || {})
    .map(([device, required]) => ({ device, required, have: store?.v?.[device] || 0 }))
    .filter(({ required, have }) => have < required);
  return {
    epoch: curEpoch(), phase: memberState(), based: fo?.based, missing,
    engine: !!eng, engineEpoch: eng?.o.cfg.room, starting: !!SYNC.starting, leader: !!L.store?.leader,
    relayUp: SYNC.relayUp, roomPresence: SYNC.net?.roomPresence(), transportPeers: SYNC.up.size,
    lingers: SYNC.lingers.map((l) => l.epoch.n),
    base: status?.base, hasSyncError: !!(status?.last_error || SYNC.lastError), device: store?.device,
    driver: eng && { running: eng.running, queued: eng.q.length, faults: eng.counters.faults, restarts: eng.counters.restarts },
    peers: status?.peers.map(({ peer, device, kind, sync, linger, epoch }) => ({ peer, device, kind, sync, linger, epoch })),
    trace: syncTrace,
  };
}
