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
//
// Pictures go the same way when they have no preview: the desktop makes one
// with its own decoder (src/backend.rs `make_preview`), which knows fewer
// formats than the browser (AVIF, ICO, SVG), and a library synced from such a
// desktop brings those records without one. The page decodes the original it
// can already show (the viewer, a board) and stores the preview made from it.
// PDFs get the first page rendered by the isolated PDF frame (pdfOpen, 4e-pdf.js)
// when their original is on this device (the desktop makes no preview of a PDF).
const VP = {
  queue: [], tried: new Set(), failed: new Set(), why: new Map(), visible: new Set(),
  busy: false, timer: 0, results: [], flushTimer: 0, gap: 300,
  pdfMs: 60000, // how long a PDF gets to open and draw its first page: one that never answers must not hold up the rest
};

/** Largest picture or PDF whose preview is made here: it is read whole and decoded in this page. */
const PAGE_PICTURE_MAX = 64 * 1024 * 1024;

/** Pictures the desktop's WebView2 (Chromium) never decodes: reading their originals there would only fail.
 *  Safari and the WKWebView of the Mac and iPhone apps decode them, so the web app and those still try. */
const WEBVIEW_UNREADABLE = new Set(["image/heic", "image/heif", "image/tiff"]);

/** A picture the page may make a preview of (not a board, a link or a clip; not too big). */
const pagePicture = (it) =>
  (it.mime || "").startsWith("image/") && !it.board && !it.clip && it.ext !== "url" && (it.size || 0) <= PAGE_PICTURE_MAX &&
  !(DS.kind === "tauri" && !APPLE_APP && WEBVIEW_UNREADABLE.has(it.mime));

/** A PDF the page may make a preview of (no board or clip; not too big). */
const pagePdf = (it) => isPdf(it) && !it.board && !it.clip && !it.pending && (it.size || 0) <= PAGE_PICTURE_MAX;

/** An entry whose missing preview the page can make: a video's frame, a picture it decodes, or a PDF's first page. */
const pagePreviewable = (it) => isVideo(it) || pagePicture(it) || pagePdf(it);

/** A picture's preview from its original on this device; undefined when the original is not here, null when this browser cannot decode it. */
async function pagePicturePreview(it, out) {
  const blob = await DS.heldPicture(it);
  if (!blob) return undefined;
  const prev = it.mime === "image/svg+xml" ? await svgPreviewFrom(blob) : await picturePreviewFrom(blob);
  if (!prev) out.why = "decode: not a picture this browser reads";
  return prev;
}

/** A PDF's first page as its preview (a PNG at preview size, with the first page's shape): from the original held
 *  here. undefined when the original is not here, null when the document cannot be opened or drawn (a password, a
 *  damaged file, no answer in time). The offscreen frame is closed before returning. */
async function pagePdfPreview(it, out) {
  const blob = await DS.heldPicture(it);
  if (!blob) return undefined;
  let bytes;
  try { bytes = await blob.arrayBuffer(); } catch (_) { out.why = "pdf: read"; return null; }
  // A password-protected PDF sends `password`; the queue does not ask for one here, so it fails once rather than
  // waiting on the open. `onError` also catches errors the frame reports without an id.
  let fail;
  const failed = new Promise((_, rej) => { fail = (code) => rej(Object.assign(new Error("pdf " + code), { code })); });
  const h = pdfOpen(bytes, {
    offscreen: true, title: it.name,
    onPassword: () => fail("password"),
    onError: (code) => fail(code),
  });
  const late = setTimeout(() => fail("timeout"), VP.pdfMs);
  try {
    await Promise.race([h.ready, failed]);
    const t = await Promise.race([h.thumbSize(PREVIEW_MAX), failed]);
    const bmp = await createImageBitmap(t.blob).catch(() => null);
    const sample = bmp ? sample48((ctx, w, hh) => ctx.drawImage(bmp, 0, 0, w, hh), bmp.width, bmp.height) : null;
    if (bmp && bmp.close) bmp.close();
    return { thumb: t.blob, width: t.width, height: t.height, palette: sample ? sample.palette : [], palette_w: sample ? sample.weights : [] };
  } catch (e) {
    out.why = "pdf: " + ((e && (e.code || e.message)) || e);
    return null;
  } finally {
    clearTimeout(late);
    h.close();
  }
}

/** Cards on screen that could get a preview (renderVisible, once per frame). */
function videoPreviewWant(ids) {
  VP.visible = new Set(ids);
  // Scrolled away before its turn: the frame is no longer worth making.
  if (VP.queue.length) VP.queue = VP.queue.filter((id) => VP.visible.has(id));
  for (const id of ids) {
    const it = entryOf(id);
    if (!it || !pagePreviewable(it) || it.has_thumb || it.pending || VP.tried.has(id) || VP.failed.has(id)) continue;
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
  if (!it || !pagePreviewable(it) || it.has_thumb) { videoPreviewSoon(0); return; }
  VP.busy = true;
  try {
    if (isPdf(it)) {
      const out = {};
      const prev = await pagePdfPreview(it, out);
      if (prev) VP.results.push([it, prev]);
      else {
        VP.failed.add(id);
        if (prev === null) { VP.why.set(id, out.why); console.warn("pdf preview", it.name, out.why); }
      }
      return;
    }
    if (!isVideo(it)) {
      const out = {};
      const prev = await pagePicturePreview(it, out);
      if (prev) VP.results.push([it, prev]);
      else {
        VP.failed.add(id);
        if (prev === null) { VP.why.set(id, out.why); console.warn("picture preview", it.name, out.why); }
      }
      return;
    }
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
