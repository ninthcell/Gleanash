// ------------------------------------------------------------------ live sync in the page
// The leader tab (Web Lock "gleanash-leader", see 1a-store.js) runs the
// sync engine (HSync, 1c-sync.js) over HNet and this tab's store; the other
// tabs show its status and pass their wants to it over the BroadcastChannel
// "gleanash-sync". When the leader tab closes, the next tab gets the lock
// and starts its own engine (same device id and instance: the relay hands
// the room slot over, peers see a restarted session).
//
// The PWA syncs only while it is open: on going online or becoming visible
// again it reconnects at once instead of waiting for the transport's backoff.
//
// Key epochs (§13, 1e-member.js): the main engine runs in the room of this
// device's epoch; for each of the last 3 older epochs (180 days after leaving
// them) a lingering engine (no replica, documents only; or, over a replica
// frozen there, handing the base out: §13.4) runs in that epoch's
// room over its own relay connection, without direct paths. A phone holds
// those extra WebSockets only while the app is open (up to 4 per library:
// a few hundred bytes of keep-alives per minute each, and one more session
// handshake per room and peer on every start). After a follow or an issue the
// engines are started again in the new rooms.
const SYNC = {
  engine: null, net: null, gen: 0, up: new Set(), relayUp: false, st: null, remote: false,
  bc: null, starting: null, lastError: "", role: "cache", device: "",
  // lingering rooms: [{epoch, eng, net, gen}]
  lingers: [],
  // previews: asked by the grid, waiting to be handed to the engine (only what is still on screen goes)
  pq: new Map(), pOut: new Map(), pTimer: 0,
  // originals: waiters by id
  oWait: new Map(), oState: new Map(), focus: null,  // focus: the video the viewer of this tab shows (syncFocusOriginal)
  // originals not asked for for lack of room: id -> {size, at}; asked again every 30 s
  noRoom: new Map(), roomTimer: 0, roomChecks: new Map(),
  // address-only items sent as fetch_url: id -> {req, at, error}
  fetching: new Map(), req: 0,
  // "PDF 다시 찾기" requests: req -> tab tag (leader), tag -> waiter (any tab)
  refindTag: 0, refindWait: new Map(), refindReqs: new Map(),
  broken: new Set(), fetched: 0, tickTimer: 0, stTimer: 0, heardClear: null, heardClearOf: null, indexTimer: 0, retryTimer: 0,
  // the relay the transport was asked to use, and the watch on a relay this device just moved to
  relayAt: "", relayWatch: 0, relayRetryTimer: 0, relayT0: null,
  // no `welcome` of the relay in use since: {relay, at (ms), shown}, null while it answers
  down: null, downTimer: 0,
  // the relay's last close was a limit of the room, and no `welcome` has shown it is over: {relay, code (4008 | 4030), at (ms), welcomedAt (ms | 0)}
  relayClose: null,
};
const PREVIEWS_OUT = 24;
// Opt-in diagnostics for the headless membership test. Keep only event metadata in memory.
const syncTrace = globalThis.GLEANASH_FOLLOW_TRACE ? [] : null;
function traceSync(event, fields) {
  if (!syncTrace) return;
  if (syncTrace.length === 128) syncTrace.shift();
  syncTrace.push({ ms: Math.round(performance.now()), event, gen: SYNC.gen, ...fields });
}
function traceSyncMessage(event, peer, msg) {
  if (!syncTrace) return;
  const type = msg.t;
  if (type === "hello") {
    const epoch = msg.epoch;
    const n = Number.isInteger(epoch?.n) ? epoch.n : undefined;
    const id = typeof epoch?.id === "string" ? epoch.id.slice(0, 32) : undefined;
    traceSync(event, { peer, type, epoch: { n, id }, linger: !!msg.linger });
  } else if (type === "delta_end" || type === "full_end") {
    traceSync(event, { peer, type, chunks: Number.isInteger(msg.chunks) ? msg.chunks : undefined });
  } else if (type === "docs") {
    traceSync(event, { peer, type });
  }
}

/** Hook the open library to sync: the leader runs the engine, the others listen. */
function syncAttach() {
  // The channel is the whole site's. A memory store has no other tab to tell, and must not hear or reach another library's.
  try {
    SYNC.bc = L.store.mode === "memory" ? null : new BroadcastChannel("gleanash-sync");
    if (SYNC.bc) SYNC.bc.onmessage = (e) => onSyncMessage(e.data || {});
  } catch (_) { SYNC.bc = null; }
  L.store.on(onSyncStoreEvent);
  L.store.on(safetyOnStore); // out of space (5g-safety.js)
  setTimeout(() => safetyArchiveNotice().catch(() => {}), 15000); // one archive only
  if (L.store.leader) syncStartEngine();
  else { SYNC.remote = true; syncPost({ t: "hi" }); }
}
/** An original was filled in for a record without a commit (1b-session.js `fillOriginal`): the engine looks at what is only here again. */
function syncOriginalFilled() {
  if (SYNC.engine) SYNC.engine.input({ in: "changed" });
  else syncPost({ t: "filled" });
}
function syncPost(m) { try { SYNC.bc && SYNC.bc.postMessage(m); } catch (_) { /* closed */ } }

function onSyncStoreEvent(e) {
  const eng = SYNC.engine;
  // A new leader (the old one closed, maybe mid-follow): up to date with the journal, the key
  // ring and the membership state on disk first; syncStartEngine then resumes a follow.
  if (e.t === "leader") { SYNC.remote = false; L.store.write(() => {}).then(memberReload).then(relayReload).then(syncStartEngine, (err) => console.error(err)); return; }
  if (!eng) return;
  if (e.t === "committed") eng.input({ in: "changed" });
  else if (e.t === "remote") {
    eng.input({ in: "changed" });
    if (L.store.device !== SYNC.device) { SYNC.device = L.store.device; eng.input({ in: "rotated" }); }
    clearTimeout(SYNC.indexTimer);
    SYNC.indexTimer = setTimeout(() => syncLoadIndex(true), 500); // files other tabs stored
  } else if (e.t === "rotated") {
    if (e.device !== SYNC.device) { SYNC.device = e.device; eng.input({ in: "rotated" }); }
  } else if (e.t === "blob") { if (e.kind !== "board") eng.blobs([{ id: e.id, kind: e.kind, len: e.len == null ? undefined : e.len }]); } // (a board's card picture is this device's own)
  else if (e.t === "space") syncSpace(e);
}

/**
 * Out of space or room again: pause or resume receiving. `e.full`: the
 * records do not fit (journal, snapshot): everything stops. `e.files`: only files do not fit: the engine
 * goes on with records and requests no file. Out of space: the
 * leader makes room at once (cached previews, then originals an archive holds: emergencyClean)
 * and again every 30 s while still full; the check inside it lifts the pause.
 */
function syncSpace(e) {
  if (SYNC.engine) { SYNC.engine.space(!e.full); SYNC.engine.fileSpace(!e.files); }
  clearInterval(SYNC.spaceTimer);
  if (e.full || e.files) {
    emergencyClean();
    SYNC.spaceTimer = setInterval(() => { if (L.store) emergencyClean().then(() => L.store && L.store.checkSpace()); }, 30000);
  }
}

function onSyncMessage(m) {
  // Ranges of an original still arriving (4b-range.js): asked by another tab of the engine, or answered by it.
  if (m.t === "range") { RANGE.ask(m); return; }
  if (m.t === "range_data" || m.t === "range_failed") { RANGE.fromTab(m); return; }
  if (m.t === "st" && !SYNC.engine) {
    SYNC.st = m.st;
    SYNC.relayUp = m.st.relayUp;
    // The leader may have dropped acknowledged ones from the local-only list.
    loadLocalOnly(L.store).then(syncStatusChanged, () => syncStatusChanged());
  }
  else if (m.t === "note" && !SYNC.engine) syncNoteUi(m.note);
  else if (m.t === "refind_done") syncRefindDone(m.tag, m.error);
  else if (m.t === "member") memberReload();
  else if (!SYNC.engine) return;
  else if (m.t === "refind") syncRefindIssue(m.id, m.url, m.tag);
  else if (m.t === "hi") syncStatusSoon(0);
  else if (m.t === "filled") { // another tab filled in an original (no commit: nothing else tells this engine)
    const eng = SYNC.engine;
    loadLocalOnly(L.store).then(() => syncLoadIndex(true, eng)).then(() => eng.input({ in: "changed" }), (e) => console.warn(e));
  }
  else if (m.t === "want") {
    if (m.previews) syncWantPreviews(m.previews, true);
    if (m.original) syncWantOriginalEngine(m.original, m.size);
  } else if (m.t === "focus") SYNC.engine.input({ in: "focus_original", id: typeof m.id === "string" ? m.id : null }); // another tab's viewer (no engine there)
  else if (m.t === "restart") syncCompareAgain();
  else if (m.t === "direct_now") lnaTryDirect(true); // a visible tab asked for the direct path (5h-lanhelp.js)
}

