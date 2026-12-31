// ------------------------------------------------------------------ viewer (swipe, pinch, double tap; on the desktop wheel zoom, drag, arrows, Esc)
// ------------------------------------------------------------------ PDF reading position (this device only)
// The position a PDF was left at is kept in localStorage (`pdfPos`), keyed by the shown item id:
// {page, offset (0..1 within the page), zoom, at, ch (the original's content hash)}. It is never
// synced (the records do not change), and an item in a locked folder (or under one) leaves no
// entry here, so what was read and how far does not stay in plain storage. Only the 200 most
// recent entries are kept; page 1 at offset 0 is nothing read yet, so no entry is kept for it.
/** Smallest zoom of the picture and PDF viewer: 10% of the fitted picture or page width. */
const VIEWER_ZOOM_MIN = 0.1;
const PDF_POS_KEY = "pdfPos", PDF_POS_MAX = 200;
function pdfPosAll() {
  try {
    const x = JSON.parse(localStorage.getItem(PDF_POS_KEY) || "{}");
    return x && typeof x === "object" && !Array.isArray(x) ? x : {};
  } catch (_) { return {}; }
}
function pdfPosSave(all) {
  try {
    if (Object.keys(all).length) localStorage.setItem(PDF_POS_KEY, JSON.stringify(all));
    else localStorage.removeItem(PDF_POS_KEY);
  } catch (_) { /* private mode: for this opening only */ }
}
function pdfPosRemove(id) {
  if (!id) return;
  const all = pdfPosAll();
  if (Object.prototype.hasOwnProperty.call(all, id)) { delete all[id]; pdfPosSave(all); }
}
const pdfPosNum = (v, lo, hi) => typeof v === "number" && Number.isFinite(v) && v >= lo && v <= hi;
/** A stored entry of the expected shape (an old or broken value is dropped). */
const pdfPosOk = (v) => !!v && typeof v === "object" && Number.isInteger(v.page) && v.page >= 1 && v.page <= 100000 &&
  pdfPosNum(v.offset, 0, 1) && pdfPosNum(v.zoom, VIEWER_ZOOM_MIN, 8) && pdfPosNum(v.at, 0, 1e15) && typeof v.ch === "string";
/** Is the item in a locked folder, or in a folder inside one? (Opened or closed: any lock counts.) */
function pdfPosLocked(it) {
  if (!it) return false;
  if (it.vault) return true;
  for (const fid of it.folders || []) {
    const seen = new Set();
    for (let f = folderOf(fid); f && !seen.has(f.id); f = f.parent ? folderOf(f.parent) : null) {
      seen.add(f.id);
      if (f.locked) return true;
    }
  }
  return false;
}
/** The saved position for `it`, or null (a different content hash, a locked item, or a stale entry is dropped). */
function pdfPosRead(it, ch) {
  if (!it) return null;
  const id = it.id, h = ch || it.ch || "";
  if (pdfPosLocked(it)) { pdfPosRemove(id); return null; }
  const all = pdfPosAll();
  if (!Object.prototype.hasOwnProperty.call(all, id)) return null;
  const v = all[id];
  const stale = !pdfPosOk(v) || (!!v.ch && !!h && v.ch !== h) || (v.page === 1 && v.offset === 0);
  if (stale) { delete all[id]; pdfPosSave(all); return null; }
  return { page: v.page, offset: v.offset, zoom: v.zoom };
}
/** Remember where `it` was left (nothing for page 1 offset 0, nothing while it is in a locked folder). */
function pdfPosStore(it, st, ch) {
  if (!it || !st) return;
  const id = it.id;
  if (pdfPosLocked(it) || (st.page === 1 && st.offset === 0)) { pdfPosRemove(id); return; }
  if (!Number.isInteger(st.page) || st.page < 1 || st.page > 100000 || !pdfPosNum(st.offset, 0, 1) || !pdfPosNum(st.zoom, VIEWER_ZOOM_MIN, 8)) return;
  const all = pdfPosAll();
  all[id] = { page: st.page, offset: st.offset, zoom: st.zoom, at: Date.now(), ch: ch || it.ch || "" };
  const ids = Object.keys(all);
  if (ids.length > PDF_POS_MAX) {
    ids.sort((a, b) => ((all[a] && all[a].at) || 0) - ((all[b] && all[b].at) || 0));
    for (const k of ids.slice(0, ids.length - PDF_POS_MAX)) delete all[k];
  }
  pdfPosSave(all);
}
let pdfSweepTimer = 0, pdfSweepRunning = false, pdfSweepAgain = false;
/** Drop entries for items that no longer exist or are now in a locked folder (boot, library changes, cleanup). */
function pdfPosSweep() {
  if (typeof DS === "undefined" || !DS || !DS.ready || !DS.ready()) return;
  if (pdfSweepRunning) { pdfSweepAgain = true; return; }
  const all = pdfPosAll();
  const ids = Object.keys(all);
  if (!ids.length) return;
  const drop = (id) => {
    const v = all[id];
    return !pdfPosOk(v) || v.page === 1 && v.offset === 0;
  };
  let changed = false;
  const pending = [];
  for (const id of ids) {
    let it = null;
    try { it = (DS.get && DS.get(id)) || (DS.item && DS.item(id)); } catch (_) { it = null; }
    if (it && typeof it.then === "function") { pending.push({ id, p: it }); continue; }
    if (!it || pdfPosLocked(it) || drop(id)) { delete all[id]; changed = true; }
  }
  if (!pending.length) { if (changed) pdfPosSave(all); return; }
  pdfSweepRunning = true;
  Promise.all(pending.map(async ({ id, p }) => {
    let it = null;
    try { it = await p; } catch (_) { it = null; }
    return { id, it };
  })).then((rows) => {
    let ch = changed;
    for (const { id, it } of rows) {
      if (!Object.prototype.hasOwnProperty.call(all, id)) continue;
      if (!it || pdfPosLocked(it) || drop(id)) { delete all[id]; ch = true; }
    }
    if (ch) pdfPosSave(all);
  }).finally(() => {
    pdfSweepRunning = false;
    if (pdfSweepAgain) { pdfSweepAgain = false; pdfPosSweep(); }
  });
}
/** Sweep soon: synchronously on the web (library lookups are in memory), shortly after on the desktop. */
function pdfPosSweepSoon() {
  if (typeof DS === "undefined" || !DS || !DS.ready || !DS.ready()) return;
  if (DS.kind === "wasm") { pdfPosSweep(); return; }
  clearTimeout(pdfSweepTimer);
  pdfSweepTimer = setTimeout(() => { pdfSweepTimer = 0; pdfPosSweep(); }, 300);
}

/**
 * `opts.list`: the viewer walks this list instead of the grid's (`S.list`), which it then leaves alone: the items of a
 * mood board (8-board.js). Without it a mood board's card opens the board screen, not the viewer.
 */
