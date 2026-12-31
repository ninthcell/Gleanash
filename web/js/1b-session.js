// ------------------------------------------------------------------ the open library
// The phone's own copy, with nothing between the screen and the device's
// storage: HStore (IndexedDB/OPFS) holds the sealed records, core.wasm
// (HCore) merges sibling versions into what the screen shows and makes the
// edits (HLC-stamped, field by field), Web Crypto (HCrypto) seals and opens.
// Same formats and the same rules as the desktop's src/session.rs.
//
// Keys: K.dk is the library data key of the current key epoch (a
// non-extractable CryptoKey kept in IndexedDB; the keys of earlier epochs of
// this device's path open older versions by their `e`, 1e-member.js);
// K.vaults the folder passwords opened in this session, by vault record id
// (forgotten when the app closes).
const K = { dk: null, vaults: new Map() };
const L = {
  store: null, clock: 0, view: null, keys: null,
  demo: false, // the demo scrapbook: a memory store, no relay, no engine (startDemo)
  // Does the browser keep this site's data when space runs short? "yes" | "no" | "unknown"
  // (readPersist, 5c-install.js; WebKit's false is "unknown"); `persistRaw`: what persisted() said (true, false, null).
  persist: "unknown", persistRaw: null,
  // The relay: `relay` is the one the transport uses now, `relayWant` the
  // library record's (meta.relay, a cache of it), `relayPrev` the relay to fall back to while the
  // wanted one has not answered yet (meta.relay_prev), `relayRetryAt` when to try the wanted one again.
  relay: "", relayWant: "", relayPrev: "", relayRetryAt: 0, relayNoticed: "", relayFailTold: "", relayDevMemo: "",
  // A relay taken from a scanned QR or a link (`relayAcceptQr`): `relayQrOver` is the record's `<relay>|<stamp>` it was put over
  // (meta.relay_qr: that record state is not followed again), `relayQr` the address while the page waits for its first welcome,
  // `relayQrTold` that its "cannot reach" toast was shown; `peerSeen` when a device was last met (meta.peer_seen, the 7-day notice).
  relayQrOver: "", relayQr: "", relayQrTold: false, peerSeen: 0,
  localOnly: new Set(), localAt: new Map(), localSize: new Map(), onlyHere: new Set(), resealed: new Set(), replaced: new Map(), told: new Set(), prevDevice: "", followed: [],
};
const libH = () => L.store.h;
const openKeys = () => [...K.vaults.keys()];

async function loadCore() {
  if (!HCore.loaded) await HCore.load(typeof GLEANASH_WASM !== "undefined" ? GLEANASH_WASM : "/core.wasm");
}

/** Open the library on this device. False when there is none. `mode` "memory": the one a public-PC connect just made. */
async function openLibrary({ mode } = {}) {
  await loadCore();
  const st = await HStore.open({ mode });
  if (!st) return false;
  // One format only (docs/PQC_DESIGN.md §6): a library of an earlier one is refused with a message.
  if (!HCore.call("member.is_current_lib", { lib: st.lib })) { st.close(); throw new Error(t("이전 형식의 스크랩북이라 이 판에서는 열 수 없습니다. 새 스크랩북을 만들고 기기를 다시 연결해 주세요")); }
  const keys = await st.meta("keys");
  if (!keys || !keys.dk) { st.close(); throw new Error(t("파일 키가 없습니다")); }
  K.dk = keys.dk;
  L.keys = keys;
  L.store = st;
  await relayReload();
  if (L.demo) L.relay = L.relayWant = ""; // the demo never reaches a relay (not the build's either)
  L.clock = HCore.call("clock.new", { device: st.device }).h;
  await loadLocalOnly(st);
  st.on(onStoreEvent);
  await checkDataKey();
  await ensureDevice();
  await memberAttach();
  await refreshLib();
  if (st.leader) housekeepingSoon();
  if (!L.demo) syncAttach(); // the demo has no engine, no relay socket, no WebRTC and no BroadcastChannel
  return true;
}

function onStoreEvent(e) {
  if (e.t === "remote" || e.t === "synced") refreshLib();
  else if (e.t === "wipe") location.reload();
  else if (e.t === "leader") housekeepingSoon();
  else if (e.t === "rotated") {
    HCore.call("clock.set_device", { h: L.clock, device: e.device });
    ensureDevice().then(refreshLib);
  }
}

/** The stored key must open this library (a damaged store must not show an empty library). */
async function checkDataKey() {
  for (const id of ["library", L.store.device]) {
    const r = HCore.call("replica.record", { h: libH(), id });
    if (!r || !r.vers.length) continue;
    const x = r.vers[0];
    const key = L.keys.epochs ? (L.keys.epochs[x.e || 0] || {}).dk : K.dk;
    if (!x.k && key && (await HCrypto.openRecord(key, r.kind, id, x.v)) === null) throw new Error(t("비밀번호가 틀렸습니다"));
    return;
  }
}

// ------------------------------------------------------------------ decryption hand-off (open.pending → Web Crypto → open.provide)
async function ensureOpen() {
  for (let round = 0; round < 1000; round++) {
    const list = HCore.call("open.pending", { h: libH(), keys: openKeys(), limit: 1500 });
    if (!list.length) return;
    const items = await Promise.all(list.map(async (x) => {
      // The library key of the epoch that sealed it (§13: versions carry `e`).
      const key = x.k ? K.vaults.get(x.k) : epochKey(x.e || 0);
      return { dot: x.dot, plain: key ? await HCrypto.openRecord(key, x.kind, x.id, x.v) : null };
    }));
    HCore.call("open.provide", { h: libH(), items });
  }
}

// ------------------------------------------------------------------ merging into the screen's model
let refreshing = null, refreshAgain = false;
/** Re-merge and redraw (coalesced). */
function refreshLib() {
  if (refreshing) { refreshAgain = true; return refreshing; }
  refreshing = (async () => {
    do { refreshAgain = false; await doRefresh(); } while (refreshAgain);
  })().catch((e) => { console.error(e); sessionNotice(e.message); }).finally(() => { refreshing = null; });
  return refreshing;
}

// Incremental (P5): core.wasm keeps the merged view and `merge.changes` hands
// over only what moved since the last call; S.lib is updated in place. The
// whole library comes only the first time for a library handle (or `all`).
async function doRefresh() {
  const h = libH();
  const all = !S.lib || L.viewH !== h;
  let P = all ? null : S.lib, tree = false, meta = false, wake = all;
  for (let i = 0; i < 3; i++) {
    await ensureOpen();
    const c = HCore.call("merge.changes", { h, keys: openKeys(), all: all && i === 0 });
    if (c.full || !P) { P = new Plain(); L.view = {}; }
    for (const id of c.removed) P.remove(id);
    for (const it of c.items) P.put(toItem(it));
    // Hash back-fill only when this refresh could have brought work (not a whole-library scan per change).
    const hashless = (it) => it.file && it.file.fk && !it.file.ch && !it.file.clip && !it.file.link && !it.file.board; // a clip, a link item or a board has no original to hash
    wake = wake || c.full || c.items.some(hashless) || (c.members || []).some(hashless);
    // Records merged into another entry (equal content), per record; and
    // entries now shown under another id (selection, open sheet and viewer follow).
    for (const id of c.members_gone || []) P.members.delete(id);
    for (const it of c.members || []) P.members.set(it.id, toItem(it));
    for (const [a, b] of Object.entries(c.replaced || {})) followEntry(a, b);
    const V = L.view;
    for (const k of ["hidden", "needs_key", "reseal", "broken", "device"]) V[k] = c[k];
    if (c.tree) {
      Object.assign(V, { folders: c.folders, lifted: c.lifted, vaults: c.vaults });
      P.folders = c.folders.map((f) => ({ id: f.id, name: f.name, parent: f.parent || null, color: f.color || "", created: f.created, lock: f.lock || null, siblings: f.siblings }));
      tree = true;
    }
    if (c.meta) {
      Object.assign(V, { meta: c.meta_docs, devices: c.devices, library_contested: c.library_contested });
      const name = V.meta.library && typeof V.meta.library.name === "string" && V.meta.library.name;
      P.name = name || t("내 스크랩북");
      meta = true;
    }
    if (Object.keys(V.reseal).length && (await reseal(V))) continue; // the re-sealed versions merge once more
    break;
  }
  L.viewH = h;
  const v = L.view;
  if (meta) { await adoptBundle(v); await adoptRelay(v); }
  S.lib = P;
  if (tree) {
    for (const f of v.lifted) {
      if (L.told.has(f)) continue;
      L.told.add(f);
      const fd = P.folders.find((x) => x.id === f);
      sessionNotice(t("두 기기에서 폴더를 서로의 안으로 옮겨서 '{0}' 폴더를 맨 위로 꺼냈습니다", fd ? fd.name : ""));
    }
  }
  updateLocalOnly();
  synced();
  syncAfterRefresh();
  replaySoon();
  relayNoteDevice().catch((e) => console.warn("device relay", e)); // the device record may have arrived after the last status
  memberRowsSoon();
  if (wake) backfillSoon();
}

/** The screen's form of a merged item. An item with an address but no file yet is a pending link.
 *  A link item has `link` and, like it, `ext` "url"; its key (`fk`) is for its preview only.
 *  A clip has `clip: {src, sch?, a, b}` (ms on the original's timeline) and a key
 *  (`fk`) for its own preview only: `file` (an original of its own) is false for it. */
function toItem(v) {
  const f = v.file || {};
  const pending = !f.fk && !!v.url;
  return {
    id: v.id, name: v.name, ext: f.link || pending ? "url" : f.ext || "", mime: f.mime || "", size: f.size || 0, width: f.width || 0, height: f.height || 0,
    tags: v.tags, folders: v.folders, annotation: v.annotation || "", cite: v.cite || null, url: v.url || "", star: v.star || 0, palette: f.palette || [], palette_w: f.palette_w || [],
    added: f.added > 0 ? f.added : v.modified, modified: v.modified, taken: f.taken || 0, taken_off: f.taken_off ?? null, deleted: v.deleted > 0, has_thumb: !!f.has_thumb, fk: f.fk || "", file: !!f.fk && !f.clip && !f.link && !f.board, clip: f.clip || null, link: !!f.link, board: v.board || null,
    vault: v.vault || null, siblings: v.siblings, pending, ch: f.ch || "", members: v.members || [],
  };
}

/** Entry `a` is now shown as `b` (merged with equal content, or its representative deleted). */
function followEntry(a, b) {
  L.replaced.delete(b); // b is shown again (e.g. kept by 정리): no older "b is now …" applies
  L.replaced.set(a, b);
  L.followed.push([a, b]); // told to the screens with the next library event (synced)
}
/** The id an entry is shown under now (after merges). */
function followId(id) {
  for (let i = 0; i < 20 && L.replaced.has(id); i++) id = L.replaced.get(id);
  return id;
}
/** The record ids behind an entry. */
const recordsOf = (it) => (it.members && it.members.length ? it.members : [it.id]);
/** Base64 SHA-256 of the original's bytes (the content hash; equal to the desktop's). */
async function contentHash(bytes) {
  return HCrypto.b64e(new Uint8Array(await crypto.subtle.digest("SHA-256", bytes)));
}