/** This device's role: a web device is always a cache. */
function syncMyRole() {
  return "cache";
}

async function syncStartEngine() {
  // Tests keep a device offline with a global set before the page's script runs.
  if (globalThis.GLEANASH_NOSYNC) return;
  if (SYNC.engine || SYNC.starting || !L.store || !L.store.leader) {
    traceSync("start_skipped", { engine: !!SYNC.engine, starting: !!SYNC.starting, leader: !!L.store?.leader });
    return;
  }
  const st = L.store;
  const room = curEpoch();
  // A stop releases this slot immediately. Only its owner may publish an engine or release the slot.
  const start = { engine: null };
  const current = () => SYNC.starting === start && L.store === st && st.leader && eqE(curEpoch(), room);
  SYNC.starting = start;
  traceSync("start_requested", { epoch: room });
  let started = false;
  try {
    started = await syncInstallEngine(st, room, start, current);
  } catch (e) {
    if (current()) throw e;
  } finally {
    if (SYNC.starting === start) SYNC.starting = null;
    if (!started && start.engine && !start.engine.closed) {
      if (SYNC.engine === start.engine) syncEnginesStop();
      else start.engine.close();
    }
    if (!started) traceSync("start_discarded", { epoch: room });
  }
}

function syncEngineCurrent(eng, st) {
  return !!eng && SYNC.engine === eng && L.store === st && !!st?.leader && eqE(curEpoch(), eng.o.cfg.room);
}

async function syncInstallEngine(st, room, start, current) {
  const state = (await st.meta("sync")) || null;
  if (!current()) return false;
  const role = syncMyRole();
  // What a path may carry is the engine's own sealed-BLOB cap (10 MiB through the relay); no setting overrides it.
  // "원본 보내기 잠시 멈춤" (syncHoldOriginals): a cache's setting; an archive always sends.
  SYNC.holdOriginals = role === "cache" && !!(await st.settings()).holdOriginals;
  if (!current()) return false;
  const cfg = { role, backfill_previews: role === "archive", can_fetch: false, seed: Math.floor(Math.random() * 2 ** 48), room, hold_originals: SYNC.holdOriginals };
  const active = () => syncEngineCurrent(eng, st);
  traceSync("start_index", { epoch: room });
  const io = {
    locked: (fn) => st.write(fn),
    journal: (units) => st.journalUnits(units),
    flushed: () => st.write(() => {}),
    read: (id, kind, offset, len) => st.blobs.readRange(id, kind, offset, len),
    write: (id, kind, offset, bytes, total) => st.blobs.appendPart(id, kind, offset, bytes, total),
    finish: (id, kind, total) => st.blobs.finishPart(id, kind, total, (src) => syncCheckSrc(id, kind, src)),
    abort: (id, kind) => { rangeReleaseFor(id, kind); return st.blobs.abortPart(id, kind); },
    rangeData: (a) => RANGE.data(a),     // a `want_range` of a viewer's stream (4b-range.js): memory only, never written
    rangeFailed: (a) => RANGE.failed(a),
    verify: async (id, kind) => {
      const it = S.lib && S.lib.record(id);
      if (!it || !it.fk) return "unknown"; // not readable here: the file is not read
      const src = await st.blobs.source(id, kind);
      return src ? syncCheckSrc(id, kind, src) : "unknown";
    },
    // A held file that failed its check: put aside until a replacement is stored (A3).
    drop: (id, kind) => st.blobs.quarantine(id, kind),
    saveState: (json) => st.setMeta("sync", json),
    send: (peer, msg) => {
      if (!active() || !SYNC.net) throw new Error("NotConnected");
      traceSyncMessage("send", peer, msg);
      SYNC.net.send(peer, msg);
    },
    trySendBlob: (peer, stream, offset, data) => active() && !!SYNC.net && SYNC.net.trySendBlob(peer, stream, offset, data),
    reconnect: (device) => { if (active()) syncConnect(device || st.device); },
    note: (n) => { if (active()) syncNote(n); },
  };
  const eng = new HSync.Engine({ core: HCore, lib: () => st.h, cfg, state, newId: () => st.newDeviceId(), io });
  start.engine = eng;
  // A restarted machine knows nothing: who I am, the documents, a follow's cut again.
  eng.onRestart = async () => {
    if (!active()) return;
    await syncLoadIndex(false, eng);
    if (!active()) return;
    await memberFeed([eng]);
    if (active()) memberBaseCut(eng);
  };
  // The file index first: a want before it would ask from offset 0 and drop a partial download.
  await syncLoadIndex(false, eng);
  if (!current()) return false;
  SYNC.engine = eng;
  SYNC.role = role;
  SYNC.device = st.device;
  traceSync("engine_installed", { configuredEpoch: cfg.room, currentEpoch: curEpoch() });
  SYNC.remote = false;
  if (st.recFull) eng.space(false);
  if (st.fileFull) eng.fileSpace(false);
  // Membership first: identity and documents, and a follow in progress resumes here
  // (also in a tab that took over as leader mid-follow): its cut, or the replay.
  await memberFeed([eng]);
  if (!current()) return false;
  memberBaseCut(eng);
  if (MB.m && MB.m.follow && MB.m.follow.based) memberRun(replayNow);
  eng.input({ in: "changed" });
  // Wants made while no engine ran here (they went to a leader that is gone): again.
  for (const [id, ws] of SYNC.oWait) syncWantOriginalEngine(id, ws[0] && ws[0].it && ws[0].it.size);
  if (SYNC.focus) eng.input({ in: "focus_original", id: SYNC.focus });
  SYNC.pOut.clear();
  syncPreviewsSoon();
  syncConnect(st.device);
  syncStartLingers(cfg, active);
  clearInterval(SYNC.tickTimer);
  SYNC.tickTimer = setInterval(syncTick, 50);
  clearInterval(SYNC.downTimer);
  SYNC.downTimer = setInterval(syncDownTick, 250); // the wait is 30 s; the tick only has to be quick to take the notice away once a `welcome` came
  syncStatusSoon(0);
  return true;
}

function syncTick() {
  const eng = SYNC.engine;
  if (!eng) return;
  eng.tick();
  for (const l of SYNC.lingers) l.eng.tick();
}

/** Every engine of this tab (main first). */
function syncEngines() { return [SYNC.engine, ...SYNC.lingers.map((l) => l.eng)].filter(Boolean); }

