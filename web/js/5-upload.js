// ------------------------------------------------------------------ adding: previews are made and everything is encrypted and stored on this device
/** The largest edge of a preview (a picture's, a video's frame). */
const PREVIEW_MAX = 640;
/** How long one step of a video may take (metadata, seek) before it has no preview. */
const VIDEO_STEP_MS = 8000;

/** A 48-pixel sample of a picture: its palette (six colours) with the share of each (`weights`), whether it has alpha, and
 *  how flat it is (a black first frame of a video). `paint` draws the source into the sample. */
function sample48(paint, W, H) {
  const sk = Math.min(1, 48 / Math.max(W, H));
  const sc = document.createElement("canvas");
  sc.width = Math.max(1, Math.round(W * sk)); sc.height = Math.max(1, Math.round(H * sk));
  const sctx = sc.getContext("2d", { willReadFrequently: true });
  paint(sctx, sc.width, sc.height);
  const px = sctx.getImageData(0, 0, sc.width, sc.height).data;
  let alpha = false, sum = 0, sum2 = 0, n = 0;
  const bins = new Map();
  for (let i = 0; i < px.length; i += 4) {
    if (px[i + 3] < 250) alpha = true;
    if (px[i + 3] < 128) continue;
    const key = ((px[i] >> 5) << 6) | ((px[i + 1] >> 5) << 3) | (px[i + 2] >> 5);
    const b = bins.get(key) || [0, 0, 0, 0];
    b[0]++; b[1] += px[i]; b[2] += px[i + 1]; b[3] += px[i + 2];
    bins.set(key, b);
    const y = (px[i] * 299 + px[i + 1] * 587 + px[i + 2] * 114) / 1000;
    sum += y; sum2 += y * y; n++;
  }
  const cand = [...bins.values()].sort((a, b) => b[0] - a[0]).map((b) => [Math.round(b[1] / b[0]), Math.round(b[2] / b[0]), Math.round(b[3] / b[0])]);
  const palette = [];
  for (const cnd of cand) {
    if (palette.every((p) => Math.abs(p[0] - cnd[0]) + Math.abs(p[1] - cnd[1]) + Math.abs(p[2] - cnd[2]) > 60)) palette.push(cnd);
    if (palette.length >= 6) break;
  }
  const mean = n ? sum / n : 0;
  return { palette, weights: paletteWeights(px, palette), alpha, mean, sd: n ? Math.sqrt(Math.max(0, sum2 / n - mean * mean)) : 0 };
}

/** Wait for one of `names` on `v` (an error or the timeout rejects). */
function mediaOnce(v, names, ms) {
  return new Promise((res, rej) => {
    const off = () => { clearTimeout(timer); for (const n of names) v.removeEventListener(n, on); v.removeEventListener("error", bad); };
    const on = () => { off(); res(); };
    // Why it failed goes into the preview's failure note (videoPreviewFrom `out.why`): the media error's code, or the wait that ran out.
    const bad = () => { off(); rej(new Error(v.error ? `error ${v.error.code}${v.error.message ? " " + v.error.message : ""}` : "no answer in " + Math.round(ms / 1000) + " s")); };
    const timer = setTimeout(bad, ms);
    for (const n of names) v.addEventListener(n, on);
    v.addEventListener("error", bad);
  });
}

/** The next decoded frame is the one to draw (not the previous one). `ms`: how long to wait for it
 *  (a paused, just-seeked video already has its frame; the wait is only a guard). */
function frameReady(v, ms = 150) {
  return new Promise((res) => {
    if (!v.requestVideoFrameCallback) { setTimeout(res, 0); return; }
    let done = false;
    const id = v.requestVideoFrameCallback(() => { done = true; res(); });
    setTimeout(() => { if (!done) { try { v.cancelVideoFrameCallback(id); } catch (_) { /* gone */ } res(); } }, ms);
  });
}

/** Draw the frame at `at` seconds of `v` at preview size (a new canvas). */
async function grabFrame(v, at) {
  if (at > 0) {
    v.currentTime = at;
    await mediaOnce(v, ["seeked"], VIDEO_STEP_MS);
  } else if (v.readyState < 2) {
    await mediaOnce(v, ["loadeddata"], VIDEO_STEP_MS);
  }
  await frameReady(v);
  const W = v.videoWidth, H = v.videoHeight;
  const k = Math.min(1, PREVIEW_MAX / Math.max(W, H));
  const c = document.createElement("canvas");
  c.width = Math.max(1, Math.round(W * k)); c.height = Math.max(1, Math.round(H * k));
  c.getContext("2d").drawImage(v, 0, 0, c.width, c.height);
  return c;
}

