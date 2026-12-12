// ------------------------------------------------------------------ video previews: frames made where they are shown
// A video's preview is a frame of it (videoPreviewFrom, 5-upload.js). Files
// added here get one as they are added (one commit, the right shape at once).
// On the desktop the shell does that too for a video added from a path (the
// thumbnail Windows makes of it, src/shellthumb.rs), so what is left for
// this queue is the rest: a video the shell makes no picture of, a web address,
// videos from before this, a library imported from Eagle before it, a library
// synced from elsewhere. Those get one lazily: only cards on screen, one at a
// time, and only from an original that is on this device (streamed by range,
// never decrypted whole). Nothing runs in the background and nothing is
// decoded for a card nobody looks at (the phone scrolls a library synced from
// a desktop: those originals are elsewhere, so nothing is downloaded here).
const VP = {
  queue: [], tried: new Set(), failed: new Set(), why: new Map(), visible: new Set(),
  busy: false, timer: 0, results: [], flushTimer: 0, gap: 300,
};

/** Cards on screen that could get a preview (renderVisible, once per frame). */
function videoPreviewWant(ids) {
  VP.visible = new Set(ids);
  // Scrolled away before its turn: the frame is no longer worth making.
  if (VP.queue.length) VP.queue = VP.queue.filter((id) => VP.visible.has(id));
  for (const id of ids) {
    const it = entryOf(id);
    if (!it || !isVideo(it) || it.has_thumb || it.pending || VP.tried.has(id) || VP.failed.has(id)) continue;
    VP.tried.add(id);
    VP.queue.push(id);
  }
  if (VP.queue.length) videoPreviewSoon(VP.gap);
}

/** Why not now: the person is looking at something else, or the app is busy with other work. */
function videoPreviewHeld() {
  if (document.visibilityState === "hidden") return true;
  if (typeof FAST !== "undefined" && FAST.on) return true; // a fast scroll: no decode on the way
  if (typeof layers !== "undefined" && layers.length) return true; // a sheet, the viewer, an import
  if (typeof S !== "undefined" && S.progress) return true; // the desktop's progress strip (an upload, an export)
  const c = navigator.connection;
  if (c && c.saveData) return true; // a phone told to go easy on data
  try { if (DS.sync().peers.some((p) => (p.transfers || []).length)) return true; } catch (_) { /* no library yet */ }
  return false;
}

function videoPreviewSoon(ms) {
  if (VP.timer) return; // already scheduled: a scroll pass must not push it back forever
  VP.timer = setTimeout(() => { VP.timer = 0; videoPreviewPump(); }, ms);
}

async function videoPreviewPump() {
  if (VP.busy) return;
  if (videoPreviewHeld()) { videoPreviewSoon(1000); return; }
  const id = VP.queue.shift();
  if (id === undefined) {
    if (VP.results.length) videoPreviewFlush();
    return;
  }
  const it = entryOf(id);
  if (!it || !isVideo(it) || it.has_thumb) { videoPreviewSoon(0); return; }
  VP.busy = true;
  try {
    const src = await DS.streamOriginal(it);
    if (!src) { VP.failed.add(id); return; } // not on this device: nothing to decode
    let prev = null;
    const out = {};
    try { prev = await videoPreviewFrom(src.url, { out }); } finally { src.done(); }
    if (prev) VP.results.push([it, prev]);
    else { VP.failed.add(id); VP.why.set(id, out.why || "no frame"); console.warn("video preview", it.name, out.why); } // a codec this browser cannot play: the card keeps its badge
  } catch (_) {
    VP.failed.add(id);
  } finally {
    VP.busy = false;
    if (VP.results.length >= 4 || (!VP.queue.length && VP.results.length)) videoPreviewFlush();
    else if (VP.results.length) { clearTimeout(VP.flushTimer); VP.flushTimer = setTimeout(videoPreviewFlush, 1500); }
    videoPreviewSoon(VP.gap);
  }
}

/** Why a card on this device has no frame (this session's attempt), or "" (not tried, made, or not here). */
function videoPreviewWhy(id) { return VP.why.get(id) || ""; }

/** Store what was made: one write per preview, one redraw for the batch. */
async function videoPreviewFlush() {
  clearTimeout(VP.flushTimer);
  if (VP.busy || !VP.results.length) return;
  const batch = VP.results.splice(0);
  let wrote = false;
  for (const [it, prev] of batch) {
    try { wrote = (await DS.setPreview(it, prev)) || wrote; } catch (e) { console.warn("preview", e); }
  }
  // The phone re-merges and draws here; the desktop's shell sends its own change events
  // (one per item, applied in place), so a full reload there would only cost a redraw.
  if (wrote && DS.kind === "wasm") { try { await DS.reload(); } catch (e) { console.warn("preview", e); } }
}