/** The lingering rooms: an engine without the library's replica and a relay connection each, no direct paths. */
async function syncStartLingers(cfg, active) {
  memberRun(memberPruneFrozen); // expired ones (not awaited: a follow, inside memberRun, starts the engines)
  for (const { epoch, k, frozen } of await memberLingerRooms()) {
    if (!active()) return;
    const l = { epoch, eng: null, net: null, k, up: new Set(), gen: 0 };
    const io = {
      locked: (fn) => fn(), journal: async () => {}, flushed: async () => {},
      read: async () => null, write: async () => {}, finish: async () => "unknown", abort: async () => {}, drop: async () => {},
      saveState: async () => {}, trySendBlob: () => true, reconnect: () => {},
      send: (peer, msg) => { if (l.net) l.net.send(peer, msg); },
      note: (n) => { if (active()) syncNote(n); },
    };
    const old = frozen ? { frozen } : { linger: { lib: L.store.lib, device: L.store.device } };
    l.eng = new HSync.Engine({ core: HCore, lib: () => 0, ...old, cfg: { ...cfg, room: epoch }, state: null, newId: () => L.store.newDeviceId(), io });
    SYNC.lingers.push(l);
    await memberFeed([l.eng]);
    if (!active()) return;
    syncConnectLinger(l, k);
  }
}
async function syncConnectLinger(l, k) {
  const relay = L.relay || (typeof GLEANASH_RELAY !== "undefined" ? GLEANASH_RELAY : "");
  if (!relay || !SYNC.lingers.includes(l)) return;
  const gen = ++l.gen;
  const timeouts = { reconnectMin: 500, reconnectMax: 30000, ...(SYNC.timeouts || {}) };
  // After a refusal (`turnedAway`): an id and instance nobody has seen, instead of this device's own.
  const who = l.refused ? { peerId: HNet.randomPeerId(), instance: HNet.randomPeerId() } : { instance: L.keys.inst };
  let net;
  try {
    net = await HNet.connect({ relay, secrets: { room: k.room, psk: k.psk }, device: L.store.device, kind: "web", ...who, direct: false, timeouts });
  } catch (_) {
    setTimeout(() => { if (l.gen === gen) syncConnectLinger(l, k); }, 15000);
    return;
  }
  if (!SYNC.lingers.includes(l) || l.gen !== gen) { net.close().catch(() => {}); return; }
  l.net = net;
  const cur = () => SYNC.lingers.includes(l) && l.net === net;
  const at = performance.now();
  // The relay refused this connection (4001) or gave its id to another (4000): the transport stops, or waits minutes before it
  // comes back (docs/PROTOCOL.md §1.5). In an old room the id means nothing (no replica, nothing to rotate): come back under a random one. Otherwise whoever
  // still holds the old key (a removed device) could keep this device out of the room, and one that was offline would not get
  // the new key from it.
  const turnedAway = () => {
    if (!cur()) return;
    l.net = null;
    for (const p of l.up) l.eng.input({ in: "peer_down", peer: p });
    l.up.clear();
    net.close().catch(() => {});
    if (performance.now() - at > 10000) l.refused = 0;
    const n = l.refused || 0;
    l.refused = n + 1;
    setTimeout(() => { if (l.gen === gen && SYNC.lingers.includes(l)) syncConnectLinger(l, k); }, Math.min(timeouts.reconnectMin * 2 ** n, timeouts.reconnectMax));
  };
  net.on("duplicate", turnedAway);
  net.on("relay", (e) => { if (!e.up && e.code === 4000) turnedAway(); });
  net.on("peer_up", (e) => { if (!cur()) return; l.up.add(e.peer); return l.eng.input({ in: "peer_up", peer: e.peer, device: e.device, kind: e.kind, path: e.path }); });
  net.on("peer_down", (e) => { if (!cur()) return; l.up.delete(e.peer); return l.eng.input({ in: "peer_down", peer: e.peer }); });
  net.on("message", (e) => (cur() && e.msg && typeof e.msg.t === "string" ? l.eng.input({ in: "message", peer: e.peer, t: e.msg.t }, e.msg) : undefined));
}
/** The lingering rooms go to the relay in L.relay again (the library moved to another relay). */
function syncReconnectLingers() {
  for (const l of SYNC.lingers) {
    const old = l.net;
    l.net = null;
    if (old) {
      for (const p of l.up) l.eng.input({ in: "peer_down", peer: p });
      l.up.clear();
      old.close().catch(() => {});
    }
    syncConnectLinger(l, l.k);
  }
}
/** Stop every engine and connection of this tab (before an epoch change); syncStartEngine() starts them again. */
function syncEnginesStop() {
  clearInterval(SYNC.tickTimer);
  clearInterval(SYNC.downTimer);
  clearInterval(SYNC.roomTimer);
  SYNC.roomTimer = 0;
  SYNC.noRoom.clear();
  SYNC.down = null;
  clearTimeout(SYNC.retryTimer);
  clearInterval(SYNC.relayWatch);
  clearTimeout(SYNC.relayRetryTimer);
  SYNC.relayT0 = null;
  SYNC.gen++;
  traceSync("engine_stop", { epoch: curEpoch().n, engine: !!SYNC.engine, starting: !!SYNC.starting });
  const pending = SYNC.starting?.engine;
  SYNC.starting = null;
  if (pending && pending !== SYNC.engine) pending.close();
  if (SYNC.net) SYNC.net.close().catch(() => {});
  SYNC.net = null;
  SYNC.up.clear();
  if (SYNC.engine) SYNC.engine.close();
  SYNC.engine = null;
  for (const l of SYNC.lingers.splice(0)) { l.eng.close(); if (l.net) l.net.close().catch(() => {}); }
}

/**
 * The blob index of the engine from the store: everything (start, restart),
 * or, after other tabs wrote (`added`), only complete files it does not know
 * yet (only this tab downloads or evicts, so nothing else can change).
 */
async function syncLoadIndex(added, eng = SYNC.engine) {
  const st = L.store;
  if (!eng || !st) return;
  const active = () => !eng.closed && L.store === st && eqE(curEpoch(), eng.o.cfg.room);
  if (!active()) return;
  if (!added) {
    // Partial downloads that do not add up start over instead of resuming on a damaged part.
    try { await st.blobs.checkParts(active); } catch (e) { if (active()) console.warn("sync: checking partial downloads", e); }
  }
  if (!active()) return;
  const all = (await st.blobs.all()).filter((m) => m.kind !== "board");
  if (!active()) return;
  if (added) eng.blobs(all.filter((m) => m.where !== "part").map((m) => ({ id: m.id, kind: m.kind, len: m.size })));
  else eng.blobs(all.map((m) => (m.where === "part" ? { id: m.id, kind: m.kind, part: m.got } : { id: m.id, kind: m.kind, len: m.size })), true);
}

/** (Re)connect the transport under this device id; the old one is dropped. */
async function syncConnect(device) {
  const st = L.store;
  const eng = SYNC.engine;
  if (!syncEngineCurrent(eng, st)) return;
  const gen = ++SYNC.gen;
  const cur = () => gen === SYNC.gen && syncEngineCurrent(eng, st);
  const old = SYNC.net;
  SYNC.net = null;
  clearTimeout(SYNC.retryTimer);
  if (old) {
    for (const p of SYNC.up) eng.input({ in: "peer_down", peer: p });
    SYNC.up.clear();
    old.close().catch(() => {});
  }
  SYNC.relayUp = false;
  syncStatusSoon();
  const relay = L.relay || (typeof GLEANASH_RELAY !== "undefined" ? GLEANASH_RELAY : "");
  // The "cannot reach the relay" clock belongs to one relay: moving to another (a record change, a scanned QR) starts it again, so the
  // status published for the new relay never carries the old one's wait (it showed "cannot reach R2" right after leaving a dead R3).
  if (SYNC.down && !relaySame(SYNC.down.relay, relay)) SYNC.down = null;
  if (SYNC.relayClose && !relaySame(SYNC.relayClose.relay, relay)) SYNC.relayClose = null;
  SYNC.relayAt = relay;
  if (!relay || !L.keys?.psk) {
    traceSync("connect_skipped", { relay: !!relay, hasRoomKey: !!L.keys?.psk });
    return;
  }
  traceSync("connect_requested", { epoch: curEpoch().n });
  let net;
  try {
    net = await HNet.connect({ relay, secrets: { room: L.keys.room, psk: L.keys.psk }, device, kind: "web", instance: L.keys.inst, direct: SYNC.direct !== false, timeouts: { reconnectMax: 10000, ...(SYNC.timeouts || {}) } });
  } catch (e) {
    if (!cur()) return;
    SYNC.lastError = String((e && e.message) || e);
    traceSync("connect_failed");
    SYNC.retryTimer = setTimeout(() => { if (cur()) syncConnect(device); }, 5000);
    return;
  }
  if (!cur()) { net.close().catch(() => {}); return; }
  SYNC.net = net;
  syncRelayWatch(net, cur);
  net.on("relay", (e) => {
    if (!cur()) return;
    traceSync("relay", { up: e.up, code: e.code });
    SYNC.relayUp = e.up;
    if (!e.up && e.code) SYNC.relayClose = e.code === 4008 || e.code === 4030 ? { relay: SYNC.relayAt, code: e.code, at: Date.now(), welcomedAt: 0 } : null;
    syncStatusSoon();
  });
  net.on("peer_up", (e) => {
    if (!cur()) return;
    traceSync("peer_up", { peer: e.peer });
    SYNC.up.add(e.peer);
    syncDownTick(); // a device is there, so the relay has welcomed this connection
    return eng.input({ in: "peer_up", peer: e.peer, device: e.device, kind: e.kind, path: e.path });
  });
  net.on("peer_down", (e) => {
    if (!cur()) return;
    traceSync("peer_down", { peer: e.peer });
    SYNC.up.delete(e.peer);
    return eng.input({ in: "peer_down", peer: e.peer });
  });
  net.on("path", (e) => {
    if (!cur()) return;
    if (e.path === "direct" && typeof lnaDirectOpened === "function") lnaDirectOpened(); // the data channel opened (5h-lanhelp.js)
    return eng.input({ in: "path", peer: e.peer, path: e.path });
  });
  net.on("message", (e) => {
    if (!cur() || !e.msg || typeof e.msg.t !== "string") return;
    traceSyncMessage("receive", e.peer, e.msg);
    return eng.input({ in: "message", peer: e.peer, t: e.msg.t }, e.msg);
  });
  net.on("blob", (e) => (cur() ? eng.input({ in: "blob", peer: e.peer, stream: e.stream, offset: e.offset }, null, e.data) : undefined));
  net.on("duplicate", () => {
    if (!cur()) return;
    traceSync("duplicate");
    return eng.input({ in: "duplicate" });
  });
  net.on("auth_failed", (e) => {
    if (!cur()) return;
    traceSync("auth_failed", { peer: e.peer, count: e.count });
    syncNote({ note: "error", text: t("인증에 실패한 기기가 있습니다: {0}", e.detail || "") });
  });
}