/** A video's poster frame: {thumb, width, height, palette, palette_w}, or null (a codec this browser cannot
 *  play, a damaged file, nothing in time). `url`: a File's or a stream's URL; `opts.preload`:
 *  "auto" for a local file (no second read), "metadata" (the default) for a streamed original;
 *  `opts.out`: an object that gets `why` ("stage: what happened") when there is no frame.
 *  `opts.from` / `opts.to` (seconds): the frame is the one at `from` (a clip's first frame), and a black or flat
 *  one is replaced by one further in, inside [from, to]; without them the frame is a little way into the video.
 *  A first try with a loose element; when it fails for a reason other than "this codec cannot be
 *  played" (a hardware decoder that only delivers frames to an element that is part of the page,
 *  seen with phones' HEVC), one more with the element in the page, hidden. */
async function videoPreviewFrom(url, opts = {}) {
  const out = opts.out || {};
  let r = await videoPreviewTry(url, opts, out, false);
  if (!r && !out.notSupported) r = await videoPreviewTry(url, opts, out, true);
  return r;
}

async function videoPreviewTry(url, opts, out, attach) {
  const v = document.createElement("video");
  v.muted = true; v.playsInline = true; v.preload = opts.preload || "metadata"; v.setAttribute("aria-hidden", "true");
  if (attach) {
    Object.assign(v.style, { position: "fixed", left: "-4px", top: "-4px", width: "2px", height: "2px", opacity: "0", pointerEvents: "none" });
    document.body.appendChild(v);
  }
  let stage = "metadata";
  out.why = ""; out.notSupported = false;
  // The desktop serves originals from http://gl.localhost (another origin, CORS answered):
  // without this the canvas would be tainted and the frame could not be read.
  v.crossOrigin = "anonymous";
  try {
    v.src = url;
    v.load();
    await mediaOnce(v, ["loadedmetadata"], VIDEO_STEP_MS);
    const W = v.videoWidth, H = v.videoHeight;
    if (!W || !H) { out.why = "metadata: no picture size (audio only?)"; out.notSupported = true; return null; }
    stage = "frame";
    const dur = isFinite(v.duration) && v.duration > 0 ? v.duration : 0;
    // A little way in (not the black fade-in), never far into a long clip.
    let at = dur ? Math.min(dur * 0.1, 3) : 0;
    if (dur && dur < 0.8) at = dur / 2;
    const ranged = opts.from != null && opts.from >= 0;
    const span = ranged ? Math.max(0, (opts.to > opts.from ? opts.to : dur || opts.from) - opts.from) : 0;
    if (ranged) at = dur ? Math.min(opts.from, Math.max(0, dur - 0.1)) : opts.from;
    let c = await grabFrame(v, at);
    let s = sample48((ctx, w, h) => ctx.drawImage(c, 0, 0, w, h), c.width, c.height);
    // A black or flat frame (a fade-in, a title card): one more look further in.
    if ((ranged ? span >= 0.5 : dur > 1.5) && s.mean < 12 && s.sd < 20) {
      const c2 = await grabFrame(v, ranged ? at + Math.min(span * 0.4, 3) : Math.min(dur * 0.4, 6));
      const s2 = sample48((ctx, w, h) => ctx.drawImage(c2, 0, 0, w, h), c2.width, c2.height);
      if (s2.sd > s.sd) { c = c2; s = s2; }
    }
    stage = "encode";
    const thumb = await new Promise((r) => c.toBlob(r, "image/jpeg", 0.82));
    if (!thumb) out.why = "encode: no JPEG";
    return thumb ? { thumb, width: W, height: H, palette: s.palette, palette_w: s.weights } : null;
  } catch (e) {
    // error 4 (MEDIA_ERR_SRC_NOT_SUPPORTED) before the first frame: no decoder or no demuxer here; a second try would only repeat it.
    out.why = `${stage}${attach ? " (in page)" : ""}: ${(e && e.message) || e}`;
    out.notSupported = stage === "metadata" && /^error 4/.test((e && e.message) || "");
    return null;
  } finally {
    // Let the decoder go at once (the URL belongs to the caller).
    try { v.removeAttribute("src"); v.load(); } catch (_) { /* already gone */ }
    if (attach) v.remove();
  }
}

async function makePreview(file) {
  const type = fileType(file);
  if (type.startsWith("video/")) {
    const url = URL.createObjectURL(await lhvcBlob(file)); // MV-HEVC gives a frame too (4d-lhvc.js)
    try { return await videoPreviewFrom(url, { preload: "auto" }); } finally { URL.revokeObjectURL(url); }
  }
  if (!type.startsWith("image/")) return null;
  if (type === "image/svg+xml") return svgPreviewFrom(file);
  return picturePreviewFrom(file);
}

