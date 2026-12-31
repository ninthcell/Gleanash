// ------------------------------------------------------------------ the data source in the phone app (mobile-tauri/)
// The iPhone app runs the phone's screens on the native backend. `phoneAppSource` is what those screens ask of their source
// (1f-source.js) and the desktop's never needed: a scrapbook in a place nobody names, a start that may have to ask for the
// password, joining in two steps, files that come from the page's own picker, the system's share sheet. No path of the device
// reaches the page: what it adds goes to the shell in pieces (`stage`), and the shell gives it to the dispatcher.

/** What the phone app offers. Nothing that names a folder or a file of this device; the role is the person's choice (`roles`). */
const PHONE_APP_CAPS = {
  desktop: false, archive: true, roles: true, share: true, install: false, logout: true, pickFiles: false, dragOut: false, openExternal: false, plainCopies: false,
  export: false, settings: false, demo: true, multiTab: false, eagle: false, backup: false, transfer: false,
};

/** A file goes to the shell in pieces of this size. */
const STAGE_PIECE = 4 * 1024 * 1024;

/** Laid over the source of 1g-tauri.js (`src`, its state `st`, its `call` and transport `tr`). */
function phoneAppSource({ src, st, call, tr, norm, loadDevices }) {
  let joining = null; // {code, relay, host} between the two steps of a join
  let merged = false; // the last file added was in the scrapbook already
  let here = { of: null, ids: new Set() }; // `onlyHere()` of the sync status `of`
  const wrongPassword = (e) => e.code === "wrong_password";
  const notReady = (e) => { throw e.code === "not_ready" ? new Error("NotReady") : e; };
  const onlyHereNow = () => (st.sync && st.sync.only_here) || {};
  const { openDemo } = src;

  /** What one call cannot say: the add's other folders, its tags, note and address go to the entry it became. Answers its id. */
  async function finishAdd(r, meta) {
    const id = ((r && r.ids) || [])[0];
    if (!id) throw new Error((r && r.message) || t("저장하지 못했습니다"));
    const e = {}, was = meta.annotation || meta.url ? await call("item", { id }) : {}; // (it may have been here before: its own stay)
    if ((meta.folders || []).length > 1) e.add_folders = meta.folders.slice(1);
    if ((meta.tags || []).length) e.add_tags = meta.tags;
    if (meta.annotation && !was.annotation) e.annotation = meta.annotation;
    if (meta.url && !was.url) e.url = meta.url;
    if (Object.keys(e).length) await call("edit", { ids: [id], edit: e });
    // The list hears of it a moment later; the "saved" sheet asks for it at once.
    try { norm(await call("item", { id })); } catch (_) { /* it comes with the event */ }
    return id;
  }

  return {
    caps: PHONE_APP_CAPS,
    /** Facts of a computer's "erase from this PC" (5f-tabs.js): not here. */
    eraseInfo: null,
    // ---- lifecycle: this device has one scrapbook, or none
    /** A scrapbook was made or connected on this device. */
    exists: async () => !!(await src.status()).exists,
    /** Open it with the key this device keeps, or with `password`. Rejects with `password_needed` when the key cannot be read, `wrong_password`. */
    open: async (password = "") => { await call("open", { password }); await src.loadAll(); return true; },
    createHere: async ({ name, password, role }) => { await call("create", { name, password, role }); await src.loadAll(); },
    /**
     * Join, step 1: take the bundle of the device showing `code` (`via`: the relay of a link or QR). The dispatcher does both
     * steps in one command; asked without a password it takes the bundle, keeps it for this code and says the password is wrong.
     */
    async joinFind(code, via = null) {
      const relay = (via && via.relay) || "";
      joining = null;
      try { await call("join", { code, relay: relay || undefined, password: "" }); } catch (e) { if (!wrongPassword(e)) throw e; }
      const set = await src.settings().catch(() => ({}));
      const own = relay && HNet.relayQrForm(relay) !== null && HNet.relayQrForm(relay) !== HNet.relayQrForm(set.build_relay || "");
      joining = { code, relay, host: own ? relay.replace(/^[a-z]+:\/\//i, "").replace(/\/+$/, "") : "" };
    },
    /** Join, step 2: the scrapbook's password and what this device keeps (`role`). False when the password is wrong. */
    async joinFinish(password, { role } = {}) {
      try { await call("join", { code: joining.code, relay: joining.relay || undefined, role, password }); } catch (e) { if (wrongPassword(e)) return false; throw e; }
      joining = null;
      await src.loadAll();
      return true;
    },
    /** The host of the relay a link named when it is not the build's, else "". */
    joinRelayHost: () => (joining ? joining.host : ""),
    /** The demo. What the page would remember of it (the view, open folders) goes with it, as on the web. */
    openDemo: async () => { await openDemo(); storagesToMemory(); },
    /** "End the demo": nothing of it stays; the first screen again. */
    endDemo: async () => { await call("close").catch(() => {}); location.replace("/"); },
    /**
     * Take the scrapbook off this device ("log out"). A device the others disconnected has the dispatcher's own command for it,
     * which leaves the scrapbook's folder in peace until it is really out. What the page remembered of it goes too.
     */
    wipe: async () => { await call(src.member().state === "removed" ? "wipe" : "forget"); await wipeSiteData(); },
    /** What this device keeps: "archive" (every original) or "cache" (those it opened). */
    setRole: async (role) => { await call("set_role", { role }); loadDevices(); },
    /** Free bytes on this device, or null when unknown. */
    diskFree: async () => { const r = await call("disk_free"); return typeof r.free === "number" ? r.free : null; },
    /** This device's id. (Where its files are is of no use to anyone here.) */
    info: () => (st.info ? { device: st.info.device } : null),

    // ---- what a cache holds and no archive has yet (the sync status' `only_here`; an archive has none)
    /** The entries whose original is only on this device: a Set of ids. */
    onlyHere() {
      const o = onlyHereNow();
      if (here.of !== o) here = { of: o, ids: new Set(o.ids || []) };
      return here.ids;
    },
    /** The same in numbers, as the web app's `syncLocalOnly()` (1d-syncapp.js). `unknown`: a cache's engine has not said yet. */
    localOnly() {
      const o = onlyHereNow(), n = (k) => o[k] || 0;
      const sum = n("originals") + n("edits") + n("addresses");
      return {
        pictures: n("originals"), edits: n("edits"), addresses: n("addresses"), writes: n("writes"), total: sum || n("writes"), ids: o.ids || [],
        bytes: n("bytes"), oldest: n("oldest"), blocked: o.blocked || { n: 0, bytes: 0 }, recheck: !!o.recheck,
        unknown: src.me().role !== "archive" && !(st.sync && st.sync.only_here),
      };
    },
    /** An archive: records and originals no other archive has. */
    soleHere: () => (st.sync && st.sync.local_only) || 0,
    /** Bytes stored here: {thumb, original, onlyHere}. */
    storageUsage: () => call("cache_usage"),
    /** The originals a cache may let go of: {count, bytes}; `clear` does it. Only the sync engine knows: "NotReady" while it does not run. */
    cachedOriginals: () => call("cache_clear", { dry: true }).catch(notReady),
    clearCachedOriginals: () => call("cache_clear").catch(notReady),

    /**
     * What the screens ask for after they added something, to show it. The backend has sent it by then, and its `refresh` would
     * empty what the page knows for a moment, the new entry too: only the numbers may be behind.
     */
    reload: async () => { st.counts = await call("counts"); },
    /** Everything read anew ("refresh" in the menu). */
    refreshAll: () => call("refresh"),

    // ---- adding
    /**
     * The system's photo picker: what was picked, for `addFile` ([]: it was cancelled). The shell fetches each when its turn comes,
     * as it is in the library; a web page's own picker is given JPEGs, and small copies of videos.
     */
    pickPhotos: async () => {
      const r = await tr.shell("pick");
      return r.names.map((name, at) => ({ name: name || String(at + 1), picked: { pick: r.pick, at } }));
    },
    /** Add a File of the page (its picker, a paste) or one of `pickPhotos`. `meta`: {folders, tags, annotation, url}. Answers the entry's id. */
    async addFile(file, meta = {}) {
      if (src.isDemo()) demoNoteAdded();
      let token;
      try {
        if (file.picked) ({ token } = await tr.shell("picked", file.picked));
        else {
          token = await tr.shell("stage_begin", { name: file.name || t("공유된 파일") });
          for (let at = 0; at < file.size; at += STAGE_PIECE) await tr.stage(token, at, new Uint8Array(await file.slice(at, at + STAGE_PIECE).arrayBuffer()));
        }
        const from = Date.now();
        const r = await call("upload", { files: [token], folder: (meta.folders || [])[0] });
        const id = await finishAdd(r, { ...meta, url: meta.url || file.sourceUrl || "" });
        merged = (st.items.get(id) || { added: from }).added < from;
        return id;
      } catch (e) {
        if (token) tr.shell("stage_drop", { token }).catch(() => {});
        throw e instanceof Error ? e : new Error(String(e)); // (the shell's own operations reject with a text)
      }
    },
    /** The last `addFile` met an entry that was there. */
    lastAddMerged: () => merged,
    /**
     * Add what is behind a web address (a picture, a page, a paper): this device fetches it itself. Without a network the address
     * is kept and the rest comes later. Answers the entry's id.
     */
    addAddress: async (url, meta = {}) => finishAdd(await call("import_url", { url, folder: (meta.folders || [])[0] }), { ...meta, url: "" }),

    // ---- files out: the system's share sheet has "save" among the rest
    share: (it) => shareItem(it),
    save: (it) => shareItem(it),
    /** The originals of `ids` in the share sheet; resolves when it is closed, to whether they went anywhere. */
    shareOut: async (ids) => !!((await tr.shell("share", { ids })) || {}).shared,
    copy: (ids) => copyItem(src.get(ids[0])), // (inside the tap: WebKit gives the clipboard to nothing later)
  };
}