// ------------------------------------------------------------------ a device left without its relay
/** The wait before "cannot reach the relay" is said: 30 s (tests shorten it: `relayDown` in `GLEANASH_RELAY_TIMES` or `SYNC.timeouts`). */
function syncRelayDownMs() {
  const o = { ...(globalThis.GLEANASH_RELAY_TIMES || {}), ...(SYNC.timeouts || {}) };
  return o.relayDown || 30000;
}
/** Days without meeting a device after which the sync screen asks to scan the relay QR (the relay answers, nobody is there). */
const RELAY_ALONE_DAYS = 7;
/**
 * Once a second in the leader tab: this session has had no `welcome` of the relay since `SYNC.down.at` (the relay was
 * never reached, or it went away, or the page moved to another address); a `welcome` clears it. The status is published
 * when that changes and when the wait is over, so the notice shows without another event.
 */
function syncDownTick() {
  if (!SYNC.engine) return;
  const n = SYNC.net, was = SYNC.down;
  const welcomed = !!n && n.roomPresence() !== null;
  const rc = SYNC.relayClose;
  if (rc && welcomed) {
    // 4008: in again, over. 4030: the relay welcomes before it counts the first message, so it is over only once this connection has stayed 10 s.
    if (rc.code === 4008 || (rc.welcomedAt && Date.now() - rc.welcomedAt >= 10000)) { SYNC.relayClose = null; syncStatusSoon(0); }
    else if (!rc.welcomedAt) rc.welcomedAt = Date.now();
  }
  if (welcomed || !SYNC.relayAt) SYNC.down = null;
  else if (!was || !relaySame(was.relay, SYNC.relayAt)) SYNC.down = { relay: SYNC.relayAt, at: Date.now(), shown: false };
  const d = SYNC.down;
  let flip = false;
  if (d && !d.shown && Date.now() - d.at >= syncRelayDownMs()) { d.shown = true; flip = true; }
  if (flip || was !== d) syncStatusSoon(0);
}
/**
 * What the app says when the relay closes it out for a limit of the room:
 * `cap` is `{code: 4008 | 4030, at}`. 4030 names the time the relay counts again: the next 00:00 UTC after `at`, in this device's time.
 * Shared by the web app (device list, sync sheet) and the desktop (settings line, toast).
 */
function relayCapText(cap) {
  if (!cap) return "";
  if (cap.code === 4008) return t("이 스크랩북에 동시에 연결된 기기가 너무 많습니다(최대 16대). 다른 기기가 앱을 닫으면 자동으로 이어집니다. 쓰지 않는 기기는 '연결 끊기'로 정리하세요");
  return t("오늘 이 스크랩북의 릴레이 사용량 한도에 닿았습니다. {0}에 다시 이어지고, 데이터는 잃지 않습니다", relayCapUntil(cap.at));
}
/** The next 00:00 UTC after `at` (ms), as a time of day in this device's zone and the interface language ("오전 9시", "9 AM"). */
function relayCapUntil(at) {
  const d = new Date(at || Date.now());
  const next = new Date(Date.UTC(d.getUTCFullYear(), d.getUTCMonth(), d.getUTCDate() + 1));
  const o = next.getMinutes() ? { hour: "numeric", minute: "2-digit" } : { hour: "numeric" };
  try { return next.toLocaleTimeString(LANG === "zh" ? "zh-CN" : LANG, o); } catch (_) { return next.toLocaleTimeString(undefined, o); }
}
/** A device is connected: remember it (at most every 10 minutes), for the 7-day notice. */
function syncPeerSeen() {
  const now = Date.now();
  if (!L.store || !L.store.leader || now - (L.peerSeen || 0) < 600000) return;
  L.peerSeen = now;
  L.store.setMeta("peer_seen", now).catch(() => {});
}
/**
 * What the sync screen says about a relay that does not help, from the status: `{ kind: "down", host }` when the
 * relay in use has said no `welcome` for 30 s while the device is online; `{ kind: "alone", days }` when the relay answers and no
 * other device has been met for 7 days; else null. Nothing is stored: the first reappears 30 s after the next open.
 */
function syncRelayHelp() {
  const st = SYNC.st;
  if (!st || !st.relay) return null;
  // The relay said why it does not let this device in: that beats "cannot connect" (and never waits for 30 s).
  if (st.relayClose) return { kind: st.relayClose.code === 4008 ? "full" : "daily", text: relayCapText(st.relayClose) };
  // The relay said "another copy holds this id" more often than the engine rotates for (3 an hour): left alone for an hour.
  if (st.relay_resting) return { kind: "rest", text: t("다른 곳에서 이 기기로 연결되어 있어 잠시 이 릴레이를 쓰지 않습니다") };
  if (st.relayDownAt) {
    if (Date.now() - st.relayDownAt >= syncRelayDownMs() && navigator.onLine !== false) return { kind: "down", host: st.relayHost || relayHost(L.relay) };
    return null;
  }
  const days = st.peerSeen ? Math.floor((Date.now() - st.peerSeen) / 864e5) : 0;
  if (st.relayUp && !(st.peers || []).length && days >= RELAY_ALONE_DAYS) return { kind: "alone", days };
  return null;
}

// ------------------------------------------------------------------ following the library's relay
/** The waits, in ms: the new relay must say `welcome` within 30 s, then it is tried again every 10 minutes. Tests shorten them (`GLEANASH_RELAY_TIMES` set before the page's script, or `SYNC.timeouts`). */
function syncRelayTimes() {
  const o = { ...(globalThis.GLEANASH_RELAY_TIMES || {}), ...(SYNC.timeouts || {}) };
  return { welcome: o.relayWelcome || 30000, retry: o.relayRetry || 600000 };
}
/**
 * Watch the relay this connection was made to. On the library's new relay, with an old one to fall back to
 * (`L.relayPrev`): no `welcome` within 30 s (the origin is refused, the address is dead, CSP …) sends the
 * transport back to the old relay with one toast; the record is not touched. On the fallback: the new
 * relay is tried again when the retry is due (every 10 minutes, kept across a restart); if the old one does
 * not answer for 30 s either, the page goes to the wanted one and stays (it falls back once per move).
 */