function openViewer(index, opts = {}) {
  if (index < 0) return;
  if (!opts.list && S.list[index] && S.list[index].board) return openBoard(S.list[index].id);
  const seq = opts.list ? { list: opts.list } : S;
  let idx = index;
  const v = document.createElement("div");
  v.className = "viewer";
  v.setAttribute("role", "dialog");
  v.setAttribute("aria-modal", "true");
  // Back, counter and "more" over the photo; the info
  // sheet opens from "more" or by swiping the photo up.
  v.innerHTML = `
    <h2 class="sr-only" id="v-title"></h2>
    <div class="stage"><div class="track" id="v-track"></div></div>${DESK() ? `<div class="v-drag" id="v-drag"></div>` : ""}
    <div class="vtop">
      <button class="rbtn photo st" id="v-back" aria-label="${DESK() ? t("닫기") : t("뒤로")}">${ico(DESK() ? "close" : "back")}</button><span class="sp"></span>
      <span class="pill photo" id="v-sub"></span><span class="sp"></span>
      <button class="rbtn photo st" id="v-more" aria-label="${t("더 보기")}">${ico("more")}</button>
    </div>
    <button class="pill photo v-orig" id="v-orig" type="button" hidden></button>
    <div class="v-src" id="v-src"></div>
    <div class="v-pdf" id="v-pdf" hidden>
      <label class="v-pdf-page"><input id="v-pdf-page" type="number" min="1" value="1" inputmode="numeric" aria-label="${t("쪽")}"><span class="v-pdf-of" aria-hidden="true">/</span><span id="v-pdf-total">0</span></label>
      <button class="v-pdf-b st" id="v-pdf-find" type="button" aria-label="${t("찾기")}" title="${t("찾기")}">${ico("search")}</button>
      <button class="v-pdf-b st" id="v-pdf-toc" type="button" aria-label="${t("목차")}" title="${t("목차")}" hidden>${ico("toc")}</button>
      <span class="v-pdf-sep" aria-hidden="true"></span>
      <button class="v-pdf-b st" id="v-pdf-out" type="button" aria-label="${t("축소")}" title="${t("축소")}">${ico("minus")}</button>
      <button class="v-pdf-pct st" id="v-pdf-pct" type="button" aria-label="${t("맞추기")}" title="${t("맞추기")}">100%</button>
      <button class="v-pdf-b st" id="v-pdf-in" type="button" aria-label="${t("확대")}" title="${t("확대")}">${ico("plus")}</button>
    </div>
    <div class="v-pdf-find" id="v-pdf-findbar" hidden>
      <input id="v-pdf-fq" type="text" maxlength="200" autocomplete="off" spellcheck="false" inputmode="search" placeholder="${t("찾을 내용")}" aria-label="${t("찾기")}">
      <span class="v-pdf-fcount" id="v-pdf-fcount" aria-live="polite"></span>
      <button class="v-pdf-b st" id="v-pdf-fprev" type="button" aria-label="${t("이전")}" title="${t("이전")}">${ico("back")}</button>
      <button class="v-pdf-b st" id="v-pdf-fnext" type="button" aria-label="${t("다음")}" title="${t("다음")}">${ico("chev")}</button>
      <button class="v-pdf-b st" id="v-pdf-fclose" type="button" aria-label="${t("닫기")}" title="${t("닫기")}">${ico("close")}</button>
    </div>
    <aside class="v-pdf-toc" id="v-pdf-tocpanel" hidden aria-label="${t("목차")}">
      <div class="v-pdf-toc-h"><b>${t("목차")}</b><button class="v-pdf-b st" id="v-pdf-toc-close" type="button" aria-label="${t("닫기")}" title="${t("닫기")}">${ico("close")}</button></div>
      <div class="v-pdf-toc-list" id="v-pdf-toc-list"></div>
    </aside>
    ${DESK() ? `<button class="v-side prev" id="v-prev" aria-label="${t("이전")}">${ico("back")}</button><button class="v-side next" id="v-next" aria-label="${t("다음")}">${ico("chev")}</button><span class="pill photo v-zoom" id="v-zoom" hidden></span>` : ""}`;
  document.body.appendChild(v);
  // The viewer covers the toolbar, so its top moves the window instead: the strip above the buttons, and the
  // row of back, counter and "more" between them. Presses there never reached the photo anyway.
  if (DESK()) { dragRegion($("#v-drag", v)); dragRegion($(".vtop", v)); }
  document.body.style.overflow = "hidden";
  setThemeColorViewer(true);
  const track = $("#v-track", v), stage = $(".stage", v);
  let z = { s: 1, x: 0, y: 0 }, base = null;

  // Originals come from the data source: decrypted here into short-lived object
  // URLs (phone), or streamed from the shell's protocol (desktop); released when leaving.
  let urls = [], fetches = [];
  /** An audio file's slide: a note, the name and the length, over the `<audio>` that plays it (no waveform: that would decode the whole file). */
  const audioHero = (it) => `<div class="aud-hero">${ico("music")}<p class="aud-name"><b>${esc(it.name)}</b></p><p class="aud-sub"><span>${esc((it.ext || "").toUpperCase())}</span><span class="aud-len"></span></p></div>`;
  /**
   * A link item: the preview large, under it the title, the site and "원본 링크에서 보기";
   * without a preview the link card. On an address `playableLink` knows, `.lk-media` has ▶ and is where the player goes
   * (with or without a preview).
   */
  const linkSlide = (it) => {
    const pend = it.pending ? `<p class="pending-note" data-pending="${esc(DS.pendingState(it.id))}">${DS.pendingState(it.id) === "fetching" ? t("데스크톱이 그림을 받아 오는 중입니다") : t("지금은 주소만 저장했습니다. 그림은 나중에 받아 옵니다")}</p>` : "";
    const src = sourceLink(it.url, "btn primary st");
    const acts = isPaperLink(it) ? `<div class="lk-acts">${src}${refindBtnHtml(it, "btn st")}</div>` : src;
    const play = playHtml(it);
    if (!it.has_thumb && !play) return `<div class="linkcard">${ico("link")}<p><b>${esc(it.name)}</b></p><p>${esc(it.url)}</p>${pend}${acts}</div>`;
    const site = siteName(it.url);
    const media = it.has_thumb ? `<img class="lk-img" data-thumb="${esc(it.id)}" alt="" draggable="false">` : ""; // (no preview yet: ▶ alone)
    return `<div class="lk"><div class="lk-media">${media}${play}</div>
      <div class="lk-cap"><p class="lk-title"><b>${esc(it.name)}</b></p>${site ? `<p class="lk-site">${esc(site)}</p>` : ""}${it.has_thumb ? "" : pend}${acts}</div></div>`;
  };
  // ---- the site's embedded player. Nothing is asked of the site until ▶ is pressed; the next `render` (another
  // slide) and closing the viewer take the iframe out.
  /**
   * ▶ on a link item whose address has a player this app can show, or without a network the note; "" otherwise.
   * An X post has no ▶ (it is often a picture, and X's preview of a video has one drawn in): a press on its preview opens
   * it (the gestures below; the button over it is for the keyboard), and without a preview there is a button with words.
   */
  const playHtml = (it) => {
    const e = playableLink(it.url);
    if (!e) return "";
    if (navigator.onLine === false) return `<p class="lk-offline">${t("인터넷에 연결하면 볼 수 있습니다")}</p>`;
    if (e.site === "x") return it.has_thumb ? `<button type="button" class="lk-play over" aria-label="${t("보기")}"></button>` : `<button type="button" class="lk-play words">${ico("eye")}${t("보기")}</button>`;
    return `<button type="button" class="lk-play" aria-label="${t("재생")}">${ico("play")}</button>`;
  };
  /** The player takes the preview's place. Its address is the one `embedLink` built, never the item's own. */
  const startEmbed = () => {
    const it = seq.list[idx], e = it && isLink(it) && playableLink(it.url);
    const box = track.children[1] && track.children[1].querySelector(".lk-media");
    if (!e || !box || box.querySelector("iframe")) return;
    const f = document.createElement("iframe");
    // The page sends no referrer; the player must get the app's origin or YouTube refuses to play (error 153).
    f.setAttribute("referrerpolicy", "strict-origin-when-cross-origin");
    f.setAttribute("allow", "autoplay; encrypted-media; picture-in-picture; fullscreen");
    f.setAttribute("allowfullscreen", "");
    f.setAttribute("sandbox", "allow-scripts allow-same-origin allow-presentation allow-popups allow-popups-to-escape-sandbox"); // (no top navigation)
    f.title = it.name;
    f.dataset.canon = e.canonical; // (what a drag out of the player is told by: 7-desktop.js ownEmbedDrop)
    f.dataset.vid = e.id;
    f.src = e.site === "x" ? `${e.embed}&theme=${themeNow()}&lang=${LANG === "zh" ? "zh-cn" : LANG}` : e.embed;
    box.classList.add("playing", e.site === "x" ? "post" : e.shorts ? "tall" : "wide");
    box.replaceChildren(f);
  };
  /** An X post says its height (what widgets.js would listen for; that script is not loaded into this page). */
  const onEmbedMessage = (ev) => {
    if (ev.origin !== "https://platform.twitter.com") return;
    const f = track.querySelector(".lk-media.post iframe");
    if (!f || ev.source !== f.contentWindow) return;
    const m = ev.data && ev.data["twttr.embed"];
    const h = m && m.method === "twttr.private.resize" && m.params && m.params[0] && m.params[0].height;
    if (typeof h === "number" && h > 0 && h <= 20000) f.style.height = Math.ceil(h) + "px";
  };
  /** The network went or came back: ▶ and the note swap (a player already there stays). */
  const onNetwork = () => {
    [...track.children].forEach((slide, k) => {
      const box = slide.querySelector(".lk-media:not(.playing)"), it = seq.list[idx + k - 1];
      if (!box || !it) return;
      box.querySelector(".lk-play, .lk-offline")?.remove();
      box.insertAdjacentHTML("beforeend", playHtml(it));
    });
  };
  window.addEventListener("message", onEmbedMessage);
  window.addEventListener("online", onNetwork);
  window.addEventListener("offline", onNetwork);
  /** What a link item's slide is drawn from: unchanged, it is left alone (a player goes on playing). */
  const linkKey = (it) => JSON.stringify([it.url, it.name, it.has_thumb, it.fk, it.pending]);
  let drawn = "";
  /** The button of a file card: save (the web), the share sheet (the iPhone app), or open with the default app / export (desktop). */
  const saveLabel = (it) => (!DESK() ? (NATIVE() ? t("공유") : t("저장")) : openableItem(it) ? t("기본 앱으로 열기") : t("내보내기…"));
  const saveClick = (it) => {
    if (DESK() && !openableItem(it)) return exportItems([it.id]);
    (DESK() ? DS.openExternal(it.id) : DS.save(it)).catch((e) => toast(e.message, "err"));
  };
  /** The button under any other item that came from a web page (a link item has it on its slide). */
  const paintSource = (it) => {
    const box = $("#v-src", v);
    box.innerHTML = isLink(it) ? "" : sourceLink(it.url, "pill photo st");
    box.classList.toggle("over-bar", isMedia(it));
    box.classList.toggle("over-pdf", isPdf(it)); // (above the PDF's bar, and hidden with it)
  };
  const slideHtml = (it) => {
    if (!it) return "";
    if (it.board) return `<div class="linkcard">${ico("board")}<p><b>${esc(it.name)}</b></p><p>${esc(t("보드 · {0}", it.board.n))}</p><button class="btn primary" data-board="${esc(it.id)}">${t("보드 열기")}</button></div>`;
    if (isLink(it)) return linkSlide(it);
    if (isPdf(it)) return `<div class="pdf-view" data-pdf="${esc(it.id)}"></div>`;
    // (the shell serves originals from another origin: without `crossorigin` a frame drawn from the video could not be read back)
    if (isVideo(it)) return `<video data-orig="${esc(it.id)}" playsinline${DS.kind === "tauri" ? ' crossorigin="anonymous"' : ""}></video>`;
    if (isAudio(it)) return `${audioHero(it)}<audio data-orig="${esc(it.id)}" preload="metadata"></audio>`;
    if ((it.mime || "").startsWith("image/") && !["heic", "heif", "tiff", "tif"].includes(it.ext)) return `<img data-orig="${esc(it.id)}" alt="" draggable="false">`;
    if (it.has_thumb) return `<img data-thumb="${esc(it.id)}" alt="" draggable="false">`;
    // The desktop's button opens the file with the default app, or exports a type that would be run, not opened.
    return `<div class="linkcard"><p><b>${esc((it.ext || t("파일")).toUpperCase())}</b></p><p>${esc(it.name)}</p><button class="btn primary" data-save="${esc(it.id)}">${saveLabel(it)}</button></div>`;
  };
  // ---- PDF documents: the bytes go to the isolated render frame (4e-pdf.js), which owns the
  // continuous scroll, the page canvases and text layers, find and the zoom gestures; this side
  // adds the page/zoom/find controls, the outline panel, the password and link prompts, the fetch
  // with progress, and the reading position.
  const pdfBar = $("#v-pdf", v);
  const pdfPageIn = $("#v-pdf-page", v);
  const pdfTotalEl = $("#v-pdf-total", v);
  const pdfZoomEl = $("#v-pdf-pct", v);
  const pdfOut = $("#v-pdf-out", v);
  const pdfIn = $("#v-pdf-in", v);
  const pdfFindBtn = $("#v-pdf-find", v), pdfFindBar = $("#v-pdf-findbar", v), pdfFindIn = $("#v-pdf-fq", v);
  const pdfFindCount = $("#v-pdf-fcount", v), pdfFindPrev = $("#v-pdf-fprev", v), pdfFindNext = $("#v-pdf-fnext", v), pdfFindClose = $("#v-pdf-fclose", v);
  const pdfTocBtn = $("#v-pdf-toc", v), pdfTocPanel = $("#v-pdf-tocpanel", v), pdfTocList = $("#v-pdf-toc-list", v), pdfTocClose = $("#v-pdf-toc-close", v);
  let pdf = null, pdfToken = 0, pdfState = null, pdfPwPrompt = false;
  let pdfItem = null, pdfCh = "", pdfRestoring = false, pdfSaveTimer = 0;
  let pdfOutline = [], pdfTocOpen = false, pdfFindOpen = false, pdfFindQ = "", pdfFindSeq = 0, pdfFindTimer = 0;
  let pdfFindBusy = false, pdfFindState = { index: 0, total: 0, page: 0 };
  const resetPdfTools = () => {
    pdfFindSeq++; clearTimeout(pdfFindTimer); pdfFindTimer = 0;
    pdfFindOpen = false; pdfFindQ = ""; pdfFindBusy = false; pdfFindState = { index: 0, total: 0, page: 0 };
    if (pdfFindBar) pdfFindBar.hidden = true;
    if (pdfFindIn) pdfFindIn.value = "";
    if (pdfFindCount) pdfFindCount.textContent = "";
    pdfOutline = []; pdfTocOpen = false;
    if (pdfTocBtn) pdfTocBtn.hidden = true;
    if (pdfTocPanel) pdfTocPanel.hidden = true;
    if (pdfTocList) pdfTocList.replaceChildren();
  };
  /** Base64 SHA-256 of the PDF bytes (the content hash the web items carry; the desktop's item has none). */
  const pdfHash = async (bytes) => {
    try { return HCrypto.b64e(new Uint8Array(await crypto.subtle.digest("SHA-256", bytes))); } catch (_) { return ""; }
  };
  const pdfErrorText = (code) => code === "password"
    ? t("이 PDF는 비밀번호가 걸려 있어 열 수 없습니다. 파일을 저장해 다른 앱에서 여세요")
    : t("PDF를 열 수 없습니다. 파일이 손상되었거나 지원하지 않는 형식입니다");
  /** The item as it is shown now (after a merge, under the shown id; folders may have changed). */
  const pdfItemNow = (it) => {
    if (!it) return null;
    try {
      const fid = DS.follow ? DS.follow(it.id) : it.id;
      return entryOf(fid) || entryOf(it.id) || (fid !== it.id ? { ...it, id: fid } : it);
    } catch (_) { return it; }
  };
  /** Write the current position now (leaving the slide, closing, hidden page). */
  const flushPdfPos = () => {
    clearTimeout(pdfSaveTimer); pdfSaveTimer = 0;
    if (!pdfItem || !pdfState || pdfRestoring) return;
    const cur = pdfItemNow(pdfItem) || pdfItem;
    pdfPosStore(cur, pdfState, cur.ch || pdfCh);
  };
  const schedulePdfSave = () => {
    if (!pdfItem || !pdfState || pdfRestoring) return;
    clearTimeout(pdfSaveTimer);
    pdfSaveTimer = setTimeout(() => { pdfSaveTimer = 0; flushPdfPos(); }, 1000);
  };
  const closePdf = () => {
    flushPdfPos();
    clearTimeout(pdfSaveTimer); pdfSaveTimer = 0;
    pdfToken++;
    if (pdf) { try { pdf.close(); } catch (_) { /* gone */ } pdf = null; }
    pdfState = null;
    pdfItem = null;
    pdfCh = "";
    pdfRestoring = false;
    pdfPwPrompt = false;
    if (pdfBar) pdfBar.hidden = true;
    resetPdfTools();
  };
  const updatePdfUi = (st) => {
    pdfState = st;
    if (!pdfBar || !pdfState) return;
    pdfBar.hidden = false;
    if (pdfTotalEl) pdfTotalEl.textContent = String(st.pages || 0);
    if (pdfPageIn) {
      pdfPageIn.max = String(st.pages || 0);
      if (document.activeElement !== pdfPageIn) pdfPageIn.value = String(st.page || 1);
    }
    if (pdfZoomEl) pdfZoomEl.textContent = Math.round((st.zoom || 1) * 100) + "%";
    if (pdfOut) pdfOut.disabled = (st.zoom || 1) <= VIEWER_ZOOM_MIN + 0.001;
    if (pdfIn) pdfIn.disabled = (st.zoom || 1) >= 7.999;
  };
  const pdfShowError = (slide, it, code) => {
    const box = slide.querySelector(".pdf-view");
    if (box) box.remove();
    slide.querySelector(".pdf-err")?.remove();
    const card = document.createElement("div");
    card.className = "linkcard pdf-err";
    card.innerHTML = `<p><b>${esc((it.ext || t("파일")).toUpperCase())}</b></p><p>${esc(it.name)}</p><p class="pdf-msg">${esc(pdfErrorText(code))}</p><button class="btn primary" type="button">${esc(saveLabel(it))}</button>`;
    card.querySelector("button").onclick = () => saveClick(it);
    slide.appendChild(card);
  };
  const confirmPdfLink = async (u, alive) => {
    if (!alive()) return;
    const ok = await askConfirm({ title: t("PDF의 링크 열기"), body: u, ok: t("열기"), icon: "globe" });
    if (!ok || !alive()) return;
    if (NATIVE()) return openSource(u);
    const w = window.open(u, "_blank", "noopener,noreferrer");
    if (!w) {
      const a = document.createElement("a");
      a.href = u; a.target = "_blank"; a.rel = "noopener noreferrer";
      document.body.appendChild(a); a.click(); a.remove();
    }
  };
  // ---- PDF find and outline (the frame searches and returns page-numbered matches; everything from
  // the PDF is shown as text, never as HTML).
  const pdfFindButtons = () => {
    const off = pdfFindBusy || !pdfFindState.total;
    if (pdfFindPrev) pdfFindPrev.disabled = off;
    if (pdfFindNext) pdfFindNext.disabled = off;
  };
  const setPdfFindCount = (s) => { if (pdfFindCount) pdfFindCount.textContent = s; };
  const closePdfFind = () => {
    if (!pdfFindOpen && pdfFindBar && pdfFindBar.hidden) return;
    pdfFindSeq++; clearTimeout(pdfFindTimer); pdfFindTimer = 0;
    pdfFindOpen = false; pdfFindBusy = false; pdfFindQ = ""; pdfFindState = { index: 0, total: 0, page: 0 };
    if (pdfFindBar) pdfFindBar.hidden = true;
    setPdfFindCount("");
    pdfFindButtons();
    if (pdf) pdf.find("", 0).catch(() => {});
  };
  // The PDF's bars come and go with the rest of the viewer's controls (`chrome-off`, as over a picture or a
  // video). A phone: one tap in the page shows or hides them, and scrolling to read hides them (the frame
  // tells both: `onTap`, `onScrolled`). The desktop: deskViewerUi, the pointer at an edge of the window, also
  // over the frame (`onPointer`). An open find bar or contents panel keeps them on screen.
  const pdfHold = () => pdfFindOpen || pdfTocOpen;
  const pdfChromeOn = () => { if (ui) ui.poke(); else v.classList.remove("chrome-off"); };
  const openPdfFind = () => {
    if (!pdf) return;
    pdfChromeOn();
    pdfFindOpen = true;
    if (pdfFindBar) pdfFindBar.hidden = false;
    if (pdfTocPanel) pdfTocPanel.hidden = true;
    pdfTocOpen = false;
    if (pdfFindIn) { pdfFindIn.focus(); pdfFindIn.select(); }
  };
  const runPdfFind = (dir) => {
    const h = pdf;
    if (!h || !pdfFindOpen) return;
    const q = pdfFindIn ? pdfFindIn.value : "";
    const run = ++pdfFindSeq;
    clearTimeout(pdfFindTimer); pdfFindTimer = 0;
    if (!q.trim()) {
      pdfFindBusy = false; pdfFindQ = ""; pdfFindState = { index: 0, total: 0, page: 0 };
      setPdfFindCount(""); pdfFindButtons();
      h.find("", 0).catch(() => {});
      return;
    }
    pdfFindBusy = true; pdfFindQ = q;
    setPdfFindCount(t("찾는 중…")); pdfFindButtons();
    h.find(q, dir, ({ page, pages }) => {
      if (run !== pdfFindSeq || h !== pdf) return;
      setPdfFindCount(t("찾는 중…") + " " + page + " / " + pages);
    }).then((res) => {
      if (run !== pdfFindSeq || h !== pdf) return;
      pdfFindBusy = false;
      pdfFindState = { index: res.index, total: res.total, page: res.page };
      setPdfFindCount(t("{0} / {1}개", res.index, res.total));
      pdfFindButtons();
    }, (err) => {
      if (run !== pdfFindSeq || h !== pdf) return;
      pdfFindBusy = false;
      if (!(err && err.code === "cancelled")) {
        pdfFindState = { index: 0, total: 0, page: 0 };
        setPdfFindCount(t("{0} / {1}개", 0, 0));
      }
      pdfFindButtons();
    });
  };
  const onPdfFindInput = () => {
    if (!pdf || !pdfFindOpen) return;
    clearTimeout(pdfFindTimer); pdfFindTimer = 0;
    const run = ++pdfFindSeq;
    pdf.find("", 0).catch(() => {}); // (cancel a search still running for the previous query)
    pdfFindBusy = true; pdfFindQ = ""; pdfFindState = { index: 0, total: 0, page: 0 };
    setPdfFindCount((pdfFindIn && pdfFindIn.value.trim()) ? t("찾는 중…") : "");
    pdfFindButtons();
    pdfFindTimer = setTimeout(() => {
      pdfFindTimer = 0;
      if (run === pdfFindSeq) runPdfFind(0);
    }, 220);
  };
  const closePdfToc = () => {
    pdfTocOpen = false;
    if (pdfTocPanel) pdfTocPanel.hidden = true;
  };
  const paintPdfToc = () => {
    if (!pdfTocList) return;
    pdfTocList.replaceChildren();
    const build = (items, depth) => {
      const ul = document.createElement("ul");
      ul.className = "v-pdf-toc-l";
      for (const it of items) {
        const li = document.createElement("li");
        const b = document.createElement("button");
        b.type = "button";
        b.className = "v-pdf-toc-item";
        b.style.paddingLeft = (12 + depth * 16) + "px";
        b.textContent = it.title;
        if (!it.page && !it.url) b.disabled = true;
        b.onclick = () => {
          if (it.page) {
            if (pdf) pdf.goto({ page: it.page, offset: 0 }).catch(() => {});
            closePdfToc();
          } else if (it.url) {
            confirmPdfLink(it.url, () => !!pdf && v.isConnected && isPdf(seq.list[idx]));
            closePdfToc();
          }
        };
        li.appendChild(b);
        if (Array.isArray(it.children) && it.children.length) li.appendChild(build(it.children, depth + 1));
        ul.appendChild(li);
      }
      return ul;
    };
    pdfTocList.appendChild(build(pdfOutline, 0));
  };
  const togglePdfToc = () => {
    if (!pdf || !pdfOutline.length) return;
    if (pdfTocOpen) { closePdfToc(); return; }
    closePdfFind();
    pdfChromeOn();
    pdfTocOpen = true;
    if (pdfTocPanel) pdfTocPanel.hidden = false;
    paintPdfToc();
  };
  const openPdfSlide = (slide, it, at) => {
    const box = slide.querySelector(".pdf-view");
    if (!box) return;
    const run = ++pdfToken;
    const alive = () => run === pdfToken && at === idx && v.isConnected && box.isConnected;
    let resume = null;
    if (pdfPosLocked(it)) pdfPosRemove(it.id); // (also dropped when the bytes are here, if the folder was locked in between)
    resetPdfTools();
    pdfItem = it;
    pdfCh = it.ch || "";
    pdfRestoring = false;
    clearTimeout(pdfSaveTimer); pdfSaveTimer = 0;
    const stateBox = document.createElement("div");
    stateBox.className = "vstate";
    stateBox.dataset.state = "fetching";
    stateBox.textContent = t("PDF를 여는 중…");
    slide.appendChild(stateBox);
    const fail = (code) => {
      if (!alive()) return;
      stateBox.remove();
      if (pdf) { try { pdf.close(); } catch (_) { /* gone */ } pdf = null; }
      pdfState = null;
      pdfItem = null;
      pdfCh = "";
      pdfRestoring = false;
      clearTimeout(pdfSaveTimer); pdfSaveTimer = 0;
      if (pdfBar) pdfBar.hidden = true;
      resetPdfTools();
      pdfShowError(slide, it, code);
    };
    const askPassword = (h) => {
      if (pdfPwPrompt) return;
      pdfPwPrompt = true;
      const wrong = stateBox.dataset.wrong === "1";
      askText({
        title: t("PDF 비밀번호"),
        body: wrong ? t("비밀번호가 틀렸습니다") : t("이 PDF는 비밀번호가 걸려 있습니다. 비밀번호를 넣어 주세요"),
        password: true, ok: t("열기"),
      }).then((pw) => {
        pdfPwPrompt = false;
        if (!alive() || h !== pdf) return;
        if (pw === null) return fail("password");
        stateBox.dataset.wrong = "1";
        h.unlock(pw);
      });
    };
    const openBytes = async (bytes) => {
      if (!alive()) return;
      const ch = it.ch || await pdfHash(bytes);
      if (!alive()) return;
      const cur = pdfItemNow(it) || it;
      pdfItem = cur;
      pdfCh = ch;
      resume = pdfPosRead(cur, ch); // (drops an entry for a locked item, a different hash, or page 1 offset 0)
      pdfRestoring = !!resume;
      stateBox.remove();
      // What the bars cover at the top and the bottom of the frame: the padding of its box (style.css `.pdf-view`).
      const pads = () => { const c = getComputedStyle(box); return { top: Math.round(parseFloat(c.paddingTop) || 0), bottom: Math.round(parseFloat(c.paddingBottom) || 0) }; };
      let h;
      h = pdfOpen(bytes, {
        viewer: true, parent: box, title: it.name, pads: pads(),
        // A phone or tablet browser (the desktop shell and a mouse do not count): the frame keeps its
        // height fit when the browser's own bars come and go (web/pdf-frame.js resizeViewer).
        touch: !DESK() && !!(window.matchMedia && matchMedia("(pointer: coarse)").matches),
        onView: (st) => {
          if (!alive() || h !== pdf) return;
          updatePdfUi(st);
          if (!pdfRestoring) schedulePdfSave();
        },
        onNav: (dir) => { if (alive() && h === pdf) go(dir); },
        onClose: () => {
          if (!alive() || h !== pdf) return;
          if (pdfFindOpen) closePdfFind();
          else if (pdfTocOpen) closePdfToc();
          else closeTop();
        },
        onFindKey: () => { if (alive() && h === pdf) openPdfFind(); },
        onTap: () => {
          if (!alive() || h !== pdf || ui) return;
          if (pdfTocOpen) return closePdfToc(); // (a tap beside the contents puts them away)
          if (!pdfFindOpen) v.classList.toggle("chrome-off");
        },
        onScrolled: () => {
          if (!alive() || h !== pdf || ui || pdfHold() || document.activeElement === pdfPageIn) return;
          v.classList.add("chrome-off");
        },
        onPointer: (x, y) => { if (alive() && h === pdf && ui) ui.pointAt(x, y); },
        onLink: (u) => { if (alive() && h === pdf) confirmPdfLink(u, alive); },
        onPassword: () => { if (alive() && h === pdf) askPassword(h); },
        onError: (code) => { if (alive() && h === pdf) fail(code); },
      });
      pdf = h;
      pdfItem = cur;
      const room = new ResizeObserver(() => { if (alive() && h === pdf) h.setPads(pads()); else room.disconnect(); }); // (a phone turned: other bars)
      room.observe(box);
      h.outline().then((items) => {
        if (!alive() || h !== pdf) return;
        pdfOutline = Array.isArray(items) ? items : [];
        if (pdfTocBtn) pdfTocBtn.hidden = !pdfOutline.length;
        if (pdfTocOpen) paintPdfToc();
      }, () => {});
      if (resume) {
        h.ready.then(({ pages }) => {
          if (!alive() || h !== pdf) return;
          const page = Math.max(1, Math.min(pages || 1, resume.page));
          return h.goto({ page, offset: resume.offset, zoom: resume.zoom }).then((s) => {
            if (!alive() || h !== pdf) return;
            pdfRestoring = false;
            updatePdfUi({ ...s, pages: pages || (pdfState && pdfState.pages) || 0 });
          }, () => {
            if (!alive() || h !== pdf) return;
            pdfRestoring = false;
            schedulePdfSave();
          });
        }, () => { if (alive() && h === pdf) pdfRestoring = false; });
      } else {
        h.ready.then(() => { if (alive() && h === pdf) { pdfRestoring = false; } }, () => { if (alive() && h === pdf) pdfRestoring = false; });
      }
      h.ready.catch((e) => { if (alive() && h === pdf) fail((e && e.code) || "open"); });
    };
    const readHeld = async () => {
      let blob = null;
      try { blob = await DS.heldPicture(it); } catch (_) { blob = null; }
      if (!blob) return null;
      try { return await blob.arrayBuffer(); } catch (_) { return null; }
    };
    (async () => {
      let bytes = await readHeld();
      if (bytes) { if (alive()) openBytes(bytes); return; }
      let o = null;
      try {
        o = await DS.original(it);
      } catch (e) {
        if (!alive()) return;
        if (!(e && e.code === "NotHere")) {
          toast((e && e.message) || String(e), "err");
          return fail("open");
        }
      }
      if (o) {
        try {
          if (!String(o.url).startsWith("blob:")) {
            const r = await fetch(o.url, { credentials: "omit" });
            if (r.ok) bytes = await r.arrayBuffer();
          }
        } catch (_) { bytes = null; } finally { if (o.done) o.done(); }
        if (!alive()) return;
        if (bytes) return openBytes(bytes);
        toast(pdfErrorText("open"), "err");
        return fail("open");
      }
      // Not on this device: fetch from a peer with the viewer's progress pill.
      const f = viewerFetchOriginal(slide, it, alive);
      fetches.push(f);
      try {
        const got = await f;
        if (!got || !alive()) return;
        if (got.done) got.done();
        bytes = await readHeld();
        if (!alive()) return;
        if (bytes) return openBytes(bytes);
        toast(pdfErrorText("open"), "err");
        return fail("open");
      } catch (e2) {
        if (!alive()) return;
        toast((e2 && e2.message) || String(e2), "err");
        fail("open");
      }
    })();
  };
  if (pdfPageIn) {
    const commitPage = () => {
      if (!pdf || !pdfState) return;
      const n = parseInt(pdfPageIn.value, 10);
      if (!Number.isFinite(n)) { pdfPageIn.value = String(pdfState.page || 1); return; }
      const p = Math.max(1, Math.min(pdfState.pages || 1, n));
      pdfPageIn.value = String(p);
      if (p !== pdfState.page) pdf.goto({ page: p, offset: 0 }).catch(() => {});
    };
    pdfPageIn.addEventListener("change", commitPage);
    pdfPageIn.addEventListener("keydown", (e) => {
      if (e.key === "Enter") { e.preventDefault(); commitPage(); pdfPageIn.blur(); }
    });
  }
  if (pdfOut) pdfOut.onclick = () => { if (pdf && pdfState) pdf.setZoom(Math.max(VIEWER_ZOOM_MIN, pdfState.zoom / 1.25)).catch(() => {}); };
  if (pdfIn) pdfIn.onclick = () => { if (pdf && pdfState) pdf.setZoom(Math.min(8, pdfState.zoom * 1.25)).catch(() => {}); };
  if (pdfZoomEl) pdfZoomEl.onclick = () => { if (pdf) pdf.setZoom(1).catch(() => {}); };
  if (pdfFindBtn) pdfFindBtn.onclick = () => { if (pdfFindOpen) { if (pdfFindIn) { pdfFindIn.focus(); pdfFindIn.select(); } } else openPdfFind(); };
  if (pdfFindPrev) pdfFindPrev.onclick = () => runPdfFind(-1);
  if (pdfFindNext) pdfFindNext.onclick = () => runPdfFind(1);
  if (pdfFindClose) pdfFindClose.onclick = () => closePdfFind();
  if (pdfFindIn) {
    pdfFindIn.addEventListener("input", onPdfFindInput);
    pdfFindIn.addEventListener("keydown", (e) => {
      if (e.key === "Enter") {
        e.preventDefault(); e.stopPropagation();
        if (pdfFindTimer) { clearTimeout(pdfFindTimer); pdfFindTimer = 0; }
        runPdfFind(e.shiftKey ? -1 : 1);
      } else if (e.key === "Escape") {
        e.preventDefault(); e.stopPropagation();
        closePdfFind();
      }
    });
  }
  if (pdfTocBtn) pdfTocBtn.onclick = () => togglePdfToc();
  if (pdfTocClose) pdfTocClose.onclick = () => closePdfToc();
  const pdfApi = {
    /** Current {page, offset (0..1 within the page), zoom}, or null when no PDF is open. */
    get: () => (pdf ? pdf.position() : Promise.resolve(null)),
    /** Go to {page, offset?, zoom?}; resolves to the position shown, or null when no PDF is open. */
    goto: (pos) => (pdf ? pdf.goto(pos) : Promise.resolve(null)),
    current: () => (pdfState ? { page: pdfState.page, offset: pdfState.offset, zoom: pdfState.zoom } : null),
  };
  S.viewerPdf = pdfApi;

  /**
   * Play a video that is still arriving from the front received (`DS.streamPartial`): the same URL goes on
   * when the rest has come, so nothing restarts. When that stream fails (the desktop answers 409/503, the
   * web 404: the partial file was made again or dropped) the slide goes back to waiting for the whole file
   * and sets `src` once it is here, as before; no error is shown for it. Returns what viewerFetchOriginal
   * needs: {onProgress, playing, finished}.
   */
  const earlyPlay = (slide, it, el, at, shown) => {
    const ok = () => at === idx && el.isConnected;
    let cur = null, busy = false, last = 0, dead = false, fin = false;
    const strip = (on) => { const b = slide.querySelector(".vstate"); if (b) b.classList.toggle("strip", on); };
    const fall = () => {
      el.removeEventListener("error", fall);
      if (!cur) return;
      const o = cur;
      cur = null; dead = true;
      const k = urls.indexOf(o);
      if (k >= 0) urls.splice(k, 1);
      o.done();
      el.removeAttribute("src");
      el.load();
      delete el.dataset.full;
      strip(false);
      // The transfer is over already: nothing else will set the source.
      if (fin && ok()) DS.original(it).then(shown).catch((e) => toast(e.message, "err"));
    };
    return {
      playing: () => !!cur,
      finished: () => { fin = true; },
      onProgress(info) {
        if (cur || busy || dead || !ok()) return;
        if (!(NATIVE() ? info.partial : info.total > 0)) return;
        if (Date.now() - last < 300) return; // the web answers null until the header is here: look again soon
        last = Date.now();
        busy = true;
        DS.streamPartial(it).then((o) => {
          busy = false;
          if (!o) return;
          if (dead || cur || !ok()) return o.done();
          cur = o;
          urls.push(o);
          el.dataset.full = "1";
          el.addEventListener("error", fall);
          el.hasVideoTrack = o.videoTrack;
          el.src = o.url;
          strip(true);
        }).catch(() => { busy = false; });
      },
    };
  };
  // The video (or audio file) on screen is told to the sync engine (`focus_original`): it serves that
  // original first and keeps the others the user opened coming in the background. Nothing (null) when the slide is
  // not a video, the viewer is closed or the page is hidden; shown again, the slide on screen is sent again.
  // The same call on the web and the desktop (`DS.focusOriginal`); a source without it ignores this.
  let player = null; // the bar of the video on screen (4c-player.js), null on a picture
  let ui = null; // the desktop: when the controls over the item show (7-desktop.js deskViewerUi)
  let onScreen = null, focused = null; // the video of the slide shown / what the engine was last told
  const tellFocus = () => {
    const id = document.visibilityState === "hidden" ? null : onScreen;
    if (id === focused) return;
    focused = id;
    if (DS.focusOriginal) DS.focusOriginal(id);
  };
  const onVisible = () => { tellFocus(); if (document.visibilityState === "hidden") flushPdfPos(); };
  const onPageHide = () => flushPdfPos();
  document.addEventListener("visibilitychange", onVisible);
  window.addEventListener("pagehide", onPageHide);
  const fill = () => {
    const shownNow = seq.list[idx];
    closePdf();
    // (a clip plays its original's file: the engine is told that one, once it is known)
    onScreen = shownNow && isMedia(shownNow) && !shownNow.pending && !shownNow.clip ? shownNow.id : null;
    tellFocus();
    urls.forEach((u) => u.done());
    urls = [];
    fetches.forEach((f) => f.cancel());
    fetches = [];
    if (player) player.destroy();
    player = null;
    [...track.children].forEach((slide, k) => {
      const pdfView = slide.querySelector(".pdf-view");
      if (pdfView && k === 1) {
        const it = entryOf(pdfView.dataset.pdf) || (opts.list && opts.list.find((x) => x.id === pdfView.dataset.pdf));
        if (it) openPdfSlide(slide, it, idx);
      }
      const el = slide.querySelector("[data-orig],[data-thumb]");
      const bo = slide.querySelector("[data-board]");
      if (bo) bo.onclick = () => openBoard(bo.dataset.board);
      const sv = slide.querySelector("[data-save]");
      if (sv) sv.onclick = () => { const it = entryOf(sv.dataset.save); if (it) saveClick(it); };
      if (!el) return;
      const eid = el.dataset.orig || el.dataset.thumb;
      const it = entryOf(eid) || (opts.list && opts.list.find((x) => x.id === eid)); // (a board's item may be in no list the source holds)
      if (!it) return;
      // preview first (cached), then the original for the picture on screen
      if (el.tagName === "IMG") { const u = DS.thumb(it, "v" + it.id); if (u && u.then) u.then((x) => { if (x && !el.dataset.full) el.src = x; }); else if (u) el.src = u; }
      if (k !== 1 || !el.dataset.orig) return;
      const at = idx;
      const aud = el.tagName === "AUDIO";
      if (aud && !canPlayAudio(it.mime)) return cannotPlay(slide, it); // (not fetched: this browser has no decoder for the type)
      if (el.tagName === "VIDEO" || aud) {
        // A clip plays its original's file, the bar held to the clip's span (times from 0 at its start).
        const hint = enterHint && enterHint.id === it.id ? enterHint : null;
        enterHint = null;
        player = playerBar(slide, el, { desk: DESK(), key: it.id, window: it.clip ? { a: it.clip.a, b: it.clip.b } : undefined, start: hint ? hint.start : 0, autoplay: !aud || !!hint,
          // a phone's video: the top bar and the clip's pill hide and show with the overlay, also when it hides by itself
          onShown: (on) => { if (player && player.video === el && player.overlay()) v.classList.toggle("chrome-off", !on); } }); // (a video plays as it is shown; audio only when a clip was just made of it)
        if (ui) player.held(ui.shown());
        else if (player.overlay()) v.classList.toggle("chrome-off", !player.shown());
        if (!it.deleted && !it.pending) { addClipButton(player, it); if (!aud) addFrameButton(player, it); }
        // "Cannot play" when the whole file is here and the browser still refuses it.
        el.addEventListener("error", () => { if (el.isConnected && el.dataset.whole && el.error && (el.error.code === 4 || el.error.code === 3)) cannotPlay(slide, it); });
      }
      if (el.tagName === "VIDEO") {
        // No picture: said when the file has one that this browser cannot decode (no error comes for that).
        const gone = () => slide.querySelector('.vstate[data-state="nopicture"]')?.remove();
        el.addEventListener("loadedmetadata", () => { if (!el.videoWidth) noPicture(slide, it, el); });
        el.addEventListener("resize", () => { if (el.videoWidth) gone(); });
        el.addEventListener("emptied", gone); // (an early stream that failed: the slide waits again)
      }
      if (aud) {
        // The length under the name (a clip: its own).
        const len = slide.querySelector(".aud-len");
        const paintLen = () => { const s = it.clip ? (it.clip.b - it.clip.a) / 1000 : el.duration; if (len && s > 0 && isFinite(s)) len.textContent = "· " + fmtClock(s); };
        el.addEventListener("loadedmetadata", paintLen);
        el.addEventListener("durationchange", paintLen);
        paintLen();
      }
      const shown = (o) => {
        if (!o) return;
        if (at !== idx || !el.isConnected) return o.done();
        urls.push(o);
        el.dataset.full = "1";
        el.dataset.whole = "1"; // (the file is all here: an error from now on is the file's)
        el.hasVideoTrack = o.videoTrack;
        el.src = o.url;
      };
      /** The file of `src` (the item itself, or a clip's original) goes on the slide. */
      const open = (src) => {
        DS.original(src).then(shown).catch((e) => {
          if (e.code !== "NotHere") return toast(e.message, "err");
          // Not on this device: from a peer, with its state on the slide. A video starts playing from the
          // front received as soon as the transfer says it can.
          const ev = isMedia(src) && DS.streamPartial ? earlyPlay(slide, src, el, at, shown) : null;
          const f = viewerFetchOriginal(slide, src, () => at === idx && el.isConnected, ev);
          fetches.push(f);
          f.then((o) => { if (ev) ev.finished(); shown(o); }, (e2) => toast(e2.message, "err"));
        });
      };
      if (!it.clip) return open(it);
      Promise.resolve(DS.originalOf ? DS.originalOf(it) : null).catch(() => null).then((orig) => {
        if (at !== idx || !el.isConnected) return;
        if (!orig) return clipGone(slide, it);
        onScreen = orig.pending ? null : orig.id;
        tellFocus();
        open(orig);
      });
    });
  };
  /**
   * A video that came up without a picture (MPEG-4 part 2 or MJPEG in MP4 / QuickTime, ProRes, HEVC 4:2:2 …): when
   * the file has a video track (`videoTrack` of the data source: MP4 / QuickTime only) the slide says that only the
   * sound plays; the player stays. A file with sound only says nothing.
   */
  const noPicture = async (slide, it, el) => {
    const url = el.src;
    const has = el.hasVideoTrack ? await el.hasVideoTrack().catch(() => false) : false;
    if (!has || !el.isConnected || el.src !== url || el.videoWidth || slide.querySelector('.vstate[data-state="nopicture"],.vstate[data-state="unsupported"]')) return;
    const box = document.createElement("div");
    box.className = "vstate";
    box.dataset.state = "nopicture";
    box.textContent = t("그림을 풀 수 없는 형식이라 소리만 재생합니다") + ` (${(it.ext || "").toUpperCase()})`;
    slide.appendChild(box);
  };
  /** An audio file this browser cannot decode (Safari has no Ogg, say): said on the slide, no bar. */
  const canPlayAudio = (mime) => { try { return !!document.createElement("audio").canPlayType(mime || ""); } catch (_) { return true; } };
  const cannotPlay = (slide, it) => {
    if (player) player.destroy();
    player = null;
    slide.querySelector(".vbar")?.remove();
    slide.querySelectorAll(".vstate").forEach((x) => x.remove());
    const box = document.createElement("div");
    box.className = "vstate";
    box.dataset.state = "unsupported";
    box.textContent = t("이 기기에서 재생할 수 없는 형식입니다") + ` (${(it.ext || "").toUpperCase()})`;
    slide.appendChild(box);
  };
  /** A clip whose original is gone (deleted): its own preview and a note, no player (the clip itself is C5's: delete it from the library). */
  const clipGone = (slide, it) => {
    if (player) player.destroy();
    player = null;
    slide.innerHTML = `${isAudio(it) ? audioHero(it) : ""}${it.has_thumb ? `<img data-thumb="${esc(it.id)}" alt="" draggable="false">` : ""}<div class="vstate" data-state="gone">${esc(t("원본이 삭제되어 재생할 수 없습니다"))}</div>`;
    const im = slide.querySelector("img");
    if (im) { const u = DS.thumb(it, "v" + it.id); if (u && u.then) u.then((x) => { if (x) im.src = x; }); else if (u) im.src = u; }
  };

  // ---- clips: "＋클립" makes one from the loop's range and the viewer goes to it
  let enterHint = null;     // {id, start}: the clip about to open starts there (seconds from its start) and plays
  let clipBusy = false;
  const pins = new Map();   // id -> {after, item}: items put next to another one in this viewer's list (they stay there when the list is asked again)
  const origNames = new Map(); // clip id -> the original's entry, or null when gone (the pill's words)
  const keepInList = (items) => {
    const cur = seq.list[idx];
    const list = items.slice();
    for (const [id, p] of pins) {
      const ai = list.findIndex((x) => x.id === p.after);
      if (ai < 0) continue; // the one it sat next to is not in this list now: it stays where the list has it
      const at = list.findIndex((x) => x.id === id);
      const item = at >= 0 ? list[at] : p.item;
      if (at >= 0) list.splice(at, 1);
      list.splice(list.findIndex((x) => x.id === p.after) + 1, 0, item);
    }
    const ni = cur ? list.findIndex((x) => x.id === cur.id) : -1;
    if (ni >= 0) idx = ni;
    return list;
  };
  if (!opts.list) S.viewerKeep = keepInList; // (a list of its own is not the grid's: nothing to keep in it)
  /** Put `item` right after the item on screen in this viewer's list (once) and slide to it. */
  const slideNextTo = (item) => {
    const cur = seq.list[idx];
    pins.set(item.id, { after: cur.id, item });
    const list = seq.list.filter((x) => x.id !== item.id);
    const ci = list.findIndex((x) => x.id === cur.id);
    list.splice(ci + 1, 0, item);
    seq.list = list;
    idx = ci;
    go(1);
  };
  const clipErrorText = (e) => t("클립을 만들지 못했습니다") + (e && e.message ? ": " + String(e.message).replace(/^[A-Za-z]+: /, "") : "");
  const makeClip = async (pl, it, btn) => {
    const lp = pl.getLoop();
    if (clipBusy || !lp.on || !lp.narrow) return;
    clipBusy = true;
    btn.disabled = true; btn.classList.add("busy"); btn.setAttribute("aria-busy", "true");
    try {
      // The span on the original's own timeline (a clip's bar counts from its start). Its first frame is the clip's preview.
      const a = pl.origin + lp.a, b = pl.origin + lp.b;
      const url = pl.video.currentSrc || pl.video.src;
      let prev = null;
      if (url && !isAudio(it)) { try { prev = await videoPreviewFrom(url, { from: a / 1000, to: b / 1000 }); } catch (_) { prev = null; } }
      const r = await DS.addClip(it.id, a, b, prev);
      if (!r || !r.item) throw new Error(t("클립을 찾을 수 없습니다"));
      if (!seq.list[idx] || seq.list[idx].id !== it.id || !v.isConnected) { toast(t("클립을 추가했습니다"), "ok"); return; } // the viewer has moved on
      const c = r.item.clip, t0 = pl.video.currentTime * 1000;
      enterHint = { id: r.item.id, start: c && t0 >= c.a && t0 < c.b ? (t0 - c.a) / 1000 : 0 };
      slideNextTo(r.item);
      toast(r.existed ? t("이미 같은 클립이 있습니다") : t("클립을 추가했습니다"), "ok", 6000, { label: t("원본으로"), fn: () => openOriginalOf(r.item) });
    } catch (e) {
      toast(clipErrorText(e), "err");
    } finally {
      clipBusy = false;
      btn.disabled = false; btn.classList.remove("busy"); btn.removeAttribute("aria-busy");
    }
  };
  /** The "＋클립" button in the slot of the bar's capsule (shown by the bar while the loop is on and narrower than the whole video). */
  const addClipButton = (pl, it) => {
    const b = document.createElement("button");
    b.type = "button"; b.className = "vb-btn st vb-addclip";
    b.title = t("클립으로 추가");
    b.setAttribute("aria-label", t("클립으로 추가"));
    b.innerHTML = `${ico("clip")}<span class="vb-lbl">${t("＋클립")}</span>`;
    pl.clip.appendChild(b);
    pl.press(b, () => makeClip(pl, it, b));
  };
  // ---- the camera button: the frame on screen becomes a picture of its own (a PNG; no link to the video), and the video stays on screen
  let frameBusy = false;
  /** The frame `el` shows now, at the video's own size: {blob, at (seconds of the file)}. */
  const frameOf = async (el) => {
    if (el.seeking) { await mediaOnce(el, ["seeked"], VIDEO_STEP_MS); await frameReady(el); }
    if (el.readyState < 2 || !el.videoWidth) throw new Error(t("그림이 아직 없습니다"));
    const at = el.currentTime, c = document.createElement("canvas");
    c.width = el.videoWidth; c.height = el.videoHeight;
    c.getContext("2d").drawImage(el, 0, 0);
    const blob = await new Promise((r) => c.toBlob(r, "image/png"));
    c.width = c.height = 0; // (its memory at once: a 4K frame is 32 MB)
    if (!blob) throw new Error("PNG");
    return { blob, at };
  };
  const viewFrame = (item) => {
    const now = entryOf(DS.follow(item.id)) || item;
    if (!v.isConnected) return openViewer(S.list.findIndex((x) => x.id === now.id));
    if (seq.list[idx] && seq.list[idx].id !== now.id) slideNextTo(now);
  };
  const saveFrame = async (pl, it, btn) => {
    if (frameBusy || publicAddRefused()) return;
    persistOnFirstAdd(); // inside the person's action: Firefox asks only here
    frameBusy = true;
    btn.disabled = true; btn.setAttribute("aria-busy", "true");
    try {
      const f = await frameOf(pl.video); // (first: the video plays on)
      if (!(await confirmTemporaryAdd())) return;
      const orig = it.clip && DS.originalOf ? await Promise.resolve(DS.originalOf(it)).catch(() => null) : null;
      const r = await DS.addFrame(it.id, `${(orig || it).name} ${fmtTenth(f.at)}`, f.blob);
      btn.innerHTML = ico("check"); // (in full screen the toast is not seen)
      setTimeout(() => { btn.innerHTML = ico("camera"); }, 1200);
      toast(r.existed ? t("이미 저장한 프레임입니다") : t("프레임을 이미지로 저장했습니다"), "ok", 6000, r.item ? { label: t("보기"), fn: () => viewFrame(r.item) } : null);
      if (APP() && !r.existed) appAdded([r.id]);
    } catch (e) {
      toast(t("프레임을 저장하지 못했습니다") + (e && e.message ? ": " + e.message : ""), "err");
    } finally {
      frameBusy = false;
      btn.disabled = false; btn.removeAttribute("aria-busy");
    }
  };
  /** The camera button after the loop toggle; not there while the file shows no picture (sound only). */
  const addFrameButton = (pl, it) => {
    const b = document.createElement("button"), el = pl.video;
    b.type = "button"; b.className = "vb-btn st vb-frame";
    b.title = t("현재 프레임을 이미지로 저장");
    b.setAttribute("aria-label", b.title);
    b.innerHTML = ico("camera");
    const seen = () => { b.hidden = !el.videoWidth; };
    seen();
    for (const n of ["loadedmetadata", "resize", "emptied"]) el.addEventListener(n, seen);
    pl.extra.appendChild(b);
    pl.press(b, () => saveFrame(pl, it, b));
  };
  /** Back to the original of a clip: its range is the clip's A and B (S6). */
  const openOriginalOf = async (clip) => {
    let orig = null;
    try { orig = await DS.originalOf(clip); } catch (_) { orig = null; }
    if (!v.isConnected) return;
    if (!orig) return toast(t("원본이 삭제되어 열 수 없습니다"), "err");
    playerPresetLoop(orig.id, clip.clip.a, clip.clip.b);
    const cur = seq.list[idx];
    if (!cur) return;
    if (cur.id === orig.id) return render();                // already on it: open it again with the range
    if (seq.list[idx - 1] && seq.list[idx - 1].id === orig.id) return go(-1);
    slideNextTo(orig);
  };
  S.viewerOpenOriginal = openOriginalOf; // the info sheet's [원본 열기] (3-sheets.js openClipOriginal)
  /** The pill under the counter on a clip: "clip · original: name ›" (the clip icon first) (a tap goes to the original). */
  const showOrigPill = (it) => {
    const pill = $("#v-orig", v);
    pill.hidden = !it.clip;
    if (!it.clip) return;
    const words = () => { const o = origNames.get(it.id); return o === undefined ? t("클립") : o ? t("클립 · 원본: {0}", o.name) : t("클립 · 원본이 삭제됨"); };
    const paint = () => { pill.innerHTML = `${ico("clip")}<span class="vo-t"></span>${origNames.get(it.id) ? ico("chev") : ""}`; pill.querySelector(".vo-t").textContent = words(); pill.disabled = origNames.get(it.id) === null; };
    paint();
    if (!origNames.has(it.id)) Promise.resolve(DS.originalOf ? DS.originalOf(it) : null).catch(() => null).then((o) => { origNames.set(it.id, o || null); if (v.isConnected && seq.list[idx] && seq.list[idx].id === it.id) paint(); });
    pill.onclick = () => openOriginalOf(it);
  };
  const render = () => {
    const it = seq.list[idx];
    if (!it) return closeTop();
    track.innerHTML = [idx - 1, idx, idx + 1].map((i) => `<div class="slide">${slideHtml(seq.list[i])}</div>`).join("");
    track.style.transition = "none";
    track.style.transform = "translateX(-100%)";
    v.dataset.id = it.id;
    $("#v-title", v).textContent = it.name;
    v.setAttribute("aria-label", it.name);
    $("#v-sub", v).textContent = `${idx + 1} / ${seq.list.length}`;
    z = { s: 1, x: 0, y: 0 }; base = null;
    drawn = linkKey(it);
    showOrigPill(it);
    paintSource(it);
    fill();
  };
  /** The picture that zooms (a link item's preview does not). */
  const curImg = () => track.children[1] && track.children[1].querySelector("img:not(.lk-img)");
  // The zoomed picture is sized by layout (width and height times the scale, then moved with a plain
  // translate), not with transform: scale(). A scale transform whose factor is not a whole number made
  // Android Chrome draw a grid of faint lines along the raster tiles of a big original (checked
  // on a Galaxy S25 with a 3000x4000 JPEG: 1.37, 2.04 and 3.77 showed the lines, layout sizing did not).
  const clearZoom = (im) => { const st = im.style; st.transform = st.width = st.height = st.maxWidth = st.maxHeight = st.flex = st.translate = ""; };
  /**
   * The picture's box at scale 1, with whatever zoom it has taken off for the moment, the middle of the stage (cx, cy) and how
   * far the box was moved off a phone's camera (style.css).
   */
  const measure = (im) => {
    const st = im.style, keep = [st.transform, st.width, st.height, st.maxWidth, st.maxHeight, st.flex, st.translate];
    clearZoom(im);
    const r = im.getBoundingClientRect(), m = stage.getBoundingClientRect();
    [st.transform, st.width, st.height, st.maxWidth, st.maxHeight, st.flex, st.translate] = keep;
    const cx = m.left + m.width / 2, cy = m.top + m.height / 2;
    return { left: r.left, top: r.top, width: r.width, height: r.height, cx, cy, aside: r.left + r.width / 2 - cx };
  };
  const px = (n) => Math.round(n * 100) / 100 + "px"; // (no 3.8e-06px)
  const setBox = (im, s, x, y) => {
    const st = im.style;
    st.maxWidth = st.maxHeight = "none"; st.flex = "none"; // the box is bigger than the slide: neither the max sizes nor flex-shrink may cut it
    st.width = px(base.width * s); st.height = px(base.height * s); st.translate = px(base.aside);
    // the slide centres the bigger box, which moves its corner by half of the growth
    st.transform = `translate(${px(x + base.width * (s - 1) / 2)},${px(y + base.height * (s - 1) / 2)})`;
  };
  const applyZoom = () => {
    const im = curImg();
    // (while a double tap animates, the box stays explicit until it is over)
    if (im) { if (!base || (z.s === 1 && !z.x && !z.y && !im.style.transition)) clearZoom(im); else setBox(im, z.s, z.x, z.y); }
    const zl = $("#v-zoom", v);
    if (zl) { // (with the controls hidden the figure still shows for a moment after a change)
      zl.hidden = z.s === 1; zl.textContent = Math.round(z.s * 100) + "%";
      zl.classList.add("fresh"); clearTimeout(zl.freshT); zl.freshT = setTimeout(() => zl.classList.remove("fresh"), BOARD_BAR_MS);
    }
  };
  /**
   * The window has another size (a phone turned, a window on an iPad): a zoomed picture keeps its scale and its point in the
   * middle (the nearest one when it was dragged past the middle: it stays on the screen).
   */
  const onSize = () => {
    const im = curImg(), was = base;
    if (!im || !was) return;
    base = z.s === 1 ? null : measure(im);
    if (base) {
      const at = (mid, start, size) => Math.min(z.s, Math.max(0, (mid - start) / size)); // (0..s over the zoomed picture)
      const fx = at(was.cx, was.left + z.x, was.width), fy = at(was.cy, was.top + z.y, was.height);
      z = { s: z.s, x: base.cx - base.left - fx * base.width, y: base.cy - base.top - fy * base.height };
    } else z = { s: 1, x: 0, y: 0 };
    applyZoom();
  };
  const sizes = new ResizeObserver(onSize); // (as a phone turns, WebKit fires the window's `resize` before the viewer has its new size)
  sizes.observe(v);
  const go = (d) => {
    const n = idx + d;
    if (d === 0 || n < 0 || n >= seq.list.length) { track.style.transition = "transform .2s"; track.style.transform = "translateX(-100%)"; return; }
    track.style.transition = "transform .22s ease-out";
    track.style.transform = `translateX(${-100 - d * 100}%)`;
    setTimeout(() => { idx = n; render(); }, 220);
  };
  const onKey = (e) => {
    const pdfHere0 = !!(pdf && isPdf(seq.list[idx]));
    if (pdfHere0 && (e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === "f") {
      e.preventDefault(); e.stopPropagation();
      openPdfFind();
      return;
    }
    if (e.target.closest && e.target.closest("input, textarea") || (v.classList.contains("with-info") && e.key !== "Escape")) return;
    if (DESK() && layers[layers.length - 1].close !== close) return; // a sheet over the viewer has the keys
    if (e.target.closest && e.target.closest(".vb-scrub") && /^(Arrow|Home$|End$)/.test(e.key)) return; // the focused scrub bar keeps its arrows
    if (player && player.ratesKey(e)) { e.preventDefault(); e.stopPropagation(); return; } // the open speed strip: Esc closes it first
    if (DESK() && player && isMedia(seq.list[idx]) && player.key(e)) { e.preventDefault(); e.stopPropagation(); return; } // I / O / L / Backspace / , / . / < / > / Shift+arrows: the loop and the speed (4c-player.js)
    const pdfHere = pdf && isPdf(seq.list[idx]);
    if (pdfHere && /^(PageUp|PageDown|Home|End)$/.test(e.key)) { e.preventDefault(); e.stopPropagation(); pdf.key(e.key); return; }
    if (pdfHere && (e.key === "+" || e.key === "=" || e.key === "-" || e.key === "0")) {
      e.preventDefault(); e.stopPropagation();
      const s = pdfState ? pdfState.zoom : 1;
      pdf.setZoom(e.key === "0" ? 1 : Math.min(8, Math.max(VIEWER_ZOOM_MIN, s * (e.key === "-" ? 0.8 : 1.25)))).catch(() => {});
      return;
    }
    if (pdfHere && e.key === " " && !e.repeat) { e.preventDefault(); e.stopPropagation(); pdf.key(e.shiftKey ? "PageUp" : "PageDown"); return; }
    if (e.key === "ArrowRight") go(1); else if (e.key === "ArrowLeft") go(-1);
    else if (e.key === "Escape") {
      e.preventDefault(); e.stopPropagation();
      if (pdfHere && (pdfFindOpen || pdfTocOpen)) { if (pdfFindOpen) closePdfFind(); else closePdfToc(); return; }
      closeTop();
    }
    // Space: a video plays / pauses, a picture closes (as before)
    else if (DESK() && e.key === " ") { e.preventDefault(); e.stopPropagation(); if (!isMedia(seq.list[idx])) closeTop(); else if (player && !e.repeat) player.toggle(); }
    else if (DESK() && (e.key === "+" || e.key === "=" || e.key === "-" || e.key === "0")) { e.preventDefault(); zoomAt(e.key === "0" ? 1 : z.s * (e.key === "-" ? 0.8 : 1.25), innerWidth / 2, innerHeight / 2); }
    else if (DESK() && e.key === "Delete") { e.preventDefault(); trashHere(); }
    else if (DESK() && (e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "c") { e.preventDefault(); const it = seq.list[idx]; if (it) copyItems([it.id]); }
  };
  const close = () => { closePdf(); if (S.viewerPdf === pdfApi) S.viewerPdf = null; if (player) player.destroy(); player = null; if (ui) ui.destroy(); onScreen = null; tellFocus(); clearTimeout(pdfSaveTimer); pdfSaveTimer = 0; document.removeEventListener("visibilitychange", onVisible); window.removeEventListener("pagehide", onPageHide); window.removeEventListener("message", onEmbedMessage); window.removeEventListener("online", onNetwork); window.removeEventListener("offline", onNetwork); sizes.disconnect(); S.onReplaced = null; S.viewerKeep = null; S.viewerOpenOriginal = null; S.viewerInfoClosed = null; setThemeColorViewer(false); if (BOARD) setThemeColorViewer(true); v.remove(); fetches.forEach((f) => f.cancel()); urls.forEach((u) => u.done()); document.body.style.overflow = BOARD ? "hidden" : ""; document.removeEventListener("keydown", onKey, true); if (DESK() && !opts.list) deskViewerClosed(seq.list[idx]); };
  document.addEventListener("keydown", onKey, true);
  // The picture on screen merged into an entry with another id: keep showing it under that id.
  S.onReplaced = (a, b) => {
    for (let i = 0; i < seq.list.length; i++) if (seq.list[i] && seq.list[i].id === a) { const n = entryOf(b); if (n) seq.list[i] = n; }
    if (pdfItem && pdfItem.id === a) { const n = entryOf(b); pdfItem = n || { ...pdfItem, id: b }; }
    const it = seq.list[idx];
    if (it && it.id === b) $("#v-title", v).textContent = it.name;
  };
  pushLayer(close, { el: v });
  if (DESK()) ui = deskViewerUi(v, { player: () => player, covered: () => !!DK.menu || layers[layers.length - 1]?.close !== close || pdfHold() });
  render();

  $("#v-back", v).onclick = () => closeTop();
  // The info sheet (or the desktop's dialog) closed: the name and the address may have changed.
  S.viewerInfoClosed = () => {
    const was = seq.list[idx], it = was && entryOf(was.id);
    if (!it) return;
    seq.list[idx] = it;
    $("#v-title", v).textContent = it.name;
    // A link item's slide shows its address; another item keeps its slide (a video goes on playing).
    if (!isLink(it)) paintSource(it); else if (linkKey(it) !== drawn) render();
  };
  v.addEventListener("click", (e) => { if (e.target.closest(".lk-play") && track.children[1].contains(e.target)) startEmbed(); });
  const info = () => {
    if (v.classList.contains("with-info")) return;
    openInfo(seq.list[idx], () => { if (S.viewerInfoClosed) S.viewerInfoClosed(); }, v);
  };
  v.openInfo = info;
  // "More": the actions that were in the viewer's bottom bar (the rating is in the info sheet).
  if (DESK()) { $("#v-prev", v).onclick = () => go(-1); $("#v-next", v).onclick = () => go(1); }
  $("#v-more", v).onclick = () => {
    const it = seq.list[idx];
    if (DESK()) return deskViewerMenu(it, $("#v-more", v), { info, trash: trashHere, original: it.clip ? () => openOriginalOf(it) : null });
    const sh = openSheet(`<h3>${esc(it.name)}</h3><div class="list">
      <button class="nav st" id="v-info">${ico("info")}<span class="lbl">${t("정보")}</span></button>
      ${it.clip ? `<button class="nav st" id="v-orig2">${ico("clip")}<span class="lbl">${t("원본 열기")}</span></button>` : ""}
      ${it.board ? "" /* a board is no file */ : `<button class="nav st" id="v-share">${ico("share")}<span class="lbl">${it.clip ? esc(clipOutLabel(it, "share")) : t("공유")}</span></button>
      <button class="nav st" id="v-copy">${ico("copy")}<span class="lbl">${t("복사")}</span></button>`}
      ${it.ext !== "url" && !it.board && !NATIVE() /* (the share sheet has "save") */ ? `<button class="nav st" id="v-save">${ico("download")}<span class="lbl">${it.clip ? esc(clipOutLabel(it, "save")) : t("저장")}</span></button>` : ""}
      <button class="nav st" id="v-trash">${ico(it.deleted ? "restore" : "trash")}<span class="lbl">${it.deleted ? t("복원") : t("휴지통")}</span></button>
    </div>`, null, { label: t("더 보기") });
    const then = (fn) => () => { closeTop(); setTimeout(fn, 280); };
    $("#v-info", sh).onclick = then(info);
    const o2 = $("#v-orig2", sh);
    if (o2) o2.onclick = then(() => openOriginalOf(it));
    const sr = $("#v-share", sh), cp = $("#v-copy", sh);
    if (sr) sr.onclick = () => { closeTop(); shareItem(it); };
    if (cp) cp.onclick = () => { closeTop(); DS.copy([it.id]); };
    const sv = $("#v-save", sh);
    if (sv) sv.onclick = () => { closeTop(); saveItem(it); };
    $("#v-trash", sh).onclick = then(trashHere);
  };
  const trashHere = async () => {
    const it = seq.list[idx];
    try { await DS.edit([it.id], { trash: !it.deleted }); }
    catch (e) { return toast(e.message, "err"); }
    toast(it.deleted ? t("복원했습니다") : t("휴지통으로 옮겼습니다"), "ok");
    const keep = seq.list.filter((x) => x.id !== it.id);
    refresh();
    seq.list = keep;
    if (!seq.list.length) { closeTop(); return; }
    idx = Math.min(idx, seq.list.length - 1);
    render();
  };

  /** Zoom to scale `s` keeping the point (cx, cy) of the window where it is (wheel, keys). */
  const zoomAt = (s, cx, cy) => {
    const im = curImg(); if (!im) return;
    if (!base) base = measure(im);
    s = Math.min(16, Math.max(VIEWER_ZOOM_MIN, s));
    const px = (cx - base.left - z.x) / z.s, py = (cy - base.top - z.y) / z.s;
    z = s === 1 ? { s: 1, x: 0, y: 0 } : { s, x: cx - base.left - px * s, y: cy - base.top - py * s };
    applyZoom();
  };
  if (DESK()) {
    stage.addEventListener("wheel", (e) => { e.preventDefault(); zoomAt(z.s * Math.exp(-e.deltaY * 0.0015), e.clientX, e.clientY); }, { passive: false });
    stage.addEventListener("dblclick", (e) => { if (!e.target.closest("video, audio, a, button, .vbar")) zoomAt(Math.abs(z.s - 1) > 0.01 ? 1 : 2.5, e.clientX, e.clientY); });
  }
  // gestures
  const pts = new Map();
  let g = null, lastTap = 0, tapTimer = null;
  stage.addEventListener("pointerdown", (e) => {
    if (e.target.closest("video, audio, a, button, .vbar")) return;
    stage.setPointerCapture(e.pointerId);
    pts.set(e.pointerId, { x: e.clientX, y: e.clientY });
    const im = curImg();
    if (im && !base) base = measure(im);
    if (pts.size === 1) g = { kind: "one", sx: e.clientX, sy: e.clientY, zx: z.x, zy: z.y, t: Date.now(), moved: false };
    // An X post's preview: a press opens the post, a drag stays a swipe or a drag out.
    if (pts.size === 1 && e.button === 0 && e.target.matches(".lk-img") && e.target.parentElement.querySelector(".lk-play.over")) g.post = true;
    // A mouse on the picture, not zoomed: a drag takes the item out of the window.
    if (pts.size === 1 && DESK() && DS.caps.dragOut && e.pointerType === "mouse" && e.button === 0 && z.s <= 1.01 && e.target.tagName === "IMG" && seq.list[idx]) {
      g.out = seq.list[idx].id;
      DS.prepareDrag([g.out]);
    }
    if (pts.size === 2) {
      const [a, b] = [...pts.values()];
      g = { kind: "pinch", d: Math.hypot(a.x - b.x, a.y - b.y) || 1, s: z.s, mx: (a.x + b.x) / 2, my: (a.y + b.y) / 2, zx: z.x, zy: z.y };
    }
  });
  stage.addEventListener("pointermove", (e) => {
    if (!pts.has(e.pointerId) || !g) return;
    pts.set(e.pointerId, { x: e.clientX, y: e.clientY });
    if (g.kind === "pinch" && pts.size >= 2 && base) {
      const [a, b] = [...pts.values()];
      const d = Math.hypot(a.x - b.x, a.y - b.y), mx = (a.x + b.x) / 2, my = (a.y + b.y) / 2;
      const s = Math.min(8, Math.max(VIEWER_ZOOM_MIN, g.s * d / g.d));
      const px = (g.mx - base.left - g.zx) / g.s, py = (g.my - base.top - g.zy) / g.s;
      z = { s, x: mx - base.left - px * s, y: my - base.top - py * s };
      applyZoom();
      return;
    }
    if (g.kind !== "one") return;
    const dx = e.clientX - g.sx, dy = e.clientY - g.sy;
    if (Math.hypot(dx, dy) > 8) g.moved = true;
    if (z.s > 1.01) { z.x = g.zx + dx; z.y = g.zy + dy; applyZoom(); return; }
    if (DESK()) {
      if (g.out && g.moved) { const id = g.out; g.out = null; systemDrag([id], { stop() { pts.clear(); g = null; } }); }
      return; // no swipes with a mouse
    }
    if (!g.dir && g.moved) g.dir = Math.abs(dx) > Math.abs(dy) ? "h" : "v";
    if (g.dir === "h") { track.style.transition = "none"; track.style.transform = `translateX(calc(-100% + ${dx}px))`; }
    if (g.dir === "v" && dy > 0) { track.style.transition = "none"; track.style.transform = `translate(-100%, ${dy}px)`; v.style.opacity = String(Math.max(0.4, 1 - dy / 500)); }
  });
  const end = (e) => {
    if (!pts.has(e.pointerId)) return;
    pts.delete(e.pointerId);
    if (!g) return;
    if (g.post && !g.moved && e.type === "pointerup") { g = null; return startEmbed(); }
    if (DESK() && g.kind === "one") { if (g.moved) DRAG_OUT.quiet = true; g = null; return; } // mouse: drag pans a zoomed picture or takes it out; no swipes or taps
    if (g.kind === "pinch") {
      if (pts.size === 0) { if (Math.abs(z.s - 1) < 0.05) { z = { s: 1, x: 0, y: 0 }; applyZoom(); } g = null; }
      else { const [a] = [...pts.values()]; g = { kind: "one", sx: a.x, sy: a.y, zx: z.x, zy: z.y, t: Date.now(), moved: true }; }
      return;
    }
    const dx = e.clientX - g.sx, dy = e.clientY - g.sy, dt = Date.now() - g.t;
    if (g.dir === "h") {
      const w = stage.clientWidth;
      if (dx < -w * 0.22 || (dx < -40 && dt < 250)) go(1); else if (dx > w * 0.22 || (dx > 40 && dt < 250)) go(-1); else go(0);
    } else if (g.dir === "v") {
      v.style.opacity = "";
      if (dy > 120) closeTop();
      else { track.style.transition = "transform .2s"; track.style.transform = "translateX(-100%)"; if (dy < -60) info(); }
    } else if (!g.moved) {
      const now = Date.now();
      if (now - lastTap < 280) {
        clearTimeout(tapTimer); lastTap = 0;
        if (Math.abs(z.s - 1) > 0.01) z = { s: 1, x: 0, y: 0 };
        else if (base) { const s = 2.5, px = e.clientX - base.left, py = e.clientY - base.top; z = { s, x: px - px * s, y: py - py * s }; }
        const im = curImg();
        if (im) {
          // width and height only animate from a set value: start from the box the picture has now
          if (base && !im.style.width) { setBox(im, 1, 0, 0); im.offsetWidth; }
          im.style.transition = "transform .2s, width .2s, height .2s"; applyZoom();
          setTimeout(() => { im.style.transition = ""; if (z.s === 1 && !z.x && !z.y) clearZoom(im); }, 220);
        }
      } else {
        lastTap = now;
        tapTimer = setTimeout(() => {
          // a phone's video: a tap beside the picture shows / hides the video's overlay too, with the top bar
          if (!player || !player.overlay()) return v.classList.toggle("chrome-off");
          const show = !player.shown();
          v.classList.toggle("chrome-off", !show);
          if (show) player.poke(); else player.hide();
        }, 290);
      }
    }
    g = null;
  };
  stage.addEventListener("pointerup", end);
  stage.addEventListener("pointercancel", end);
}
