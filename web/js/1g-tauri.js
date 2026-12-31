// ------------------------------------------------------------------ the data source on the desktop: the Tauri shell's command surface
// docs/DESKTOP_IPC.md §11: one envelope in (`invoke("gl", bytes)`), the answer
// out (an ArrayBuffer of JSON); the dispatcher's events on "gl:event", the
// shell's (drop, window state) on "gl:shell"; window operations through
// `invoke("shell", {op, args})`; previews and originals straight from
// <GL_BASE>/p/<id> and /o/<id> (http://gl.localhost on Windows, gl://localhost on macOS; ranges, `?c=` cancellation tags).
// The page never asks for key material: secrets only go in (open, create,
// join, password, lock, unlock, old_key).
//
// `makeTauriSource(transport, {phone})`: the transport is {call(envelope) → Promise<answer>,
// listen(name, fn), shell(op, args) → Promise}. In the shell it is
// `tauriTransport()`; web/tests/tauri_adapter.mjs drives the same code with a
// recorded one under Node. `phone`: the iPhone app's page (mobile-tauri/), the
// phone's screens on the same backend; what only it has is in 1f-appsource.js.

// Where the shell serves previews and originals: it hands the page its own value (`window.__GL_BASE__`: `http://gl.localhost`
// on Windows, `gl://localhost` on macOS); the Windows one is the default (Node tests, the dev page).
const GL_BASE = (typeof window !== "undefined" && window.__GL_BASE__) || "http://gl.localhost";
const B64CHARS = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/** Standard base64 of bytes (a preview sent to the shell; no btoa, so Node runs it too). */
function b64encode(u8) {
  let s = "";
  for (let i = 0; i < u8.length; i += 3) {
    const a = u8[i], b = i + 1 < u8.length ? u8[i + 1] : 0, c = i + 2 < u8.length ? u8[i + 2] : 0;
    s += B64CHARS[a >> 2] + B64CHARS[((a & 3) << 4) | (b >> 4)] +
      (i + 1 < u8.length ? B64CHARS[((b & 15) << 2) | (c >> 6)] : "=") + (i + 2 < u8.length ? B64CHARS[c & 63] : "=");
  }
  return s;
}

/** A Blob as base64, by the browser itself where it can (a frame of a 4K video is over 10 MB). */
function blobB64(blob) {
  if (typeof FileReader === "undefined") return blob.arrayBuffer().then((b) => b64encode(new Uint8Array(b)));
  return new Promise((res, rej) => {
    const r = new FileReader();
    r.onload = () => res(r.result.slice(r.result.indexOf(",") + 1));
    r.onerror = () => rej(r.error);
    r.readAsDataURL(blob);
  });
}

/** The shell's own transport (window.__TAURI__ with withGlobalTauri). */
function tauriTransport() {
  const T = window.__TAURI__, enc = new TextEncoder(), dec = new TextDecoder();
  return {
    call: async (env) => JSON.parse(dec.decode(await T.core.invoke("gl", enc.encode(JSON.stringify(env))))),
    listen: (name, fn) => T.event.listen(name, (e) => fn(e.payload)),
    shell: (op, args) => T.core.invoke("shell", { op, args: args || null }),
    /** The phone app: the next bytes of a file the page adds (`token` from `shell stage_begin`, `at`: where they start). */
    stage: (token, at, bytes) => T.core.invoke("stage", bytes, { headers: { "gl-token": token, "gl-at": String(at) } }),
  };
}

