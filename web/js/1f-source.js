// ------------------------------------------------------------------ the data source (docs/ARCHITECTURE.md §7)
// The one place the screens get data from and perform actions. Two
// implementations with the same surface (and 1f-appsource.js, what the iPhone app lays over the second):
//   HWasmSource  (this file): the phone / PWA — the library in this page
//                (1b-session.js on core.wasm, HStore, HNet, 1d/1e sync and membership)
//   HTauriSource (1g-tauri.js): the desktop shell — the native session behind
//                the command surface (docs/DESKTOP_IPC.md), media from http://gl.localhost
// `DS` is the one in use (chosen in 1g-tauri.js). The screens (2-…, 3-…, 4-…,
// 5*-…, 6-…, 7-desktop.js) read only through DS and listen to its events.
//
// Items are plain objects with the fields of the shared `Item` (shared/src/lib.rs):
//   {id, name, ext, mime, size, width, height, tags, folders, annotation, url,
//    star, palette, palette_w, added, modified, taken, taken_off, deleted, has_thumb, members}
// plus `file` (it has files), `pending` (address-only, not downloaded),
// `vault` (the locked folder it is in), `siblings` (concurrent versions).
// The phone's objects carry more (the file key, the hash: its own crypto runs
// in this page); screens never use those fields. The desktop's carry no key.
//
// Surface (both implementations):
//   kind, caps                       "wasm" | "tauri"; what this platform offers (below)
//   on(fn) -> off                    events: {t: "library", full, rev, items, removed, replaced}
//                                    {t: "sync"} {t: "member"} {t: "notice", text} {t: "progress", text}
//                                    {t: "blob", id} {t: "opened"} {t: "closed"}
//   ready()                          a library is open and loaded
//   name() folders() counts() get(id) follow(id) oldKeys() openVaults()
//   sync() devices() member() me()   synchronous snapshots of the last known state
//   list(query, offset, limit)       a page {rev, total, offset, items} (a value or a promise)
//   date_hist(query, by, bounds?)    raw date histogram {rev, min, max, none, counts} (listing::date_hist):
//                                    items of query without its date filter, zero stamps left out:
//                                    none = how many are stamped 0, bounds: ascending ms edges ->
//                                    counts per [bounds[i], bounds[i+1]) (null without bounds);
//                                    a value or a promise
//   dateHist(query, by)              the calendar's whole-period histogram (2/2 uses it):
//                                    promise of {from: "YYYY-MM-DD", to: "YYYY-MM-DD", days: [n, ...], none}
//                                    days from..to inclusive (UTC days for `taken`, local for the rest),
//                                    days[i] on day (from + i days), none = items stamped 0 (no date);
//                                    empty {from: "", to: "", days: [], none}; cached by (query without date, rev, by)
//   thumb(it, tag)                   preview URL (string, promise, or null); cancelThumbs(tags)
//   streamOriginal(it)               promise of {url, done} for a held original played
//                                    without decrypting it whole (a video), or null
//                                    (not here, or no ranged stream)
//   streamPartial(it)                promise of {url, done} for a video's original still arriving, played
//                                    from the front received (the viewer asks once fetchOriginal's `on`
//                                    says it can: {total} > 0 on the web, {partial} on the desktop), or null
//   heldPicture(it)                  promise of a picture's (or PDF's) original (a Blob) when it is on this device, else null
//                                    (never fetched from a peer: the page makes the preview the desktop could not)
//   setPreview(it, {width, height, palette, palette_w, thumb})
//                                    store a preview made here for an item that has
//                                    none (a video's frame, a picture only the browser decodes); promise of true when written
//   addClip(srcId, a, b, prev)       a clip of a video: the span a-b (ms of the original's timeline) with its
//                                    first frame {thumb, width, height, palette, palette_w} or null; promise of {id, existed, item}
//   addFrame(srcId, name, blob)      a frame of a video as a picture of its own (a PNG Blob), in the video's folders and with its tags;
//                                    promise of {id, existed, item}
//   clipsOf(ids|null)                the ids of the clips that lose their original when `ids` (null: the whole trash) are deleted for good (a value or a promise)
//   originalOf(clip)                 the entry a clip was made from (a value or a promise), or null when it is gone
//   boardsUsing(ids, trash)          how many boards lose a picture when `ids` (with `trash`, also the whole trash) are deleted for good (a promise)
//   boardGet(id)                     a mood board's {id, elements, refs, hidden?, used, board}
//   boardNew(name, folder, items)    a new board with the entries on it: its id
//   boardEdit(id, put, del)          elements put (whole) and removed, one commit: {changed}
//   boardThumbGet(id, refs)          the card picture this device drew for a board from the entries `refs` (8c-board-thumb.js):
//   boardThumbPut(id, refs, bytes)   promise of the bytes (a Uint8Array) or null / of true when kept. This device only, sealed
//   item(id)                         the entry `id` also when no list holds it (a value or a promise), or null
//   original(it)                     promise {url, done()}; rejects with code "NotHere" when not here
//                                    (a video's also has videoTrack(), here and from streamPartial: promise of "the file
//                                    has a video track", MP4 / QuickTime only; asked once the player has the metadata)
//   fetchOriginal(it, on)            bring the original here; on("fetching"|"direct"|"offline"|"nospace", info); .cancel() (the engine decides the path)
//   originalState(it)                promise of the inspector's one line ("이 기기에 있음" …)
//   pendingState(id) localOnly() info()
//   onlyHere()                       the entries whose original is only on this device (a Set of ids; empty on an archive)
//   edit(ids, e)                     element operations: {name, star, annotation, url, add_tags, remove_tags,
//                                    add_folders, remove_folders, move_folder, trash} (the desktop's ItemEdit)
//   deleteForever(ids) emptyTrash() tidy(id)
//   createFolder(name, parent) updateFolder(id, {name, parent, color}) deleteFolder(id)
//   lockFolder(id, pw) unlockFolder(id, pw)->bool relockFolder(id) relockAll() removeLock(id) oldKey(kid, pw)->bool
//   renameLibrary(name) changePassword(old, new) renameDevice(name) compareAgain()
//   pairNeeds() -> {password, restored}: what a code asks first (the library password after a 연결 끊기) and offers (a restored PC)
//   pairOffer({onCode, onDone, onFail, password, restored}) -> promise {cancel}
//   removalTargets(member, cascade) memberName(member) disconnect(members) keepBranch() repair(code) wipe()
//   member().contested               contested epochs: {at, sides: [{doc, member, name, open, this}], on,
//                                    answered}; answerContest(at.id || "", doc) picks a side
//   save(it) copy(ids) share(it)     files out
//   member().outsider                not a member yet (a PC restored from a backup; the phone: always false)
//   member().lostBranch              waiting because this device's branch lost and the winner does not know it
//   member().unknown                 waiting as a device the others do not know (a restored backup): re-pair with a code
//   member().byIds                   removed: the member ids behind `by` (a 연결 끊기 back is offered after "not me")
//   devices()[].behind               a current member with no record of this device's key epoch: not followed yet
// Data safety (both implementations):
//   space()                          {full, read_only, unsaved, text}: out of space (event {t: "space"} on the desktop)
//   storageUsage() cachedOriginals() clearCachedOriginals()   the phone only (5g-safety.js): bytes held {thumb, original, onlyHere, quota, used};
//                                    the originals that may be dropped now {count, bytes}; drop them
//   recentlyDeleted()                promise of rows {id, kind: "item"|"folder", name, locked, at, days_left}
//   restoreDeleted(ids) forgetDeleted(ids)   "되살리기" (promise of the ids brought back) / "지금 지우기"
//   archives()                       [{id, name, kind}] devices with the archive role
//   unseenArchives()                 [{name, days}] archives this cache has not connected to for 7 days or more
// The desktop only (caps.backup): backupState() backup() setBackup(dest, every) backupNow()
//   missingOriginals() newLibraryFromBackup({backup, dir, password, day?, newPassword?}) moveToNewLibrary({dir, newPassword}) moveToNewLibraryProbe()
//   (the dispatcher's backup commands, DESKTOP_IPC.md §5).
// Queries: {view: "all"|"uncat"|"untagged"|"recent"|"random"|"tags"|"trash"|"onlyhere"|"folder:<id>"|"tag:<t>" ("onlyhere": the phone only),
//           search, filters: {tags, folders, shapes, min_star, exts, kind: ""|"image"|"video"|"audio"|"link"|"board",
//           color: {h, s, v, dh, ds, dv}|null, date: {by: "added"|"modified"|"taken", from: "YYYY-MM-DD"|"", to: "YYYY-MM-DD"|""}|null},
//           sort: "added"|"name"|"size"|"star"|"modified"|"pixels"|"taken", desc: bool (when left out: the field's own default;
//           the former "old" is "added" ascending), seed}
let DS = null;