function syncRelayWatch(net, cur) {
  clearInterval(SYNC.relayWatch);
  clearTimeout(SYNC.relayRetryTimer);
  // A relay taken from a scanned QR (relayAcceptQr): never gone back from. When it says nothing for 30 s the person is told once
  // (the PC may have it off) and the page goes on trying there; its first `welcome` ends the watch.
  if (L.relayQr && relaySame(L.relayQr, L.relay)) {
    if (!SYNC.relayT0 || !relaySame(SYNC.relayT0.relay, L.relay)) SYNC.relayT0 = { relay: L.relay, at: performance.now() };
    const q0 = SYNC.relayT0, wait = syncRelayTimes().welcome;
    SYNC.relayWatch = setInterval(() => {
      if (!cur()) { clearInterval(SYNC.relayWatch); return; }
      if (net.roomPresence() !== null) { clearInterval(SYNC.relayWatch); L.relayQr = ""; return; }
      if (performance.now() - q0.at < wait) return;
      clearInterval(SYNC.relayWatch);
      relayQrUnreachable();
    }, 100);
    return;
  }
  if (!L.relayPrev) { SYNC.relayT0 = null; return; }
  const times = syncRelayTimes();
  if (!relaySame(L.relay, L.relayWant)) {
    SYNC.relayT0 = null;
    // On the old relay: when it says nothing for 30 s either, the wanted relay for good.
    let lastUp = performance.now();
    SYNC.relayWatch = setInterval(async () => {
      if (!cur()) { clearInterval(SYNC.relayWatch); return; }
      if (net.roomPresence() !== null) { lastUp = performance.now(); return; }
      if (performance.now() - lastUp < times.welcome) return;
      clearInterval(SYNC.relayWatch);
      clearTimeout(SYNC.relayRetryTimer);
      try { if (!(await relayGiveUp())) return; } catch (e) { console.warn("relay give up", e); return; }
      if (!cur()) return;
      syncConnect(L.store.device);
      syncReconnectLingers();
    }, 100);
    const wait = Math.max(0, (L.relayRetryAt || Date.now() + times.retry) - Date.now());
    SYNC.relayRetryTimer = setTimeout(async () => {
      if (!cur()) return;
      try { await relayTryAgain(); } catch (e) { console.warn("relay retry", e); return; }
      syncConnect(L.store.device);
      syncReconnectLingers();
    }, wait);
    return;
  }
  // A reconnect on the same relay (the app became visible …) does not give it a new 30 s.
  if (!SYNC.relayT0 || !relaySame(SYNC.relayT0.relay, L.relay)) SYNC.relayT0 = { relay: L.relay, at: performance.now() };
  const t0 = SYNC.relayT0;
  SYNC.relayWatch = setInterval(async () => {
    if (!cur()) { clearInterval(SYNC.relayWatch); return; }
    if (net.roomPresence() !== null) { clearInterval(SYNC.relayWatch); return; } // the relay's welcome came
    if (performance.now() - t0.at < times.welcome) return;
    clearInterval(SYNC.relayWatch);
    SYNC.relayT0 = null;
    try { if (!(await relayFellBack(Date.now() + times.retry))) return; } catch (e) { console.warn("relay fall back", e); return; }
    if (!cur()) return;
    syncConnect(L.store.device);
    syncReconnectLingers();
  }, 100);
}
/** The library record named another relay (adoptRelay): connect to it, or just end the watch when the transport is on it already. */
function syncRelayMoved() {
  clearInterval(SYNC.relayWatch);
  clearTimeout(SYNC.relayRetryTimer);
  SYNC.relayT0 = null;
  if (!SYNC.engine) return;
  if (SYNC.net && relaySame(SYNC.relayAt, L.relay)) return;
  syncConnect(L.store.device);
  syncReconnectLingers();
}
/** A first sync on the wanted relay is done (relayNoteDevice): nothing to watch any more. */
function syncRelayConfirmed() {
  clearInterval(SYNC.relayWatch);
  clearTimeout(SYNC.relayRetryTimer);
  SYNC.relayT0 = null;
}

/** Reconnect now if the transport looks dead (online again, app visible again). */
function syncKick() {
  const n = SYNC.net;
  if (!SYNC.engine) return;
  if (n && n.retryIfRoomFull()) return; // waiting out a full room (4008): try now; the wait keeps its place in the doubling
  const stale = n && n.lastRelayRx && performance.now() - n.lastRelayRx > 25000;
  if (!n || !SYNC.relayUp || stale) syncConnect(L.store.device);
}
addEventListener("online", syncKick);
document.addEventListener("visibilitychange", () => { if (document.visibilityState === "visible") syncKick(); });
// Leaving (or into the back-forward cache): say goodbye; coming back from that cache: connect again.
addEventListener("pagehide", () => { const n = SYNC.net; if (!n) return; SYNC.net = null; SYNC.relayUp = false; SYNC.gen++; n.close().catch(() => {}); });
addEventListener("pageshow", (e) => { if (e.persisted) syncKick(); });

/**
 * Change sync settings (relay, role…): stored, and the engine restarted with them.
 * `tunnelLimit` is an old field: ignored, never stored, and it cannot change what a
 * path may carry (the engine's 10 MiB relay cap is fixed).
 */
async function syncSettings(patch) {
  const rest = { ...(patch || {}) };
  delete rest.tunnelLimit;
  if (!Object.keys(rest).length) return;
  await L.store.setMeta("settings", { ...(await L.store.settings()), ...rest });
  const eng = SYNC.engine;
  if (!eng) return;
  await eng.restart();
}

/**
 * "원본 보내기 잠시 멈춤": no original added here goes to another device while it is on (cellular data); previews
 * and records still do. Stored in the settings; the engine restarts with it, and its new sessions offer the originals
 * again when it is turned off. In a tab without the engine only the setting changes (the leader reads it when it starts).
 */
async function syncHoldOriginals(on) {
  on = !!on;
  await L.store.setMeta("settings", { ...(await L.store.settings()), holdOriginals: on });
  SYNC.holdOriginals = on;
  const eng = SYNC.engine;
  if (eng && !!eng.o.cfg.hold_originals !== on) {
    eng.o.cfg.hold_originals = on;
    await eng.restart();
  }
  syncStatusSoon(0);
}

/** Stop syncing in this tab (logout, wipe). */
function syncStop() {
  syncEnginesStop();
  try { SYNC.bc && SYNC.bc.close(); } catch (_) { /* closed */ }
  SYNC.bc = null;
}

/** "Compare again": new machine from the saved state and fresh sessions (each starts with a hello and checksum). */
function syncCompareAgain() {
  if (!SYNC.engine) { syncPost({ t: "restart" }); return; }
  SYNC.lastError = "";
  SYNC.engine.restart();
}

// ------------------------------------------------------------------ notes and status
function syncNote(n) {
  if (n.note === "docs_arrived" || n.note === "membership" || n.note === "admit_wanted" || n.note === "base_ready") { memberNote(n); syncStatusSoon(); return; }
  if (n.note === "status") { syncStatusSoon(); if (MB.m && MB.m.follow && !MB.m.follow.based) memberUi(); return; }
  if (n.note === "error") { SYNC.lastError = n.text; syncStatusSoon(); return; }
  if (n.note === "diverged") { syncStatusSoon(0); return; }
  if (n.note === "fetch_done") { syncFetchDone(n.req, n.error); return; }
  if (n.note === "blob_ready" || n.note === "blob_unavailable" || n.note === "blob_waiting_direct" || n.note === "blob_no_space") {
    syncPost({ t: "note", note: n });
    syncNoteUi(n);
    if (n.note === "blob_ready" && n.kind === "thumb" && ++SYNC.fetched % 300 === 0) housekeepingSoon();
  }
}

/**
 * A file arrived, no connected device has it, or it may only come over a direct path:
 * previews on screen, the viewer.
 */
function syncNoteUi(n) {
  if (n.kind === "thumb") {
    if (n.note === "blob_waiting_direct" || n.note === "blob_no_space") return; // previews are small; the engine says this for originals
    SYNC.pOut.delete(n.id);
    if (n.note === "blob_ready") syncThumbArrived(n.id);
    syncPreviewsSoon();
  } else {
    const ws = SYNC.oWait.get(n.id) || [];
    if (n.note === "blob_ready") { rangeReleaseFor(n.id, "original", true); SYNC.oState.delete(n.id); SYNC.oWait.delete(n.id); for (const w of ws) w.ready(); }
    else if (n.note === "blob_waiting_direct") {
      // The engine's rule, not the UI's: over the relay this original may not go at all.
      SYNC.oState.set(n.id, "direct");
      for (const w of ws) w.state("direct", { size: (w.it && w.it.size) || 0 });
    } else if (n.note === "blob_no_space") {
      // No room on this device for it (the records go on): the viewer says so; it comes by itself once there is room.
      SYNC.oState.set(n.id, "nospace");
      for (const w of ws) w.state("nospace", { need: n.need || 0 });
    } else { SYNC.oState.set(n.id, "offline"); for (const w of ws) w.state("offline"); }
  }
}

function syncStatusSoon(ms = 250) {
  if (SYNC.stTimer) return;
  SYNC.stTimer = setTimeout(syncPublish, ms);
}
async function syncPublish() {
  SYNC.stTimer = 0;
  const eng = SYNC.engine;
  if (!eng || !L.store) return;
  let st;
  try { st = eng.status(); } catch (e) { console.warn(e); return; }
  st.relayUp = SYNC.relayUp;
  st.relay = !!(L.relay || (typeof GLEANASH_RELAY !== "undefined" && GLEANASH_RELAY));
  st.lastError = SYNC.lastError || st.last_error || "";
  st.relayHost = relayHost(SYNC.relayAt || L.relay || "");
  st.relayDownAt = SYNC.down ? SYNC.down.at : 0;
  st.relayClose = SYNC.relayClose ? { code: SYNC.relayClose.code, at: SYNC.relayClose.at } : null;
  st.peerSeen = L.peerSeen || 0;
  if (st.peers.length) syncPeerSeen();
  st.counters = eng.counters;
  SYNC.st = st;
  // Caught up with another device since the open: housekeeping may delete dead items' files now, soon if it held back.
  if (st.caught_up && !L.store.caughtUp) { L.store.caughtUp = true; if (L.store.sweptHeld && typeof housekeepingSoon === "function") housekeepingSoon(); }
  syncPost({ t: "st", st: { ...st, counters: undefined } });
  relayNoteDevice().catch((e) => console.warn("device relay", e));
  // Acknowledged by an archive: no longer only here, may be evicted.
  if (L.localOnly.size) {
    const ok = eng.mayEvict([...L.localOnly], syncFks([...L.localOnly]));
    if (ok.length) {
      try { await L.store.removeLocal(ok); for (const id of ok) { L.localOnly.delete(id); L.localAt.delete(id); L.localSize.delete(id); } } catch (e) { console.warn(e); }
    }
  }
  syncFetchPending();
  syncStatusChanged();
  // Something is happening: publish again soon. A file that is wanted counts (not a parked one: that waits for a path or
  // a holder, and their coming is told): the engine says nothing when its stream starts or moves, so on an idle connection
  // a viewer would hear of its video only once it is stored. Sooner while nothing of it is
  // here yet: the viewer starts playing on the first word of it.
  const coming = st.wanted > st.parked;
  const moving = st.peers.some((p) => p.transfers.length || p.sync === "syncing" || p.sync === "hello");
  if (coming && !st.peers.some((p) => p.transfers.some((x) => !x.out && x.done > 0))) syncStatusSoon(200);
  else if (coming || moving) syncStatusSoon(500);
}