/**
 * Read the originals only on this device, with the time each was added here, from the store (`L.localOnly`, `L.localAt`),
 * and the size each is stored at (`L.localSize`: the sealed file, the number the storage line counts too).
 */
async function loadLocalOnly(st) {
  const at = await st.localOnlyAt();
  L.localAt = at;
  L.localOnly = new Set(at.keys());
  const had = L.localSize;
  L.localSize = new Map();
  for (const id of L.localOnly) {
    let n = had.get(id);
    if (n === undefined) { try { const m = await st.blobs.meta(id, "original"); n = m && m.where !== "part" ? m.size : undefined; } catch (_) { /* store closing */ } }
    if (n !== undefined) L.localSize.set(id, n);
  }
}

/** Items not on any other device yet (pictures, edits, address-only items; 1d-syncapp.js): the banner and the logout warning. */
function updateLocalOnly() {
  const lo = syncLocalOnly(); // (the demo has no other device to send to: nothing is "only here")
  L.lastLo = lo; // the screen wake lock reads it (1d-syncapp.js syncWakeUpdate)
  setLocalOnlyCount(lo.total, lo);
  // The pictures among them, for the card marks (2-main.js cardOnlyHere) and the view of them (1f-source.js "onlyhere"):
  // cards on screen follow when the set changes, whatever the view option says (the sign is always drawn).
  const before = L.onlyHere;
  L.onlyHere = new Set(lo.ids.filter((id) => L.localOnly.has(id)));
  if (before.size !== L.onlyHere.size || [...L.onlyHere].some((id) => !before.has(id))) {
    if (S.view === "onlyhere" && DS && DS.changed) DS.changed(); // the list itself changes: ask it again
    else visibleSoon();
  }
  return lo.total;
}

/** §3.4: the one automatic write. Items sealed with another key than their folder now needs. */
async function reseal(v) {
  const ids = Object.keys(v.reseal).filter((id) => {
    const r = HCore.call("replica.record", { h: libH(), id });
    const sig = id + "|" + (r ? r.vers.map((x) => x.dot.join(":")).join(",") : "");
    if (L.resealed.has(sig)) return false;
    L.resealed.add(sig);
    return true;
  });
  if (!ids.length) return false;
  try {
    const r = await writeOps(() => HCore.call("merge.edit_items", { h: libH(), clock: L.clock, now: Date.now(), keys: openKeys(), ids, patch: {} }));
    return r.ops.length > 0;
  } catch (e) { console.warn("re-seal", e); return false; }
}

/** §5.4: the password bundle in the library record is the one that counts. */
async function adoptBundle(v) {
  const b = v.meta.library && v.meta.library.keys;
  if (!b || !b.wrapped_dk) return;
  const cur = L.keys.bundle || {};
  const nb = { salt: b.salt, iter: b.iter, wrapped_dk: b.wrapped_dk };
  if (b.e) { nb.e = b.e; nb.eid = b.eid || ""; } // a ring bundle of a later base epoch
  if (b.wrapped_bk) nb.wrapped_bk = b.wrapped_bk; // the backup key under the password and under the library key (§1.2a)
  if (b.bk) nb.bk = b.bk;
  if (cur.wrapped_dk === b.wrapped_dk && cur.salt === b.salt && cur.iter === b.iter && (cur.e || 0) === (b.e || 0)) {
    // Only the backup key changed (a desktop made it): not a new password, no notice.
    if ((cur.wrapped_bk || "") !== (nb.wrapped_bk || "") || (cur.bk || "") !== (nb.bk || "")) {
      L.keys = { ...L.keys, bundle: nb };
      await L.store.setMeta("keys", L.keys);
    }
    return;
  }
  const had = !!cur.wrapped_dk;
  L.keys = { ...L.keys, bundle: nb };
  await L.store.setMeta("keys", L.keys);
  if (had && L.adoptedNotice !== b.wrapped_dk) {
    L.adoptedNotice = b.wrapped_dk;
    // K1: my bundle's base is on a branch I left by following another device's 연결 끊기: that branch's password is the one now.
    const path = L.keys.path || [];
    const onPath = (x) => path.some((e) => (e.n | 0) === (x.e | 0) && (e.id || "") === (x.eid || ""));
    sessionNotice(path.length > 1 && !onPath(cur) && onPath(b)
      ? t("다른 기기의 연결 끊기를 따르면서 스크랩북 비밀번호가 그 기기 쪽에서 쓰는 비밀번호로 돌아갔습니다. 다음에 열 때는 그 비밀번호를 쓰세요")
      : t("다른 기기에서 스크랩북 비밀번호를 바꿨습니다. 다음에 열 때는 새 비밀번호를 쓰세요"));
  }
}

/**
 * The library record's `relay` is the relay of this device (the stored
 * `meta.relay` is only a cache of it). When another device changed it, this page moves there at once:
 * the old address is kept as `relay_prev` (1d-syncapp.js falls back to it when the new relay does not
 * answer within 30 s and tries again every 10 minutes), the person is told once per move (`relay_noticed`
 * = `<relay>|<stamp of the record's relay field>`), and the first sync there writes the device record's
 * `relay` (relayNoteDevice). Go never writes the library record's `relay` and never types one.
 */
async function adoptRelay(v) {
  if (!L.store || !L.store.leader) return; // the leader tab owns the connection and these writes
  const lib = v.meta.library;
  const rec = relayOfRecord(lib);
  if (!rec || relaySame(rec, L.relayWant)) return;
  const inUse = L.relay;
  const stamp = (lib._h && lib._h.relay) || "";
  const key = `${rec}|${stamp}`;
  if (L.relayQrOver === key) return; // a relay from a QR stands over this very state of the record (relayAcceptQr)
  // A relay to fall back to exists only when this device was on one and that one answers now: when the
  // transport is down (the old relay is dead, §3.9.3) there is nothing worth going back to, so the page
  // stays on the new address, with no 30 s wait and no fall-back toast.
  const had = !!inUse && !relaySame(inUse, rec);
  const prev = had && (!SYNC.engine || SYNC.relayUp) ? inUse : "";
  L.relayWant = rec;
  L.relayPrev = prev;
  L.relayRetryAt = 0;
  L.relay = rec;
  const metas = { relay: rec, relay_prev: prev, relay_retry: 0 };
  const told = had && L.relayNoticed !== key;
  if (told) { L.relayNoticed = key; metas.relay_noticed = key; }
  await L.store.setMetas(metas);
  if (told) sessionNotice(t("다른 기기에서 릴레이를 {0}(으)로 바꿔 이 기기도 옮겼습니다", relayHost(rec)));
  syncRelayMoved();
}

/**
 * A relay QR or link (`#r=…&m=…`, or a pairing link `#j=…&r=…&m=…`) names the
 * library's relay for a device that lost it. `m` must be right for the PSK of the key generation this device is on, not an earlier
 * one (§5.3: a member removed since still holds those); then `meta.relay` becomes `r` and the transport goes there at once, with no
 * fall-back to the old address (the person chose it, and the old one is usually dead). The library record is not written (Go never does). The record's own state at this moment is
 * remembered (`relay_qr`) so that a merge that still brings the old address does not take the page back; what the record says
 * later (another value, another stamp) is followed as always. Resolves to "ok" | "same" | "mismatch" | "unusable" | "none".
 * `quiet`: no toast when the address is the one in use already (a link opened right after pairing).
 */
async function relayAcceptQr(hit, { quiet = false } = {}) {
  const st = L.store;
  if (!st || !st.leader || !L.keys || !hit || !hit.relay) return "none";
  if (!L.keys.psk || !(await HNet.relayQrOk(L.keys.psk, hit.relay, hit.tag))) return "mismatch";
  const r = relayNorm(hit.relay);
  if (!relayUsable(r)) return "unusable";
  if (relaySame(r, L.relay) && !L.relayPrev) {
    if (!quiet) { sessionNotice(t("릴레이를 받았습니다: {0}", relayHost(r))); if (typeof syncKick === "function") syncKick(); }
    return "same";
  }
  const lib = L.view && L.view.meta && L.view.meta.library;
  const rec = relayOfRecord(lib), stamp = (lib && lib._h && lib._h.relay) || "";
  L.relayQrOver = rec ? `${rec}|${stamp}` : "";
  L.relayWant = r;
  L.relayPrev = "";
  L.relayRetryAt = 0;
  L.relay = r;
  L.relayQr = r;
  L.relayQrTold = false;
  await st.setMetas({ relay: r, relay_prev: "", relay_retry: 0, relay_qr: L.relayQrOver });
  sessionNotice(t("릴레이를 받았습니다: {0}", relayHost(r)));
  syncRelayMoved();
  return "ok";
}
/** The relay a QR's text carries (`<origin>/#r=…&m=…`, with or without `j`): `{ relay, tag }`, or null. */
function relayHitFromText(text) {
  let url;
  try { url = new URL(text); } catch (_) { return null; }
  if (url.protocol !== "https:" && url.protocol !== "http:") return null;
  const h = pairRelayFromParams(url.hash);
  return h.relay ? h : null;
}
/** A relay link opened in this browser (the hash the app was opened with): taken once the library is open. */
async function relayAcceptHash(hash) {
  const h = pairRelayFromParams(hash);
  if (!h.relay) return "none";
  return relayAcceptQr(h, { quiet: true });
}
/** The relay taken from a QR did not answer within the wait (1d-syncapp.js): said once; the page stays on it and tries again. */
function relayQrUnreachable() {
  if (L.relayQrTold) return;
  L.relayQrTold = true;
  sessionNotice(t("QR의 릴레이({0})에 연결할 수 없습니다. PC에서 그 릴레이가 켜져 있는지 확인하세요", relayHost(L.relay)));
}

/** The relay state from the store (open, and a tab that became the leader). */
async function relayReload() {
  const st = L.store;
  const prev = (await st.meta("relay_prev")) || "";
  const retry = (await st.meta("relay_retry")) || 0;
  L.relayWant = (await st.meta("relay")) || GLEANASH_RELAY;
  L.relayPrev = prev;
  L.relayNoticed = (await st.meta("relay_noticed")) || "";
  L.relayFailTold = (await st.meta("relay_failtold")) || "";
  L.relayQrOver = (await st.meta("relay_qr")) || "";
  // When another device was last met: the 7-day notice counts from it. A device with no stamp yet starts counting now.
  let seen = +(await st.meta("peer_seen")) || 0;
  if (!seen && st.leader) { seen = Date.now(); await st.setMeta("peer_seen", seen); }
  L.peerSeen = seen;
  // Fell back a moment ago: stay on the old relay until the retry is due (not 30 s of waiting at every start).
  const holding = !!prev && retry > Date.now();
  L.relay = holding ? prev : L.relayWant;
  L.relayRetryAt = holding ? retry : 0;
}