function makeTauriSource(tr, { phone = false } = {}) {
  const hub = makeHub();
  let seq = 0;
  const st = {
    status: { state: "closed" }, name: "", folders: [], counts: null, items: new Map(), replaced: new Map(), rev: 0,
    sync: null, devices: [], members: [], member: {}, info: null, settings: null, pair: null, waits: new Map(), thumbV: new Map(), playSeq: 0,
    // Data safety: the `space` answer, the `backup` answer.
    space: null, backup: null,
    // The app's own update (docs/DESKTOP_IPC.md "The app's own update"): the last status; null before the window asked.
    update: null,
    // The decrypted temp copies: {n, pending, foreign} of the last `plain_copies` event or answer.
    plain: { n: 0, pending: 0, foreign: 0 },
  };
  const NONE_HERE = new Set();
  const NO_SPACE = { full: null, read_only: false, unsaved: false, text: "" };
  /** One command; rejects with {code, message} when refused. */
  async function call(cmd, fields = {}) {
    // Commands naming an item by `id` (item, tidy, open_external …) share the field with the
    // envelope's id: the dispatcher echoes it, and nothing here reads it (one answer per invoke).
    const a = await tr.call({ v: 1, id: ++seq, cmd, ...fields });
    if (!a.ok) throw Object.assign(new Error(a.error || a.code), { code: a.code });
    return a.result;
  }
  const message = (r) => (r && r.message) || "";
  /** `videoTrack()` of an original's URL: the shell reads the file's `moov`. */
  const videoTrackOf = (id) => async () => !!(await call("video_track", { id })).video;
  /** An item as the screens use it: the shared fields with their defaults (the surface leaves empty ones out). */
  function norm(x) {
    const it = {
      id: x.id, name: x.name || "", ext: x.ext || "", mime: x.mime || "", size: x.size || 0, width: x.width || 0, height: x.height || 0,
      tags: x.tags || [], folders: x.folders || [], annotation: x.annotation || "", cite: x.cite || null, url: x.url || "", star: x.star || 0, palette: x.palette || [], palette_w: x.palette_w || [],
      added: x.added || 0, modified: x.modified || 0, taken: x.taken || 0, taken_off: x.taken_off ?? null, deleted: !!x.deleted, has_thumb: !!x.has_thumb, members: x.members || [],
      file: !!x.file, clip: x.clip || null, board: x.board || null, link: !!x.link, ch: x.ch || "", pending: !!x.pending, vault: x.vault || null, siblings: x.siblings || 0,
    };
    st.items.set(it.id, it);
    return it;
  }
  /** The screens' query in the command surface's form (listing::Query). */
  function wireQuery(q) {
    const v = q.view || "all";
    const out = { search: q.search || "", filters: {}, sort: "Added", desc: true };
    if (v.startsWith("folder:")) Object.assign(out, { view: "folder", arg: v.slice(7) });
    else if (v.startsWith("tag:")) Object.assign(out, { view: "tag", arg: v.slice(4) });
    else if (v === "random") Object.assign(out, { view: "random", arg: Math.floor((q.seed || 0) * 4294967295) });
    else out.view = v;
    // The filter popover (listing::Filters; `shapes` is the additive any-of list).
    const f = q.filters;
    if (f) {
      if ((f.tags || []).length) out.filters.tags = f.tags;
      if ((f.folders || []).length) out.filters.folders = f.folders;
      if ((f.shapes || []).length) out.filters.shapes = f.shapes;
      if (f.min_star) out.filters.min_star = f.min_star;
      if ((f.exts || []).length) out.filters.exts = f.exts;
      const color = cleanColor(f.color);
      if (color) out.filters.color = color;
      if (f.kind) out.filters.kind = f.kind;
      const date = dateBounds(f.date);
      if (date) out.filters.date = date;
    }
    out.sort = { added: "Added", name: "Name", size: "Size", star: "Star", modified: "Modified", pixels: "Pixels", taken: "Taken" }[sortField(q.sort)];
    out.desc = typeof q.desc === "boolean" ? q.desc : sortDesc(q.sort);
    return out;
  }
  // ---- keeping the snapshots: counts, devices and membership after changes (coalesced)
  const soon = (fn, ms) => { let tm = 0; return () => { if (!tm) tm = setTimeout(() => { tm = 0; fn(); }, ms); }; };
  const loadCounts = soon(async () => {
    try { st.counts = await call("counts"); st.info = await call("info"); hub.emit({ t: "counts" }); } catch (e) { if (e.code !== "no_library") console.warn(e); }
  }, 60);
  /**
   * Out of space (`space`): asked when the library opens, at every notice (the dispatcher says a
   * full drive and its end once each as a notice) and every 5 s while full, read-only or a change
   * waits; {t: "space"} when it changed.
   */
  const loadSpace = soon(async () => {
    try {
      const sp = await call("space");
      const changed = JSON.stringify(sp) !== JSON.stringify(st.space || NO_SPACE);
      st.space = sp;
      if (changed) hub.emit({ t: "space" });
    } catch (e) { if (e.code !== "no_library") console.warn(e); }
  }, 150);
  setInterval(() => { const s = st.space; if (s && (s.full || s.read_only || s.unsaved)) loadSpace(); }, 5000);
  const loadDevices = soon(async () => {
    try {
      const [devs, members, ms, bk] = await Promise.all([call("devices"), call("members"), call("member_state"), call("backup").catch(() => st.backup)]);
      st.devices = devs; st.members = members; st.backup = bk;
      const before = JSON.stringify(st.member);
      st.member = ms;
      hub.emit({ t: "sync" });
      if (JSON.stringify(ms) !== before) hub.emit({ t: "member" });
    } catch (e) { if (e.code !== "no_library") console.warn(e); }
  }, 300);
  async function loadAll() {
    clearDateHist();
    st.status = await call("status");
    if (st.status.state !== "open") return;
    const was = { ...st };
    const [folders, counts, info, sync, settings, plain] = await Promise.all([call("folders"), call("counts"), call("info"), call("sync_status").catch(() => null), call("settings"), phone ? null : call("plain_copies").catch(() => null)]);
    const got = { folders, counts, info, sync, settings, name: st.status.name || info.name };
    for (const k in got) if (st[k] === was[k]) st[k] = got[k]; // (what an event brought meanwhile is newer than the answer)
    if (plain) st.plain = { n: plain.n, pending: plain.pending, foreign: plain.foreign };
    st.space = await call("space").catch(() => null);
    loadDevices();
  }

  // ---- events from the dispatcher and the shell (`listening`: once both are heard)
  const heard = tr.listen("gl:event", (e) => {
    switch (e.ev) {
      case "library": {
        clearDateHist();
        if (e.full) st.items.clear();
        const items = (e.items || []).map(norm);
        for (const id of e.removed || []) st.items.delete(id);
        for (const [a, b] of e.replaced || []) st.replaced.set(a, b);
        if (e.folders) st.folders = e.folders;
        if (e.name) st.name = e.name;
        st.rev = e.rev;
        loadCounts();
        hub.emit({ t: "library", full: !!e.full, rev: e.rev, items, removed: e.removed || [], replaced: e.replaced || [] });
        break;
      }
      case "sync": {
        st.sync = e.status;
        // The relay turned this device away for a limit of the room (4008 / 4030): one toast per episode, with the reason.
        const cap = e.status && e.status.relay_cap;
        if (cap && cap.code !== st.capToast) hub.emit({ t: "notice", text: relayCapText(cap) });
        st.capToast = cap ? cap.code : 0;
        hub.emit({ t: "sync" });
        loadDevices();
        break;
      }
      case "notice": hub.emit({ t: "notice", text: e.text }); loadSpace(); break;
      case "progress": hub.emit({ t: "progress", text: e.text }); break;
      case "import": hub.emit({ ...e, t: "import" }); break;
      case "restore": hub.emit({ ...e, t: "restore" }); break;
      case "export": hub.emit({ ...e, t: "export" }); break;
      case "blob": st.thumbV.set(e.id, (st.thumbV.get(e.id) || 0) + 1); hub.emit({ t: "blob", id: e.id }); break;
      case "original_wait": for (const w of st.waits.get(e.id) || []) w("fetching", { text: e.text, partial: !!e.partial }); break;
      case "pair_code": if (st.pair) st.pair.onCode({ code: e.code, link: e.link, seconds: e.seconds, build_down: !!e.build_down }); break;
      case "pair_done": if (st.pair) { st.pair.onDone({ name: e.name }); st.pair = null; } loadDevices(); break;
      case "pair_failed": if (st.pair) { st.pair.onFail(new Error(e.error)); st.pair = null; } break;
      case "opened": loadAll().then(() => hub.emit({ t: "opened" }), console.warn); break;
      case "update": st.update = e.status; hub.emit({ t: "update", status: e.status }); break;
      case "plain_copies": st.plain = { n: e.n || 0, pending: e.pending || 0, foreign: e.foreign || 0 }; hub.emit({ t: "plain", ...st.plain }); break;
      case "closed": clearDateHist(); st.status = { state: "closed" }; st.items.clear(); st.space = st.backup = null; hub.emit({ t: "closed" }); break;
      default: break;
    }
  });
  const listening = Promise.all([heard, tr.listen("gl:shell", (e) => hub.emit({ t: "shell", ...e }))]);

  const peersOf = (s) => {
    if (!s) return [];
    return (s.peers || []).map((p) => ({
      peer: p.device, device: p.device, name: p.name, kind: p.kind, role: p.role, path: p.direct ? "direct" : "relay", sync: p.sync,
      transfers: (s.transfers || []).filter((x) => x.device === p.device).map((x) => ({ id: x.id, name: x.name, kind: x.original ? "original" : "thumb", out: x.out, done: x.done, total: x.total })),
    }));
  };
  const follow = (id) => { for (let i = 0; i < 20 && st.replaced.has(id); i++) id = st.replaced.get(id); return id; };

  const src = {
    kind: "tauri",
    caps: { desktop: true, archive: true, share: false, install: false, logout: false, pickFiles: true, dragOut: true, openExternal: true, plainCopies: true, export: true, settings: true, demo: true, multiTab: false, eagle: true, backup: true, transfer: true },
    on: hub.on,
    /** Resolves when the events are heard: what is asked for only then misses none. */
    listening: () => listening,
    call, wireQuery,
    // ---- lifecycle (owned dispatcher: the shell may already be opening the last library)
    status: async () => (st.status = await call("status")),
    loadAll,
    openLib: async ({ dir, password }) => { await call("open", { dir: dir || undefined, password: password || "" }); await loadAll(); },
    createLib: async ({ dir, name, password }) => { await call("create", { dir, name, password }); await loadAll(); },
    joinLib: async ({ dir, code, password, relay }) => { await call("join", { dir, code, password, relay: relay || undefined }); await loadAll(); },
    /** Free bytes on the volume holding `dir` (a folder the person chose; need not exist yet), or null when unknown. No library needs to be open. */
    diskFree: async (dir) => { const r = await call("disk_free", { dir }); return typeof r.free === "number" ? r.free : null; },
    /** The demo library (`demo`: made in a temporary folder, deleted when closed). */
    openDemo: async () => { await call("demo"); await loadAll(); },
    isDemo: () => !!st.status.demo,
    /** `forget`: also stop opening automatically on this Windows account (the remembered key goes, the setting goes off). */
    closeLib: (forget) => call("close", forget ? { forget: true } : undefined),
    quit: () => call("quit"),
    settings: async () => (st.settings = await call("settings")),
    setSettings: async (patch) => (st.settings = await call("set_settings", patch)),
    // ---- snapshots
    ready: () => st.status.state === "open",
    name: () => st.name,
    folders: () => st.folders,
    counts: () => st.counts || { all: 0, uncat: 0, untagged: 0, trash: 0, tags: [], exts: [], folders: {} },
    get: (id) => st.items.get(id),
    item: async (id) => { try { return norm(await call("item", { id })); } catch (_) { return null; } },
    follow,
    oldKeys: () => ((st.info && st.info.needs_key) || []).map((o) => ({ kid: o.kid, folder: o.folder, name: o.folder_name || t("삭제된 폴더"), items: o.items })),
    openVaults: () => st.folders.filter((f) => f.locked && f.open).length,
    hidden: () => (st.info && st.info.hidden) || 0,
    broken: () => (st.info && st.info.broken) || 0,
    list: async (q, offset = 0, limit = 1000) => {
      const r = await call("list", { query: wireQuery(q), offset, limit: Math.min(limit, 1000) });
      return { rev: r.rev, total: r.total, offset: r.offset, items: r.items.map(norm) };
    },
    /** The raw date histogram (`date_hist`): {rev, min, max, none, counts}; counts null without bounds. */
    date_hist: (q, by, bounds) => {
      const qq = q && q.filters ? { ...q, filters: { ...q.filters, date: null } } : q;
      return call("date_hist", { query: wireQuery(qq), by, ...(bounds ? { bounds } : {}) });
    },
    /** The calendar's whole-period histogram (see dateHistOf): {from, to, days, none}. */
    dateHist: (q, by) => dateHistOf(src, q, by, st.rev),
    thumb: (it, tag) => {
      if (!it.has_thumb) return null;
      const v = st.thumbV.get(it.id);
      return `${GL_BASE}/p/${encodeURIComponent(it.id)}?c=${encodeURIComponent(tag || "")}${v ? "&v=" + v : ""}${it.ch ? "&h=" + encodeURIComponent(it.ch) : ""}`;
    },
    cancelThumbs: (tags) => { tr.shell("cancel", { tags }).catch(() => {}); },
    /** The original streamed by the shell (ranges for video); NotHere when it is not on this computer. */
    async original(it) {
      if (it.pending) throw new Error(t("지금은 주소만 저장했습니다. 그림은 나중에 받아 옵니다"));
      const d = await call("item", { id: it.id });
      if (!d.original_here) throw Object.assign(new Error(t("이 파일은 아직 이 기기에 없습니다")), { code: "NotHere" });
      return { url: `${GL_BASE}/o/${encodeURIComponent(it.id)}`, done() {}, videoTrack: videoTrackOf(it.id) };
    },
    /**
     * A video's original still arriving, streamed by the shell from the front received (a ranged `/o/<id>`
     * that waits for what is not here). `done()` cancels a request the shell
     * still holds. Asked once `fetchOriginal` said `partial`; no check here.
     */
    async streamPartial(it) {
      if (it.pending || !/^(video|audio)\//.test(it.mime || "")) return null;
      const tag = "o" + it.id + "." + (++st.playSeq);
      return { url: `${GL_BASE}/o/${encodeURIComponent(it.id)}?c=${encodeURIComponent(tag)}`, partial: true, done() { tr.shell("cancel", { tags: [tag] }).catch(() => {}); }, videoTrack: videoTrackOf(it.id) };
    },
    /** The same, or null when the original is not on this computer (a preview made from it is skipped). */
    async streamOriginal(it) {
      if (it.pending) return null;
      try { return await src.original(it); } catch (_) { return null; }
    },
    /** A picture's or PDF's original from the shell when it is on this computer, else null (nothing is fetched from a peer). */
    async heldPicture(it) {
      if (it.pending || !((it.mime || "").startsWith("image/") || isPdf(it))) return null;
      try {
        const o = await src.original(it);
        const r = await fetch(o.url, { credentials: "omit" });
        return r.ok ? await r.blob() : null;
      } catch (_) { return null; }
    },
    /** A preview made here for an item that has none (a video's frame, a picture its decoder does not read): the shell seals and commits it. */
    async setPreview(it, prev) {
      const data = b64encode(new Uint8Array(await prev.thumb.arrayBuffer()));
      const r = await call("set_preview", { id: it.id, width: prev.width, height: prev.height, palette: prev.palette || [], palette_w: prev.palette_w || [], data });
      return !!(r && r.ok);
    },
    /** A clip of the video `srcId`: the shell seals the frame and writes the record. {id, existed, item}. */
    async addClip(srcId, a, b, prev) {
      const args = { src: srcId, a, b };
      if (prev) args.preview = { width: prev.width, height: prev.height, palette: prev.palette || [], palette_w: prev.palette_w || [], data: b64encode(new Uint8Array(await prev.thumb.arrayBuffer())) };
      const r = await call("add_clip", args);
      let item = null;
      try { item = norm(await call("item", { id: r.id })); } catch (_) { item = st.items.get(r.id) || null; }
      return { id: r.id, existed: !!r.existed, item };
    },
    /** A frame of the video `srcId` (a PNG Blob) as a picture of its own: the shell seals it. {id, existed, item}. */
    async addFrame(srcId, name, blob) {
      if (phone && src.isDemo()) demoNoteAdded();
      const r = await call("add_frame", { src: srcId, name, data: await blobB64(blob) });
      let item = null;
      try { item = norm(await call("item", { id: r.id })); } catch (_) { item = st.items.get(r.id) || null; }
      return { id: r.id, existed: !!r.existed, item };
    },
    /** The entry a clip was made from: the one named by its `src` (any record of its entry), or null when it is gone. */
    async originalOf(it) {
      const c = it && it.clip;
      if (!c) return null;
      const known = st.items.get(follow(c.src));
      if (known && !known.clip) return known;
      // Not in the list the page holds (another view, a merged entry's other record) or merged elsewhere: the core finds it by the id, then by the content hash.
      try { const d = await call("original_of", { id: it.id }); return d && !d.clip ? norm(d) : null; } catch (_) { return null; }
    },
    boardsUsing: async (ids, trash) => (await call("boards_using", { ids, trash: !!trash })).count,
    /** A mood board: the dispatcher's board commands, DESKTOP_IPC.md. */
    boardGet: (id) => call("board_get", { id }),
    boardNew: async (name, folder, items = []) => (await call("board_new", { name, folder: folder || undefined, items })).id,
    boardEdit: (id, put = {}, del = []) => call("board_edit", { id, put, del }),
    /** The board's card picture kept by the shell for this computer (sealed, `boards/` in the library folder). */
    async boardThumbGet(id, refs) {
      const r = await call("board_thumb", { id, refs });
      return r && r.data ? Uint8Array.from(atob(r.data), (c) => c.charCodeAt(0)) : null;
    },
    boardThumbPut: async (id, refs, bytes) => !!(await call("board_thumb_put", { id, refs, data: b64encode(bytes) })).ok,
    /** The clips that lose their original when `ids` (null: the whole trash) are deleted for good: their ids. */
    async clipsOf(ids) {
      const r = await call("clips_of", ids ? { ids } : { trash: true });
      return (r && r.ids) || [];
    },
    fetchOriginal(it, on) {
      const ws = st.waits.get(it.id) || [];
      ws.push(on);
      st.waits.set(it.id, ws);
      const p = call("fetch_original", { id: it.id }).catch((e) => { if (e.code === "direct_only") on("direct", {}); else on("offline", { text: e.message }); throw e; })
        .finally(() => { const l = (st.waits.get(it.id) || []).filter((x) => x !== on); if (l.length) st.waits.set(it.id, l); else st.waits.delete(it.id); });
      p.cancel = () => {};
      return p;
    },
    /**
     * The viewer shows the original of `id` (a video) now, or nothing that needs one (null): the sync engine serves it
     * first and keeps the other originals coming in the background. The same id as
     * `fetchOriginal` (the shell maps a merged entry to the record it asks for). Best effort: no answer is awaited.
     */
    focusOriginal(id) { call("focus_original", { id: id || null }).catch(() => {}); },
    anyPeer: () => !!(st.sync && (st.sync.peers || []).some((p) => p.sync !== "hello")),
    whereText: () => t("이 파일은 아직 이 기기에 없습니다"),
    async originalState(it) {
      if (it.pending) return t("주소만 저장됨");
      if (it.ext === "url") return t("주소");
      const d = await call("item", { id: it.id });
      if (d.original_here) return t("이 기기에 있음"); // never "only here" on the desktop: that warning is the web app's
      const peers = peersOf(st.sync).filter((p) => p.sync !== "hello" && p.role === "archive");
      if (peers.length) return t("{0}에 있음 · 연결됨", peers.map((p) => src.peerName(p)).join(", "));
      return t("이 파일은 아직 이 기기에 없습니다");
    },
    /**
     * The originals this device does not hold yet (sync status): {count, bytes (the records' plain sizes),
     * partial (of those bytes, already here in downloads under way), locked (at most that many more, in records
     * not readable here: no sizes), lockedReceiving (one of those is arriving)}.
     */
    originalsMissing: () => { const m = (st.sync && st.sync.originals_missing) || {}; return { count: m.count || 0, bytes: m.bytes || 0, partial: m.partial || 0, locked: m.locked || 0, lockedReceiving: !!m.locked_receiving }; },
    pendingState: () => "",
    /** The entries whose original is only on this device: none, this is an archive. */
    onlyHere: () => NONE_HERE,
    localOnly: () => ({ pictures: 0, edits: 0, addresses: 0, writes: 0, total: (st.sync && st.sync.local_only) || 0, blocked: { n: 0, bytes: 0 } }), // an archive: nothing waits for a direct path
    info: () => (st.info ? { device: st.info.device, dir: st.info.dir } : null),
    // ---- sync, devices, membership
    sync() {
      const s = st.sync;
      const view = s ? { relay: !!s.relay, relayUp: !!s.running, peers: peersOf(s), diverged: !!s.diverged } : null;
      const o = syncSummary(view, false);
      return { ...o, remote: false, relayCap: (s && s.relay_cap) || null, relayResting: !!(s && s.relay_resting), peers: view ? view.peers : [], wanted: (s && s.wanted) || 0, parked: (s && s.parked) || 0, error: (s && s.error) || "", diverged: o.s === "err" };
    },
    peerName: (p) => p.name || deviceKindLabel(p.kind),
    me() {
      const d = src.devices().find((x) => x.this) || {};
      return { device: (st.info && st.info.device) || d.id || "", name: d.name || "", role: d.role || (st.sync && st.sync.role) || "archive", canArchive: true };
    },
    devices() {
      const ids = new Set(st.members.map((m) => m.id));
      const removing = !!src.member().state;
      const peers = peersOf(st.sync);
      const records = st.devices.map((d) => ({
        id: d.id, name: d.name || "", kind: d.kind, role: d.role, created: d.created || 0,
        temp: d.temp || 0,
        member: d.member || null,
        by: d.introduced_by && (d.this || st.members.some((m) => m.id === d.member)) ? d.introduced_by : "",
      }));
      const links = new Map();
      for (const d of st.devices) links.set(d.id, { connected: !!d.connected, path: d.direct ? "direct" : "relay", sync: d.sync || "", transfers: [] });
      for (const p of peers) {
        const l = links.get(p.device) || { connected: true, path: p.path, sync: p.sync, transfers: [] };
        links.set(p.device, { ...l, connected: true, path: p.path, sync: p.sync, transfers: p.transfers });
      }
      const mine = st.members.find((m) => m.this);
      const myMember = (mine && mine.id) || (st.member && st.member.me) || null;
      const meRow = st.devices.find((x) => x.this) || {};
      return deviceListView({
        records, peers, links, fallbackName: deviceKindLabel,
        memberIds: ids.size ? ids : null,
        removedIds: new Set(st.devices.filter((d) => d.removed && d.member).map((d) => d.member)),
        removing,
        me: {
          id: (st.info && st.info.device) || meRow.id || "",
          member: myMember,
          kind: phone ? "ios" : "desktop",
          role: meRow.role || (st.sync && st.sync.role) || "archive",
          name: meRow.name || "",
        },
      });
    },
    member() {
      const m = st.member || {}, s = st.sync || {};
      // removed_by: the names of the devices that disconnected this one, joined (sync status);
      // rekeying: [dots of the base received, of all] while following a rekey.
      const rb = m.removed_by || s.removed_by;
      const by = typeof rb === "string" ? (rb ? [rb] : []) : Array.isArray(rb) ? rb.map((x) => src.memberName(x)) : [];
      const rk = m.rekeying || s.rekeying;
      const state = by.length ? "removed" : m.following || rk ? "following" : m.waiting || s.waiting ? "waiting" : "";
      const progress = Array.isArray(rk) && rk[1] ? Math.floor((100 * rk[0]) / rk[1]) : null;
      // Not (yet) a member: a PC restored from a backup has a new identity until a member
      // admits it with "다시 연결".
      // (Restored at a later key epoch it knows no member list at all yet: `members` is empty.)
      const outsider = !state && !!m.me && !st.members.some((x) => x.id === m.me);
      // Contested epochs: the peers events carry them as they change.
      // Waiting because this device's branch lost and the winner does not know it.
      const lostBranch = state === "waiting" && !!(s.lost_branch || m.lost_branch);
      // Waiting as a device the others do not know: a restored backup after a disconnect.
      const unknown = state === "waiting" && !!(s.unknown || m.unknown);
      // `byIds`: the members behind `by` (member_state's `removed_by_ids`).
      const byIds = state === "removed" && Array.isArray(m.removed_by_ids) ? m.removed_by_ids : [];
      return { state, by, byIds, progress, after: !!st.after, outsider, lostBranch, unknown, contested: s.contested || m.contested || [] };
    },
    memberName(m) { const r = st.members.find((x) => x.id === m); return r && r.name ? r.name : t("다른 기기"); },
    clearAfter() { st.after = false; },
    // ---- writing (element operations; the dispatcher commits each call once)
    edit: (ids, e) => call("edit", { ids, edit: e }),
    deleteForever: (ids) => call("batch", { req: { ids, action: "delete" } }),
    emptyTrash: () => call("empty_trash"),
    tidy: async (id) => { const r = await call("tidy", { id }); const it = st.items.get(id); return it ? Math.max(1, it.members.length - 1) : message(r); },
    createFolder: async (name, parent) => { const id = await call("folder", { name: name.trim(), parent: parent || undefined }); return { id, name: name.trim(), parent: parent || null }; },
    updateFolder: (id, change) => call("update_folder", { id, req: change }),
    deleteFolder: (id) => call("delete_folder", { id }),
    lockFolder: (id, pw) => call("lock", { folder: id, pw }),
    /** The folders are read again before it answers: an add that waited for the password finds the folder open. */
    unlockFolder: async (id, pw) => {
      try { await call("unlock", { folder: id, pw }); } catch (e) { if (e.code === "wrong_password") return false; throw e; }
      st.folders = await call("folders");
      return true;
    },
    /** `{message, plain_left, plain_foreign}`: `plain_left` = decrypted copies of its pictures another app still has open. */
    relockFolder: (id) => call("relock", { folder: id }),
    relockAll: async () => { let left = 0; for (const f of st.folders.filter((x) => x.locked && x.open)) left += ((await call("relock", { folder: f.id })) || {}).plain_left || 0; return { plain_left: left }; },
    removeLock: (id) => call("remove_lock", { folder: id }),
    oldKey: (kid, pw) => call("old_key", { kid, pw }).then(() => true, (e) => { if (e.code === "wrong_password" || e.code === "failed") return false; throw e; }),
    renameLibrary: (name) => call("rename_library", { name }),
    changePassword: (o, n) => call("password", { old: o, new: n }),
    renameDevice: async (name) => { await call("rename_device", { name }); loadDevices(); },
    compareAgain: () => call("compare_again"),
    reload: () => call("refresh"),
    pairNeeds: () => call("pair_needs"),
    async pairOffer(h) {
      st.pair = h;
      try { await call("pair_offer", { password: h.password || undefined, restored: !!h.restored }); } catch (e) { st.pair = null; throw e; }
      return { cancel: () => { if (st.pair === h) st.pair = null; return call("pair_cancel").catch(() => {}); } };
    },
    removalTargets: (member, cascade) => call("removal_targets", { member, cascade }),
    async disconnect(targets) {
      st.after = true;
      // Exactly what the confirmation named, with one rekey (several devices at once too).
      await call("disconnect_members", { members: targets });
      loadDevices();
    },
    keepBranch: async () => { await call("keep_branch"); loadDevices(); },
    answerContest: async (at, doc) => { await call("contest_answer", { at, doc }); loadDevices(); },
    repair: async (code) => { await call("repair", { code }); loadDevices(); },
    wipe: () => call("wipe"),
    // ---- "erase Gleanash from this PC": the screen's facts, then the erase (the program ends after the answer)
    eraseInfo: () => call("erase_info"),
    erase: ({ library, exe }) => call("erase", { library: !!library, exe: !!exe }),
    // ---- adding and files out (paths the person chose: drops and dialogs)
    upload: (paths, folder) => call("upload", { paths, folder: folder || undefined }).then(message),
    addAddress: (url, meta = {}) => call("address", { url, folder: (meta.folders || [])[0] }),
    importUrl: (url, folder) => call("import_url", { url, folder: folder || undefined }).then(message),
    paste: (folder) => call("paste", { folder: folder || undefined }).then(message),
    /** The same two, also saying which entries the files became (a mood board puts them on itself): {message, ids}. */
    uploadAdded: (paths, folder) => call("upload", { paths, folder: folder || undefined }).then((r) => ({ message: message(r), ids: (r && r.ids) || [] })),
    pasteAdded: (folder) => call("paste", { folder: folder || undefined }).then((r) => ({ message: message(r), ids: (r && r.ids) || [] })),
    /**
     * A browser's picture dropped on the window (`{kind: "drop", web: {token, …}}`, docs/DESKTOP_IPC.md §11.5): the shell
     * holds its bytes under `token` for 60 s, once. It adds them at once (the original is looked for afterwards) and says
     * which entries they became, like `uploadAdded`: {message, ids}. A refusal rejects with {code, message}. Waits for the
     * network when only an address came.
     */
    webDrop: async (token, folder) => {
      const a = await tr.shell("web_drop", { token, folder: folder || undefined }); // (an envelope, like a `gl` call's)
      if (!a || !a.ok) throw Object.assign(new Error((a && (a.error || a.code)) || "web_drop"), { code: a && a.code });
      return { message: message(a.result), ids: (a.result && a.result.ids) || [] };
    },
    copy: (ids) => call("copy", { ids }).then(message),
    exportTo: (ids, dir) => call("export", { ids, dir }).then(message),
    openExternal: (id) => call("open_external", { id }).then(message),
    /** A web address in the default browser (the window itself never follows links). */
    openUrl: (url) => call("open_url", { url }).then(() => ""),
    refindState: () => (typeof navigator !== "undefined" && navigator.onLine === false ? { ok: false, why: t("오프라인") } : { ok: true, why: "" }),
    refindPdf: (it) => call("refind_pdf", { id: it.id }).then(message),
    // ---- importing an Eagle library: a folder the person picked
    eagleProbe: (path) => call("eagle_probe", { path }),
    eagleImport: (path, opts = {}) => call("eagle_import", { path, ...opts }),
    eagleCancel: () => call("eagle_cancel"),
    // ---- other formats: the whole library out; a media folder or an archive in
    exportProbe: (opts) => call("export_probe", opts),
    exportLibrary: (format, dir, opts = {}) => call("export_library", { format, dir, ...opts }),
    folderProbe: (path) => call("folder_probe", { path }),
    folderImport: (path, opts = {}) => call("folder_import", { path, ...opts }),
    archiveHead: (path) => call("archive_head", { path }),
    archiveProbe: (path, password) => call("archive_probe", { path, password }),
    archiveImport: (path, password, opts = {}) => call("archive_import", { path, password, ...opts }),
    /** Write an archive into a new folder (then openLib with the password); no library needs to be open. */
    archiveOpen: (path, password, dir, newPassword) => call("archive_open", { path, password, dir, new_password: newPassword }),
    /** Stop the running import or export (any kind). */
    importCancel: () => call("import_cancel"),
    // ---- data safety (the dispatcher's commands, DESKTOP_IPC.md §5)
    /** Out of space: {full: {drive, what, need, free} | null, read_only, unsaved, text} (the last answer). */
    space: () => st.space || NO_SPACE,
    recentlyDeleted: () => call("recently_deleted"),
    restoreDeleted: (ids) => call("restore_deleted", { ids }),
    forgetDeleted: (ids) => call("forget_deleted", { ids }),
    /** Archives this cache has not connected to for 7 days or more: [{name, days}]. */
    unseenArchives: () => ((st.backup && st.backup.archives_unseen) || []),
    /** Devices with the archive role: [{id, name, kind}]. */
    archives: () => st.devices.filter((d) => d.role === "archive").map((d) => ({ id: d.id, name: d.name || deviceKindLabel(d.kind), kind: d.kind })),
    /** The backup settings and last result as last asked (null before); `backup()` asks again. */
    backupState: () => st.backup,
    backup: async () => { st.backup = await call("backup"); return st.backup; },
    /** `password` (optional): the scrapbook password, to put the backup key under it; not kept. */
    setBackup: async (dest, every, password) => { const r = await call("set_backup", password ? { dest, every, password } : { dest, every }); loadDevices(); return r; },
    backupNow: async (password) => { const r = await call("backup_now", password ? { password } : {}); loadDevices(); return r; },
    /** The dated copies of the backup folder, newest first: [{day, docs, pinned, until, at}]. */
    backupGenerations: () => call("backup_generations"),
    backupPin: (day, pinned) => call("backup_pin", { day, pinned }),
    /** What a backup folder holds, with no library open: {lib, name, gens: [{day, docs, ...}], legacy, opened, probe}. */
    backupProbe: (backup, password) => call("backup_probe", { backup, password }),
    /** "이 날짜로 되돌리기": the preview {revert, revive, newer_kept, originals_missing, locked_skipped, unreadable, blocked?}, the job, and the originals alone. */
    restorePlan: (day, password) => call("restore_plan", password ? { day, password } : { day }),
    restoreTo: (day, password) => call("restore_to", password ? { day, password } : { day }),
    fillOriginals: (password) => call("fill_originals", password ? { password } : {}),
    missingOriginals: () => call("missing_originals"),
    /** A new library in the empty folder `dir` made from a backup (of either format; `day`: its generation, the newest by
     *  default); `password` opens the backup, `newPassword` (default: the same) is the new library's. It is open when this answers;
     *  no library needs to be open. */
    newLibraryFromBackup: async ({ backup, dir, password, day, newPassword }) => { const r = await call("new_library_from_backup", { backup, dir, password, day: day || undefined, new_password: newPassword || undefined }); await loadAll(); return r; },
    /** The open library carried into a new library in the empty folder `dir` (the old one is closed, left as it is); the new
     *  library's password is asked for (`newPassword`). */
    moveToNewLibrary: async ({ dir, newPassword }) => { const r = await call("move_to_new_library", { dir, new_password: newPassword }); await loadAll(); return r; },
    /** What moveToNewLibrary would carry: {items, folders, originals, originals_here, originals_missing (only other devices hold them), ...}. */
    moveToNewLibraryProbe: () => call("move_to_new_library_probe"),
    save: (it) => src.openExternal(it.id),
    share: () => Promise.resolve(),
    // ---- the app's own update (docs/DESKTOP_UPDATE.md §4); `update` events carry every change of the status
    update: {
      /** The last status as known (null before `load`). */
      status: () => st.update,
      /** Ask once when the window opens; events keep it current after that. */
      load: async () => { st.update = await call("update_status"); hub.emit({ t: "update", status: st.update }); return st.update; },
      check: async () => { st.update = await call("update_check"); hub.emit({ t: "update", status: st.update }); return st.update; },
      setAuto: async (auto) => { st.update = await call("update_set_auto", { auto: !!auto }); hub.emit({ t: "update", status: st.update }); return st.update; },
      /** "Update now" (`force`: cancel the import or export that makes it wait). Rejects with code `not_ready` when nothing waits. */
      apply: async (force) => { st.update = await call("update_apply", force ? { force: true } : {}); hub.emit({ t: "update", status: st.update }); return st.update; },
      /** The `updated` / `rolled_back` notice was shown. */
      ack: async () => { st.update = await call("update_ack"); hub.emit({ t: "update", status: st.update }); return st.update; },
    },
    // ---- the shell (window, dialogs, drag out)
    shell: (op, args) => tr.shell(op, args),
    pickFolder: async (title) => ((await tr.shell("pick_folder", { title })) || [])[0] || "",
    /** `filter`: {name, exts: ["gleanash"]} (optional). */
    pickFiles: async (title, filter) => (await tr.shell("pick_files", { title, filter })) || [],
    // ---- the decrypted temp copies: never a path, only ids
    /** {n, pending, foreign} as last told. */
    plainState: () => st.plain,
    /** {now, idle_ms, n, pending, foreign, copies: [{id, item, name, purpose, created, used, expires, size, pending, foreign, locked}]}. */
    plainCopies: () => call("plain_copies"),
    /** Remove every copy now: {deleted, left, foreign}. */
    plainClear: () => call("plain_copies_clear"),
    /** A file another app saved there: `action` add | export (`dir`: a folder the person picked) | discard. Resolves to a message. */
    plainKeep: (id, action, dir) => call("plain_copy_keep", { id, action, ...(dir ? { dir } : {}) }).then(message),
    prepareDrag: (ids) => tr.shell("prepare_drag", { ids }).catch(() => 0),
    dragOut: (ids) => tr.shell("drag_out", { ids }),
    // The shell watches the real pointer of a drag inside the window and starts the system drag when it leaves;
    // `now`: start it now. What happens comes as gl:shell {kind: "drag_out"} (docs/DESKTOP_IPC.md §11.5).
    dragWatch: (ids, now) => tr.shell("drag_watch", { ids, now: !!now }).catch(() => null),
    dragTrace: (line) => tr.shell("drag_trace", { line }).catch(() => null),
  };
  return phone ? Object.assign(src, phoneAppSource({ src, st, call, tr, norm, loadDevices })) : src;
}

const HTauriSource = typeof window !== "undefined" && window.__TAURI__ ? makeTauriSource(tauriTransport(), { phone: GL_PLATFORM === "ios" }) : null;
DS = HTauriSource || HWasmSource;