/** Status changed (here or from the leader): banner count, indicator, open sheets. */
function syncStatusChanged() {
  updateLocalOnly();
  publicPcPaint(); // changes not sent, an archive came or went (5i-publicpc.js)
  syncOriginalsUpdate();
  if (typeof renderSyncIndicator === "function") renderSyncIndicator();
  if (typeof renderSyncSheet === "function") renderSyncSheet();
  if (typeof syncViewerUpdate === "function") syncViewerUpdate();
  if (typeof infoOrigRefresh === "function") infoOrigRefresh(); // "이 기기에만 있음" ends while the info sheet is open
  if (typeof lnaOnStatus === "function") lnaOnStatus(); // direct path opened, or the waiting card's text
  syncWakeUpdate();
}

// ------------------------------------------------------------------ the screen stays on while originals go
// A phone stops the page when its screen turns off, and with it the sync: after a trip, the person would have to keep
// tapping the screen until every new photo reached the PC. While originals added here are waiting and an archive is
// connected that can take some of them, the screen is kept on (Screen Wake Lock); when the last one has gone, the
// person is told they may close the app. Nothing on the desktop, without the API, or while paused.
const WAKE = { lock: null, asking: false, want: false, held: false };
function syncWakeUpdate() {
  if (DESK() || DS.isDemo() || typeof navigator === "undefined" || !navigator.wakeLock) return;
  const lo = (NATIVE() ? DS.localOnly() : L.lastLo) || { pictures: 0, blocked: { n: 0 } };
  const n = lo.pictures || 0, blocked = (lo.blocked && lo.blocked.n) || 0;
  const archive = ((NATIVE() ? DS.sync() : SYNC.st || {}).peers || []).some((p) => p.role === "archive" && p.sync !== "hello");
  const want = n > blocked && archive && !SYNC.holdOriginals;
  WAKE.want = want;
  if (want) WAKE.held = true;
  else if (WAKE.held) {
    WAKE.held = false;
    if (n === 0 && archive) toast(t("모두 넘어갔습니다. 닫아도 됩니다."), "ok", 8000);
  }
  if (want && !WAKE.lock && !WAKE.asking && document.visibilityState === "visible") {
    WAKE.asking = true;
    navigator.wakeLock.request("screen").then((l) => {
      WAKE.lock = l;
      l.addEventListener("release", () => { if (WAKE.lock === l) WAKE.lock = null; });
      if (!WAKE.want) syncWakeRelease();
    }).catch(() => { /* refused (battery saver, not visible): the sync goes on while the screen is on */ }).finally(() => { WAKE.asking = false; });
  } else if (!want && WAKE.lock) syncWakeRelease();
}
function syncWakeRelease() {
  const l = WAKE.lock;
  WAKE.lock = null;
  if (l) l.release().catch(() => {});
}
// The lock ends when the page is hidden: take it again when it is shown.
document.addEventListener("visibilitychange", () => { if (document.visibilityState === "visible") syncWakeUpdate(); });

/**
 * Items that exist only on this device: pictures added here
 * whose original no archive acknowledged, and items the engine reports as
 * not yet on an archive (record versions not covered) that were written
 * here: unsent edits and address-only items. What came from another device
 * is not counted (that device has it), nor an edit already on an archive
 * whose item the engine lists only for its original (a copy fetched here
 * that the archive cannot check now, e.g. its locked folder closed there).
 */
function syncLocalOnly() {
  if (L.demo) return { pictures: 0, addresses: 0, edits: 0, total: 0, ids: [], writes: 0, bytes: 0, oldest: 0, blocked: { n: 0, bytes: 0 }, recheck: false }; // no other device to send to
  // The store's mark of an original added here stays until an archive itself has acknowledged it (it protects the file from
  // eviction and keeps the offers going); it counts as only here unless the engine says other devices passed on that an
  // archive has it (`heard_clear`: display only).
  const ids = new Set([...L.localOnly].filter((id) => !syncHeardClear(id)));
  if (SYNC.st && SYNC.st.local_only) for (const id of SYNC.st.local_only) ids.add(id);
  // `blocked`: of the pictures above, the ones an archive is connected for but that are over the relay tunnel's
  // size limit: they move only on a direct path (the engine's `local_only_blocked`). 0 with no archive
  // connected (that is "turn the PC on") or any direct archive. The warning steps read it from here too.
  const bl = (SYNC.st && SYNC.st.local_only_blocked) || null;
  // `bytes`: the size of those pictures (the originals), `oldest`: the earliest time one was added here (ms, 0 with none or
  // unknown): the warning steps (5c-install.js `onlyHereState`).
  const out = { pictures: 0, addresses: 0, edits: 0, total: 0, ids: [], writes: 0, bytes: 0, oldest: 0, blocked: { n: (bl && bl.n) || 0, bytes: (bl && bl.bytes) || 0 }, recheck: syncRecheck() };
  const mine = new Set([L.store && L.store.device, L.prevDevice].filter(Boolean));
  const unsent = SYNC.st && SYNC.st.local_records ? new Set(SYNC.st.local_records) : null; // null: every listed item's record
  for (const id of ids) {
    const it = S.lib && S.lib.record(id);
    // Not readable here (a locked folder not opened, an old password needed): still this
    // device's, counted as a picture or an edit (A8, A13). Dead records are not counted.
    if (!it && !syncLive(id)) continue;
    if (L.localOnly.has(id)) {
      out.pictures++;
      // The stored (sealed) size, the number the storage line counts: not the item's own size, which is the plain file.
      out.bytes += L.localSize.get(id) ?? ((it && +it.size) || 0);
      const at = L.localAt && L.localAt.get(id);
      if (at > 0 && (!out.oldest || at < out.oldest)) out.oldest = at;
    }
    else if (unsent && !unsent.has(id)) continue; // its record is on an archive: only the copy of its original is unchecked
    else if (!syncWrittenHere(id, mine)) continue;
    else if (it && it.pending) out.addresses++;
    else out.edits++;
    out.total++;
    out.ids.push(id);
  }
  // Every write of this device no archive has (deletes, folders, devices, the library
  // record too: the engine's count, A13). Shown when it is more than the items above.
  const w = (SYNC.st && SYNC.st.local_writes) || 0;
  out.writes = Math.max(0, w - out.edits - out.addresses);
  if (!out.total && out.writes) out.total = out.writes;
  return out;
}
/**
 * A device was disconnected and no archive of the new key epoch has shown this device what it holds yet (the engine's
 * `recheck`): the edits and other writes counted above are then everything written here, not what is missing.
 * Pictures are not affected (their acknowledgements stay). Only while an archive is left to check with.
 */
function syncRecheck() {
  return !!(SYNC.st && SYNC.st.recheck) && typeof archiveDevices === "function" && archiveDevices().length > 0;
}
/** The words said instead of those counts while `syncRecheck()`. */
const recheckText = () => t("기기 연결을 끊은 뒤라 보관 기기와 다시 확인하는 중입니다. 보관 기기를 켜면 끝납니다.");
/**
 * Other devices passed on that an archive has this original (the engine's `heard_clear`): no longer shown as only
 * here. Display only: the file, the store's mark and the offers to the archives stay until an archive acknowledges it itself.
 * Only what the engine names counts: an id missing from its `local_only` for another reason (an acknowledged original this
 * device may not free yet, a dead record) stays shown as before.
 */