/**
 * The new relay did not answer in time (1d-syncapp.js): the transport goes back to the old one, with a
 * toast once per move, and the new one is tried again at `retryAt`. The record is left as it is.
 */
async function relayFellBack(retryAt) {
  if (!L.relayPrev || !L.store) return false;
  L.relay = L.relayPrev;
  L.relayRetryAt = retryAt;
  const lib = L.view && L.view.meta && L.view.meta.library;
  const key = `${L.relayWant}|${(lib && lib._h && lib._h.relay) || ""}`;
  const told = L.relayFailTold !== key;
  if (told) L.relayFailTold = key;
  await L.store.setMetas({ relay_retry: retryAt, ...(told ? { relay_failtold: key } : {}) });
  if (told) sessionNotice(t("새 릴레이({0})에 연결할 수 없어 옛 릴레이로 계속 연결합니다", relayHost(L.relayWant)));
  return true;
}

/**
 * The old relay, fallen back to, does not answer either (1d-syncapp.js, §3.9.3): the wanted relay for good.
 * A move falls back once; the page does not go to and fro between two relays that both do not answer.
 */
async function relayGiveUp() {
  if (!L.store || !L.relayPrev) return false;
  L.relay = L.relayWant;
  L.relayPrev = "";
  L.relayRetryAt = 0;
  await L.store.setMetas({ relay_prev: "", relay_retry: 0 });
  return true;
}

/** The retry is due: the wanted relay again (1d-syncapp.js connects). */
async function relayTryAgain() {
  if (!L.store || !L.relayPrev) return;
  L.relay = L.relayWant;
  L.relayRetryAt = 0;
  await L.store.setMetas({ relay_retry: 0 });
}

/**
 * After a first sync with another device on this relay (past the first hello): the device record says
 * so (`relay`; counted per member by the desktop), and the fallback address
 * is dropped. Written once per device id and relay, through the same commit path as every edit.
 */
async function relayNoteDevice() {
  const st = L.store;
  if (!st || !st.leader || !L.relay || L.relayDevBusy || !SYNC.relayUp || !SYNC.st || !relaySame(SYNC.relayAt, L.relay)) return;
  if (!SYNC.st.peers.some((p) => p.sync !== "hello")) return;
  const dev = st.device, relay = relayNorm(L.relay), memo = dev + "|" + relay;
  if (L.relayDevMemo !== memo) {
    const cur = L.view && L.view.meta && L.view.meta[dev];
    if (!cur) return; // the device record is not merged yet: the next status
    L.relayDevBusy = true;
    try {
      if (!(typeof cur.relay === "string" && relaySame(cur.relay, relay))) {
        await writeOps(() => HCore.call("merge.edit_meta", { h: libH(), clock: L.clock, now: Date.now(), id: dev, kind: "d", set: { relay } }));
      }
      L.relayDevMemo = memo;
    } finally { L.relayDevBusy = false; }
    await refreshLib(); // the device list and the next merge see the written field
  }
  if (relaySame(L.relay, L.relayWant) && (L.relayPrev || L.relayRetryAt)) {
    L.relayPrev = "";
    L.relayRetryAt = 0;
    await st.setMetas({ relay_prev: "", relay_retry: 0 });
    syncRelayConfirmed();
  }
}

/** The device list's "on the old relay" mark for a row: this device while it has fallen back, another by its device record's `relay`. */
function relayDeviceOld(d) {
  if (!L.store || !L.view || !L.view.meta) return false;
  if (d.this) return !!L.relayWant && !!L.relay && !relaySame(L.relay, L.relayWant);
  const lib = relayOfRecord(L.view.meta.library);
  if (!lib) return false;
  // The newest of the member's device records that names a relay (a member's records rotate).
  let best = null;
  for (const [id, m] of Object.entries(L.view.meta)) {
    if (!m || typeof m.relay !== "string" || !m.relay || !(L.view.devices || {})[id]) continue;
    if (id !== d.id && !(d.member && m.member === d.member)) continue;
    const at = (m._h && m._h.relay) || "";
    if (!best || at > best.at) best = { relay: m.relay, at };
  }
  return !!best && relayStale(lib, best.relay);
}

// ------------------------------------------------------------------ writing
/**
 * Make record writes with `prepare` (a core edit helper: its ops), seal them
 * here and commit them as one unit, inside the store's write lock. Runs
 * `prepare` again if versions it needs were not opened yet or changed.
 * `extra`: keys of vault records created by this very write. `local`: ids whose
 * original is only here, marked in the same transaction as the commit (A4).
 */
async function writeOps(prepare, extra = new Map(), local = null) {
  return L.store.write(async () => {
    for (let attempt = 0; attempt < 5; attempt++) {
      await ensureOpen();
      let out;
      try { out = prepare(); } catch (e) { if (e.code === "NeedOpen") continue; throw e; }
      const list = (out == null ? [] : Array.isArray(out) ? out : out.ops ? out.ops : [out]).filter(Boolean);
      if (!list.length) return { ops: [], out };
      // logs: per op, what the own-edit log needs (§13.4; replica.commit `plains`): the plaintext it
      // writes, the one it was built on when that is not the record's own merged document (a merged
      // entry's write without the user's change), or entries to log instead (the tidy intent).
      const ops = [], expect = {}, plains = [], logs = [];
      for (const o of list) {
        expect[o.id] = o.base || [];
        const lg = {};
        if (o.before != null) lg.before = o.before;
        if (o.instead) lg.instead = o.instead;
        logs.push(lg);
        if (o.delete) { ops.push({ t: "delete", id: o.id }); continue; }
        lg.after = o.doc;
        const key = o.key ? extra.get(o.key) || K.vaults.get(o.key) : K.dk;
        if (!key) throw new Error(t("잠긴 폴더를 먼저 열어 주세요"));
        const op = { t: "put", id: o.id, kind: o.kind, v: await HCrypto.sealRecord(key, o.kind, o.id, o.doc) };
        if (o.key) op.k = o.key;
        ops.push(op);
        plains.push([ops.length - 1, o.doc]);
      }
      let r;
      try { r = await L.store.commit(ops, expect, local, logs); } catch (e) { if (e.code === "Changed") continue; throw e; }
      // What was just sealed need not be opened again.
      HCore.call("open.provide", { h: libH(), items: plains.filter(([i]) => r.dots[i]).map(([i, doc]) => ({ dot: r.dots[i], plain: doc })) });
      return { ops: list, out, dots: r.dots };
    }
    throw new Error(t("다른 기기에서 계속 바뀌고 있어 저장하지 못했습니다"));
  });
}

function deviceName() {
  const ua = navigator.userAgent;
  // An iPad asking for the desktop site says "MacIntel" with touch points. An
  // iPhone's UA says "like Mac OS X" as well, so "Mac" in the UA is no iPad.
  const ipad = /iPad/.test(ua) || (navigator.platform === "MacIntel" && (navigator.maxTouchPoints || 0) > 1);
  const os = ENV.ios ? (ipad ? "iPad" : "iPhone") : /Android/.test(ua) ? "Android" : /Mac/.test(ua) ? "Mac" : /Windows/.test(ua) ? "Windows" : /Linux/.test(ua) ? "Linux" : "";
  const br = /Edg\//.test(ua) ? "Edge" : /Firefox\//.test(ua) ? "Firefox" : /Chrome\//.test(ua) ? "Chrome" : /Safari\//.test(ua) ? "Safari" : t("웹");
  return ENV.standalone ? `Gleanash · ${os || br}` : [br, os].filter(Boolean).join(" · ");
}

/** This device in the device list, once per device id; after a rotation the old entry moves. */
async function ensureDevice() {
  const dev = L.store.device;
  const live = (id) => { const r = HCore.call("replica.record", { h: libH(), id }); return !!(r && r.vers.length); };
  if (live(dev)) {
    const cur = HCore.call("merge.doc", { h: libH(), id: dev });
    if (cur && cur.kind !== "web") {
      await writeOps(() => CM("merge.edit_meta", { h: libH(), clock: L.clock, now: Date.now(), id: dev, kind: "d", set: { kind: "web" } }));
    }
    L.prevDevice = dev;
    return;
  }
  const prev = L.prevDevice && L.prevDevice !== dev && live(L.prevDevice) ? L.prevDevice : "";
  await writeOps(() => {
    // A web device is always a cache: nothing here sets another role.
    let doc = { name: deviceName(), kind: "web", role: "cache", created: Date.now() };
    const ops = [];
    if (prev) {
      const old = HCore.call("merge.doc", { h: libH(), id: prev });
      if (old) doc = { ...doc, name: old.name || doc.name, created: old.created || doc.created, temp: old.temp || 0 };
      const r = HCore.call("replica.record", { h: libH(), id: prev });
      ops.push({ id: prev, kind: "d", delete: true, base: r.vers.map((x) => x.dot) });
    }
    ops.unshift(HCore.call("merge.edit_meta", { h: libH(), clock: L.clock, now: Date.now(), id: dev, kind: "d", device: doc }));
    return ops;
  });
  L.prevDevice = dev;
}

/**
 * Public-PC mode: mark this device temporary, `at` = when it connected (ms). The other devices'
 * lists then say so and later offer to disconnect it. A rename keeps the mark, and it moves with the record to a new device id.
 */
async function setDeviceTemp(at) {
  await ensureDevice(); // the mark goes on a whole record
  // With the relay it is on, so that relayNoteDevice() has nothing to add later (it would count as a change not sent).
  const set = L.relay ? { temp: at, relay: relayNorm(L.relay) } : { temp: at };
  await writeOps(() => CM("merge.edit_meta", { h: libH(), clock: L.clock, now: Date.now(), id: L.store.device, kind: "d", set }));
  await refreshLib();
}

async function setDeviceName(name) {
  const dev = L.store.device;
  await writeOps(() => {
    const cur = HCore.call("merge.doc", { h: libH(), id: dev }) || {};
    return HCore.call("merge.edit_meta", { h: libH(), clock: L.clock, now: Date.now(), id: dev, kind: "d", device: { name: name.trim() || cur.name || deviceName(), kind: "web", role: "cache", created: cur.created || Date.now() } });
  });
  await refreshLib();
}

// ------------------------------------------------------------------ items
/** Files up to this size are read into memory to be hashed; larger ones (videos) are hashed while they are sealed. */
const INLINE_ADD = 64 * 1024 * 1024;

/** The device's UTC offset in minutes east of UTC at `utcMs` (the core explorer asks for it for an mp4 `mvhd`). */
function takenLocalOffset(utcMs) { return -new Date(utcMs).getTimezoneOffset(); }