/** The preview of a picture (a File or Blob) as this browser decodes it, turned as its EXIF says, or null when it cannot. */
async function picturePreviewFrom(blob) {
  let bmp;
  try { bmp = await createImageBitmap(blob, { imageOrientation: "from-image" }); } catch (_) { return null; }
  const W = bmp.width, H = bmp.height, k = Math.min(1, PREVIEW_MAX / Math.max(W, H));
  const c = document.createElement("canvas");
  c.width = Math.max(1, Math.round(W * k)); c.height = Math.max(1, Math.round(H * k));
  c.getContext("2d").drawImage(bmp, 0, 0, c.width, c.height);
  const { palette, weights, alpha } = sample48((ctx, w, h) => ctx.drawImage(bmp, 0, 0, w, h), W, H);
  if (bmp.close) bmp.close();
  const thumb = await new Promise((r) => c.toBlob(r, alpha ? "image/png" : "image/jpeg", 0.82));
  return thumb ? { thumb, width: W, height: H, palette, palette_w: weights } : null;
}

/** An SVG's preview: the page rasterizes it through an <img> (a blob: URL) at preview size, as a PNG with its alpha,
 *  palette and own size. An SVG in an <img> runs no script and loads no outside resource, and it is never put in the
 *  DOM (no innerHTML); the same-origin blob leaves the canvas readable. Null when this browser cannot decode it. */
async function svgPreviewFrom(blob) {
  const url = URL.createObjectURL(blob);
  const img = new Image();
  img.src = url;
  try {
    await img.decode();
    const [W, H] = svgSize(await blob.text(), img.naturalWidth, img.naturalHeight);
    const k = Math.min(1, PREVIEW_MAX / Math.max(W, H));
    const c = document.createElement("canvas");
    c.width = Math.max(1, Math.round(W * k)); c.height = Math.max(1, Math.round(H * k));
    c.getContext("2d").drawImage(img, 0, 0, c.width, c.height);
    const { palette, weights } = sample48((ctx, w, h) => ctx.drawImage(img, 0, 0, w, h), W, H);
    const thumb = await new Promise((r) => c.toBlob(r, "image/png"));
    return thumb ? { thumb, width: W, height: H, palette, palette_w: weights } : null;
  } catch (_) { return null; }
  finally { URL.revokeObjectURL(url); }
}

/** An SVG image that states neither a width and height nor a viewBox (the replaced element's default object size,
 *  as a browser draws it in an <img>). */
const SVG_DEFAULT_SIZE = [300, 150];

/** An SVG's pixel size: what naturalWidth/naturalHeight decoded to when the root states a width and height, else
 *  its viewBox, else the browser's natural size, else the default. */
function svgSize(text, naturalWidth, naturalHeight) {
  const tag = (/<svg\b[^>]*>/i.exec(text) || [""])[0];
  const attr = (name) => {
    const m = new RegExp("\\s" + name + "\\s*=\\s*(?:\"([^\"]*)\"|'([^']*)')", "i").exec(tag);
    return m ? (m[1] ?? m[2]).trim() : "";
  };
  const abs = (v) => v !== "" && !/%\s*$/.test(v);
  if (abs(attr("width")) && abs(attr("height")) && naturalWidth > 0 && naturalHeight > 0) return [naturalWidth, naturalHeight];
  const vb = attr("viewBox").split(/[\s,]+/).filter(Boolean).map(Number);
  if (vb.length === 4 && vb.every(Number.isFinite) && vb[2] > 0 && vb[3] > 0) return [Math.max(1, Math.round(vb[2])), Math.max(1, Math.round(vb[3]))];
  if (naturalWidth > 0 && naturalHeight > 0) return [naturalWidth, naturalHeight];
  return SVG_DEFAULT_SIZE;
}

function uploadDefaults() {
  const d = { folders: [], tags: [] };
  if (S.view.startsWith("folder:")) d.folders = [S.view.slice(7)];
  if (S.view.startsWith("tag:")) d.tags = [S.view.slice(4)];
  return d;
}

/** Seal a file and its preview on this device and commit the item (nothing leaves the device here). Returns its id. */
async function uploadOne(file, meta) {
  return addLocalFile(file, meta, await makePreview(file));
}

/** Room this browser must keep free beyond the files being added (the sealing, the journal and the previews). */
const ADD_SPACE_MARGIN = 64 * 1024 * 1024;

/**
 * Before files are added on the web app: when their total size is
 * more than the browser's remaining quota minus a 64 MB margin, ask whether to go on (only part of them
 * may fit; what was added stays safe). Resolves to true to go on. No `estimate()`, or one that fails:
 * go on without asking. The iPhone app goes by the free space of the device. The desktop never asks.
 */