/** A small event hub. */
function makeHub() {
  const fns = new Set();
  return {
    on(fn) { fns.add(fn); return () => fns.delete(fn); },
    emit(ev) { for (const fn of [...fns]) { try { fn(ev); } catch (e) { console.error(e); } } },
  };
}

/** Is the entry a video or an audio file? (it needs the original streamed, not a thumbnail.) */
const isVid = (it) => /^(video|audio)\//.test(it.mime || "");

/** The overall sync state from a status in the screen's form: off, idle, busy, ok, err. */
function syncSummary(st, remote) {
  if (!st) return { s: "off", text: remote ? t("연결하는 중…") : t("오프라인") };
  if (!st.relay) return { s: "off", text: t("오프라인 · 릴레이가 설정되지 않음") };
  if (!st.relayUp) return { s: "off", text: t("오프라인") };
  const peers = st.peers || [];
  if (st.diverged || peers.some((p) => p.sync === "diverged")) return { s: "err", text: t("다른 기기와 기록이 어긋남 · 다시 비교가 필요합니다") };
  if (!peers.length) return { s: "idle", text: t("연결된 기기 없음") };
  const busy = peers.filter((p) => p.sync !== "in_sync" || (p.transfers || []).length);
  if (busy.length) return { s: "busy", text: peers.length === 1 ? t("기기 1대와 동기화 중") : t("기기 {0}대와 동기화 중", peers.length) };
  return { s: "ok", text: (peers.length === 1 ? t("기기 1대와 연결됨") : t("기기 {0}대와 연결됨", peers.length)) + " · " + t("동기화됨") };
}