/**
 * The date a file's own metadata records (EXIF, MP4), read by the core
 * explorer through `taken.probe`: the prefix (64 KiB) and each `need` come
 * from `file.slice` (a File or Blob), never the whole file, or from `bytes`
 * when the caller already has them in memory; each `need_offset` is answered
 * with `localOffset(utcMs)`. Returns `{taken, taken_off?}` or null.
 */
async function probeTaken(file, now, localOffset = takenLocalOffset) {
  // A Uint8Array already read from the file: no second read of the File (an
  // Android gallery's content URI can stop answering a later read).
  const mem = file && ArrayBuffer.isView(file) ? new Uint8Array(file.buffer, file.byteOffset, file.byteLength) : null;
  const len = mem ? mem.length : file.size || 0;
  if (!len) return null;
  const piece = async (at, n) => (mem ? mem.subarray(at, at + n) : new Uint8Array(await file.slice(at, at + n).arrayBuffer()));
  const prefixLen = Math.min(len, 64 << 10);
  const b64 = HCrypto.b64e(await piece(0, prefixLen));
  const reads = [];
  let offset;
  for (let steps = 0; steps < 64; steps++) {
    const args = { len, now, b64, reads };
    if (offset !== undefined) args.offset = offset;
    const r = HCore.call("taken.probe", args);
    if (r.need) {
      const at = r.need.offset, n = r.need.len;
      reads.push({ offset: at, b64: HCrypto.b64e(await piece(at, n)) });
      continue;
    }
    if (r.need_offset != null) { offset = localOffset(r.need_offset); continue; }
    return r.done || null;
  }
  return null;
}

/** Seal and store one file (preview and original first, §6), then commit its item. */
async function addLocalFile(file, meta, prev) {
  const big = file.size > INLINE_ADD;
  const bytes = big ? null : new Uint8Array(await file.arrayBuffer());
  let ch = big ? null : await contentHash(bytes);
  // Already in the library: no new record; the add's
  // folders, tags and address go to that entry, which leaves the trash.
  // When this device holds no original of that entry (a browser cleared its data after the
  // records had gone to the archive), the file just added is that original: sealed under the
  // key and id of the entry's record and kept as an only-here original.
  // `dropTemp`: undoes what was sealed under a new id before the hash was known (a large file).
  const merged = async (dropTemp) => {
    await refreshLib();
    const hit = HCore.call("merge.find", { h: libH(), ch, folders: meta.folders || [] });
    if (!hit) return null;
    const gap = await originalGap(itemById(followId(hit)));
    await editItems([hit], { add: { folders: meta.folders || [], tags: meta.tags || [], url: meta.url || file.sourceUrl || "" } });
    L.lastAddMerged = true;
    if (dropTemp) await dropTemp();
    let filled = false;
    if (gap) {
      // The merge itself is done: a file that cannot be stored (no room) leaves the plain "merged" notice.
      try { filled = await fillOriginal(gap, big ? file : bytes); } catch (e) { console.warn("fill original", e); }
    }
    sessionNotice(filled ? t("이미 스크랩북에 있어 합쳤습니다. 없던 원본을 채웠습니다") : t("이미 스크랩북에 있어 합쳤습니다"));
    return followId(hit);
  };
  if (ch) { const m = await merged(); if (m) return m; }
  L.lastAddMerged = false;
  const id = HCrypto.newId(), fk = HCrypto.newFileKey(), now = Date.now();
  // The date taken from the file's own metadata, in the same commit. A probe
  // that fails leaves the item without a date; it never stops the add. The
  // bytes already in memory answer it when there are any: an Android gallery's
  // content URI can stop answering a later read (or slice) of the picked File
  // by the time the original is sealed.
  let tk = null;
  try { tk = await probeTaken(bytes || file, now); } catch (e) { console.warn("taken probe", e); }
  // The original first, segment by segment (docs/FILE_FORMAT.md): a large file is read from the File in
  // pieces and hashed in the same pass, never whole in memory.
  const hasher = big ? HCrypto.sha256() : null;
  const sealedSize = await L.store.blobs.putSealed(id, "original", (sink) => HCrypto.sealFileTo(fk, id, "original", bytes || file, sink, { onPlain: hasher ? (p) => hasher.update(p) : undefined }));
  if (big) {
    ch = HCrypto.b64e(hasher.digest());
    // The copy sealed under the new id goes first (its id is in its AAD, so it cannot stand for the record's), then the
    // original of the record is sealed from the File again.
    const m = await merged(async () => { await L.store.blobs.remove(id, "original"); await L.store.blobs.remove(id, "thumb"); });
    if (m) return m;
  }
  const fname = composedName(file.name).split(/[\\/]/).pop();
  const dot = fname.lastIndexOf(".");
  let ext = dot > 0 && fname.length - dot <= 6 ? fname.slice(dot + 1).toLowerCase() : "";
  if (!ext) ext = ({ "image/jpeg": "jpg", "image/png": "png", "image/gif": "gif", "image/webp": "webp", "video/mp4": "mp4" })[file.type] || "";
  if (ext === "jpeg") ext = "jpg";
  // `meta.added`: when it was added elsewhere (a folder's file time).
  const info = { ext, mime: fileType(file) || "application/octet-stream", size: bytes ? bytes.length : file.size, added: meta.added > 0 ? meta.added : now, fk, ch };
  if (tk) {
    info.taken = tk.taken;
    if (tk.taken_off != null) info.taken_off = tk.taken_off;
  }
  if (prev) {
    Object.assign(info, { width: prev.width, height: prev.height, palette: prev.palette, palette_w: prev.palette_w, has_thumb: true });
    await L.store.blobs.put(id, "thumb", await HCrypto.sealFile(fk, id, "thumb", new Uint8Array(await prev.thumb.arrayBuffer())));
  }
  const name = (composedName(meta.name) || (dot > 0 ? fname.slice(0, dot) : fname)).trim() || `image-${Math.floor(now / 1000)}`;
  // Marked only-here in the commit's own transaction (A4: a tab killed in between left
  // the original unprotected from eviction).
  await writeOps(() => HCore.call("merge.new_item", { h: libH(), clock: L.clock, now, id, name, file: info, folders: meta.folders || [], tags: meta.tags || [], url: meta.url || file.sourceUrl || "", annotation: meta.annotation || "" }), undefined, [id]);
  L.localOnly.add(id);
  L.localAt.set(id, Date.now());
  L.localSize.set(id, sealedSize);
  updateLocalOnly(); // the sign on the card and the chip, now
  noteOnlyHereAdded(); // 5c-install.js: the one-time words right after an add
  return id;
}

/**
 * The record of entry `it` an original can be filled in for: this device holds no original of any of the entry's
 * records, and the record has a file key (not a clip, a link, a board or an address only). Null: nothing to fill.
 */
async function originalGap(it) {
  if (!L.store || !S.lib || !it || it.pending || it.clip || it.link || it.board) return null;
  const recs = recordsOf(it).map((id) => (id === it.id ? it : S.lib.record(id))).filter((r) => r && r.fk && !r.clip && !r.link && !r.board && !r.pending);
  for (const r of recs) if (await L.store.blobs.has(r.id, "original")) return null;
  return recs[0] || null;
}
/**
 * Seal `src` (the bytes, or a large File) as the original of the record `rec` (its id and file key) and keep it as
 * an original only on this device. No record and no commit: nothing gets a dot. The engine then offers it to the
 * archives like any original added here; an archive that has it checks it by opening it (a different nonce makes a
 * different ciphertext of the same bytes, and that does not matter), one that lacks it fetches it.
 */
async function fillOriginal(rec, src) {
  const sealedSize = await L.store.blobs.putSealed(rec.id, "original", (sink) => HCrypto.sealFileTo(rec.fk, rec.id, "original", src, sink));
  await L.store.addLocal([rec.id]);
  L.localOnly.add(rec.id);
  L.localAt.set(rec.id, Date.now());
  L.localSize.set(rec.id, sealedSize);
  updateLocalOnly();
  noteOnlyHereAdded();
  syncOriginalFilled();
  return true;
}

/** A preview made on this device for an entry that has none (a video's frame,
 *  5h-video.js): the sealed preview first (nothing advertises a file that is not
 *  durable yet), then the file group of the record whose key seals it. A merged
 *  entry writes the record the entry's file group comes from. False: nothing written. */
async function setItemPreview(it, prev) {
  if (!it || !it.fk || it.has_thumb || !L.store || !S.lib) return false;
  const rec = recordsOf(it).map((id) => (id === it.id ? it : S.lib.record(id))).find((r) => r && r.fk && r.fk === it.fk);
  if (!rec) return false;
  const sealed = await HCrypto.sealFile(rec.fk, rec.id, "thumb", new Uint8Array(await prev.thumb.arrayBuffer()));
  await L.store.blobs.put(rec.id, "thumb", sealed);
  const r = await writeOps(() => HCore.call("merge.set_preview", { h: libH(), clock: L.clock, now: Date.now(), keys: openKeys(), id: rec.id, fk: rec.fk, width: prev.width, height: prev.height, palette: prev.palette, palette_w: prev.palette_w }));
  return r.ops.length > 0;
}

/** A clip of the video entry `srcId` (a clip of it names the real original: core's `clip::plan`), the span `a`–`b` (ms of the
 *  original's own timeline). `prev`: the clip's first frame {thumb (a Blob), width, height, palette, palette_w} or null (none yet).
 *  {id, existed, item}: the same span of the same original again writes nothing (`existed`; out of the trash if it was in it).
 *  The preview is sealed under the clip's own new key and stored first, then the record is written (one commit). */
async function addClipOf(srcId, a, b, prev) {
  if (!L.store || !S.lib) throw new Error(t("스크랩북이 열려 있지 않습니다"));
  await refreshLib(); // the core's view must be current (`merge.changes`)
  const id = HCrypto.newId(), fk = HCrypto.newFileKey();
  const args = () => ({ h: libH(), clock: L.clock, now: Date.now(), keys: openKeys(), id, fk, src: srcId, a, b, preview: prev ? { width: prev.width, height: prev.height, palette: prev.palette || [], palette_w: prev.palette_w || [] } : undefined });
  const dry = HCore.call("merge.add_clip", args());
  let out = dry;
  if (!dry.existed || dry.ops.length) {
    if (!dry.existed && prev) await L.store.blobs.put(id, "thumb", await HCrypto.sealFile(fk, id, "thumb", new Uint8Array(await prev.thumb.arrayBuffer())));
    try { out = (await writeOps(() => HCore.call("merge.add_clip", args()))).out || dry; }
    catch (e) { if (!dry.existed && prev) await L.store.blobs.remove(id, "thumb").catch(() => {}); throw e; }
    if (out.existed && prev) await L.store.blobs.remove(id, "thumb").catch(() => {}); // another write made it first
  }
  await refreshLib();
  return { id: out.id, existed: !!out.existed, item: itemById(followId(out.id)) };
}