async function confirmSpaceForAdd(files) {
  if (DESK()) return true;
  const total = files.reduce((n, f) => n + (f.size || 0), 0);
  if (!total) return true;
  let free;
  if (NATIVE()) free = await DS.diskFree().catch(() => null);
  else try {
    const e = await navigator.storage.estimate();
    if (!e || !e.quota) return true;
    free = e.quota - (e.usage || 0);
  } catch (_) { return true; }
  if (free == null || total <= free - ADD_SPACE_MARGIN) return true;
  const words = NATIVE() ? t("이 기기에 남은 공간이 {0}뿐이라 {1} 중 일부만 추가될 수 있습니다. 계속할까요?", fmtSize(Math.max(0, free)), fmtSize(total)) : t("이 브라우저에 남은 공간이 {0}뿐이라 {1} 중 일부만 추가될 수 있습니다. 계속할까요?", fmtSize(Math.max(0, free)), fmtSize(total));
  return askConfirm({ title: t("저장 공간이 모자랄 수 있습니다"), body: words, ok: t("계속"), icon: "alert" });
}

/**
 * Files over 4 GiB sealed never reach another device (`tooBigToSend`): on a phone or in a browser such a file would
 * stay only there, so ask first. Resolves to true to go on. The desktop keeps it and says so after the add.
 */
async function confirmTooBigForAdd(files) {
  if (DESK()) return true;
  const big = files.filter((f) => tooBigToSend(f.size || 0));
  if (!big.length) return true;
  const size = fmtSize(big.reduce((n, f) => n + f.size, 0));
  return askConfirm({ title: t("4GiB가 넘는 파일은 다른 기기로 보낼 수 없습니다"), body: NATIVE() ? t("{0}개 파일({1})이 4GiB를 넘습니다. 추가하면 이 기기에만 있고 다른 기기로 넘어가지 않습니다. 그래도 추가할까요?", big.length, size) : t("{0}개 파일({1})이 4GiB를 넘습니다. 추가하면 이 기기에만 있고 보관 기기로 넘어가지 않으며, 이 브라우저의 데이터가 지워지면 함께 사라집니다. 그래도 추가할까요?", big.length, size), ok: t("추가"), icon: "alert" });
}

/** How long an add runs before its progress sheet shows: one picture is sealed well under this
 *  (measured: web/tests/add_timing.mjs), so a short add shows no sheet that slides in and straight out again. */
const ADD_PROGRESS_DELAY = 1000;
/** A progress sheet that did show stays at least this long, so one that shows just before the end does not flash. */
const ADD_PROGRESS_MIN = 600;

/**
 * A progress sheet that opens only when the work is still running after ADD_PROGRESS_DELAY ms.
 * `ids`: the ids of its title, bar and name line; `title(n)`: the title after n of `total`.
 * Back does not close it while it runs: the files are being written, and the sheet is the only sign of it.
 * Returns {step(n, name), done()}; done() closes it (after ADD_PROGRESS_MIN if it showed) and resolves to whether it showed.
 */
function lateProgress(ids, total, title, sheetId) {
  let running = true, sh = null, shownAt = 0, n = 0, name = "";
  const paint = () => {
    if (!sh) return;
    $("#" + ids.title, sh).textContent = title(n);
    $("#" + ids.bar, sh).style.width = (total ? (n / total) * 100 : 0) + "%";
    $("#" + ids.name, sh).textContent = name;
  };
  const timer = setTimeout(() => {
    if (!running) return;
    sh = openSheet(`<h3 id="${ids.title}"></h3><div class="progress"><div id="${ids.bar}"></div></div><div class="note-line" id="${ids.name}"></div>`, null, { swallow: () => running });
    if (sheetId) sh.id = sheetId;
    shownAt = Date.now();
    paint();
  }, ADD_PROGRESS_DELAY);
  return {
    step(done, now) { n = done; name = now; paint(); },
    async done() {
      clearTimeout(timer);
      if (!sh) { running = false; return false; }
      const left = ADD_PROGRESS_MIN - (Date.now() - shownAt);
      if (left > 0) await new Promise((r) => setTimeout(r, left));
      running = false;
      closeLayer(sh);
      return true;
    },
  };
}

