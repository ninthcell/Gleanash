// Hooks that tools/phone-trace.mjs puts into the app's page over CDP. Nothing is
// deployed or stored: the hooks wrap the app's own globals (HNet, HSync, RANGE, L.store.blobs, the service worker's
// `orig` messages, the viewer's <video>) and keep events in memory; `__pt.remove()` puts everything back (a reload does
// too). No file name, title or picture is read. While installed, the viewer's video and pictures are drawn black and
// videos are muted, and the screen is kept on.
(() => {
  if (window.__pt) window.__pt.remove();
  const ev = [], undo = [];
  const now = () => Math.round(performance.now());
  const log = (k, o) => ev.push({ t: now(), k, ...o });
  const wrap = (obj, name, make) => {
    const orig = obj[name], own = Object.prototype.hasOwnProperty.call(obj, name);
    obj[name] = make(orig);
    undo.push(() => { if (own) obj[name] = orig; else delete obj[name]; });
  };
  const listen = (target, type, fn, capture) => { target.addEventListener(type, fn, capture); undo.push(() => target.removeEventListener(type, fn, capture)); };
  const every = (ms, fn) => { const h = setInterval(fn, ms); undo.push(() => clearInterval(h)); };

  // ---- one-second buckets
  let agg;
  const fresh = () => ({ rx: {}, wr: {}, range: 0, feedN: 0, feedMs: 0, feedMax: 0, long: 0, longMax: 0, lag: 0, swPings: 0 });
  agg = fresh();
  const seenStream = new Set();

  // ---- transport
  const NP = HNet._.Net.prototype;
  wrap(NP, "emit", (f) => function (type, e) {
    if (type === "blob") {
      const k = e.stream >>> 0;
      const a = agg.rx[k] || (agg.rx[k] = { bytes: 0, n: 0 });
      a.bytes += e.data.length; a.n++;
      if (!seenStream.has(k)) { seenStream.add(k); log("first_chunk", { stream: k, offset: e.offset }); }
    } else if (type === "message") {
      const m = e.msg || {};
      if (m.t === "blob_start") { seenStream.delete(m.stream >>> 0); log("blob_start", { id: m.id, kind: m.kind, stream: m.stream >>> 0, offset: m.offset, total: m.total }); }
      else if (m.t === "blob_none" || m.t === "blob_range_none") log(m.t, { id: m.id, kind: m.kind, reason: m.reason || m.why });
    } else if (type === "peer_up") log("peer_up", { path: e.path });
    else if (type === "peer_down") log("peer_down", { reason: e.reason });
    else if (type === "path") log("path", { path: e.path });
    else if (type === "relay") log("relay", { up: e.up, code: e.code });
    return f.call(this, type, e);
  });
  wrap(NP, "send", (f) => function (peer, msg) {
    if (msg && msg.t === "blob_want") log("send_want", { id: msg.id, kind: msg.kind, offset: msg.offset, user: msg.user });
    else if (msg && msg.t === "blob_range") log("send_range", { id: msg.id, offset: msg.offset, len: msg.len ?? msg.length });
    return f.call(this, peer, msg);
  });
  wrap(NP, "newPc", (f) => function (p) {
    log("ice_start", {});
    const pc = f.call(this, p);
    pc.addEventListener("iceconnectionstatechange", () => log("ice", { state: pc.iceConnectionState }));
    return pc;
  });
  wrap(NP, "dropDirect", (f) => function (p, why, tell) { if (p.pc) log("drop_direct", { why }); return f.call(this, p, why, tell); });

  // ---- engine
  const EP = HSync.Engine.prototype;
  wrap(EP, "input", (f) => function (x, msg, bytes) {
    if (x.in === "want_original" || x.in === "focus_original") log(x.in, { id: x.id });
    else if (x.in === "want_range") log("want_range", { id: x.id, offset: x.offset, len: x.length });
    else if (x.in === "want_previews") log("want_previews", { n: x.ids.length });
    return f.call(this, x, msg, bytes);
  });
  wrap(EP, "feed", (f) => function (it) {
    const a = performance.now();
    try { return f.call(this, it); } finally { const d = performance.now() - a; agg.feedN++; agg.feedMs += d; agg.feedMax = Math.max(agg.feedMax, d); }
  });
  wrap(EP, "act", (f) => async function (a, ...rest) {
    if (a.act === "range_failed") log("range_failed", { id: a.id, offset: a.offset, reason: a.reason });
    else if (a.act === "abort_blob") log("abort_blob", { id: a.id, kind: a.kind });
    else if (a.act === "note" && /^blob_|^error/.test(a.note.note)) log("note", { note: a.note.note, id: a.note.id, kind: a.note.kind });
    const slow = a.act === "finish_blob" || a.act === "verify_blob" || a.act === "save_state";
    const t0 = performance.now();
    try { return await f.call(this, a, ...rest); } finally {
      const ms = Math.round(performance.now() - t0);
      if (slow && (ms > 50 || a.act !== "save_state")) log("engine_blocked", { act: a.act, id: a.id, kind: a.kind, ms });
    }
  });

  // ---- storage: one `appendPart` is one chunk, one strict transaction
  const blobs = L.store.blobs;
  const firstWrite = new Set();
  wrap(blobs, "appendPart", (f) => async function (id, kind, offset, bytes, total) {
    const a = performance.now();
    await f.call(this, id, kind, offset, bytes, total);
    const d = performance.now() - a;
    const w = agg.wr[id + "/" + kind] || (agg.wr[id + "/" + kind] = { id, kind, n: 0, bytes: 0, ms: 0, max: 0, got: 0, total: 0 });
    w.n++; w.bytes += bytes.length; w.ms += d; w.max = Math.max(w.max, d); w.got = offset + bytes.length; w.total = total;
    if (!firstWrite.has(id + "/" + kind)) { firstWrite.add(id + "/" + kind); log("first_write", { id, kind, offset, ms: Math.round(d) }); }
  });

  // ---- the viewer's early play (4-viewer.js): the progress it is told, and what asking for a stream of the partial file gives
  let lastAsk = "";
  const once = (k, o) => { const s = k + JSON.stringify(o); if (s !== lastAsk) { lastAsk = s; log(k, o); } };
  let firstProgress = false;
  wrap(DS, "fetchOriginal", (f) => (it, on) => {
    firstProgress = false;
    return f(it, (state, info) => {
      if (state === "fetching" && info?.total > 0 && !firstProgress) { firstProgress = true; log("progress", { id: it.id, done: info.done, total: info.total }); }
      else if (state !== "fetching") once("progress_state", { state });
      return on && on(state, info);
    });
  });
  wrap(DS, "streamPartial", (f) => async (it) => {
    const o = await f(it);
    once("stream_partial", { id: it.id, got: o ? "url" : "null" });
    return o;
  });
  wrap(HCrypto, "openFileReader", (f) => async function (fk, id, kind, src) {
    try {
      const r = await f.call(this, fk, id, kind, src);
      if (src.state) once("reader", { id, legacy: !!r.legacy, partial: true });
      return r;
    } catch (e) {
      if (src.state) once("reader_error", { id, msg: String(e && e.message || e).slice(0, 80).replace(/[0-9]+/g, "#"), notYet: !!e?.notYet });
      throw e;
    }
  });

  // ---- the status the page publishes (1d-syncapp.js): the viewer's progress and its early play come only from it
  wrap(window, "syncPublish", (f) => async function () {
    const t = SYNC.engine?.status().peers.reduce((n, p) => n + p.transfers.length, 0);
    once("publish", { transfers: t });
    return f.apply(this, arguments);
  });

  // ---- the end of a download: the check reads the whole file from the IndexedDB pieces, then finishPart copies them to OPFS
  wrap(window, "syncCheckSrc", (f) => async function (id, kind, src) {
    const a = performance.now();
    try { return await f.apply(this, arguments); } finally { if (kind === "original") log("checked", { id, ms: Math.round(performance.now() - a) }); }
  });

  // ---- range previews
  wrap(RANGE, "send", (f) => function (req) { log("range_ask", { id: req.id, offset: req.offset, len: req.length }); return f.call(this, req); });
  const rangeSeen = new Map();
  wrap(RANGE, "data", (f) => function (a) {
    agg.range += a.data.length;
    const k = a.id + "/" + Math.floor((a.offset - 33) / (31 * 65552));
    if (!rangeSeen.has(k)) { rangeSeen.set(k, true); log("range_first", { id: a.id, offset: a.offset }); }
    return f.call(this, a);
  });

  // ---- what the <video> asks the service worker, and when the page answers
  let reqNo = 0;
  listen(navigator.serviceWorker, "message", (e) => {
    const m = e.data || {};
    if (m.type !== "orig" || !e.ports || !e.ports[0]) return;
    const port = e.ports[0], n = ++reqNo, t0 = now();
    const s = ORIG_STREAMS.get(m.token);
    log("sw_req", { n, id: s?.rec, start: m.start, len: m.end - m.start, partial: !!s?.part });
    const post = port.postMessage.bind(port);
    port.postMessage = (msg, tr) => {
      if (msg && msg.wait) agg.swPings++;
      else log("sw_ans", { n, ok: !!msg?.ok, len: msg?.bytes?.byteLength, ms: now() - t0 });
      return post(msg, tr);
    };
  });

  // ---- the viewer's <video>: black and silent while measuring
  const style = document.createElement("style");
  style.textContent = ".viewer video, .viewer img { filter: brightness(0) !important; }";
  document.head.appendChild(style);
  undo.push(() => style.remove());
  const hush = (el) => { if (el.tagName === "VIDEO" || el.tagName === "AUDIO") { el.muted = true; el.volume = 0; } };
  const mo = new MutationObserver((list) => { for (const m of list) for (const n of m.addedNodes) if (n.nodeType === 1) { hush(n); n.querySelectorAll?.("video,audio").forEach(hush); } });
  mo.observe(document.body, { childList: true, subtree: true });
  undo.push(() => mo.disconnect());
  document.querySelectorAll("video,audio").forEach(hush);
  for (const type of ["loadstart", "loadedmetadata", "loadeddata", "canplay", "playing", "waiting", "stalled", "error", "emptied", "play"]) {
    listen(document, type, (e) => {
      const v = e.target;
      if (v.tagName !== "VIDEO") return;
      hush(v);
      if (type === "play") return;
      const b = v.buffered;
      log("video_" + type, { rs: v.readyState, ct: +v.currentTime.toFixed(2), w: v.videoWidth, dur: Math.round(v.duration || 0), buf: b.length ? +b.end(b.length - 1).toFixed(1) : 0, err: v.error?.code });
      if (type === "loadstart" && v.requestVideoFrameCallback) v.requestVideoFrameCallback(() => log("first_frame", {}));
    }, true);
  }

  // ---- long tasks, timer lag, and a line every second
  try {
    const po = new PerformanceObserver((l) => { for (const e of l.getEntries()) { agg.long += e.duration; agg.longMax = Math.max(agg.longMax, e.duration); } });
    po.observe({ type: "longtask" });
    undo.push(() => po.disconnect());
  } catch (_) { /* not there */ }
  let last = performance.now();
  every(100, () => { const n = performance.now(); agg.lag = Math.max(agg.lag, n - last - 100); last = n; });
  let slide = "";
  every(200, () => {
    const s = document.querySelector(".viewer .vstate")?.dataset.state || "";
    if (s !== slide) { slide = s; log("slide_state", { state: s }); }
  });
  let prevStats = {};
  every(1000, () => {
    const net = SYNC.net, st = SYNC.engine?.status();
    const stats = net ? { ...net.stats } : {};
    const delta = {};
    for (const k of ["rxFrames", "rxBusyMs", "retransmits", "duplicates", "acksSent", "holdAcks"]) delta[k] = Math.round((stats[k] || 0) - (prevStats[k] || 0));
    prevStats = stats;
    const peers = st ? st.peers.map((p) => ({ path: p.path, kind: p.kind, transfers: p.transfers.map((x) => ({ id: x.id, kind: x.kind, done: x.done, total: x.total, out: x.out })) })) : [];
    const queued = net ? [...net.peersMap.values()].reduce((n, p) => n + p.dq.bytes, 0) : 0;
    log("sec", { ...agg, feedMs: Math.round(agg.feedMs), feedMax: Math.round(agg.feedMax), long: Math.round(agg.long), longMax: Math.round(agg.longMax), lag: Math.round(agg.lag), queued, engineQ: SYNC.engine?.q.length, net: delta, peers, wanted: st?.wanted, visible: document.visibilityState });
    agg = fresh();
  });

  let wake = null;
  navigator.wakeLock?.request("screen").then((w) => { wake = w; }, () => {});

  window.__pt = {
    drain: () => ev.splice(0),
    now,
    undo: (f) => undo.push(f),
    remove() {
      for (const f of undo.splice(0).reverse()) { try { f(); } catch (_) { /* gone */ } }
      wake?.release().catch(() => {});
      delete window.__pt;
    },
    log,
  };
  return true;
})();