/** A frame of the video entry `srcId` (a PNG Blob) as an ordinary picture named `name`, in the video's folders (so under its
 *  lock too) and with its tags; nothing in it points to the video. {id, existed, item}; `existed`: that very picture was there. */
async function addFrameOf(srcId, name, blob) {
  if (!L.store || !S.lib) throw new Error(t("스크랩북이 열려 있지 않습니다"));
  await refreshLib();
  const from = itemById(followId(srcId));
  if (!from) throw new Error(t("항목이 없습니다"));
  const file = new File([blob], "frame.png", { type: "image/png" });
  const id = await addLocalFile(file, { name, folders: [...from.folders], tags: [...from.tags] }, await makePreview(file));
  const existed = !!L.lastAddMerged;
  await refreshLib();
  return { id, existed, item: itemById(followId(id)) };
}

/** The entry a clip was made from: by the record id, else by the content hash; null when it is gone. */
function clipOriginalOf(it) {
  const c = it && it.clip;
  if (!c || !S.lib) return null;
  const hit = itemById(followId(c.src));
  if (hit && !hit.clip) return hit;
  return (c.sch && S.lib.items.find((x) => !x.clip && x.ch === c.sch)) || null;
}

/**
 * The clips that lose their original when the entries `ids` (null: everything in the trash) are deleted for good: their
 * ids, without the clips that go along anyway and without those whose original has another entry of the same content that
 * stays (listing: Session::clips_of).
 */
function clipsOfDeleting(ids) {
  if (!S.lib) return [];
  const going = new Set(ids ? ids.map((i) => followId(i)) : S.lib.items.filter((i) => i.deleted).map((i) => i.id));
  const out = [];
  for (const c of S.lib.items) {
    if (!c.clip || going.has(c.id)) continue;
    const o = clipOriginalOf(c);
    if (!o || !going.has(o.id)) continue;
    const sch = c.clip.sch;
    if (sch && S.lib.items.some((x) => !x.clip && x.ch === sch && !going.has(x.id))) continue;
    out.push(c.id);
  }
  return out;
}

/**
 * How many boards lose a picture when the entries `ids` (with `trash`, also everything in the trash) are deleted for
 * good (Session::boards_using): not the boards that go along, and not a picture
 * another entry of the same content keeps showing.
 */
async function boardsUsingDeleting(ids, trash) {
  if (!S.lib) return 0;
  const going = new Set(ids.map((i) => followId(i)));
  if (trash) for (const x of S.lib.items) if (x.deleted) going.add(x.id);
  const stays = (sch) => !!sch && S.lib.items.some((x) => !x.board && x.ch === sch && !going.has(x.id));
  let n = 0;
  for (const b of S.lib.items.filter((x) => x.board && x.board.n && !going.has(x.id))) {
    let c;
    try { c = await boardContentOf(b.id); } catch (_) { continue; } // gone meanwhile
    if (Object.entries(c.refs).some(([eid, at]) => going.has(at) && !stays((c.elements[eid] || {}).sch))) n++;
  }
  return n;
}

/** A mood board's elements and what each shows here (`merge.board_get`): {id, v, elements, refs, hidden?, used, board}. */
async function boardContentOf(id) {
  if (!L.store || !S.lib) throw new Error(t("스크랩북이 열려 있지 않습니다"));
  return HCore.call("merge.board_get", { h: libH(), keys: openKeys(), id: followId(id) });
}
/** Where this device keeps the card picture of board `id` drawn from the entries `refs`, and its key: the board's file key
 *  and theirs, so it opens only while each of them does (a lock closed: not). Null: one of them is not here.
 *  Kept with the previews (kind "board", their budget), never offered to a peer. */
async function boardThumbSlot(id, refs) {
  const it = S.lib && S.lib.item(followId(id));
  if (!L.store || !it || !it.board || !it.fk) return null;
  const parts = [it.fk];
  for (const r of [...refs].sort()) {
    const x = S.lib.item(r);
    if (!x) return null;
    parts.push(r + " " + x.fk);
  }
  const key = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(["gleanash:boardthumb", ...parts].join("\n")));
  return { id: it.id, fk: HCrypto.b64e(new Uint8Array(key)) };
}
async function readBoardThumb(id, refs) {
  const at = await boardThumbSlot(id, refs);
  const sealed = at && (await L.store.blobs.read(at.id, "board"));
  return sealed ? HCrypto.openFile(at.fk, at.id, "board", sealed) : null;
}
async function writeBoardThumb(id, refs, bytes) {
  const at = await boardThumbSlot(id, refs);
  if (!at) return false;
  await L.store.blobs.put(at.id, "board", await HCrypto.sealFile(at.fk, at.id, "board", bytes));
  return true;
}
/** A new mood board `name` in `folder` (or null) with the entries `items` on it: its id. */
async function newBoard(name, folder, items = []) {
  await refreshLib(); // the core's view must be current (`merge.changes`)
  const id = HCrypto.newId(), fk = HCrypto.newFileKey();
  await writeOps(() => HCore.call("merge.board_new", { h: libH(), clock: L.clock, now: Date.now(), id, fk, name, folder: folder || undefined, items }));
  await refreshLib();
  return id;
}
/** Put (each replaces the whole element) and remove elements of a board: one commit, or none when nothing differs. */
async function editBoard(id, put = {}, del = []) {
  const r = await writeOps(() => HCore.call("merge.board_edit", { h: libH(), clock: L.clock, now: Date.now(), keys: openKeys(), id: followId(id), put, del }));
  await refreshLib();
  return { changed: r.ops.length > 0 };
}