/** Upload several files with a progress sheet (only when it takes a while); ends with the "saved" sheet. Throws if nothing was saved. */
async function uploadFiles(files, meta, extra = {}) {
  if (publicAddRefused()) return;
  persistOnFirstAdd(); // inside the person's action: Firefox asks only here
  if (!(await openLocksFor(meta.folders))) return;
  if (!(await confirmTemporaryAdd()) || !(await confirmSpaceForAdd(files)) || !(await confirmTooBigForAdd(files))) return;
  const title = (n) => t("암호화해서 저장하는 중… {0}/{1} {2}", n, files.length, "");
  const pr = lateProgress({ title: "u-title", bar: "u-bar", name: "u-name" }, files.length, title);
  const ids = [];
  let failed = 0, lastErr = null;
  for (let i = 0; i < files.length; i++) {
    pr.step(i, files[i].name || "");
    try { ids.push(await DS.addFile(files[i], meta)); } catch (e) { failed++; lastErr = e; }
    pr.step(i + 1, files[i].name || "");
  }
  const shown = await pr.done();
  await DS.reload();
  if (failed) toast(t("{0}개는 올리지 못했습니다", failed) + (lastErr ? ": " + lastErr.message : ""), "err");
  if (ids.length && APP()) appAdded(ids);
  // After a progress sheet, the saved sheet waits for it to slide out; without one it opens at once.
  if (ids.length) setTimeout(() => openSavedSheet(ids, extra), shown ? 300 : 0);
  else if (lastErr) throw lastErr;
}

// ------------------------------------------------------------------ a folder of media (the web app's part)
// The folder picked (`<input webkitdirectory>`: every browser gives each file
// its path in the folder) becomes a top folder and its sub-folders the same
// tree below; files are ordinary adds (sealed on this device, equal content
// merged: importing again adds nothing new). Left out: names starting with
// ".", Thumbs.db, desktop.ini, *.part, empty files (a browser does not show
// hidden attributes or links); by default only pictures, videos, PDFs and links.
const FOLDER_MEDIA = ["jpg", "jpeg", "png", "gif", "webp", "bmp", "heic", "heif", "avif", "tif", "tiff", "svg", "mp4", "mov", "webm", "mkv", "avi", "m4v", "pdf", "url"];

/** What a folder holds: {root, media: [{file, dirs, name}], other: [...], skipped}. `dirs`: the folder path below the root. */
function folderPlan(files) {
  const out = { root: "", media: [], other: [], skipped: 0 };
  for (const f of files) {
    const parts = (f.webkitRelativePath || f.name).split("/").filter(Boolean);
    if (!out.root) out.root = parts.length > 1 ? parts[0] : "";
    const name = parts[parts.length - 1] || "";
    const low = name.toLowerCase();
    if (parts.some((p) => p.startsWith(".")) || low === "thumbs.db" || low === "desktop.ini" || low.endsWith(".part") || !f.size) { out.skipped++; continue; }
    const dot = name.lastIndexOf(".");
    const ext = dot > 0 ? name.slice(dot + 1).toLowerCase() : "";
    const e = { file: f, dirs: parts.slice(1, -1), name: dot > 0 ? name.slice(0, dot) : name, ext };
    (FOLDER_MEDIA.includes(ext) ? out.media : out.other).push(e);
  }
  return out;
}

/** The folder for a path below the root: one with that name under that parent if there is one, else a new one. That name is
 *  one that looks the same (a folder may be stored with the letters of its name apart), the one spelled exactly so first. */
async function folderFor(made, parent, name) {
  const key = (parent || "") + "/" + name;
  if (made.has(key)) return made.get(key);
  const typed = composedName(name);
  const same = DS.folders().filter((f) => (f.parent || null) === (parent || null) && composedName(f.name) === typed && !isClosed(f.id));
  const have = same.find((f) => f.name === name) || same[0];
  const id = have ? have.id : (await DS.createFolder(typed, parent || null)).id;
  made.set(key, id);
  return id;
}