function syncHeardClear(id) {
  const st = SYNC.st;
  if (!st || !st.heard_clear || !st.heard_clear.length) return false;
  if (st !== SYNC.heardClearOf) { SYNC.heardClearOf = st; SYNC.heardClear = new Set(st.heard_clear); }
  return SYNC.heardClear.has(id);
}
/** Does the record have a live version here (readable or not)? */
function syncLive(id) {
  if (!L.store || !L.store.h) return false;
  const r = HCore.call("replica.record", { h: L.store.h, id });
  return !!r && r.vers && r.vers.length > 0;
}
/** Does a current version of this record come from this device (cached until the next re-merge)? */
function syncWrittenHere(id, mine) {
  if (!SYNC.written) SYNC.written = new Map();
  let w = SYNC.written.get(id);
  if (w === undefined) {
    const r = HCore.call("replica.record", { h: L.store.h, id });
    w = !!r && r.vers.some((x) => mine.has(Array.isArray(x.dot) ? x.dot[0] : x.dot.dev));
    SYNC.written.set(id, w);
  }
  return w;
}

// ------------------------------------------------------------------ previews on demand
/** The grid / viewer needs this preview and it is not here. Batched; dropped if it scrolls away before it is asked for. */
function syncWantPreview(id) {
  if (SYNC.pOut.has(id) || SYNC.pq.has(id)) return;
  SYNC.pq.set(id, Date.now());
  syncPreviewsSoon();
}
function syncPreviewsSoon() {
  if (SYNC.pTimer) return;
  SYNC.pTimer = setTimeout(syncPreviewsFlush, 120);
}
function syncPreviewsFlush() {
  SYNC.pTimer = 0;
  const now = Date.now();
  for (const [id, at] of SYNC.pOut) if (now - at > 60000) SYNC.pOut.delete(id);
  const ids = [];
  for (const id of [...SYNC.pq.keys()]) {
    if (SYNC.pOut.size + ids.length >= PREVIEWS_OUT) break;
    SYNC.pq.delete(id);
    if (!syncOnScreen(id)) continue; // scrolled away: not asked for
    ids.push(id);
  }
  if (!ids.length) return;
  for (const id of ids) SYNC.pOut.set(id, now);
  syncWantPreviews(ids, false);
}
function syncWantPreviews(ids, fromTab) {
  if (SYNC.engine) SYNC.engine.input({ in: "want_previews", ids });
  else if (!fromTab) syncPost({ t: "want", previews: ids });
}
function syncOnScreen(id) {
  if (typeof nodes !== "undefined" && nodes.has && nodes.has(id)) return true;
  const v = document.querySelector(".viewer");
  return !!(v && v.querySelector(`[data-thumb="${CSS.escape(id)}"],[data-orig="${CSS.escape(id)}"]`));
}
/**
 * A preview arrived from a peer: the data source says `blob`, as the desktop's does. The grid card reads it again
 * (2-main.js `reloadThumb`), and so do the pictures drawn from previews: a board's card (8c-board-thumb.js), the board
 * screen and its drawer. Without `blob` here, a board card drawn while previews were missing would keep
 * its colour cells. The viewer's pictures are read again here.
 */
function syncThumbArrived(id) {
  HWasmSource.emit({ t: "blob", id });
  const it = itemById(id);
  if (!it) return;
  for (const img of document.querySelectorAll(`.viewer [data-thumb="${CSS.escape(id)}"], .viewer [data-orig="${CSS.escape(id)}"]`)) {
    if (img.dataset.full) continue;
    thumbURL(it).then((u) => { if (u && !img.dataset.full) img.src = u; });
  }
}
/**
 * Does this file open with the item's file key (docs/PROTOCOL.md §12.5)? "good" / "bad", or "unknown" when the
 * item is not readable here (a locked folder not opened, its record not here yet).
 */
async function syncCheckSrc(id, kind, src) {
  const it = S.lib && S.lib.record(id);
  if (!it || !it.fk) return "unknown";
  // "good" names the key it opened with: the acknowledgment is for that key (A11).
  // Streaming (docs/FILE_FORMAT.md): one segment in memory at a time.
  try { return (await HCrypto.verifyFile(it.fk, id, kind, src)) !== null ? { verdict: "good", fk: syncFkId(it.fk) } : "bad"; } catch (_) { return "bad"; }
}
/** The identity of a file key as acknowledgments carry it (`gleanash_core::file_key_id`). */
function syncFkId(fk) { return fk ? HCore.call("merge.file_key_id", { fk }) : ""; }
/** id → the identity of this library's record's file key, for `Engine.mayEvict`. */
function syncFks(ids) {
  const out = {};
  for (const id of ids) { const it = S.lib && S.lib.record(id); if (it && it.fk) out[id] = syncFkId(it.fk); }
  return out;
}

/** A stored file that does not decrypt is put aside (kept until a replacement is stored, A3) and asked for again (once per session). */
async function syncBlobBroken(id, kind) {
  const k = id + "/" + kind;
  try { await L.store.blobs.quarantine(id, kind); } catch (_) { /* gone */ }
  if (SYNC.broken.has(k)) return false;
  SYNC.broken.add(k);
  if (kind === "thumb") syncWantPreview(id); else syncWantOriginalEngine(id);
  return true;
}

// ------------------------------------------------------------------ originals on open / save
/** Free space an original needs on top of its own two copies while it arrives (the journal, the previews). */
const ORIGINAL_ROOM = 64 * 1024 * 1024;

/**
 * Ask for an original (the leader tab's engine; other tabs pass it on). `size`: the file's size in the
 * record, when the caller has it. On the web the browser's room is checked first (syncRoomFor): an original
 * that cannot fit is not asked for, the viewer says so (`blob_no_space`) and it is asked again every 30 s.
 */
function syncWantOriginalEngine(id, size) {
  SYNC.oState.set(id, "fetching");
  if (!SYNC.engine) { syncPost({ t: "want", original: id, size }); return; }
  const eng = SYNC.engine;
  // One check per original at a time: the same want from several waiters and tabs asks once.
  let c = SYNC.roomChecks.get(id);
  if (!c) {
    c = syncRoomFor(id, size).finally(() => SYNC.roomChecks.delete(id));
    SYNC.roomChecks.set(id, c);
  }
  c.then((no) => {
    if (SYNC.engine !== eng) return; // the engine went (a tab took over): the next one is asked by the waiters
    if (!no) { SYNC.noRoom.delete(id); eng.input({ in: "want_original", id }); syncStatusSoon(100); return; } // (the publishing starts here: syncPublish)
    SYNC.noRoom.set(id, { size, at: SYNC.noRoom.has(id) ? SYNC.noRoom.get(id).at : Date.now() });
    syncNoRoomTimer();
    syncNote({ note: "blob_no_space", id, kind: "original", need: no.short });
  });
}

/**
 * Is there room to receive this original? It arrives as pieces
 * in IndexedDB that are then copied to OPFS, so it takes about twice its sealed length for a while,
 * plus a margin. Not enough room: the previews, then the originals an archive holds, are deleted
 * first (`Store.makeRoom`: never a local-only or unacknowledged one, invariant 6) when that makes
 * enough. Resolves to null (ask for it: there is room, or no way to tell: no `estimate()`, size
 * unknown) or {short}: the bytes still missing. Pieces already received count.
 */
async function syncRoomFor(id, size) {
  const st = L.store;
  if (!st || DESK()) return null;
  try {
    if (!(size > 0)) { const r = S.lib && S.lib.record(id); size = r && r.size; }
    const e = navigator.storage && navigator.storage.estimate ? await navigator.storage.estimate() : null;
    if (!e || !e.quota) return null;
    const m = await st.blobs.meta(id, "original");
    if (m && m.where !== "part") return null; // it is here
    const total = (m && m.total) || (size > 0 ? HCrypto.sealedLength(size) : 0);
    if (!total) return null;
    const need = 2 * total - (m ? m.got || 0 : 0) + ORIGINAL_ROOM;
    const short = need - (e.quota - (e.usage || 0));
    if (short <= 0) return null;
    // Room by deleting what may go (the leader tab only); the room found is counted, not asked of estimate() again (it lags).
    let freed = 0;
    if (st.leader) freed = await st.write(() => st.makeRoom(short, blobMayDrop));
    return freed >= short ? null : { short: short - freed };
  } catch (err) { console.warn("room for an original", err); return null; }
}