/** An address as stored for a link: trimmed, the scheme in lower case (`webUrl` takes only that). */
const tidyUrl = (u) => String(u).trim().replace(/^https?:\/\//i, (m) => m.toLowerCase());

/** The browser cannot download web addresses (CORS, §7): keep an address-only item; a desktop fills it in later. */
async function addAddress(url, meta = {}) {
  url = tidyUrl(url);
  const id = HCrypto.newId(), now = Date.now();
  let name = meta.name || "";
  if (!name) {
    try {
      const u = new URL(url);
      const last = decodeURIComponent(u.pathname.split("/").filter(Boolean).pop() || "");
      name = last.replace(/\.[a-z0-9]{1,5}$/i, "") || u.hostname;
    } catch (_) { name = url; }
  }
  await writeOps(() => HCore.call("merge.new_item", { h: libH(), clock: L.clock, now, id, name, file: { added: now }, folders: meta.folders || [], tags: meta.tags || [], url, annotation: meta.annotation || "" }));
  return id;
}

/** Change items (one commit). `patch`: name, star, annotation, url, tags, add_tags, remove_tags, folders, add_folder, remove_folder, move_folder, trash. */
async function editItems(ids, patch) {
  if (typeof patch.url === "string") patch = { ...patch, url: checkedAddress(ids, patch.url) };
  const r = await writeOps(() => HCore.call("merge.edit_items", { h: libH(), clock: L.clock, now: Date.now(), keys: openKeys(), ids, patch }));
  await refreshLib();
  return r;
}

/** The address an edit of `ids` writes. For a link item (or an address-only one) the address is the content: only
 *  a web address is taken, never none. A media item's is only where it came from. */
function checkedAddress(ids, url) {
  const link = ids.map((id) => itemById(followId(id))).some((it) => it && (it.link || it.pending) && url.trim() !== it.url);
  if (!link) return url;
  const tidy = tidyUrl(url);
  if (!webUrl(tidy)) throw new Error(t("http:// 또는 https://로 시작하는 주소를 넣어 주세요"));
  return tidy;
}

/** Delete entries for good: every record of each. */
async function deleteItems(entryIds) {
  const ids = [...new Set(entryIds.flatMap((id) => { const it = itemById(followId(id)); return it ? recordsOf(it) : [id]; }))];
  await writeOps(() => ids.map((id) => HCore.call("replica.record", { h: libH(), id })).filter((r) => r && r.vers.length).map((r) => ({ id: r.id, kind: r.kind, delete: true, base: r.vers.map((x) => x.dot) })));
  // The only-here mark stays (A5): another device's concurrent edit may bring the item
  // back, and then its original must still be protected. Housekeeping clears it with the
  // file, 30 days after the item died.
  await refreshLib();
}

/** "정리": the entry's merged result kept in its representative, its other records deleted (one commit). Returns how many were deleted. */
async function tidyEntry(id) {
  // Keep a record whose original is here: the copy of the file surely somewhere stays.
  const it = itemById(followId(id));
  let keep = null;
  // A clip or a link item has no original (its key seals its preview): the record whose preview is here stays, else the first.
  const noOriginal = !!(it && (it.clip || it.link));
  const kindHeld = noOriginal ? "thumb" : "original";
  for (const rid of it ? recordsOf(it) : [id]) if (await L.store.blobs.has(rid, kindHeld)) { keep = rid; break; }
  if (!keep && noOriginal) keep = recordsOf(it)[0];
  if (!keep) throw new Error(t("이 기기에 원본이 있어야 정리할 수 있습니다"));
  const r = await writeOps(() => HCore.call("merge.tidy", { h: libH(), clock: L.clock, now: Date.now(), keys: openKeys(), id, keep }));
  const gone = r.ops.filter((o) => o.delete).map((o) => o.id);
  // (Only-here marks of the deleted records stay, as in deleteItems: A5.)
  await refreshLib();
  return gone.length;
}

/**
 * Content hashes for records that have a file but no hash, for originals this
 * device holds (a phone holds what it added or opened), up to `max` per commit.
 * Returns how many were written. Records whose original does not open are
 * skipped for this session.
 */
async function backfillHashes(max = 500) {
  if (!S.lib || !L.store) return 0;
  L.backfillTried = L.backfillTried || new Set();
  const held = await L.store.blobs.heldIds("original");
  const recs = [...S.lib.items, ...S.lib.members.values()].filter((x) => x.fk && !x.clip && !x.link && !x.board && !x.ch && !x.pending && held.has(x.id) && !L.backfillTried.has(x.id));
  const fills = [];
  for (const x of recs) {
    if (fills.length >= max) break;
    L.backfillTried.add(x.id);
    const src = await L.store.blobs.source(x.id, "original");
    if (!src) continue;
    // Streaming: the plaintext's SHA-256 a segment at a time.
    const h = HCrypto.sha256();
    try {
      const r = await HCrypto.openFileReader(x.fk, x.id, "original", src);
      if (r) { await r.copyTo(async (p) => h.update(p)); fills.push({ id: x.id, fk: x.fk, ch: HCrypto.b64e(h.digest()) }); }
    } catch (_) { /* does not open: skipped this session */ }
  }
  if (!fills.length) return 0;
  const r = await writeOps(() => HCore.call("merge.backfill", { h: libH(), clock: L.clock, now: Date.now(), keys: openKeys(), fills }));
  await refreshLib();
  return r.ops.length;
}
/** Run the back-fill in idle batches after a refresh (never while another runs). */
function backfillSoon() {
  if (L.backfilling || L.noBackfill) return;
  L.backfilling = true;
  setTimeout(async () => {
    try { while ((await backfillHashes()) > 0) await new Promise((r) => setTimeout(r, 500)); }
    catch (e) { console.warn("hash back-fill", e); }
    finally { L.backfilling = false; }
  }, 1500);
}

// ------------------------------------------------------------------ folders
const folderActions = (actions, extra) => writeOps(() => HCore.call("merge.edit_folders", { h: libH(), clock: L.clock, now: Date.now(), keys: [...openKeys(), ...(extra ? extra.keys() : [])], actions }), extra);
async function createFolder(name, parent) {
  const id = HCrypto.newId();
  await folderActions([{ a: "create", id, name: name.trim(), parent: parent || null }]);
  await refreshLib();
  return folderById(id) || { id, name };
}
async function updateFolder(id, change) {
  await folderActions([{ a: "update", id, ...change }]);
  await refreshLib();
}
async function deleteFolder(id) {
  await folderActions([{ a: "delete", id }]);
  await refreshLib();
}
/** Set (or, if open, change) a folder password: vault record + folder + its items re-sealed, one commit. */
async function lockFolder(id, pw) {
  const kid = HCrypto.newId();
  const { lock, key } = await HCrypto.newLock(kid, pw);
  await folderActions([{ a: "lock", id, kid, vault: { folder: id, ...lock, created: Date.now() } }], new Map([[kid, key]]));
  K.vaults.set(kid, key);
  await refreshLib();
}
async function removeLock(id) {
  await folderActions([{ a: "unlock", id }]);
  await refreshLib();
}
/** Open a folder password (current or old) by its vault record. */
async function openKey(kid, pw) {
  const vault = L.view && L.view.vaults[kid];
  if (!vault) return false;
  const key = await HCrypto.openLock(kid, vault, pw);
  if (!key) return false;
  K.vaults.set(kid, key);
  await refreshLib(); // also re-seals what needed this key
  return true;
}
const unlockFolderKey = (folderId, pw) => { const f = folderById(folderId); return f && f.lock ? openKey(f.lock, pw) : Promise.resolve(false); };
/** Close an opened locked folder again: its keys, and what they opened, are forgotten. */
function relockFolder(folderId) {
  const kids = Object.entries((L.view && L.view.vaults) || {}).filter(([, v]) => v.folder === folderId).map(([k]) => k);
  for (const k of kids) K.vaults.delete(k);
  HCore.call("open.forget", { h: libH(), keys: kids });
  return refreshLib();
}
function relockAll() {
  K.vaults.clear();
  HCore.call("open.forget", { h: libH(), keys: Object.keys((L.view && L.view.vaults) || {}) });
  return refreshLib();
}
/** Old folder passwords some items still need: [{kid, folder, name, items}]. */
function oldKeysNeeded() {
  const v = L.view;
  if (!v) return [];
  const count = new Map();
  for (const ks of Object.values(v.needs_key)) for (const k of ks) count.set(k, (count.get(k) || 0) + 1);
  return [...count].map(([kid, n]) => {
    const folder = (v.vaults[kid] || {}).folder || "";
    const f = folderById(folder);
    return { kid, folder, name: f ? f.name : t("삭제된 폴더"), items: n };
  });
}

// ------------------------------------------------------------------ library
async function renameLibrary(name) {
  const n = name.trim();
  if (!n) return;
  await writeOps(() => HCore.call("merge.edit_meta", { h: libH(), clock: L.clock, now: Date.now(), id: "library", kind: "n", set: { name: n } }));
  await refreshLib();
}

/**
 * The raw ring DK₀‖…‖DK_n of my path from the password: the bundle's ring up to where it meets the path
 * (its base; epoch 0 when the base is on a branch this device left by following another, VERIFY_FINDINGS K1),
 * then the forward links. Null if the password is wrong; throws KeyGap when a link is missing. WIPE IT.
 */
async function ringFromPassword(pw, bundle, lib, path, links) {
  const base = { n: bundle.e || 0, id: bundle.eid || "" };
  const ring = base.n > 0 ? await HCrypto.openRingRaw(pw, bundle, HCore.call("keychain.aads", { lib, base }).ring) : await HCrypto.openBundleRaw(pw, bundle);
  if (!ring) return null;
  if (path.length <= 1) { const out = ring.slice(0, 32 * path.length); ring.fill(0); return out; }
  let plan;
  try { plan = HCore.call("keychain.plan", { lib, bundle, path, links }); } catch (e) { ring.fill(0); throw new Error(t("이 기기의 열쇠가 이어지지 않습니다. 다른 기기에서 스크랩북 비밀번호를 다시 정해 주세요")); }
  const out = new Uint8Array(32 * path.length);
  out.set(ring.subarray(0, 32 * (plan.start + 1)));
  ring.fill(0);
  let i = plan.start;
  for (const l of plan.links) {
    const prev = await HCrypto.aesKey(out.subarray(32 * i, 32 * i + 32));
    const raw = await HCrypto.open(prev, l.aad, HCrypto.b64d(l.sealed));
    if (!raw || raw.length !== 32) { out.fill(0); return null; }
    out.set(raw, 32 * (i + 1));
    raw.fill(0);
    i++;
  }
  return out;
}

/**
 * The backup key of epoch `cur`, raw, from the library record `lib`: in its
 * password bundle when the bundle's base is `cur` (`bk`, under that epoch's library key), else in `bk.<epoch id>`
 * (a rekey's issuer wrote it under the new epoch's key). null: none yet. `ring` is DK₀‖…‖DK_n.
 */
async function currentBk(lib, ring, cur) {
  if (!lib) return null;
  const dk = ring.subarray(32 * cur.n, 32 * cur.n + 32), kb = lib.keys || {};
  if (kb.bk && (kb.e || 0) === cur.n && (kb.eid || "") === (cur.id || "")) return HCrypto.openBk(dk, kb.bk);
  const f = cur.n > 0 && lib[HCrypto.bkField(cur.id)];
  return typeof f === "string" && f ? HCrypto.openBk(dk, f) : null;
}

/**
 * §5.4: the key of the current epoch's ring wrapped for the new password (epoch 0: today's bundle; later: the
 * ring up to the current epoch, which becomes the bundle's base, §13.7), kept here and published in the
 * library record. Also gives a device from before §13 its local copy of epoch 0's key (ring0).
 */
async function changePassword(oldPw, newPw) {
  const lib = L.store.lib, path = L.keys.path || [G0], cur = path[path.length - 1];
  const ring = await ringFromPassword(oldPw, L.keys.bundle, lib, path, L.keys.links || {});
  if (!ring) throw new Error(t("지금 비밀번호가 틀렸습니다"));
  try {
    // The ring must be this library's (its current key opens a record sealed in the current epoch).
    const k = await HCrypto.aesKey(ring.subarray(32 * cur.n, 32 * cur.n + 32));
    const r = HCore.call("replica.record", { h: libH(), id: L.store.device });
    const v = r && r.vers.find((x) => !x.k && (x.e || 0) === cur.n);
    if (v && (await HCrypto.openRecord(k, r.kind, r.id, v.v)) === null) throw new Error(t("지금 비밀번호가 틀렸습니다"));
    let nb;
    if (cur.n === 0) nb = await HCrypto.newBundle(newPw, ring.subarray(0, 32));
    else nb = { ...(await HCrypto.newRingBundle(newPw, HCore.call("keychain.aads", { lib, base: cur }).ring, ring.subarray(0, 32 * (cur.n + 1)))), e: cur.n, eid: cur.id };
    // The backup key goes under the new password in the same commit, so a
    // desktop's next backup opens with it. Made here when the library has none yet.
    const bk = (await currentBk(L.view && L.view.meta && L.view.meta.library, ring, cur)) || HCrypto.random(32);
    try { nb = await HCrypto.withBk(nb, newPw, ring.subarray(32 * cur.n, 32 * cur.n + 32), bk); } finally { bk.fill(0); }
    await writeOps(() => HCore.call("merge.edit_meta", { h: libH(), clock: L.clock, now: Date.now(), id: "library", kind: "n", set: { keys: nb } }));
    L.keys = { ...L.keys, bundle: nb };
    if (!L.keys.ring0) L.keys.ring0 = await makeRing0(ring.subarray(0, 32));
    await L.store.setMeta("keys", L.keys);
  } finally { ring.fill(0); }
  await refreshLib();
}

/**
 * Keys of a library whose raw ring DK₀‖…‖DK_n of `path` exists right now (new library, or opened with the
 * password after pairing): the current key, every epoch's key and room secrets, the local copy of DK₀
 * (ring0). Wipes `ring`.
 */
async function keysFromRaw(ring, bundle, path = [G0], links = {}) {
  try {
    const epochs = [];
    for (let i = 0; i < path.length; i++) epochs.push(await epochEntry(path[i], ring.subarray(32 * i, 32 * i + 32)));
    const inst = Array.from(HCrypto.random(8), (b) => b.toString(16).padStart(2, "0")).join("");
    const b = { salt: bundle.salt, iter: bundle.iter, wrapped_dk: bundle.wrapped_dk };
    if (bundle.e) { b.e = bundle.e; b.eid = bundle.eid || ""; }
    if (bundle.wrapped_bk) b.wrapped_bk = bundle.wrapped_bk;
    if (bundle.bk) b.bk = bundle.bk;
    const cur = epochs[epochs.length - 1];
    return { bundle: b, dk: cur.dk, room: cur.room, psk: cur.psk, inst, epochs, path, links, ring0: await makeRing0(ring.subarray(0, 32)) };
  } finally { ring.fill(0); }
}

/** §5.1: a new library on this device; its id is bound to this device's signing key (§13.11: no root can be planted). */
async function createLibrary(name, pw) {
  await loadCore();
  const ident = await newIdent();
  const lib = HCore.call("member.bound_lib", { sign: ident.signPub });
  const raw = HCrypto.random(32);
  const bundle = await HCrypto.newBundle(pw, raw);
  const keys = await keysFromRaw(raw, bundle);
  const member = freshMember(lib, ident, [await rootCard(lib, ident, Date.now())]);
  await HStore.create({ lib, keys, relay: GLEANASH_RELAY, extra: { member } });
  await openLibrary();
  await writeOps(() => HCore.call("merge.edit_meta", { h: libH(), clock: L.clock, now: Date.now(), id: "library", kind: "n", set: { name: name.trim() || t("내 스크랩북"), keys: bundle } }));
  await refreshLib();
}

/**
 * §5.2 step 6: the bundle from pairing + the library password. False if the password is wrong. `ident`: the
 * identity this device sent its public keys of; the offering device certified them (`chain`).
 * `temporary`: the public-PC session: everything in memory, this device marked temporary.
 */
async function joinLibrary(bundle, pw, ident, relayTagOk, { temporary = false } = {}) {
  await loadCore();
  const lib = bundle.lib;
  if (!HCore.call("member.is_current_lib", { lib })) throw new Error(t("이 기기는 이전 형식이라 연결할 수 없습니다. 두 기기를 모두 최신판으로 업데이트해 주세요"));
  const path = Array.isArray(bundle.path) && bundle.path.length ? bundle.path : [G0];
  // After a 연결 끊기 the library's bundle stops short of the path, and the offering device adds one of its epoch (`ring`).
  const ring = await ringFromPassword(pw, bundle.ring || bundle, lib, path, bundle.links || {});
  if (!ring) return false;
  // The forward links of my path, from the ring: the library's bundle may stop short of it, and a code brings none.
  const links = { ...(bundle.links || {}) };
  for (let i = 1; i < path.length; i++) {
    if (links[path[i].id]) continue;
    const prev = await HCrypto.aesKey(ring.subarray(32 * (i - 1), 32 * i));
    links[path[i].id] = HCrypto.b64e(await HCrypto.seal(prev, HCore.call("keychain.aads", { lib, to: path[i] }).link, ring.subarray(32 * i, 32 * i + 32)));
  }
  const keys = await keysFromRaw(ring, bundle, path, links);
  // A link's relay (`r`) is trusted only with a tag that this library's key made.
  if (relayTagOk && !(await relayTagOk(keys))) throw new Error(t("이 QR의 릴레이 인증값이 맞지 않아 연결하지 않았습니다. 기기 추가 화면의 QR을 다시 스캔하거나 연결 코드를 직접 입력하세요"));
  ident = ident || (await newIdent());
  const { rekeys, admits } = bundleDocs(bundle);
  const chain = Array.isArray(bundle.chain) && bundle.chain.length && bundle.chain[bundle.chain.length - 1].sign === ident.signPub ? bundle.chain : [await rootCard(lib, ident, Date.now())];
  const member = { ...freshMember(lib, ident, chain), rekeys, admits };
  const at = path[path.length - 1];
  let cuts = {}, fps = {};
  if (at.n > 0) {
    const ok = await HCrypto.verifyChecks(HCore.call("rekey.checks", { docs: rekeys, admits: [] }));
    ({ cuts, fps } = HCore.call("rekey.cuts", { lib, docs: rekeys, admits: [], ok, epoch: at }));
  }
  // Everything from here on is written down: the public-PC session takes over the page's storage first.
  const mode = temporary ? "memory" : "persistent";
  const extra = temporary ? { member, settings: PUBLIC_PC_BUDGETS } : { member };
  if (temporary) await beginPublicPc();
  try {
    await HStore.create({ lib, keys, relay: bundle.relay || GLEANASH_RELAY, extra, epoch: at.n, cuts, fps, mode });
    // The device record (always role cache) is made on open (ensureDevice).
    await openLibrary({ mode });
    if (temporary) { await setDeviceTemp(Date.now()); publicPcConnected(); }
  } catch (e) {
    if (temporary) await abortPublicPc();
    throw e;
  }
  return true;
}

// ------------------------------------------------------------------ the demo scrapbook
// `/?demo` (6-boot.js): a library made in this page, in memory (1a-store.js `mode: "memory"`), with a random key and a password
// nobody knows, and no relay: `syncAttach()` is never called, so there is no engine, no socket, no WebRTC and no channel. What
// this page would put on disk (localStorage, sessionStorage) stays in memory too (1a-publicpc.js), so a connected library of this
// browser is not touched either way: its store is not opened, and "end the demo" is a plain load of "/".
const DEMO = { real: null };

/** Start the demo library and fill it (`fillDemo`). The caller shows it (`enterLibrary`). Throws, with the page as it was, on failure. */
async function startDemo() {
  if (L.store || L.demo) throw new Error("a library is open already");
  await loadCore();
  DEMO.real = storagesToMemory();
  L.demo = true;
  cacheChannelOff();
  try {
    // The same order as createLibrary: identity, the library id bound to it, a random key, its bundle (under a random password
    // that is forgotten here), the member state, the store.
    const ident = await newIdent();
    const lib = HCore.call("member.bound_lib", { sign: ident.signPub });
    const raw = HCrypto.random(32);
    const bundle = await HCrypto.newBundle(HCrypto.b64e(HCrypto.random(24)), raw);
    const keys = await keysFromRaw(raw, bundle);
    const member = freshMember(lib, ident, [await rootCard(lib, ident, Date.now())]);
    await HStore.create({ lib, keys, relay: "", extra: { member, settings: PUBLIC_PC_BUDGETS }, mode: "memory" });
    await openLibrary({ mode: "memory" });
    await writeOps(() => HCore.call("merge.edit_meta", { h: libH(), clock: L.clock, now: Date.now(), id: "library", kind: "n", set: { name: t("데모 스크랩북"), keys: bundle } }));
    await fillDemo();
    await refreshLib();
  } catch (e) {
    abortDemo();
    throw e;
  }
}
/** The start failed: the page as it was (the memory is forgotten, localStorage and sessionStorage are the browser's again). */
function abortDemo() {
  clearPublicPcMemory();
  for (const [name, d] of Object.entries(DEMO.real || {})) { if (d) Object.defineProperty(window, name, d); else delete window[name]; }
  DEMO.real = null;
  L.demo = false;
  cacheChannel();
}
/** "End the demo": forget the memory and load the first page anew; the connected library of this browser, if any, opens as usual. */
function endDemo() {
  demoUiStop(); // 5j-demoui.js: no question from the browser for a page that leaves on purpose
  clearPublicPcMemory();
  document.body.replaceChildren(); // nothing of the demo stays on screen while the page loads
  location.replace("/");
}
/**
 * Put the demo's entries in: `demoFill()` (5j-demo.js) reads `web/demo/demo.json`. It returns once the first entry is in and goes
 * on in the background (`DEMO.fill`).
 */
async function fillDemo() {
  return demoFill();
}
/** The bundle another device needs (§5.2 step 3; its base epoch when not 0, §13.7). */
function pairBundle() {
  const b = L.keys.bundle;
  const out = { lib: L.store.lib, relay: L.relayWant || L.relay || GLEANASH_RELAY, salt: b.salt, iter: b.iter, wrapped_dk: b.wrapped_dk };
  if (b.e) { out.e = b.e; out.eid = b.eid || ""; }
  if (b.wrapped_bk) out.wrapped_bk = b.wrapped_bk; // the backup key rides with the bundle
  if (b.bk) out.bk = b.bk;
  return out;
}

/** Items that exist only here (logout warning, banner). */
const localOnlyCount = () => updateLocalOnly();

async function wipeLibrary() {
  // The demo has nothing on disk, and what follows deletes the connected library's store and the site's storage: never from there.
  if (L.demo) return endDemo();
  // A public-PC session has nothing on disk, and what follows deletes the normal library and the site's storage: never from there.
  if (publicPc()) return clearPublicPcMemory();
  syncStop();
  if (L.store) L.store.close();
  L.store = null;
  K.dk = null;
  K.vaults.clear();
  // HStore.wipe throws when something may be left: the rest goes all the same.
  try { await HStore.wipe(); } finally { await wipeSiteData(); }
}

/**
 * What this site keeps outside the library's own store, so that "log out" leaves nothing of the
 * user behind: the pictures an Android share parked in Cache Storage (plain files; they stay when saving them failed), the
 * view settings (language, theme, sort, filters, open folders: ids of this library's folders) and the session flags.
 * The app shell's cache (`gleanash-shell-*`) and the service worker hold no user data and stay: the installed app still opens
 * its first screen offline. Each part is best effort: a browser without one of these storages has nothing to clear there.
 */
async function wipeSiteData() {
  try {
    if (typeof caches !== "undefined") for (const k of await caches.keys()) if (k === "gleanash-share") await caches.delete(k);
  } catch (_) { /* no Cache Storage */ }
  try { localStorage.clear(); } catch (_) { /* no storage */ }
  try { sessionStorage.clear(); } catch (_) { /* no storage */ }
}

// ------------------------------------------------------------------ housekeeping (leader tab)
let hkTimer = null;
// Originals are evicted only on a cache, and only those an archive acknowledged for
// this record's key (A2): the engine says which (none without an engine here).
const blobMayDrop = (ids) => (syncMyRole() === "cache" && SYNC.engine ? SYNC.engine.mayEvict(ids, syncFks(ids)) : []);
function housekeepingSoon() {
  clearTimeout(hkTimer);
  hkTimer = setTimeout(async () => {
    if (!L.store || !L.store.leader) return;
    // Dead items' files wait until the sync caught up after the open (Store.sweepReleased).
    const st = L.store, expire = st.sweepReleased();
    try { await st.write(() => st.housekeeping(undefined, blobMayDrop, expire)); } catch (e) { console.warn("housekeeping", e); }
    st.sweptHeld = !expire;
    hkTimer = setTimeout(housekeepingSoon, 10 * 60 * 1000);
  }, 5000);
}
/**
 * Out of space (leader tab; on the "space" event and every 30 s while still full): delete cached
 * files now, whatever the budgets say, until there is room.
 * Lifting `full` (the "space" event) is what resumes receiving.
 */
let rescuing = false;
async function emergencyClean() {
  const st = L.store;
  if (rescuing || !st || !st.leader || !st.full) return;
  rescuing = true;
  try { await st.write(() => st.freeSpace(blobMayDrop)); } catch (e) { console.warn("emergencyClean", e); } finally { rescuing = false; }
}

// ------------------------------------------------------------------ cache usage and "clear cached originals" (devices page)
// Which originals may go is the engine's word (blobMayDrop), and only the
// leader tab has the engine: another tab asks the leader over its own channel and waits for the answer.
let cacheBc = null;
const cacheWait = new Map();
let cacheSeq = 0;
/** The public-PC session shares no channel with other tabs (they are of another library, or none). */
function cacheChannelOff() {
  if (cacheBc) cacheBc.close();
  cacheBc = null;
}
function cacheChannel() {
  if (publicPc() || L.demo) return false;
  if (cacheBc !== null) return cacheBc;
  try {
    cacheBc = new BroadcastChannel("gleanash-cache");
    cacheBc.onmessage = async (e) => {
      const m = e.data || {};
      if (m.t === "res") { const w = cacheWait.get(m.id); if (w) { cacheWait.delete(m.id); clearTimeout(w.timer); m.err ? w.reject(new Error(m.err)) : w.resolve(m.r); } return; }
      if (m.t !== "req" || !L.store || !L.store.leader || !SYNC.engine) return;
      let out;
      try { out = { t: "res", id: m.id, r: await cacheOpHere(m.op) }; } catch (err) { out = { t: "res", id: m.id, err: String((err && err.message) || err) }; }
      try { cacheBc.postMessage(out); } catch (_) { /* closed */ }
    };
  } catch (_) { cacheBc = false; }
  return cacheBc;
}
/** "plan": the originals that may be dropped now, {count, bytes}; "clear": drop them. Only where the engine is. */
async function cacheOpHere(op) {
  const st = L.store;
  if (!st || !SYNC.engine) throw new Error("NotReady");
  if (op === "plan") { const l = await st.blobs.droppable(await st.localOnly(), blobMayDrop); return { count: l.length, bytes: l.reduce((n, m) => n + m.size, 0) }; }
  return st.write(() => st.clearOriginals(blobMayDrop));
}
function cacheOp(op) {
  const st = L.store;
  if (!st) return Promise.reject(new Error("NotReady"));
  if (st.leader) return cacheOpHere(op);
  const bc = cacheChannel();
  if (!bc) return Promise.reject(new Error("NotReady"));
  return new Promise((resolve, reject) => {
    const id = ++cacheSeq;
    const timer = setTimeout(() => { cacheWait.delete(id); reject(new Error("NotReady")); }, 15000);
    cacheWait.set(id, { resolve, reject, timer });
    try { bc.postMessage({ t: "req", id, op }); } catch (e) { cacheWait.delete(id); clearTimeout(timer); reject(e); }
  });
}
/** What this device holds: {thumb, original, onlyHere} bytes and the browser's {quota, used} (0 when it does not say). */
async function cacheUsage() {
  const st = L.store;
  if (!st) return null;
  // "only here" is what is shown as such (the engine's set, hearsay included), not the store's protection mark
  const u = await st.blobs.usage(new Set([...await st.localOnly()].filter((id) => !syncHeardClear(id))));
  let e = null;
  try { e = navigator.storage && navigator.storage.estimate ? await navigator.storage.estimate() : null; } catch (_) { /* unknown */ }
  return { thumb: u.thumb, original: u.original, onlyHere: u.onlyHere, quota: (e && e.quota) || 0, used: (e && e.usage) || 0 };
}
/** Drop the cached originals (in the leader tab); lifts this tab's "full" if the room is back. */
async function clearCachedOriginals() {
  const r = await cacheOp("clear");
  if (L.store) await L.store.checkSpace();
  return r;
}
if (typeof BroadcastChannel !== "undefined") cacheChannel(); // every tab listens: whichever is the leader answers

// ------------------------------------------------------------------ decrypted library (what the screen shows)
class Plain {
  constructor() { this.name = ""; this.items = []; this.idx = new Map(); this.folders = []; this.members = new Map(); }
  /** An entry, or a record merged into another entry (its own id and file key). */
  record(id) { return this.item(id) || this.members.get(id); }
  item(id) {
    const i = this.idx.get(id);
    return i !== undefined && this.items[i] && this.items[i].id === id ? this.items[i] : undefined;
  }
  put(it) {
    const i = this.idx.get(it.id);
    if (i !== undefined && this.items[i] && this.items[i].id === it.id) this.items[i] = it;
    else { this.idx.set(it.id, this.items.length); this.items.push(it); }
  }
  remove(id) {
    const i = this.idx.get(id);
    if (i === undefined) return;
    this.idx.delete(id);
    const last = this.items.pop();
    if (i < this.items.length) { this.items[i] = last; this.idx.set(last.id, i); }
  }
  putFolder(f) { const i = this.folders.findIndex((x) => x.id === f.id); if (i >= 0) this.folders[i] = f; else this.folders.push(f); }
  removeFolder(id) { const i = this.folders.findIndex((x) => x.id === id); if (i >= 0) this.folders.splice(i, 1); }
}

/** The re-merge is done: the screens hear it from the data source (1f-source.js). */
function synced() {
  if (!S.lib) return;
  HWasmSource.changed(L.followed.splice(0));
}
/** Something to tell the person once (a folder lifted, the password changed elsewhere …): a data-source event. */
function sessionNotice(text) { HWasmSource.emit({ t: "notice", text }); }

// ------------------------------------------------------------------ files (sealed in the local store)
const thumbCache = new Map(); // id -> {url, fk} (oldest first); a link item's preview is made anew under a new key
const thumbPending = new Map();
function sniff(b) {
  if (b[0] === 0x89 && b[1] === 0x50) return "image/png";
  if (b[0] === 0x47 && b[1] === 0x49) return "image/gif";
  if (b[0] === 0x52 && b[8] === 0x57) return "image/webp";
  return "image/jpeg";
}
/** The record of entry `it` whose file of this kind is here, with it: {rec, sealed}, or null. */
async function heldRecord(it, kind) {
  for (const id of recordsOf(it)) {
    const rec = id === it.id ? it : S.lib && S.lib.record(id);
    if (!rec || !rec.fk) continue;
    const sealed = await L.store.blobs.read(id, kind);
    if (sealed) return { rec, sealed };
  }
  return null;
}
/** The decrypted preview as an object URL (cached), or null. */
function thumbURL(it) {
  if (!it.has_thumb || !it.fk || !L.store) return Promise.resolve(null);
  const hit = thumbCache.get(it.id);
  if (hit) {
    thumbCache.delete(it.id);
    if (hit.fk === it.fk) { thumbCache.set(it.id, hit); return Promise.resolve(hit.url); }
    URL.revokeObjectURL(hit.url);
  }
  if (thumbPending.has(it.id)) return thumbPending.get(it.id);
  const p = (async () => {
    try {
      const held = await heldRecord(it, "thumb");
      if (!held) { syncWantPreview(it.id); return null; } // not on this device (yet): from a peer
      const { rec, sealed } = held;
      const plain = await HCrypto.openFile(rec.fk, rec.id, "thumb", sealed);
      // Damaged, or the old preview of a link item made anew: dropped, asked for again.
      if (!plain) { await syncBlobBroken(rec.id, "thumb"); if (rec.link) syncWantPreview(rec.id); return null; }
      const url = URL.createObjectURL(new Blob([plain], { type: sniff(plain) }));
      thumbCache.set(it.id, { url, fk: it.fk });
      if (thumbCache.size > 800) { const [k, v] = thumbCache.entries().next().value; URL.revokeObjectURL(v.url); thumbCache.delete(k); }
      return url;
    } catch (_) { return null; } finally { thumbPending.delete(it.id); }
  })();
  thumbPending.set(it.id, p);
  return p;
}
/** The decrypted original as a Blob; error code "NotHere" when it is not on this device (a damaged one is dropped first, once). */
async function originalBlob(it) {
  if (it.pending) throw new Error(t("지금은 주소만 저장했습니다. 그림은 나중에 받아 옵니다"));
  const notHere = () => Object.assign(new Error(t("이 파일은 아직 이 기기에 없습니다")), { code: "NotHere" });
  // A merged entry: whichever of its records has the original here.
  const held = await heldSource(it, "original");
  if (!held) throw notHere();
  const { rec, src } = held;
  // Segment by segment into the Blob's parts (the browser may keep large Blobs on disk).
  const parts = [];
  let ok = false;
  try {
    const r = await HCrypto.openFileReader(rec.fk, rec.id, "original", src);
    if (r) { await r.copyTo(async (p) => { parts.push(p); }); ok = true; }
  } catch (_) { ok = false; }
  if (!ok) {
    if (await syncBlobBroken(rec.id, "original")) { sessionNotice(t("파일이 손상되어 다른 기기에서 다시 받아 옵니다")); throw notHere(); }
    throw new Error(t("파일을 열 수 없습니다 (손상되었거나 키가 다름)"));
  }
  return new Blob(parts, { type: safeType(it.mime) });
}
/** A synced record's type, for a Blob: a plain `type/subtype` or nothing in particular. */
const safeType = (mime) => (/^[a-z0-9.+-]+\/[a-z0-9.+-]+$/.test(mime || "") ? mime : "application/octet-stream");
/** A file name from a synced name: the rules of the desktop's `safe_file_name` (src/demo.rs). */
function safeFileName(name) {
  const edge = /[.\p{White_Space}]/u; // Windows drops dots and spaces at the end of a name
  let c = [...String(name).replace(/\p{Cf}/gu, "").replace(/[/\\:*?"<>|\p{Cc}]/gu, "_")];
  const end = (n) => { while (n > 0 && edge.test(c[n - 1])) n--; return n; };
  let from = 0;
  while (from < c.length && edge.test(c[from])) from++;
  c = c.slice(from);
  c.length = end(c.length);
  if (c.length > 120) { // keep the extension
    const dot = c.lastIndexOf(".");
    const ext = dot >= 0 && c.length - dot <= 12 ? c.slice(dot) : [];
    c = [...c.slice(0, end(120 - ext.length)), ...ext];
  }
  let s = c.join("");
  if (!s) return "file";
  if (/^((COM|LPT)[0-9¹²³]|CON|PRN|AUX|NUL|CONIN\$|CONOUT\$)$/.test(s.split(".")[0].trimEnd().toUpperCase())) s = "_" + s;
  // Extensions Explorer reads by itself (links, saved searches, libraries, themes).
  return /\.(lnk|url|scf|library-ms|search-ms|searchconnector-ms|website|pif|theme|themepack|desktopthemepack)$/i.test(s) ? s + ".txt" : s;
}
/** The file name an item goes out under (save, share). */
const itemFileName = (it) => safeFileName(it.ext ? `${it.name}.${it.ext}` : it.name);
/** The original, fetched from a peer first when it is not here (save, share: the user asked for it). */
async function originalBlobFetched(it) {
  try { return await originalBlob(it); } catch (e) {
    if (e.code !== "NotHere") throw e;
    sessionNotice(t("원본을 다른 기기에서 받는 중…"));
    const p = syncFetchOriginal(it, (s, info) => { if (s === "direct") sessionNotice(t("원본이 커서 직접 연결을 기다리는 중입니다")); else if (s === "offline") sessionNotice(syncWhereText()); else if (s === "nospace") sessionNotice(noSpaceText(info)); });
    await p;
    return originalBlob(it);
  }
}
async function saveOriginal(it) {
  if (it.clip) { // a clip has no file of its own: its original, whole, under the original's name
    it = clipOriginalOf(it);
    if (!it) throw new Error(t("원본이 삭제됨"));
  }
  const blob = await originalBlobFetched(it);
  const a = document.createElement("a");
  a.href = URL.createObjectURL(blob);
  a.download = itemFileName(it);
  document.body.appendChild(a);
  a.click();
  setTimeout(() => { URL.revokeObjectURL(a.href); a.remove(); }, 4000);
}

const folderById = (id) => S.lib.folders.find((f) => f.id === id);
const itemById = (id) => (S.lib ? S.lib.item(id) : undefined);
/** A locked folder whose current password is not open here. */
const isClosedVault = (id) => { const f = folderById(id); return !!(f && f.lock && !K.vaults.has(f.lock)); };