async function webFolderImport(files) {
  if (publicAddRefused()) return;
  const p = folderPlan(files);
  const size = (l) => l.reduce((n, e) => n + e.file.size, 0);
  const dirs = new Set(p.media.concat(p.other).map((e) => e.dirs.join("/")).filter(Boolean));
  let settle = () => {};
  const sh = openSheet(`<div class="dialog" id="wfi-sheet"><span class="dlg-ic">${ico("folder")}</span><h3>${t("폴더 가져오기")}</h3>
      <p class="body-text">${esc(t("'{0}' 폴더가 스크랩북 맨 위의 폴더가 되고, 하위 폴더도 같은 모양으로 만들어집니다. 파일은 이 기기에서 암호화해서 추가합니다", p.root || t("폴더")))}</p>
      <div class="group">
        <div class="row" id="wfi-files"><span class="lbl">${t("그림·동영상·PDF·링크")}</span><span class="v">${p.media.length.toLocaleString()} · ${fmtSize(size(p.media))}</span></div>
        <div class="row"><span class="lbl">${t("하위 폴더")}</span><span class="v">${dirs.size.toLocaleString()}</span></div>
        ${p.skipped ? `<div class="row"><span class="lbl">${t("가져오지 않음 (숨김·시스템 파일)")}</span><span class="v">${p.skipped.toLocaleString()}</span></div>` : ""}
      </div>
      ${p.other.length ? `<label class="dlg-toggle"><input type="checkbox" id="wfi-all"><span>${esc(t("다른 파일도 가져오기"))} (${p.other.length.toLocaleString()}, ${fmtSize(size(p.other))})</span></label>` : ""}
      <div class="actions"><button class="btn st" id="wfi-no">${t("취소")}</button><button class="btn primary st" id="wfi-go" ${p.media.length || p.other.length ? "" : "disabled"}>${t("가져오기")}</button></div></div>`, () => settle(null), { cls: "dlg", label: t("폴더 가져오기") });
  sh.id = "folder-import-web";
  // Closed any way (back, a tap outside): nothing happens.
  const go = await new Promise((res) => {
    settle = res;
    $("#wfi-no", sh).onclick = () => closeTop();
    $("#wfi-go", sh).onclick = () => { persistOnFirstAdd(); const all = !!($("#wfi-all", sh) || {}).checked; res({ all }); closeTop(); };
  });
  if (!go || !(await confirmTemporaryAdd())) return;
  const list = go.all ? p.media.concat(p.other) : p.media;
  if (!(await confirmSpaceForAdd(list.map((e) => e.file))) || !(await confirmTooBigForAdd(list.map((e) => e.file)))) return;
  const pr = lateProgress({ title: "wfi-title", bar: "wfi-bar", name: "wfi-name" }, list.length, (n) => t("가져오는 중… {0}/{1}", n, list.length), "folder-import-progress");
  const made = new Map();
  let added = 0, merged = 0, failed = 0, lastErr = null;
  try {
    const root = await folderFor(made, null, p.root || t("가져온 폴더"));
    for (let i = 0; i < list.length; i++) {
      const e = list[i];
      const path = [...e.dirs, e.file.name].join("/");
      pr.step(i, path);
      try {
        let fid = root;
        for (const d of e.dirs) fid = await folderFor(made, fid, d);
        let url = "";
        if (e.ext === "url" && e.file.size < 1 << 20) url = ((await e.file.text()).match(/^\s*URL=(.+)$/m) || [, ""])[1].trim();
        await DS.addFile(e.file, { folders: [fid], tags: [], name: e.name, added: e.file.lastModified || 0, url });
        if (DS.lastAddMerged()) merged++; else added++;
      } catch (x) { failed++; lastErr = x; }
      pr.step(i + 1, path);
    }
  } finally {
    await pr.done();
    await DS.reload();
  }
  if (added && APP()) appAdded();
  toast(t("새로 추가 {0} · 이미 있던 파일 {1}", added, merged) + (failed ? " · " + t("{0}개는 올리지 못했습니다", failed) + (lastErr ? ": " + lastErr.message : "") : ""), failed ? "err" : "ok");
}

/** After a share or upload: quick folder + tag assignment. A closed locked folder asks for its password when it is picked. */
function openSavedSheet(ids, extra = {}) {
  const items = ids.map(entryOf).filter(Boolean);
  if (!items.length) return;
  const sel = new Set(items[0].folders), before = new Set(sel);
  const sh = openSheet(`<h3 class="saved-h">${ico("check")}${t("{0}개 저장됨", items.length)}</h3>
    <div class="shared-thumbs">${items.map((it) => it.has_thumb ? `<img data-t="${esc(it.id)}">` : `<div class="ph"></div>`).join("")}</div>
    ${extra.note ? `<div class="note-line" style="word-break:break-all">${esc(extra.note)}</div>` : ""}
    <div class="field"><label>${t("폴더")}</label><div class="chips wrap" id="s-f"></div></div>
    <div class="field"><label>${t("태그")}</label><div id="s-t"></div></div>
    <div class="actions"><button class="btn st" id="s-view">${ico("eye")}${t("보기")}</button><button class="btn primary st" id="s-ok">${ico("check")}${t("완료")}</button></div>`);
  sh.querySelectorAll("[data-t]").forEach((img) => { const it = entryOf(img.dataset.t); if (!it) return; const u = DS.thumb(it, "s" + it.id); if (u && u.then) u.then((x) => { if (x) img.src = x; }); else if (u) img.src = u; });
  const drawF = () => {
    const byUse = DS.folders().filter((f) => !f.parent || !isClosed(f.parent)).sort( // (not the folders inside a closed locked one)
      (a, b) => folderCount(b.id) - folderCount(a.id));
    $("#s-f", sh).innerHTML = byUse.map((f) => `<button class="chip st ${sel.has(f.id) ? "on" : ""}" data-f="${esc(f.id)}" aria-pressed="${sel.has(f.id)}">${ico(f.locked ? (f.open ? "unlock" : "lock") : "folder")}<span class="ct">${esc(f.name)}</span></button>`).join("") +
      `<button class="chip add st" id="s-fnew">${ico("folderPlus")}${t("새 폴더")}</button>`;
    sh.querySelectorAll("[data-f]").forEach((b) => (b.onclick = async () => { const id = b.dataset.f; if (isClosed(id)) { if (!(await openLocksFor([id]))) return; sel.add(id); } else if (sel.has(id)) sel.delete(id); else sel.add(id); drawF(); }));
    $("#s-fnew", sh).onclick = async () => { const f = await newFolder(null); if (f) { sel.add(f.id); drawF(); } };
  };
  drawF();
  const ti = tagInput($("#s-t", sh), []);
  const apply = async () => {
    const tags = ti.get();
    const fset = [...sel];
    try {
      await DS.edit(items.map((i) => i.id), { add_folders: fset, remove_folders: [...before].filter((f) => !sel.has(f)), add_tags: tags });
    } catch (e) { toast(e.message, "err"); }
  };
  $("#s-ok", sh).onclick = async () => { await apply(); closeTop(); toast(t("저장했습니다"), "ok"); };
  $("#s-view", sh).onclick = async () => {
    await apply();
    closeTop();
    setTimeout(() => { setView("recent"); openViewer(S.list.findIndex((i) => i.id === items[0].id)); }, 300);
  };
}