/** Originals not asked for lack of room are asked again every 30 s (room may have come: other data freed, other originals removed). */
function syncNoRoomTimer() {
  if (SYNC.roomTimer) return;
  SYNC.roomTimer = setInterval(() => {
    if (!SYNC.engine) return;
    for (const [id, v] of SYNC.noRoom) {
      // Nobody here waits for it and the tab that asked has long had its answer: let it go.
      if (!SYNC.oWait.has(id) && Date.now() - v.at > 10 * 60 * 1000) { SYNC.noRoom.delete(id); continue; }
      syncWantOriginalEngine(id, v.size);
    }
    if (!SYNC.noRoom.size) { clearInterval(SYNC.roomTimer); SYNC.roomTimer = 0; }
  }, 30000);
}
/**
 * The viewer shows the original of `id` (a video) now, or nothing that needs one (`null`: the viewer closed, shows a
 * picture, or its tab is hidden): the engine serves that original first and keeps the other originals the user
 * opened coming in the background (`focus_original`). `id` is the entry id, the one
 * `syncWantOriginalEngine` asks for. A tab without the engine tells the tab that has it (BroadcastChannel `focus`,
 * like `range`). The last value sent is kept: an engine started later in this tab (this tab became the leader)
 * gets it again.
 */
function syncFocusOriginal(id) {
  SYNC.focus = id || null;
  if (SYNC.engine) SYNC.engine.input({ in: "focus_original", id: SYNC.focus });
  else if (SYNC.remote) syncPost({ t: "focus", id: SYNC.focus });
}
/** Is a connected device on a direct path? */
const syncDirectPeer = () => !!(SYNC.st && SYNC.st.peers.some((p) => p.path === "direct" && p.sync !== "hello"));
const syncAnyPeer = () => !!(SYNC.st && SYNC.st.peers.some((p) => p.sync !== "hello"));

/**
 * The sealed original from a peer. `on(state, info)`: "fetching" {done,total} / "direct" {size}
 * (the engine says this original may only come over a direct path: it is asked for once and
 * received as soon as one is up) / "offline" (no connected device has it).
 * The engine decides what a path may carry; there is no override here.
 * Resolves when it is stored here; `cancel()` stops waiting (the transfer itself continues).
 */
function syncFetchOriginal(it, on = () => {}) {
  let cancelled = false, w;
  const p = new Promise((resolve) => {
    const ask = () => { if (!cancelled) syncWantOriginalEngine(it.id, it.size); };
    w = { ready: () => resolve(true), state: (s, info) => on(s, info || {}), go: ask, it, on };
    const list = SYNC.oWait.get(it.id) || [];
    list.push(w);
    SYNC.oWait.set(it.id, list);
    // Already known to be waiting for a direct path: asked once, and again when one appears.
    if (SYNC.oState.get(it.id) === "direct") { w.waitDirect = true; on("direct", { size: it.size }); }
    ask();
  });
  p.cancel = () => { cancelled = true; const l = (SYNC.oWait.get(it.id) || []).filter((x) => x !== w); if (l.length) SYNC.oWait.set(it.id, l); else SYNC.oWait.delete(it.id); };
  return p;
}
/** On every status: progress to waiters, a direct path that appeared, a holder that came back. */
function syncOriginalsUpdate() {
  if (!SYNC.st) return;
  const direct = syncDirectPeer();
  for (const [id, ws] of SYNC.oWait) {
    let tr = null;
    for (const p of SYNC.st.peers) for (const x of p.transfers) if (x.id === id && x.kind === "original" && !x.out) tr = x;
    // It is arriving: an earlier "waiting for a direct path" is over (it would show again while the file is stored).
    if (tr && SYNC.oState.get(id) === "direct") SYNC.oState.set(id, "fetching");
    for (const w of ws) {
      if (w.waitDirect && direct) { w.waitDirect = false; w.go(); }
      if (tr) w.on("fetching", { done: tr.done, total: tr.total });
      else if (SYNC.oState.get(id) === "direct") { w.waitDirect = !direct; w.on("direct", { size: (w.it && w.it.size) || 0 }); }
      else if (SYNC.oState.get(id) === "offline" && syncAnyPeer() && !w.retried) { w.retried = true; w.go(); }
    }
  }
}

/**
 * "원본은 ○○에 있음 · 오프라인" when no connected device has an original: the rule shared with the desktop
 * (gleanash_sync::where_original in core.wasm): the archive devices not connected now, else any other device
 * not connected now; never this one, never a connected one.
 */
function syncWhereText() {
  const devs = (L.view && L.view.devices) || {};
  const online = SYNC.st && SYNC.st.peers ? SYNC.st.peers.map((p) => p.device).filter(Boolean) : [];
  const devices = Object.entries(devs).map(([id, d]) => ({ id, role: d && d.role === "archive" ? "archive" : "cache" }));
  const ids = HCore.call("sync.where_original", { devices, me: L.store.device, online });
  const names = ids.map((id) => (devs[id] && devs[id].name) || t("다른 기기"));
  // None named: every other device is connected and none has it: gone everywhere (A15), said plainly.
  return names.length ? t("원본은 {0}에 있음 · 오프라인", names.join(", ")) : t("원본이 어느 기기에도 없습니다. 오래전에 지워진 항목이 다른 기기의 편집으로 되살아났을 수 있습니다");
}

// ------------------------------------------------------------------ address-only items
/** A connected device that can download web addresses: the native app (as `fetch_url` in sync/src/machine.rs chooses). */
const syncFetcher = () => ((SYNC.st && SYNC.st.peers) || []).some((p) => p.kind !== "web" && p.sync !== "hello");
/** Ask a connected native app to fill address-only items (the leader tab; a few at a time, failures wait 5 minutes). */
function syncFetchPending() {
  const eng = SYNC.engine;
  if (!eng || !S.lib || !syncFetcher()) return;
  const now = Date.now();
  let busy = 0;
  for (const f of SYNC.fetching.values()) if (!f.done && !f.error) busy++;
  for (const it of S.lib.items) {
    if (busy >= 8) break;
    if (!it.pending || it.deleted || !it.url) continue;
    const f = SYNC.fetching.get(it.id);
    if (f && (!f.error || now - f.at < 300000) && !(f.done && now - f.at > 120000)) continue;
    const req = ++SYNC.req;
    SYNC.fetching.set(it.id, { req, at: now });
    busy++;
    eng.input({ in: "fetch_url", req, url: it.url, id: it.id });
  }
}
function syncFetchDone(req, error) {
  for (const [id, f] of SYNC.fetching) {
    if (f.req !== req) continue;
    if (error) { f.error = error; f.at = Date.now(); } else { f.done = true; f.at = Date.now(); }
    if (typeof syncViewerUpdate === "function") syncViewerUpdate();
  }
  const tag = SYNC.refindReqs.get(req);
  if (tag !== undefined) {
    SYNC.refindReqs.delete(req);
    syncPost({ t: "refind_done", tag, error: error ? String(error) : "" });
    syncRefindDone(tag, error);
  }
}
/** A paper link item's "PDF 다시 찾기": send fetch_url to a native app (the leader tab does),
 * resolve when it answers done, reject with "PDF를 찾지 못했습니다" otherwise. */
function syncRefindIssue(id, url, tag) {
  const eng = SYNC.engine;
  if (!eng) return;
  const req = ++SYNC.req;
  SYNC.refindReqs.set(req, tag);
  eng.input({ in: "fetch_url", req, url, id });
}
function syncRefindDone(tag, error) {
  const w = SYNC.refindWait.get(tag);
  if (!w) return;
  SYNC.refindWait.delete(tag);
  clearTimeout(w.timer);
  if (error) w.reject(new Error(t("PDF를 찾지 못했습니다")));
  else w.resolve(true);
}
function syncRefindPdf(id, url) {
  const fail = () => Promise.reject(new Error(t("PDF를 찾지 못했습니다")));
  if (typeof navigator !== "undefined" && navigator.onLine === false) return fail();
  if (!syncFetcher()) return fail();
  const tag = ++SYNC.refindTag;
  const p = new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      SYNC.refindWait.delete(tag);
      reject(new Error(t("PDF를 찾지 못했습니다")));
    }, 120000);
    SYNC.refindWait.set(tag, { resolve, reject, timer });
  });
  if (SYNC.engine) syncRefindIssue(id, url, tag);
  else syncPost({ t: "refind", tag, id, url });
  return p;
}
/** State of an address-only item: "fetching" (asked a native app), "failed" (its error), or "" (waiting for one). */
function syncPendingState(id) {
  const f = SYNC.fetching.get(id);
  if (!f) return "";
  return f.error ? "failed" : "fetching";
}

/** After every re-merge: role from the device record, address-only items to fill. */
function syncAfterRefresh() {
  SYNC.written = null;
  const eng = SYNC.engine;
  if (!eng) return;
  const role = syncMyRole();
  if (role !== SYNC.role) { SYNC.role = role; eng.input({ in: "set_role", role }); }
  // Records arrived or a folder was opened: files that could not be checked may be now.
  eng.input({ in: "recheck" });
  syncFetchPending();
}