// ================================================================== the phone: this page's own library
const HWasmSource = (() => {
  const hub = makeHub();
  const has = () => !!S.lib;
  const rand = (seed, s) => { let h = 2166136261 ^ Math.floor(seed * 1e9); for (let i = 0; i < s.length; i++) h = Math.imul(h ^ s.charCodeAt(i), 16777619); return h >>> 0; };
  const sub = (id) => {
    const out = [id];
    for (let i = 0; i < out.length; i++) for (const f of S.lib.folders) if (f.parent === out[i] && !out.includes(f.id)) out.push(f.id);
    return out;
  };
  const plainFolder = (f) => ({ id: f.id, name: f.name, parent: f.parent || null, color: f.color || "", created: f.created, locked: !!f.lock, open: !!(f.lock && K.vaults.has(f.lock)) });
  let folderCache = null, folderKey = null, countCache = null, countKey = null;

  /** The selection of one query, from memory (the same rules as listing::select). */
  function select(q) {
    const v = q.view || "all";
    let items = S.lib.items.filter((i) => (v === "trash" ? i.deleted : !i.deleted));
    if (v === "uncat") items = items.filter((i) => i.folders.length === 0);
    else if (v === "untagged") items = items.filter((i) => i.tags.length === 0);
    else if (v === "onlyhere") items = items.filter((i) => recordsOf(i).some((id) => L.onlyHere.has(id))); // originals no archive has yet
    else if (v.startsWith("folder:")) { const ids = new Set(sub(v.slice(7))); items = items.filter((i) => i.folders.some((f) => ids.has(f))); }
    else if (v.startsWith("tag:")) { const tg = v.slice(4); items = items.filter((i) => i.tags.includes(tg)); }
    const words = (q.search || "").trim().toLowerCase().normalize("NFC").split(/\s+/).filter(Boolean);
    if (words.length) items = items.filter((i) => {
      const c = i.cite;
      const cites = c ? [c.title, ...(c.author || []).map((a) => a.family || a.literal || ""), c.container, c.doi, c.arxiv, c.abstract] : [];
      const hay = (i.name + "." + i.ext + " " + i.tags.join(" ") + " " + i.annotation + " " + i.url + (c ? " " + cites.filter(Boolean).join(" ") : "")).toLowerCase().normalize("NFC");
      return words.every((w) => hay.includes(w.replace(/^#/, "")));
    });
    // The filter popover: every tag, any of the folders (with their sub-folders), any of the
    // shapes, at least the rating, any of the file types (listing::select's rules).
    const f = q.filters;
    if (f) {
      const tags = f.tags || [], exts = f.exts || [], shapes = f.shapes || [], minStar = f.min_star || 0, kind = f.kind || "";
      const inFolders = (f.folders || []).length ? new Set(f.folders.flatMap((x) => sub(x))) : null;
      const color = cleanColor(f.color);
      const date = dateBounds(f.date); // {by, from: ms|null, to: ms|null}: [from, to), zero stamps left out
      const dateOk = (i) => {
        if (!date) return true;
        const ts = (date.by === "taken" ? i.taken : date.by === "modified" ? i.modified : i.added) || 0;
        return ts !== 0 && (date.from == null || ts >= date.from) && (date.to == null || ts < date.to);
      };
      if (tags.length || exts.length || shapes.length || minStar || inFolders || kind || color || date) items = items.filter((i) =>
        (!kind || kindMatches(kind, i)) &&
        (!tags.length || tags.every((tg) => i.tags.includes(tg))) &&
        (!inFolders || i.folders.some((x) => inFolders.has(x))) &&
        (!shapes.length || shapes.some((s) => shapeMatches(s, i))) &&
        (i.star || 0) >= minStar &&
        (!exts.length || exts.includes(i.ext)) &&
        (!color || colorMatches(color, i.palette, i.palette_w)) &&
        dateOk(i));
    }
    const idCmp = (a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0);
    // listing::SortBy::Taken: items without a date taken last either way (newest added first,
    // then id); dated items by taken, added, id, reversed by desc.
    const takenOrder = (desc) => (a, b) => {
      const az = !a.taken, bz = !b.taken;
      if (az !== bz) return az ? 1 : -1;
      if (az) return (b.added || 0) - (a.added || 0) || idCmp(a, b);
      const o = (a.taken || 0) - (b.taken || 0) || (a.added || 0) - (b.added || 0) || idCmp(a, b);
      return desc ? -o : o;
    };
    // Ascending; a descending order reverses the whole comparison, ties included (listing::select).
    const by = {
      added: (a, b) => a.added - b.added,
      name: (a, b) => a.name.localeCompare(b.name, "ko", { numeric: true }), size: (a, b) => a.size - b.size,
      star: (a, b) => a.star - b.star || a.added - b.added, modified: (a, b) => a.modified - b.modified,
      pixels: (a, b) => a.width * a.height - b.width * b.height,
    };
    if (v === "random") items.sort((a, b) => rand(q.seed || 0, a.id) - rand(q.seed || 0, b.id));
    else if (v === "recent") items = items.sort((a, b) => by.added(b, a)).slice(0, 300);
    else {
      const field = sortField(q.sort), desc = typeof q.desc === "boolean" ? q.desc : sortDesc(q.sort);
      if (field === "taken") items.sort(takenOrder(desc)); // undated last in both directions: not a plain reversal
      else {
        const cmp = by[field];
        items.sort(desc ? (a, b) => cmp(b, a) : cmp);
      }
    }
    return items;
  }
  let rev = 0, lastQ = null, lastList = null, lastRev = -1;
  const joining = { ident: null, bundle: null, via: null };

  const src = {
    kind: "wasm",
    get caps() {
      return { desktop: false, share: !!navigator.share, install: true, logout: true, pickFiles: false, dragOut: false, openExternal: false, export: false, settings: false, demo: true, multiTab: true, backup: false };
    },
    on: hub.on,
    /** Library changed (1b-session.js after every re-merge): the list is made again from memory. */
    changed(replaced) { rev++; folderCache = countCache = folderKey = null; clearDateHist(); hub.emit({ t: "library", full: true, rev, items: [], removed: [], replaced: replaced || [] }); },
    emit: hub.emit,
    ready: () => has(),
    name: () => (S.lib ? S.lib.name : ""),
    folders() {
      if (!S.lib) return [];
      const key = S.lib.folders.map((f) => f.id + (f.lock || "") + f.name + (f.parent || "") + (f.lock && K.vaults.has(f.lock) ? 1 : 0)).join("|");
      if (key !== folderKey) { folderKey = key; folderCache = S.lib.folders.map(plainFolder); }
      return folderCache;
    },
    counts() {
      if (!S.lib) return { all: 0, uncat: 0, untagged: 0, trash: 0, tags: [], exts: [], folders: {} };
      if (countCache && countKey === rev && countCache.n === S.lib.items.length) return countCache;
      const live = S.lib.items.filter((i) => !i.deleted);
      const tags = new Map(), exts = new Map();
      for (const it of live) {
        for (const tg of it.tags) tags.set(tg, (tags.get(tg) || 0) + 1);
        exts.set(it.ext || "", (exts.get(it.ext || "") || 0) + 1);
      }
      const folders = {};
      for (const f of S.lib.folders) { const ids = new Set(sub(f.id)); folders[f.id] = live.filter((i) => i.folders.some((x) => ids.has(x))).length; }
      countCache = {
        n: S.lib.items.length, all: live.length, uncat: live.filter((i) => !i.folders.length).length, untagged: live.filter((i) => !i.tags.length).length,
        trash: S.lib.items.length - live.length, tags: [...tags.entries()].sort((a, b) => a[0].localeCompare(b[0], "ko")),
        exts: [...exts.entries()].sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0)), folders,
      };
      countKey = rev;
      return countCache;
    },
    get: (id) => (S.lib ? S.lib.item(id) : undefined),
    item: (id) => (S.lib && S.lib.item(id)) || null,
    follow: (id) => followId(id),
    oldKeys: () => (S.lib ? oldKeysNeeded() : []),
    openVaults: () => K.vaults.size,
    list(q, offset = 0, limit = 1000) {
      if (!S.lib) return { rev, total: 0, offset, items: [] };
      const key = JSON.stringify(q);
      if (key !== lastQ || lastRev !== rev || !lastList) { lastQ = key; lastRev = rev; lastList = select(q); }
      return { rev, total: lastList.length, offset, items: lastList.slice(offset, offset + Math.min(limit, 1000)) };
    },
    /** The raw date histogram (listing::date_hist): {rev, min, max, none, counts}; counts null without bounds. */
    date_hist(q, by, bounds) {
      if (!S.lib) return { rev, min: null, max: null, none: 0, counts: bounds ? new Array(Math.max(0, bounds.length - 1)).fill(0) : null };
      const mode = by === "taken" ? "taken" : by === "modified" ? "modified" : "added";
      const qq = q && q.filters ? { ...q, filters: { ...q.filters, date: null } } : q;
      let none = 0;
      const stamps = [];
      for (const i of select(qq)) {
        const t = (mode === "taken" ? i.taken : mode === "modified" ? i.modified : i.added) || 0;
        if (t === 0) none++;
        else stamps.push(t);
      }
      stamps.sort((a, b) => a - b);
      const min = stamps.length ? stamps[0] : null, max = stamps.length ? stamps[stamps.length - 1] : null;
      let counts = null;
      if (bounds) {
        counts = new Array(Math.max(0, bounds.length - 1)).fill(0);
        if (bounds.length >= 2 && stamps.length) {
          let k = 0;
          const last = bounds[bounds.length - 1];
          for (const ts of stamps) {
            if (ts < bounds[0]) continue;
            if (ts >= last) break;
            while (ts >= bounds[k + 1]) k++;
            counts[k]++;
          }
        }
      }
      return { rev, min, max, none, counts };
    },
    /** The calendar's whole-period histogram (see dateHistOf): {from, to, days, none}. */
    dateHist: (q, by) => dateHistOf(src, q, by, rev),
    thumb: (it) => thumbURL(it),
    cancelThumbs() {},
    /** A video's (or audio file's) original as a ranged stream (only what is played is decrypted), or null. */
    async streamOriginal(it) {
      if (!isVid(it)) return null;
      const s = await originalStreamURL(it).catch(() => null);
      if (s && s.partial) { s.done(); return null; } // an arriving original is not "held" (a preview is made from a finished one)
      return s;
    },
    /** A video still arriving, played over the front received (4a-stream.js), or null (header not here yet, no service worker). */
    streamPartial: (it) => (isVid(it) ? originalStreamURL(it).catch(() => null) : Promise.resolve(null)),
    /** A picture's or PDF's original decrypted here when this device holds it, else null (nothing is fetched). */
    async heldPicture(it) {
      if (it.pending || !((it.mime || "").startsWith("image/") || isPdf(it))) return null;
      try { return await originalBlob(it); } catch (_) { return null; }
    },
    /** A preview made here (a video's frame, a picture) for an item that has none: sealed and committed by this page. */
    setPreview: (it, prev) => setItemPreview(it, prev),
    /** A clip of the video `src` (entry id), the span a–b ms of its timeline, with its first frame `prev` (or null): {id, existed, item} (1b-session.js). */
    addClip: (srcId, a, b, prev) => addClipOf(srcId, a, b, prev),
    /** A frame of the video `srcId` (a PNG Blob) as a picture of its own: {id, existed, item} (1b-session.js). */
    addFrame: (srcId, name, blob) => { if (L.demo) demoNoteAdded(); return addFrameOf(srcId, name, blob); },
    /** The entry a clip was made from, or null when it is gone (a value, or a promise on the desktop). */
    originalOf: (it) => clipOriginalOf(it),
    boardGet: (id) => boardContentOf(id),
    boardNew: (name, folder, items) => newBoard(name, folder, items),
    boardEdit: (id, put, del) => editBoard(id, put, del),
    boardThumbGet: (id, refs) => readBoardThumb(id, refs),
    boardThumbPut: (id, refs, bytes) => writeBoardThumb(id, refs, bytes),
    /** The clips that would lose their original if `ids` (null: the whole trash) were deleted for good: their ids. */
    clipsOf: (ids) => clipsOfDeleting(ids),
    boardsUsing: (ids, trash) => boardsUsingDeleting(ids, trash),
    /** A video streams through the service worker (only the segments it plays are decrypted, 4a-stream.js); the rest is decrypted whole. */
    async original(it) {
      if (isVid(it)) {
        const s = await originalStreamURL(it).catch(() => null);
        // An arriving one is not here yet: the viewer asks for it (fetchOriginal) and plays it early (streamPartial).
        if (s && s.partial) s.done(); else if (s) return s;
      }
      let b = await originalBlob(it);
      if ((it.mime || "").startsWith("video/")) b = await lhvcBlob(b); // MV-HEVC plays (4d-lhvc.js)
      const url = URL.createObjectURL(b);
      return { url, done: () => URL.revokeObjectURL(url), videoTrack: () => lhvcBlobVideo(b) };
    },
    fetchOriginal: (it, on) => syncFetchOriginal(it, on),
    /** The viewer shows the original of `id` (a video) now, or nothing that needs one (null): see `syncFocusOriginal`. */
    focusOriginal: (id) => syncFocusOriginal(id),
    anyPeer: () => syncAnyPeer(),
    whereText: () => syncWhereText(),
    async originalState(it) {
      if (it.pending) return t("주소만 저장됨");
      if (it.ext === "url") return t("주소");
      const ids = recordsOf(it);
      let here = false;
      try { for (const id of ids) if (await L.store.blobs.has(id, "original")) { here = true; break; } } catch (_) { /* store closing */ }
      if (here) return ids.some((id) => L.localOnly.has(id) && !syncHeardClear(id)) ? t("이 기기에만 있음") : t("이 기기에 있음");
      const peers = ((SYNC.st && SYNC.st.peers) || []).filter((p) => p.sync !== "hello" && p.role === "archive");
      if (peers.length) return t("{0}에 있음 · 연결됨", peers.map(src.peerName).join(", "));
      try { return syncWhereText(); } catch (_) { return t("이 파일은 아직 이 기기에 없습니다"); }
    },
    pendingState: (id) => syncPendingState(id),
    /** Can "PDF 다시 찾기" run now? Gleanash Go needs a connected desktop and the network; with no desktop says why. */
    refindState() {
      if (typeof navigator !== "undefined" && navigator.onLine === false) return { ok: false, why: t("오프라인") };
      return typeof SYNC !== "undefined" && syncFetcher() ? { ok: true, why: "" } : { ok: false, why: t("연결된 기기 없음") };
    },
    refindPdf: (it) => syncRefindPdf(it.id, it.url),
    localOnly: () => { updateLocalOnly(); return syncLocalOnly(); },
    onlyHere: () => L.onlyHere,
    info() {
      if (!L.store || !L.store.h) return null;
      try { const i = L.store.info(); return { device: i.device, counter: i.counter, digest: i.digest, backend: L.store.blobs.backend, leader: !!L.store.leader }; } catch (_) { return null; }
    },
    // ---- sync and devices
    sync() {
      const st = SYNC.st;
      const o = syncSummary(st, SYNC.remote);
      return { ...o, remote: SYNC.remote, help: syncRelayHelp(), peers: (st && st.peers) || [], wanted: (st && st.wanted) || 0, parked: (st && st.parked) || 0, error: (st && (st.lastError || st.last_error)) || SYNC.lastError || "", diverged: o.s === "err" };
    },
    peerName(p) {
      const d = L.view && L.view.devices && L.view.devices[p.device];
      return (d && d.name) || p.name || deviceKindLabel(p.kind);
    },
    me() {
      const all = (L.view && L.view.devices) || {}, dev = L.store ? L.store.device : "";
      return { device: dev, name: ((all[dev] || {}).name) || deviceName(), role: syncMyRole() };
    },
    devices() {
      if (!L.store) return [];
      const st = SYNC.st, peers = (st && st.peers) || [];
      const all = (L.view && L.view.devices) || {}, meta = (L.view && L.view.meta) || {}, me = L.store.device;
      const rows = MB.rows;
      const records = Object.entries(all).map(([id, d]) => {
        const mr = rows && rows.rows[id];
        const member = mr ? mr.member : (typeof meta[id]?.member === "string" ? meta[id].member : null);
        return { id, name: d.name || "", kind: d.kind, role: d.role, created: d.created || 0, temp: d.temp || 0, member, by: mr && mr.in ? mr.by : "" };
      });
      const links = new Map();
      for (const p of peers) if (p.device) links.set(p.device, { connected: true, path: p.path || "", sync: p.sync || "", transfers: p.transfers || [] });
      const myMember = typeof myMemberId === "function" ? myMemberId() : "";
      return deviceListView({
        records, peers, links, fallbackName: deviceKindLabel,
        memberIds: rows && rows.members ? new Set(Object.keys(rows.members)) : null,
        removedIds: rows && rows.removed ? new Set(rows.removed) : null,
        removing: !!memberState(),
        me: { id: me, member: myMember || null, kind: "web", role: syncMyRole(), name: (all[me] || {}).name || deviceName() },
      });
    },
    member() {
      const st = memberState();
      const by = ((MB.m && MB.m.removed && MB.m.removed.by) || []).map(src.memberName);
      // Waiting because this device's branch lost and the winner does not know it.
      const lostBranch = st === "waiting" && !!MB.m.waiting_at;
      // `byIds`: the members behind `by` (offered a 연결 끊기 back after "not me").
      const byIds = st === "removed" ? [...((MB.m && MB.m.removed && MB.m.removed.by) || [])] : [];
      return { state: st, by, byIds, progress: st === "following" ? memberProgress() : null, after: !!MB.after, outsider: false, lostBranch, unknown: st === "waiting" && !!MB.m.unknown, contested: memberContests() };
    },
    memberName(m) {
      const meta = (L.view && L.view.meta) || {}, devs = (L.view && L.view.devices) || {};
      for (const [id, d] of Object.entries(devs)) if (meta[id] && meta[id].member === m) return d.name || deviceKindLabel(d.kind);
      return t("다른 기기");
    },
    clearAfter() { MB.after = false; },
    // ---- lifecycle: a library on this device (IndexedDB/OPFS), made here or joined by a code
    exists: () => HStore.exists(),
    /** The demo scrapbook (`startDemo`): in memory, nothing connects; the caller shows it (`enterLibrary`). */
    openDemo: () => startDemo(),
    isDemo: () => !!L.demo,
    /** "End the demo": the first page anew, and the connected library of this browser opens as usual. */
    endDemo: () => endDemo(),
    open: () => openLibrary(),
    create: ({ name, password }) => createLibrary(name, password),
    /**
     * Join, step 1: find the device showing `code` (this device's public keys go first, §13.7) and take its bundle.
     * `via` = `{ relay, tag }` from the link or QR: the pairing room is then on that relay, else on the
     * build's. The tag is checked in step 2, once the password gives the library key to check it with.
     */
    async joinFind(code, via = null) {
      const relay = (via && via.relay) || GLEANASH_RELAY;
      if (!relay) throw new Error(t("릴레이 주소가 없어 기기를 연결할 수 없습니다"));
      await loadCore();
      joining.ident = joining.ident || (await newIdent());
      joining.via = via && via.relay ? { relay, tag: via.tag } : null;
      try {
        joining.bundle = await HNet.pairJoin({ relay, code, kind: "web", name: deviceName(), hello: helloKeys(joining.ident) });
      } catch (e) {
        // The words of "the relay does not answer" differ for a typed code (the official relay) and a link (its relay).
        if (e && joining.via) e.relayHost = HNet.relayQrForm(relay) && relay.replace(/^[a-z]+:\/\//i, "").replace(/\/+$/, "");
        throw e;
      }
      if (!HCore.call("member.is_current_lib", { lib: joining.bundle.lib })) { joining.bundle = null; throw new Error(t("이 기기는 이전 형식이라 연결할 수 없습니다. 두 기기를 모두 최신판으로 업데이트해 주세요")); }
    },
    /** Join, step 2: the library password. False if it is wrong (the bundle is kept for another try). A link's relay tag that does not fit the library refuses the join. */
    joinFinish: (pw, opts) => joinLibrary(joining.bundle, pw, joining.ident, joining.via && ((keys) => HNet.relayQrOk(keys.psk, joining.via.relay, joining.via.tag)), opts),
    /** The host of the relay this library uses when it is not the build's (shown with the password prompt), else "". The bundle's relay (authenticated by the pairing key) beats the link's. */
    joinRelayHost() {
      const r = (joining.bundle && joining.bundle.relay) || (joining.via && joining.via.relay) || "";
      const form = HNet.relayQrForm(r);
      if (form === null || (GLEANASH_RELAY && HNet.relayQrForm(GLEANASH_RELAY) === form)) return "";
      return r.replace(/^[a-z]+:\/\//i, "").replace(/\/+$/, "");
    },
    // ---- adding (the phone adds File objects from the picker, a share, a paste or a drop)
    addFile: (file, meta) => { if (L.demo) demoNoteAdded(); return uploadOne(file, meta); }, // (a picture added to the demo is lost with the tab: 5j-demoui.js asks once)
    /** The last `addFile` met an entry that was there. */
    lastAddMerged: () => !!L.lastAddMerged,
    addAddress: (url, meta) => addAddress(url, meta),
    // ---- writing
    edit: (ids, e) => editItems(ids, e),
    deleteForever: (ids) => deleteItems(ids),
    emptyTrash: () => deleteItems(S.lib.items.filter((i) => i.deleted).map((i) => i.id)),
    tidy: (id) => tidyEntry(id),
    createFolder: (name, parent) => createFolder(name, parent),
    updateFolder: (id, change) => updateFolder(id, change),
    deleteFolder: (id) => deleteFolder(id),
    lockFolder: (id, pw) => lockFolder(id, pw),
    unlockFolder: (id, pw) => unlockFolderKey(id, pw),
    relockFolder: (id) => relockFolder(id),
    relockAll: () => relockAll(),
    removeLock: (id) => removeLock(id),
    oldKey: (kid, pw) => openKey(kid, pw),
    renameLibrary: (name) => renameLibrary(name),
    changePassword: (o, n) => changePassword(o, n),
    renameDevice: (name) => setDeviceName(name),
    compareAgain: () => syncCompareAgain(),
    reload: () => refreshLib(),
    /** "Add device": a code + QR link served from this page for 10 minutes. */
    pairNeeds: () => ({ password: pairNeedsPassword(), restored: (curEpoch().n | 0) > 0 }),
    async pairOffer({ onCode, onDone, onFail, password, restored }) {
      if (L.demo) throw new Error("the demo connects to nothing"); // a demo is never offered to a relay
      const relay = L.relay || GLEANASH_RELAY;
      if (!relay) throw new Error(t("릴레이 주소가 없어 기기를 연결할 수 없습니다"));
      const opts = await pairOpts(password, !!restored);
      const offer = await HNet.pairOffer({ relay, bundle: pairBundle(), kind: "web", member: (hello) => memberRun(() => memberPairOffer(hello, opts)) });
      // A library on a relay other than the build's puts it in the link, with its tag.
      const link = `${location.origin}/#j=${offer.code.replace(/-/g, "")}${await HNet.pairLinkExtra(relay, GLEANASH_RELAY, L.keys.psk)}`;
      onCode({ code: offer.code, link, seconds: 600 });
      offer.done.then((j) => onDone({ name: j.name || j.kind || "?" }), (e) => onFail(e));
      return { cancel: () => offer.cancel() };
    },
    removalTargets: (member, cascade) => removalTargets(member, cascade),
    async disconnect(targets) { MB.after = true; await memberDisconnect(targets); memberRowsSoon(); memberUi(); },
    keepBranch: () => memberKeepBranch(),
    answerContest: (at, doc) => memberAnswer(at, doc),
    repair: (code) => memberRepair(code),
    wipe: () => wipeLibrary(),
    // ---- data safety (5g-safety.js): this page's own store and engine
    space: () => ({ full: L.store && L.store.recFull ? { drive: "", what: "", need: 0, free: null } : null, read_only: false, unsaved: false, text: spaceText() }),
    // The web app's own storage (5g-safety.js): what it holds, and dropping cached originals; not on the desktop.
    storageUsage: () => cacheUsage(),
    cachedOriginals: () => cacheOp("plan"),
    clearCachedOriginals: () => clearCachedOriginals(),
    recentlyDeleted: () => recentlyDeletedRows(),
    restoreDeleted: (ids) => restoreDeleted(ids),
    forgetDeleted: (ids) => forgetDeleted(ids),
    unseenArchives: () => unseenArchives(),
    archives: () => archiveDevices().map(([id, d]) => ({ id, name: d.name || deviceKindLabel(d.kind), kind: d.kind })),
    // ---- files out
    save: (it) => saveOriginal(it),
    share: (it) => shareItem(it),
    copy: (ids) => copyItem(itemById(ids[0])),
  };
  return src;
})();

// ================================================================== the calendar's per-day histogram
/** How many local days back from the latest item the calendar counts (about 41 years). */
const DATE_HIST_MAX_DAYS = 15000;
const dateHistCache = new Map();
/** Drop the cached histograms: a library change (rev), open or close. */
function clearDateHist() { dateHistCache.clear(); }
function dateHistRemember(key, value) {
  dateHistCache.set(key, value);
  while (dateHistCache.size > 8) dateHistCache.delete(dateHistCache.keys().next().value);
}
/** Whole calendar days from local day `a` to local day `b` ("YYYY-MM-DD"). */
function daysBetween(a, b) {
  const p = parseDay(a), q = parseDay(b);
  return Math.round((Date.UTC(q.y, q.m - 1, q.d) - Date.UTC(p.y, p.m - 1, p.d)) / 86400000);
}
/**
 * The whole-period histogram for the date calendar (`DS.dateHist(query, by)`):
 *   Promise<{from: "YYYY-MM-DD", to: "YYYY-MM-DD", days: [number, …], none: number}>
 * `by`: "added" | "modified" | "taken". `query` is the current query; its date filter is left out
 * (view, search and the other filters stay). `from`..`to` are local days for `added`/`modified`
 * and UTC days for `taken` (floating wall clock), inclusive:
 * the first day keeps the latest DATE_HIST_MAX_DAYS days ending at the latest item
 * (older items are not counted). `days[i]` is the count on the day `from` + i days
 * (`days.length === daysBetween(from, to) + 1`). `none` is how many items are stamped 0
 * (no date under `by`). No dated items: `{from: "", to: "", days: [], none}`.
 *
 * Two calls: `date_hist(q, by)` for min/max and none, then `date_hist(q, by, bounds)` with the
 * day boundaries (ms) for the counts. The answer is cached by (query without date, rev, by);
 * a cache hit at the source's current rev makes no call. Any library change drops the cache.
 */
async function dateHistOf(src, query, by, knownRev) {
  const mode = by === "taken" ? "taken" : by === "modified" ? "modified" : "added";
  const q = { ...(query || {}), filters: { ...((query && query.filters) || {}), date: null } };
  const base = JSON.stringify(q) + "\n" + mode + "\n";
  if (knownRev != null && dateHistCache.has(base + knownRev)) return dateHistCache.get(base + knownRev);
  for (let attempt = 0; attempt < 3; attempt++) {
    const head = await src.date_hist(q, mode);
    const rev = head ? head.rev : 0;
    const none = head && head.none ? Number(head.none) || 0 : 0;
    const key = base + rev;
    if (dateHistCache.has(key)) return dateHistCache.get(key);
    if (!head || head.min == null || head.max == null) {
      const empty = { from: "", to: "", days: [], none };
      dateHistRemember(key, empty);
      return empty;
    }
    let first = dayKey(head.min, mode);
    const last = dayKey(head.max, mode);
    if (daysBetween(first, last) > DATE_HIST_MAX_DAYS - 1) {
      const sl = parseDay(last);
      first = dayKey(dayStart({ y: sl.y, m: sl.m, d: sl.d - (DATE_HIST_MAX_DAYS - 1) }, mode), mode);
    }
    const p1 = parseDay(first), n = daysBetween(first, last);
    const bounds = [];
    for (let i = 0; i <= n + 1; i++) bounds.push(dayStart({ y: p1.y, m: p1.m, d: p1.d + i }, mode)); // n+1 days, day after last included
    const full = await src.date_hist(q, mode, bounds);
    if (!full || full.rev !== rev) continue; // the library changed between the two calls: ask again
    const out = { from: first, to: last, days: (full.counts || []).slice(), none };
    dateHistRemember(key, out);
    return out;
  }
  return { from: "", to: "", days: [], none: 0 };
}