/** A web address kept as such (shared, typed, or a dropped picture the browser was not allowed to fetch). Most sites
 *  refuse another page's download (CORS) and no proxy may see it: an address-only item is saved, and a desktop
 *  fills in the picture later. */
async function importUrl(url, title, note, base) {
  if (publicAddRefused() || !(await openLocksFor((base || {}).folders))) return;
  if (NATIVE()) return appAddAddresses([url], base); // this device fetches it itself (5k-app.js)
  if (!(await confirmTemporaryAdd())) return;
  const id = await DS.addAddress(url, { ...(base || {}), name: title || "", annotation: note || "" });
  await DS.reload();
  toast(t("지금은 주소만 저장했습니다. 그림은 나중에 받아 옵니다"));
  setTimeout(() => openSavedSheet([id], { note: url }), 300);
  return id;
}

/** "Import from a web address" on the phone: asks for the address, then saves it like a shared one. */
async function phoneImportUrlAsk() {
  if (!canAddHere(false) || publicAddRefused()) return;
  const url = await askText({ title: t("웹 주소에서 가져오기"), placeholder: "https://", icon: "link", ok: t("가져오기"),
    check: async (v) => (/^https?:\/\//i.test(v.trim()) ? "" : t("http:// 또는 https://로 시작하는 주소를 넣어 주세요")) });
  if (url) await importUrl(url.trim(), "", "", uploadDefaults()).catch((e) => toast(e.message, "err"));
}

/**
 * The phone's add button (bottom right): the same entries as the desktop's add menu in its narrow
 * layout (7-desktop.js openAddMenu): pick photos and videos, paste, import from a web address, a new mood board,
 * and below a line the folder import (where the desktop has its imports).
 * The file and folder pickers open inside the tap itself (browsers allow it only there); the others open once this
 * sheet has closed (paste and the address question need the screen free of layers, as the "more" sheet's entries do).
 */
function openAddSheet() {
  if (!DS.ready() || layers.length || S.selecting || publicAddRefused()) return;
  const sh = openSheet(`<h3>${t("추가")}</h3>
    <div class="list">
      <button class="nav st" id="a-files">${ico("image")}<span class="lbl">${t("사진·동영상 선택…")}</span></button>
      ${APP() ? `<button class="nav st" id="a-docs">${ico("plus")}<span class="lbl">${t("파일 추가…")}</span></button>` : ""}
      <button class="nav st" id="a-paste">${ico("paste")}<span class="lbl">${t("붙여넣기")}</span></button>
      <button class="nav st" id="a-url">${ico("link")}<span class="lbl">${t("웹 주소에서 가져오기…")}</span></button>
      <button class="nav st" id="a-board">${ico("board")}<span class="lbl">${t("새 보드")}</span></button>
    </div>
    ${DESK() ? "" : `<div class="list" style="margin-top:10px"><button class="nav st" id="a-folder">${ico("folder")}<span class="lbl">${t("폴더 가져오기…")}</span></button></div>`}`, null, { label: t("추가") });
  $("#a-files", sh).onclick = () => { if (APP()) appPickPhotos(); else $("#picker").click(); closeTop(); }; // (5k-app.js)
  const docs = $("#a-docs", sh); // the webview's own picker: files, the camera
  if (docs) docs.onclick = () => { $("#picker").click(); closeTop(); };
  $("#a-paste", sh).onclick = () => { closeTop(); setTimeout(() => pasteButton(), 300); };
  $("#a-url", sh).onclick = () => { closeTop(); setTimeout(() => phoneImportUrlAsk().catch((e) => toast(e.message, "err")), 300); };
  $("#a-board", sh).onclick = () => { closeTop(); whenSettled(() => boardCreate()); }; // 8d-board-add.js
  const fo = $("#a-folder", sh);
  if (fo) fo.onclick = () => { $("#dir-picker").click(); closeTop(); };
}

/**
 * What a share would save, to be confirmed: the worker cannot tell every web page's POST from the system's
 * share sheet (sw.js), so nothing is saved unasked.
 */
function confirmShare(files, url) {
  const shown = (s, max) => { const c = [...s.replace(/[\p{Cc}\p{Cf}]/gu, "")]; return c.length > max ? c.slice(0, max).join("") + "…" : c.join(""); };
  const lines = [];
  if (files.length) {
    lines.push(t("파일 {0}개 · {1}", files.length, fmtSize(files.reduce((a, f) => a + f.size, 0))));
    for (const f of files.slice(0, 5)) lines.push(shown(f.name, 80));
    if (files.length > 5) lines.push(t("외 {0}개", files.length - 5));
  }
  if (url) lines.push(shown(url, 200));
  lines.push("", t("직접 공유한 것이 아니면 취소하세요"));
  return askConfirm({ title: t("공유받은 항목을 저장할까요?"), body: lines.join("\n"), ok: t("저장"), icon: "download" });
}

/** How long a share the service worker parked waits to be saved (sw.js SHARE_TTL): older ones are dropped unasked. */
const SHARE_TTL = 24 * 3600 * 1000;
const shareExpired = (stamp) => !(Date.now() - Number(stamp) < SHARE_TTL);
const shareStampOf = (req) => new URL(req.url).pathname.split("/")[2] || "";

/** Files parked by the service worker after an Android share. */
async function processParkedShare(stamp) {
  history.replaceState(null, "", "/");
  const cache = await caches.open("gleanash-share");
  const keys = (await cache.keys()).filter((r) => shareStampOf(r) === stamp);
  if (!keys.length) return;
  if (shareExpired(stamp)) { for (const k of keys) await cache.delete(k); return; }
  let meta = { title: "", text: "", url: "" };
  const files = [];
  for (const k of keys) {
    const res = await cache.match(k);
    if (k.url.endsWith("/meta")) meta = await res.json();
    else {
      const blob = await res.blob();
      files.push(new File([blob], decodeURIComponent(res.headers.get("X-Name") || "") || "shared", { type: res.headers.get("Content-Type") || blob.type }));
    }
  }
  const url = meta.url || ((meta.text || "").match(/https?:\/\/\S+/) || [""])[0];
  const note = (meta.text || "").replace(url, "").trim();
  const drop = async () => { for (const k of keys) await cache.delete(k); };
  try {
    if (!files.length && !url) toast(t("공유된 내용에 저장할 것이 없습니다"));
    else if (!(await confirmShare(files, url))) { /* refused: dropped */ }
    else if (files.length) await uploadFiles(files, { url, annotation: note, folders: [], tags: [] }, { note: url });
    else await importUrl(url, meta.title, note);
    await drop();
  } catch (e) {
    toast(t("저장 실패: {0} (앱을 다시 열면 재시도합니다)", e.message));
  }
}

async function handleIncoming() {
  // A public-PC session leaves Cache Storage alone: what a share parked there is the normal library's, and opening it makes it.
  const shares = !publicPc() && !NATIVE() && !L.demo && "caches" in window; // (a picture parked there is the connected library's)
  const q = new URLSearchParams(location.search);
  if (shares && q.get("share")) return processParkedShare(q.get("share"));
  if (shares) {
    const cache = await caches.open("gleanash-share");
    const keys = await cache.keys();
    for (const k of keys) if (shareExpired(shareStampOf(k))) await cache.delete(k); // left behind a day ago: never asked about again
    const stamp = keys.map(shareStampOf).find((s) => s && !shareExpired(s));
    if (stamp) return processParkedShare(stamp);
  }
  const h = new URLSearchParams(location.hash.slice(1));
  if (h.has("upload")) { history.replaceState(null, "", "/"); $("#picker").click(); }
  else if (h.get("view")) { history.replaceState(null, "", "/"); setView(h.get("view")); }
}
