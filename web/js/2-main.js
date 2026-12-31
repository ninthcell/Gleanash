// ------------------------------------------------------------------ main shell
// Phone layout: a large title with the
// connection status under it, round buttons (＋ · 검색 · ⋯ on the right, the
// folder drawer's toggle on the left), and the grid. The drawer, the "more"
// sheet and the device list are in 5f-tabs.js / 5d-devices.js. The desktop
// layout (7-desktop.js) uses the same grid, list model, sheets and data source
// in a wide window.
let gridEl, mainEl;
/** The desktop layout is in use (the Windows and Mac apps). */
const DESK = () => !!(DS && DS.caps.desktop);
/** A native app: the library is its backend's, and nothing of a browser (its storage, the service worker, installing) applies. */
const NATIVE = () => !!(DS && DS.kind === "tauri");
/** The iPhone app: the phone's screens on the native backend (5k-app.js). */
const APP = () => NATIVE() && !DESK();
/** What the grid scrolls in: the window on the phone, the grid's own pane on the desktop. */
const scroller = () => (DESK() ? $("#main") : null);
const scrollTop0 = () => { const s = scroller(); if (s) s.scrollTop = 0; else window.scrollTo(0, 0); };

/**
 * An iPhone on its side asks for the same room at both ends of the screen, though the camera is at one of them. Which one, says
 * the way it was turned: the other end is used too (style.css, --safe-l and --safe-r). A device that asks for different room at
 * its two ends is taken at its word, as the iPhone app does itself (mobile-tauri/ios/App/Glue.swift, `Ends`).
 */
function cameraSide() {
  const root = document.documentElement, was = root.dataset.camera;
  delete root.dataset.camera;
  if (Math.abs(window.orientation) === 90) { // (iOS and Android only)
    const css = getComputedStyle(root), [l, r] = ["--safe-l", "--safe-r"].map((k) => parseFloat(css.getPropertyValue(k)) || 0);
    if (l && l === r) root.dataset.camera = window.orientation === 90 ? "left" : "right";
  }
  return root.dataset.camera !== was;
}
cameraSide();
window.addEventListener("resize", cameraSide);
// Which way it was turned is known a moment after the new size: what is laid out by the size is laid out again.
window.addEventListener("orientationchange", () => { if (cameraSide()) window.dispatchEvent(new Event("resize")); });

function renderShell() {
  if (DESK()) return renderDeskShell(); // 7-desktop.js
  document.documentElement.classList.add("in-lib");
  // The stage holds the header and the grid; the fixed layers below stay outside it.
  document.getElementById("app").innerHTML = `
    <div class="app-stage" id="stage">
      <header class="topbar" id="top">
        <div class="lh-bar">
          <button class="rbtn st" id="b-drawer" aria-label="${t("메뉴")}" aria-expanded="false" aria-controls="drawer">${ico("menu")}</button>
          <div class="lh-actions" id="bar"></div>
        </div>
        <div class="lh-row"><div class="lh-title" id="lh-title"></div></div>
        <div class="searchrow" id="searchrow" hidden>${ico("search")}<input id="q" type="search" placeholder="${t("이름, 태그, 메모, 주소 검색")}" aria-label="${t("검색")}" autocomplete="off" enterkeyhint="search"></div>
      </header>
      <div id="offline"></div>
      <main id="main"><div id="content"></div></main>
    </div>
    <div class="dock" id="dock"></div>
    <button class="fab st" id="fab" aria-label="${t("추가")}" title="${t("추가")}" aria-haspopup="dialog" hidden>${ico("plus")}</button>
    <input type="file" id="picker" accept="image/*,video/*,audio/*,application/pdf,.pdf" multiple hidden>
    <input type="file" id="dir-picker" webkitdirectory multiple hidden>
    <div class="toast" id="toast" role="status" aria-live="polite"></div>
    <div class="drop-hint" id="drop-hint"></div>`;
  mainEl = $("#main");
  $("#b-drawer").addEventListener("click", openDrawer);
  $("#fab").onclick = () => openAddSheet(); // 5-upload.js
  bindDrawerSwipe();
  $("#q").addEventListener("input", (e) => { S.search = e.target.value; refresh(); window.scrollTo(0, 0); });
  $("#picker").onchange = (e) => { const files = [...e.target.files]; e.target.value = ""; if (files.length) uploadFiles(files, uploadDefaults()).catch((err) => toast(err.message, "err")); };
  $("#dir-picker").onchange = (e) => { const files = [...e.target.files]; e.target.value = ""; if (files.length) webFolderImport(files).catch((err) => toast(err.message, "err")); };
}

/** The listeners of the shell on screen (it is drawn anew after a login). */
let drawerSwipe = null;
/**
 * A right swipe on the grid opens the folder drawer (the phone's navigation). Not from the screen's left edge: that is the
 * browser's own back gesture. The iPhone app has none, so there a swipe from the edge opens the drawer as well, all the way
 * down the screen: over the toolbar and under a short list too.
 */
function bindDrawerSwipe() {
  if (drawerSwipe) drawerSwipe.abort();
  drawerSwipe = new AbortController();
  const { signal } = drawerSwipe, on = APP() ? document : mainEl;
  let sx = 0, sy = 0, sw = false;
  on.addEventListener("touchstart", (e) => {
    const { clientX: x, clientY: y } = e.touches[0];
    sw = !DESK() && !layers.length && !S.selecting && e.touches.length === 1 && mainEl.isConnected && (x < 24 ? APP() : mainEl.contains(e.target));
    sx = x; sy = y;
  }, { passive: true, signal });
  // A horizontal gesture is ours: stop the browser's own swipe (the back
  // gesture on a phone's left edge, overscroll) while it is still ours.
  mainEl.addEventListener("touchmove", (e) => {
    if (!sw) return;
    const dx = e.touches[0].clientX - sx, dy = e.touches[0].clientY - sy;
    if (dx > 16 && dx > Math.abs(dy) * 1.4) {
      e.preventDefault();
    }
  }, { passive: false });
  on.addEventListener("touchend", (e) => {
    if (!sw) return;
    sw = false;
    const dx = e.changedTouches[0].clientX - sx, dy = e.changedTouches[0].clientY - sy;
    if (dx > 64 && dx > Math.abs(dy) * 1.3 && Math.abs(dy) < 90) openDrawer();
  }, { signal });
  on.addEventListener("touchcancel", () => { sw = false; }, { signal });
}
window.addEventListener("scroll", () => { if (!DESK()) visibleSoon(); }, { passive: true });

// A zero-height sticky anchor keeps each thumb in its own pane and stacking context.
// The document scroller uses a fixed anchor so the gallery keeps window scrolling.
const scrollMeters = new WeakMap();
window.addEventListener("scroll", (event) => {
  const page = event.target === document;
  const sc = page ? document.scrollingElement : event.target;
  if (page ? DESK() : !sc.matches(".d-pane, .d-scroll, .d-insp, .drawer-in, .sheet, .d-pop, .desk .login")) return;
  const range = sc.scrollHeight - sc.clientHeight;
  let meter = scrollMeters.get(sc);
  if (range <= 0) {
    meter?.thumb.classList.remove("on");
    return;
  }
  const anchorParent = page ? $("#app") : sc;
  if (!meter || meter.anchor.parentElement !== anchorParent) {
    const anchor = document.createElement("div");
    anchor.className = "scroll-meter" + (page ? " page-meter" : "");
    anchor.setAttribute("aria-hidden", "true");
    const thumb = anchor.appendChild(document.createElement("span"));
    anchorParent.prepend(anchor);
    meter = { anchor, thumb, timer: 0, drag: null, travel: 0 };
    scrollMeters.set(sc, meter);
    function fadeLater() {
      clearTimeout(meter.timer);
      if (!meter.drag) meter.timer = setTimeout(() => thumb.classList.remove("on"), 650);
    }
    thumb.addEventListener("pointerdown", (e) => {
      if (e.button !== 0 || e.pointerType !== "mouse" || meter.travel <= 0) return;
      e.preventDefault();
      e.stopPropagation();
      meter.drag = { y: e.clientY, top: sc.scrollTop };
      thumb.setPointerCapture(e.pointerId);
      fadeLater();
    });
    thumb.addEventListener("pointermove", (e) => {
      if (!meter.drag) return;
      const range = sc.scrollHeight - sc.clientHeight;
      sc.scrollTop = meter.drag.top + (e.clientY - meter.drag.y) * range / meter.travel;
    });
    thumb.addEventListener("lostpointercapture", () => {
      meter.drag = null;
      fadeLater();
    });
    meter.fadeLater = fadeLater;
  }
  const css = getComputedStyle(sc);
  const start = page ? parseFloat(getComputedStyle(meter.anchor).top) : parseFloat(css.paddingTop) + 6;
  const track = sc.clientHeight - start - 6;
  if (track <= 0) return;
  const height = Math.min(track, Math.max(20, track * sc.clientHeight / sc.scrollHeight));
  meter.travel = track - height;
  const progress = Math.max(0, Math.min(1, sc.scrollTop / range));
  if (!page) meter.anchor.style.setProperty("--scroll-padding", css.paddingRight);
  meter.thumb.style.height = height + "px";
  meter.thumb.style.transform = `translateY(${progress * meter.travel}px)`;
  meter.thumb.classList.add("on");
  meter.fadeLater();
}, { capture: true, passive: true });

/** One pass of renderVisible per frame, however many scroll events came. */
let visFrame = 0;
function visibleSoon() { if (!visFrame) visFrame = requestAnimationFrame(() => { visFrame = 0; renderVisible(); }); }
window.addEventListener("resize", () => layoutGrid());

function renderBar() {
  const bar = $("#bar");
  if (!bar) return;
  const head = $("#lh-title"), dock = $("#dock"), barRow = $(".lh-bar");
  // The header scrolls with the page, so a shorter header would pull the grid up when the selection begins.
  // While selecting it keeps the height it had just before (measured before anything below changes), and the
  // toolbar row is only made invisible, not removed.
  const topbar = $("#top");
  if (topbar) {
    if (S.selecting) { if (!topbar.style.minHeight) topbar.style.minHeight = topbar.offsetHeight + "px"; }
    else topbar.style.minHeight = "";
    topbar.style.alignContent = S.selecting ? "start" : "";
  }
  document.documentElement.classList.toggle("selecting", S.selecting);
  // The add button floats at the bottom right (outside the stage); not in the trash or while selecting.
  const fab = $("#fab");
  if (fab) fab.hidden = S.selecting || S.view === "trash";
  if (barRow) barRow.style.visibility = S.selecting ? "hidden" : ""; // the selection bar replaces the toolbar
  if (S.selecting) {
    head.innerHTML = `<h1>${t("{0}개 선택", S.sel.size)}</h1>${publicPcUnsentHtml()}`;
    bar.innerHTML = "";
    const trash = S.view === "trash";
    const b = (id, icon, label, aria = label) => `<button class="tab st" id="${id}" aria-label="${aria}">${ico(icon)}<span>${label}</span></button>`;
    const btns = [b("b-cancel", "close", t("취소"), t("선택 취소")), b("b-all", "selectAll", t("모두 선택")),
      ...(trash ? [b("b-restore", "restore", t("복원"))] : [b("b-tag", "tag", t("태그")), b("b-folder", "folder", t("폴더")), b("b-board", "board", t("보드"))]),
      b("b-trash", "trash", trash ? t("영구 삭제") : t("삭제"))];
    dock.innerHTML = `<nav class="tabbar selbar" aria-label="${t("{0}개 선택", S.sel.size)}" style="grid-template-columns:repeat(${btns.length},minmax(0,1fr))">${btns.join("")}</nav>`;
    $("#b-cancel").onclick = () => setSelecting(false);
    $("#b-all").onclick = () => { if (S.sel.size === S.list.length) S.sel.clear(); else S.list.forEach((i) => S.sel.add(i.id)); updateSel(); };
    if (trash) $("#b-restore").onclick = () => batch("restore", {}, t("복원했습니다"));
    else {
      $("#b-tag").onclick = () => { if (S.sel.size) openTagSheet([...S.sel]); };
      $("#b-folder").onclick = () => { if (S.sel.size) addSelectionToFolders(); };
      $("#b-board").onclick = () => { // 8d-board-add.js
        const items = boardGridMenu([...S.sel]);
        if (items.length) menuSheet(t("{0}개 선택", S.sel.size), items);
        else if (S.sel.size) toast(t("보드는 보드에 넣을 수 없습니다"), "err");
      };
    }
    $("#b-trash").onclick = () => trashSelection();
    return;
  }
  const title = viewName();
  head.innerHTML = `${S.view !== "all" ? `<button class="back st" id="b-allview">${ico("back")}${esc(viewName("all"))}</button>` : ""}
    <h1 id="lh-h1">${esc(title)}</h1>${DS.isDemo() ? demoPillHtml() : syncIndicatorHtml()}${publicPcUnsentHtml()}`; // (the demo has no sync status: its pill stands there)
  const allv = $("#b-allview");
  if (allv) allv.onclick = () => setView("all");
  const bs = $("#b-sync");
  if (bs) bs.onclick = () => openDevices(); // 5d-devices.js: the device list sheet (the demo has none)
  renderSyncIndicator();
  // The desktop toolbar's order: search, filter, view (the filter is for the lists of items, not the tag list).
  const nf = S.view === "tags" ? 0 : filterCount();
  bar.innerHTML = `${S.view !== "tags" ? `<button class="rbtn st ${S.searchOpen ? "on" : ""}" id="b-search" aria-label="${t("검색")}" aria-pressed="${S.searchOpen}">${ico("search")}</button>
    <button class="rbtn st b-filter ${nf ? "on" : ""}" id="b-filter" aria-label="${nf ? t("필터") + " · " + t("필터 {0}개", nf) : t("필터")}" aria-haspopup="dialog">${ico("filter")}${nf ? `<span class="d-badge">${nf}</span>` : ""}</button>` : ""}
    <button class="rbtn st" id="b-sort" aria-label="${t("보기")}" aria-haspopup="dialog">${ico("sliders")}</button>
    <button class="rbtn st" id="b-more" aria-label="${t("더 보기")}">${ico("more")}</button>`;
  const sb = $("#b-search");
  if (sb) sb.onclick = () => setSearch(!S.searchOpen);
  const fb = $("#b-filter");
  if (fb) fb.onclick = openFilterSheet; // 3-sheets.js
  $("#b-sort").onclick = openViewSheet; // 3-sheets.js
  if (filterSheet) renderFilterPop(filterSheet); // the list changed under an open filter sheet: its count and the lists follow
  $("#b-more").onclick = openMoreSheet;
  dock.innerHTML = ""; // no bottom bar: only the selection actions use the dock (above)
}

/** The add button: the file picker (phone; the iPhone app: the system's photo picker) or the shell's file dialog (desktop). */
function pickAndAdd() {
  if (DESK()) return deskPickFiles(); // 7-desktop.js
  if (publicAddRefused()) return;
  if (APP()) return void appPickPhotos(); // 5k-app.js
  $("#picker").click();
}

function renderOffline() {
  // The library is on this device: there is no "offline" state any more (peers come with the sync step).
  const el = $("#offline");
  if (el) { el.innerHTML = demoBandHtml() + publicPcNoteHtml(); bindPublicPcNote(); bindDemoBand(); }
}

/** Ask the list again and draw everything (synchronously where the source answers at once). */
function refresh() {
  if (!DS.ready() || !$("#content")) return;
  LM.load(() => draw(false));
}
/** Draw with the list as it is. `keep`: only items changed (the desktop's inspector is left alone when its item did not). */
function draw(keep) {
  if (!$("#content")) return;
  keepGridSteady(() => {
    if (DESK()) return deskDraw(keep); // 7-desktop.js
    renderBar();
    renderOffline();
    $("#searchrow").hidden = !(S.searchOpen && !S.selecting);
    renderContent();
    publicPcPaint(); // the add buttons of a public-PC session
  });
  contestUi(); // 5i-contest.js: the band and the question
}
/**
 * `change` may add or take a banner above the grid (inside #content). A scrolled page then keeps the pictures where
 * they are; at the top they slide to the new place.
 */
function keepGridSteady(change) {
  const c = $("#content"), g = gridEl;
  const depth = () => g.getBoundingClientRect().top - c.getBoundingClientRect().top;
  const was = c && g && g.isConnected ? depth() : null;
  change();
  if (was === null || g !== gridEl || !g.isConnected) return;
  const d = depth() - was, sc = scroller();
  if (Math.abs(d) < 1) return;
  if ((sc ? sc.scrollTop : window.scrollY) > 0) { if (sc) sc.scrollTop += d; else window.scrollBy(0, d); }
  else if (!reducedMotion()) g.animate({ transform: [`translateY(${-d}px)`, "none"] }, { duration: 240, easing: GLIDE_EASE });
}

/** Every change of the data source reaches the screens here. */
function onSourceEvent(ev) {
  if (ev.t === "library") {
    // Entries now shown under another id: selection and open views follow.
    for (const [a, b] of ev.replaced || []) {
      if (S.sel.has(a)) { S.sel.delete(a); S.sel.add(b); }
      if (typeof S.onReplaced === "function") S.onReplaced(a, b);
    }
    for (const id of [...S.sel]) if (!entryOf(id)) S.sel.delete(id);
    if (S.view.startsWith("folder:") && !folderOf(S.view.slice(7))) S.view = "all";
    renderDrawerIfOpen(); // counts, folders and tags of the open drawer
    renderFolderPicker(); // the open folder picker's list
    if (typeof refreshDevSheetSoon === "function") refreshDevSheetSoon(); // device names and roles
    if (typeof pdfPosSweepSoon === "function") pdfPosSweepSoon(); // reading positions of gone or now locked PDFs
    if (!$("#content")) return;
    for (const [a, b] of ev.replaced || []) rekeyCard(a, b); // the same picture: its card stays
    LM.onLibrary(ev, draw);
  } else if (ev.t === "sync") {
    renderSyncIndicator();
    renderSyncSheet();
    if (DESK()) deskSyncChanged(); else if (NATIVE()) appSyncChanged();
  } else if (ev.t === "member") onMemberChanged();
  else if (ev.t === "notice" && ev.text) toast(ev.text);
  else if (ev.t === "blob") reloadThumb(ev.id);
  else if (DESK()) deskEvent(ev);
  else if (NATIVE()) appEvent(ev);
}

const emptyHtml = (icon, body) => `<div class="empty"><span class="em">${ico(icon)}</span>${body}</div>`;
function renderContent() {
  const c = $("#content");
  // The direct connection card stays on the library's screen until it is closed (5h-lanhelp.js).
  const lanCard = !NATIVE() && !S.selecting && S.view !== "tags" && S.view !== "trash" ? lnaCardHtml() : "";
  if (S.view === "tags") {
    const tags = tagCounts();
    c.innerHTML = tags.length
      ? `<div class="page"><div class="list">${tags.map(([t, n]) => `<button class="nav st" data-tag="${esc(t)}">${ico("tag")}<span class="lbl">${esc(t)}</span><span class="cnt">${n}</span></button>`).join("")}</div></div>`
      : emptyHtml("tag", `<p>${t("아직 태그가 없습니다")}</p>`);
    c.querySelectorAll("[data-tag]").forEach((b) => (b.onclick = () => setView("tag:" + b.dataset.tag)));
    gridEl = null; emptyKey = "";
    return;
  }
  if (S.view.startsWith("folder:") && isClosed(S.view.slice(7))) {
    const f = closedLockOf(S.view.slice(7)); // the folder itself, or the closed locked folder it is in
    c.innerHTML = emptyHtml("lock", `<p>${t("{0}은(는) 비밀번호가 걸린 폴더입니다", "<b>" + esc(f.name) + "</b>")}<br><small>${t("안의 사진은 이 폴더의 키로 따로 암호화되어 있습니다")}</small></p><button class="btn primary st" id="unlock-here">${ico("unlock")}${t("열기")}</button>`);
    $("#unlock-here").onclick = () => unlockFolder(f.id);
    gridEl = null; emptyKey = "";
    return;
  }
  if (!S.list.length && S.view === "onlyhere" && !S.search) { // every one of them has gone to an archive
    c.innerHTML = lanCard + emptyHtml("check", `<p id="oh-empty">${esc(t("모두 보관 기기로 넘어갔습니다"))}</p>`);
    if (lanCard) bindLanCard(c);
    gridEl = null; emptyKey = LM.key;
    return;
  }
  if (!S.list.length) {
    const msg = S.search ? t("검색 결과가 없습니다") : S.view === "trash" ? t("휴지통이 비어 있습니다") : t("아직 항목이 없습니다");
    const hint = DESK() ? t("파일을 창에 끌어다 놓거나 Ctrl+V로 붙여넣을 수 있습니다") : NATIVE() ? t("다른 앱에서 <b>공유 → Gleanash</b>로도 저장할 수 있습니다") : t("다른 앱에서 <b>공유 → Gleanash Go</b>로도 저장할 수 있습니다");
    c.innerHTML = lanCard + emptyHtml(S.view === "trash" ? "trash" : S.search ? "search" : "image", `<p>${msg}</p>${
      !S.search && S.view !== "trash" ? `<button class="btn primary st" id="empty-up">${ico("plus")}${t("사진 올리기")}</button>${publicPc() ? `<p class="note-line" id="pub-add-why" hidden>${esc(publicAddWhy())}</p>` : ""}${
        // An empty library on the desktop: bring an Eagle library in (7b-eagle.js).
        DESK() && eagleOn() && S.view === "all" && !S.search && !DS.counts().all ? `<button class="btn st" id="empty-eagle">${ico("download")}${t("Eagle 라이브러리 가져오기…")}</button>` : ""}<p style="font-size:13px">${hint}</p>` : ""}`);
    const up = $("#empty-up");
    if (up) up.onclick = () => pickAndAdd();
    const eg = $("#empty-eagle");
    if (eg) eg.onclick = () => eagleImportStart();
    if (lanCard) bindLanCard(c);
    gridEl = null; emptyKey = LM.key;
    return;
  }
  let trashBar = "";
  if (S.view === "trash") trashBar = `<div class="trash-bar"><button class="chip danger st" id="empty-trash">${ico("trash")}${t("휴지통 비우기")}</button></div>`;
  const banners = DESK() ? deskBannersHtml() : ""; // old folder passwords (7-desktop.js)
  // The view of the originals only on this device: what its sign means, in one line.
  const onlyBar = S.view === "onlyhere" ? `<p class="note-line oh-note" id="oh-view-note">${withIcon(t("{0} 표시가 있는 사진은 보관 기기가 받아 갈 때까지 이 기기에만 있습니다.", ONLY_HERE_MARK))}</p>` : "";
  const above = lanCard + banners + trashBar + onlyBar;
  const bindAbove = () => {
    if (banners) bindBanners(c);
    if (lanCard) bindLanCard(c);
    if (trashBar) $("#empty-trash").onclick = () => emptyTrashAsk();
  };
  const classes = `grid ${S.names ? "" : "no-names"} ${S.selecting ? "selecting" : ""}`;
  // The same list again (an edit, a sync from another device, a banner, the selection): the grid, its cards and the
  // scroll position stay (drawing it anew flashed every card), and the cards that change place travel there.
  if (gridEl && gridEl.isConnected && c.contains(gridEl) && gridKey === LM.key) {
    if (above !== gridAbove) {
      // The desktop's originals band (#d-orig, mountOrigStrip) is not ours.
      while (gridEl.previousSibling && gridEl.previousSibling.id !== "d-orig") gridEl.previousSibling.remove();
      gridEl.insertAdjacentHTML("beforebegin", above);
      gridAbove = above;
      bindAbove();
    }
    gridEl.classList.toggle("selecting", S.selecting);
    gridEl.classList.toggle("no-names", !S.names);
    return layoutGrid(true);
  }
  const wasEmpty = emptyKey === LM.key; // the first items of a list that was empty: they come in softly too
  gridKey = LM.key; gridAbove = above; emptyKey = "";
  c.innerHTML = `${above}<div class="${classes}" id="grid"></div>`;
  bindAbove();
  gridEl = $("#grid");
  dropNodes();
  bindGrid();
  layoutGrid(wasEmpty);
}
/**
 * The query the grid on screen was drawn for (LM.key: a redraw for the same one keeps the grid), what is drawn above it,
 * and the query whose list was empty when last drawn.
 */
let gridKey = "", gridAbove = "", emptyKey = "";

async function emptyTrashAsk() {
  const r = await confirmDeleteForever({ trash: true, title: t("휴지통의 항목을 모두 영구 삭제할까요?"), ok: t("휴지통 비우기") });
  if (!r) return;
  try {
    await DS.emptyTrash();
    if (r.clips.length) await DS.deleteForever(r.clips); // the clips of what was in the trash, if the person left the box on
    toast(t("휴지통을 비웠습니다"), "ok");
  } catch (e) { toast(e.message, "err"); }
}
/**
 * Ask before deleting for good (`ids`: entries, or `trash`: the whole trash). When clips of those originals would be left
 * with no original, the dialog has a box "이 원본으로 만든 클립 n개도 함께 삭제", on by default.
 * When boards would lose a picture a line says how many.
 * Resolves to null (cancelled) or {clips: ids to delete along with them}. Moving to the trash asks nothing.
 */
async function confirmDeleteForever({ ids = [], trash = false, title, ok = t("영구 삭제"), body = "" }) {
  let clips = [];
  try { clips = (DS.clipsOf && (await DS.clipsOf(trash ? null : ids))) || []; } catch (_) { clips = []; }
  const toggle = clips.length ? { label: t("이 원본으로 만든 클립 {0}개도 함께 삭제", clips.length), state: { value: true } } : null;
  const boards = async (more) => { try { return (DS.boardsUsing && (await DS.boardsUsing([...(trash ? [] : ids), ...more], trash))) || 0; } catch (_) { return 0; } };
  const withClips = await boards(clips), alone = clips.length ? await boards([]) : withClips; // the box takes the clips off boards too
  const note = () => { const n = toggle && !toggle.state.value ? alone : withClips; return n ? t("보드 {0}개에서 쓰고 있습니다", n) : ""; };
  if (!(await askConfirm({ title, body, ok, danger: true, toggle, note }))) return null;
  return { clips: toggle && toggle.state.value ? clips : [] };
}
/** The locked folders that `folderIds` are in or under (each folder with a lock of its own on the way up, itself included). */
function lockIdsOf(folderIds) {
  const out = new Set();
  for (const fid of folderIds) {
    const seen = new Set();
    for (let f = folderOf(fid); f && !seen.has(f.id); f = f.parent ? folderOf(f.parent) : null) { seen.add(f.id); if (f.locked) out.add(f.id); }
  }
  return out;
}
/**
 * A clip whose original is in a locked folder, moved out of that lock: asked once, because the clip's preview frame (an audio clip's name and span) is then no longer sealed with the original.
 * `patch` is the item edit (`add_folders`, `remove_folders`, `move_folder`). Resolves true to go on.
 */
async function confirmClipLeavesLock(ids, patch) {
  if (!(patch.remove_folders || patch.move_folder !== undefined)) return true; // only leaving a folder can leave its lock
  let hits = 0, audio = false;
  for (const id of ids) {
    const it = entryOf(id);
    if (!it || !it.clip) continue;
    let orig = null;
    try { orig = await DS.originalOf(it); } catch (_) { orig = null; }
    const need = orig ? lockIdsOf(orig.folders || []) : new Set();
    if (!need.size) continue;
    const had = lockIdsOf(it.folders);
    if (![...need].every((l) => had.has(l))) continue; // it is outside already
    let f = new Set(it.folders);
    if (patch.move_folder !== undefined) f = new Set(patch.move_folder ? [patch.move_folder] : []);
    for (const x of patch.remove_folders || []) f.delete(x);
    for (const x of patch.add_folders || []) f.add(x);
    const now = lockIdsOf(f);
    if ([...need].some((l) => !now.has(l))) { hits++; if (!it.has_thumb) audio = true; }
  }
  if (!hits) return true;
  return askConfirm({
    title: hits > 1 ? t("클립 {0}개를 잠금 밖으로 옮길까요?", hits) : t("클립을 잠금 밖으로 옮길까요?"),
    body: audio ? t("이 클립의 원본은 잠긴 폴더에 있습니다. 밖으로 옮기면 클립의 이름과 구간이 잠금 밖에 보입니다. 원본은 그대로 잠겨 있습니다.")
      : t("이 클립의 원본은 잠긴 폴더에 있습니다. 밖으로 옮기면 미리보기 한 장이 잠금 밖에 보입니다. 원본은 그대로 잠겨 있습니다."),
    ok: t("옮기기"), icon: "lock",
  });
}

// ------------------------------------------------------------------ masonry grid (only visible cards are in the page)
// pmax[i]: lowest bottom edge among cards 0..i; smin[i]: highest top edge among
// cards i.. (both monotone): the cards near the screen are found by binary
// search, not by walking the whole list on every scroll event.
// Cards that scroll out of range are kept for re-use (`pool`): a fast scroll then
// moves and refills existing nodes instead of making and dropping a screenful
// of elements per frame (desktop-tauri/README.md: the 40,000 px/s stress scroll).
let pos = [], nodes = new Map(), pool = [], pmax = [], smin = [], thumbTag = 0, cancels = [];
// 0: no re-use (every card made and dropped, as before the pool; measurements compare the two).
let POOL_MAX = 400;
function colsFor(w) {
  if (DESK()) return Math.max(2, Math.round(w / [150, 196, 260][S.size])); // 5 columns at the mockup's width
  const base = w < 600 ? 3 : w < 900 ? 4 : w < 1300 ? 5 : 6;
  return Math.max(1, base + [1, 0, -1][S.size]);
}
/**
 * Lay the cards out. `content`: the list may have changed on the grid on screen (an edit, a sync): cards that change place
 * travel there, new ones fade in with their picture, gone ones fade out. A resize, another thumbnail size or a
 * new view place everything at once.
 */
function layoutGrid(content = false) {
  if (!gridEl) return;
  const W = gridEl.clientWidth;
  // A panel toggle moved the grid's left edge at once; the cards keep their old screen places by
  // starting the grid displaced by that much, and both come to rest together (glideGrid).
  if (glideFrom !== null) {
    const d = glideFrom - gridEl.getBoundingClientRect().left;
    glideFrom = null;
    if (d && !matchMedia("(prefers-reduced-motion: reduce)").matches) gridEl.animate({ transform: [`translateX(${d}px)`, "none"] }, { duration: 240, easing: GLIDE_EASE });
  }
  const gap = parseFloat(getComputedStyle(gridEl).getPropertyValue("--grid-gap")) || 4, cols = colsFor(W), cw = (W - gap * (cols - 1)) / cols;
  const h = new Array(cols).fill(0), list = S.list, n = list.length;
  const shape = W + "/" + cols, resized = !!laid && laid !== shape;
  laid = shape;
  let changed = laidIds.length !== n;
  laidIds.length = n;
  // This pass runs on every resize of the pane (a window being dragged wider fires it per frame), so
  // it reuses its position objects and its two edge arrays instead of making 50,000 new ones each
  // time: no allocation per frame, no collector pauses (style.css §6).
  if (pos.length > n) pos.length = n;
  for (let i = 0; i < n; i++) {
    const it = list[i];
    const bb = it.board && it.board.bbox; // a mood board's card has the shape of what is on it
    let ar = it.width && it.height ? it.height / it.width : bb && bb[2] && bb[3] ? bb[3] / bb[2] : 1;
    ar = Math.min(2.4, Math.max(0.45, ar));
    let c = 0; for (let j = 1; j < cols; j++) if (h[j] < h[c] - 1) c = j;
    const p = pos[i] || (pos[i] = { x: 0, y: 0, w: 0, h: 0 });
    const x = c * (cw + gap), ph = Math.round(cw * ar);
    if (laidIds[i] !== it.id || p.x !== x || p.y !== h[c] || p.h !== ph) { changed = true; laidIds[i] = it.id; }
    p.x = x; p.y = h[c]; p.w = cw; p.h = ph;
    h[c] += p.h + gap;
  }
  pmax.length = n; smin.length = n;
  for (let i = 0, m = -Infinity; i < n; i++) pmax[i] = m = Math.max(m, pos[i].y + pos[i].h);
  for (let i = n - 1, m = Infinity; i >= 0; i--) smin[i] = m = Math.min(m, pos[i].y);
  let max = 0; for (const x of h) if (x > max) max = x;
  gridEl.style.height = max + "px";
  if (resized) stopTween();
  const tween = content && changed && !resized && !reducedMotion();
  if (tween) startTween();
  renderVisible(tween);
}
/** The grid's width and columns, and the ids in order, as last laid out ("" : a grid not laid out yet). */
let laid = "", laidIds = [];
const reducedMotion = () => matchMedia("(prefers-reduced-motion: reduce)").matches;
/** The content tween: `.grid.tween .card.mv` moves for 240 ms (style.css); renderVisible picks the cards. */
let tweenTimer = 0;
function startTween() {
  gridEl.classList.add("tween");
  clearTimeout(tweenTimer);
  tweenTimer = setTimeout(() => { stopTween(); visibleSoon(); }, 320); // visibleSoon: cards that travelled out of range go
}
function stopTween() {
  clearTimeout(tweenTimer);
  if (!gridEl || !gridEl.classList.contains("tween")) return;
  gridEl.classList.remove("tween");
  for (const n of nodes.values()) n.classList.remove("mv");
}
/** How long a new card waits for its preview before it is shown as it is (a peer that has it may be gone). */
const COMING_MS = 3000;
/** A card new on screen after a change of the list: unseen until its picture is in (startThumb), then it fades in. */
function comeIn(n) {
  n.classList.add("coming");
  n._coming = setTimeout(() => reveal(n), COMING_MS);
  if (!n._img) reveal(n); // no preview to wait for
}
function reveal(n) {
  if (!n._coming) return;
  clearTimeout(n._coming);
  n._coming = 0;
  n.classList.remove("coming");
  n._anim = n.animate([{ opacity: 0, transform: "scale(.94)" }, { opacity: 1, transform: "none" }], { duration: 240, easing: GLIDE_EASE });
}
/** The cards of entries that left the list, while they fade out. */
const leaving = new Set();
function goOut(n) {
  if (n._coming) return releaseNode(n); // never seen: nothing to fade
  quiet(n);
  n.classList.remove("mv");
  n.classList.add("going");
  leaving.add(n);
  n._anim = n.animate([{ opacity: 1, transform: "none" }, { opacity: 0, transform: "scale(.94)" }], { duration: 180, easing: "ease-out", fill: "forwards" });
  n._anim.onfinish = () => {
    if (!leaving.delete(n)) return;
    n.classList.remove("going");
    releaseNode(n);
    n._css = "display:none"; n.style.cssText = n._css;
  };
}
/** Stop a card's own fade (it is being re-used or dropped). */
function quiet(n) {
  if (n._coming) { clearTimeout(n._coming); n._coming = 0; n.classList.remove("coming"); }
  if (n._anim) { n._anim.onfinish = null; n._anim.cancel(); n._anim = null; }
}
/** Entry `a` is now shown as `b` (the same picture, merged): its card is `b`'s from here on. */
function rekeyCard(a, b) {
  const n = nodes.get(a);
  if (!n || nodes.has(b)) return;
  nodes.delete(a);
  nodes.set(b, n);
  n.dataset.id = b;
  if (n._for === a) n._for = b;
}
/**
 * A side panel is about to open or close: the grid takes its new width at once (one layout, no
 * column shuffling on each frame of a width tween) and the cards on screen glide to their new
 * places (`.grid.glide .card.mv`, style.css). Call it before the width changes.
 */
let glideTimer = 0, glideFrom = null;
const GLIDE_EASE = "cubic-bezier(.2, .8, .2, 1)";
function glideGrid() {
  if (!gridEl) return;
  gridEl.classList.add("glide");
  // layoutGrid starts the grid displaced to this (below); a second call before that layout keeps the first
  if (glideFrom === null) glideFrom = gridEl.getBoundingClientRect().left;
  clearTimeout(glideTimer);
  glideTimer = setTimeout(() => {
    glideFrom = null;
    for (const n of nodes.values()) n.classList.remove("mv");
    if (gridEl) gridEl.classList.remove("glide");
  }, 320);
}
/** Forget every card (a new grid element). */
function dropNodes() {
  for (const n of nodes.values()) { releaseNode(n); n.remove(); }
  for (const n of leaving) { releaseNode(n); n.remove(); }
  for (const n of pool) n.remove();
  nodes = new Map(); pool = []; leaving.clear();
  clearTimeout(tweenTimer);
  laid = ""; laidIds.length = 0;
}
/** A card out of range: its preview request is dropped, the node waits in the pool. */
function releaseNode(n) {
  quiet(n);
  if (n._tag && !n._done) cancels.push(n._tag);
  n._tag = null; n._done = true; n._for = null; n._wait = null;
  pool.push(n);
}
/** Which preview an item has. Only a link item's is made anew under the same id (a new key, a new hash), so the picture is read again. */
const previewKey = (it) => (it.link ? it.fk || it.ch || "" : "");
/** What a card shows: when this changes the card is drawn again. */
const cardSig = (it) => [it.name, it.has_thumb ? 1 : 0, it.ext, it.mime, it.width, it.height, it.clip ? it.clip.a + "-" + it.clip.b : "", it.board ? it.board.n + "-" + it.board.rev : "",
  isLink(it) ? it.url : "", previewKey(it),
  cardOnlyHere(it) ? 1 : 0, // (always drawn: the "only on this device" sign does not follow the view option)
  S.badges ? [it.star, it.pending ? 1 : 0, it.vault ? 1 : 0, it.siblings || 0].join(",") : ""].join("|");
/**
 * Draw `it` into card `n` (new, re-used from the pool, or changed). A card with a
 * preview keeps its <img>: only the source changes, and the old picture is hidden
 * (`.ld`) until the new one is decoded. `force`: the preview itself changed.
 */
function fillCard(n, it, force) {
  n._sig = cardSig(it);
  if (!it.has_thumb) {
    n._img = n._cx = null;
    n._tag = null; n._done = true; n._for = it.id;
    n.classList.remove("ld");
    n.innerHTML = cardInner(it);
    if (it.board) boardThumbWant(it.id); // its picture is drawn here (8c-board-thumb.js)
    return;
  }
  if (!n._img) {
    n.textContent = "";
    const img = document.createElement("img");
    img.decoding = "async"; img.alt = ""; img.draggable = false;
    const cx = document.createElement("span");
    cx.className = "cx";
    n.append(img, cx);
    n._img = img; n._cx = cx; n._for = null;
  }
  n._cx.innerHTML = cardExtras(it);
  const pv = previewKey(it);
  if (n._for === it.id && n._pv === pv && !force) return; // same picture: only the name or the marks changed
  n._pv = pv;
  // The same entry's preview again (the original arrived, it was made anew): the picture on screen stays until the new one is in.
  const swap = n._for === it.id && !n.classList.contains("ld") && n._img.naturalWidth > 0;
  // A card re-used for another entry drops the picture it had: when this entry's preview is not here yet (it comes
  // from a peer), the card is shown empty, never with another entry's picture.
  if (n._for !== it.id) n._img.removeAttribute("src");
  n._for = it.id;
  n._tag = "g" + ++thumbTag;
  if (!swap) n.classList.add("ld");
  // A very fast scroll: no request yet (most of these cards are gone a frame later); asked once it slows down.
  if (FAST.on) { n._wait = it; n._done = true; return; }
  startThumb(n, it);
}
/** Ask the data source for the card's preview (desktop: an gl:// request, cancelled if the card leaves first). */
function startThumb(n, it) {
  const img = n._img, tag = n._tag;
  n._wait = null;
  n._done = false;
  const shown = () => { if (n._tag === tag) { n._done = true; n.classList.remove("ld"); } };
  img.onerror = shown;
  img.onload = () => {
    shown();
    // A new card comes in once its picture can be painted (no preview, or not here yet: it keeps waiting).
    if (n._coming && n._tag === tag) { const go = () => { if (n._tag === tag) reveal(n); }; img.decode().then(go, go); }
  };
  const u = DS.thumb(it, tag);
  if (u && typeof u.then === "function") u.then((x) => { if (n._tag !== tag) return; if (x) img.src = x; else shown(); });
  else if (u) img.src = u;
  else shown();
}
/** A preview arrived (or was dropped as damaged): read it again where it shows. */
function reloadThumb(id) {
  const n = nodes.get(id), it = entryOf(id);
  if (n && it) fillCard(n, it, true);
}
// Scroll speed: above FAST_PX_MS (6,000 px/s; a person's fast wheel is ~4,000) cards take no previews
// until the scroll has slowed or stopped for 120 ms. At the 40,000 px/s stress scroll the requests
// and their cancellations, not the cards, were what dropped frames (desktop-tauri/README.md).
const FAST_PX_MS = 6, FAST = { on: false, y: 0, t: 0, timer: 0 };
function scrollPace(y) {
  const now = performance.now(), v = FAST.t ? Math.abs(y - FAST.y) / Math.max(1, now - FAST.t) : 0;
  FAST.y = y; FAST.t = now;
  // The timer restarts only while the scroll is fast: a slower scroll after a fast one gets its previews 120 ms later.
  if (v > FAST_PX_MS) {
    FAST.on = true;
    clearTimeout(FAST.timer);
    FAST.timer = setTimeout(() => {
      FAST.on = false; FAST.t = 0;
      for (const n of nodes.values()) if (n._wait) startThumb(n, n._wait);
    }, 120);
  }
}
/** `tween`: the list changed under the cards on screen (layoutGrid). */
function renderVisible(tween = false) {
  if (!gridEl || !gridEl.isConnected) return;
  const sc = scroller();
  scrollPace(sc ? sc.scrollTop : window.scrollY);
  const vh = sc ? sc.clientHeight : innerHeight;
  const top = gridEl.getBoundingClientRect().top - (sc ? sc.getBoundingClientRect().top : 0);
  // The phone keeps a screen above and two below (fast flicks); the desktop half a screen each way (a wheel moves less, and fewer cards keep frames short).
  const from = DESK() ? -top - vh * 0.5 : -top - vh, to = DESK() ? -top + vh * 1.5 : -top + vh * 2;
  const keep = new Set(), want = [];
  const first = (a, ok) => { let lo = 0, hi = a.length; while (lo < hi) { const m = (lo + hi) >> 1; if (ok(a[m])) hi = m; else lo = m + 1; } return lo; };
  const end = Math.min(S.list.length, first(smin, (y) => y > to));
  for (let i = first(pmax, (b) => b >= from); i < end; i++) {
    const p = pos[i];
    if (!p || p.y + p.h < from || p.y > to) continue;
    keep.add(S.list[i].id);
    want.push(i);
  }
  // On the screen itself (not only in the range kept around it): only such cards animate.
  const onScreen = (y, ph) => y + ph > -top && y < -top + vh;
  if (tween && nodes.size) {
    const at = new Map();
    for (let i = 0; i < S.list.length && at.size < nodes.size; i++) if (nodes.has(S.list[i].id)) at.set(S.list[i].id, i);
    for (const [id, n] of nodes) {
      const i = at.get(id);
      if (i === undefined) { if (onScreen(n._y, n._h)) { nodes.delete(id); goOut(n); } }
      // Leaving the range from a place on the screen: it travels there, it does not blink out.
      else if (!keep.has(id) && onScreen(n._y, n._h)) { keep.add(id); want.push(i); }
    }
  }
  // Out of range first, so this frame's new cards re-use those nodes.
  for (const [id, n] of nodes) if (!keep.has(id)) { releaseNode(n); nodes.delete(id); }
  const desk = DESK(), glide = gridEl.classList.contains("glide");
  for (const i of want) {
    const it = S.list[i], p = pos[i];
    let n = nodes.get(it.id);
    const fresh = !n;
    // Only a card that was already here travels; one made or re-used now must not fly in from its last place.
    if (n && glide) n.classList.add("mv");
    if (n && tween) n.classList.toggle("mv", onScreen(n._y, n._h) || onScreen(p.y, p.h));
    if (!n) {
      n = POOL_MAX ? pool.pop() : null;
      if (!n) { n = document.createElement("div"); n.className = "card"; gridEl.appendChild(n); }
      n.classList.remove("mv");
      n.dataset.id = it.id;
      fillCard(n, it);
      nodes.set(it.id, n);
    } else if (n._sig !== cardSig(it)) fillCard(n, it);
    // Only what changed is written: an unchanged style or attribute still costs a style pass per card per frame.
    const css = `left:${p.x}px;top:${p.y}px;width:${p.w}px;height:${p.h}px`;
    if (n._css !== css) { n._css = css; n.style.cssText = css; n._y = p.y; n._h = p.h; }
    if (fresh && tween && onScreen(p.y, p.h)) comeIn(n);
    const sel = S.sel.has(it.id), foc = desk && S.focus === it.id;
    if (n._sel !== sel) { n._sel = sel; n.classList.toggle("sel", sel); }
    if (n._foc !== foc) { n._foc = foc; n.classList.toggle("focus", foc); }
  }
  // Nodes left in the pool are hidden; beyond a few screens' worth they go.
  while (pool.length > POOL_MAX) pool.pop().remove();
  for (const n of pool) if (n._css !== "display:none") { n._css = "display:none"; n.style.cssText = n._css; }
  // Scrolled away before the preview came: the desktop shell drops the request.
  if (cancels.length) DS.cancelThumbs(cancels.splice(0));
  // Videos on screen with no preview yet: a frame is made for them, a few at a time (5h-video.js).
  if (!FAST.on) videoPreviewWant(want.map((i) => S.list[i].id));
}
/** A card without a preview (the placeholder and the rest). */
function cardInner(it) {
  if (it.board) return `<div class="bthumb" data-bthumb="${esc(it.id)}">${boardThumbInner(it)}</div>${cardExtras(it)}`; // the picture this device drew
  if (isAudio(it)) return `<div class="ph aud"><div>${ico("music")}<span>${esc(it.ext || t("파일"))}</span><small>${esc(it.name)}</small></div></div>${cardExtras(it)}`; // an audio file: a note, its type and name
  return `<div class="ph"><div>${esc(it.ext === "url" || it.pending ? t("링크") : it.ext || t("파일"))}<small>${esc(it.name)}</small></div></div>${cardExtras(it)}`;
}
/** The corner badge (each with its icon): a board "보드 · 14", a clip of a video or an audio file "0:06" (its length), a video "mp4", an audio file "mp3", a GIF. */
function cardBadge(it) {
  if (it.board) return `<span class="badge board">${ico("board")}${esc(t("보드 · {0}", it.board.n))}</span>`;
  if (it.clip) return `<span class="badge clip" title="${esc(t("클립"))}">${ico("clip")}${esc(fmtClock((it.clip.b - it.clip.a) / 1000))}</span>`;
  if (isVideo(it)) return `<span class="badge">${ico("play")}${esc(it.ext)}</span>`;
  if (isAudio(it)) return `<span class="badge">${ico("music")}${esc(it.ext)}</span>`;
  if (isPdf(it)) return '<span class="badge">PDF</span>';
  return it.ext === "gif" ? '<span class="badge">GIF</span>' : "";
}
/**
 * A link item: the link sign bottom left, a small play sign in the middle when its address has a player.
 * Not on an X post: it is often a picture, and X's preview of a video has a play sign drawn in.
 */
function cardLink(it) {
  if (!isLink(it)) return "";
  const e = playableLink(it.url);
  return `<span class="c-link" role="img" aria-label="${t("링크")}" title="${t("링크")}">${ico("link")}</span>${e && e.site !== "x" ? `<span class="c-play" aria-hidden="true">${ico("play")}</span>` : ""}`;
}
/** What lies over the picture: the video/GIF badge, the name, the link signs, the check and the marks (cardMarks). */
function cardExtras(it) {
  return `${cardBadge(it)}<div class="name">${esc(it.name)}</div><div class="check"></div>${cardLink(it)}${cardMarks(it)}`;
}
/**
 * Only on this device: originals added to a cache that no archive has confirmed yet (the web app's sync state,
 * updateLocalOnly; the iPhone app's sync status). An archive never shows it.
 */
const cardOnlyHere = (it) => { const here = DS.onlyHere(); return here.size > 0 && recordsOf(it).some((id) => here.has(id)); };
/**
 * The card marks: round state marks top left, and the rating as small stars bottom right. "Only on this device" is
 * always drawn (the original is at risk until an archive has it, whatever the view option says); the rest
 * (address only, in a locked folder, merged versions, the stars) follow the view option "별점과 상태 표시", off by
 * default: the design's quiet grid.
 */
function cardMarks(it) {
  const st = [];
  if (cardOnlyHere(it)) st.push(["onlyHere", t("이 기기에만 있음")]);
  if (S.badges) {
    if (it.pending) st.push(["link", t("주소만 저장됨")]);
    if (it.vault) st.push(["lock", t("잠금 폴더 안")]);
    if (it.siblings > 1) st.push(["merge", t("합쳐진 사진")]); // the web's items count their one version too
  }
  const stars = S.badges && it.star ? `<span class="c-stars" title="${esc(t("별 {0}개", it.star))}">${ico("star").repeat(it.star)}</span>` : "";
  return `${st.length ? `<span class="c-marks">${st.map(([i, l]) => `<span class="c-mark${i === "onlyHere" ? " oh" : ""}" title="${esc(l)}" aria-label="${esc(l)}">${ico(i)}</span>`).join("")}</span>` : ""}${stars}`;
}
function updateSel() {
  for (const [id, n] of nodes) {
    const sel = S.sel.has(id), foc = DESK() && S.focus === id;
    if (n._sel !== sel) { n._sel = sel; n.classList.toggle("sel", sel); }
    if (n._foc !== foc) { n._foc = foc; n.classList.toggle("focus", foc); }
  }
  if (DESK()) return deskSelChanged();
  renderBar();
}
/** Enter the selection (long press, the "more" sheet): a back step of its own. */
function beginSelecting() {
  if (S.selecting) return;
  S.selecting = true; S.sel.clear();
  if (!DESK()) pushEntry({ kind: "mode", id: "select", close: () => endSelecting() });
}
/** The selection off, on the entry it has: the popstate closes it here (no state changes from the router). */
function endSelecting() {
  if (!S.selecting) return;
  S.selecting = false; S.sel.clear();
  refresh();
}
function setSelecting(on) {
  if (on === S.selecting) return;
  if (on) beginSelecting();
  else {
    const at = entries.findIndex((x) => x.kind === "mode" && x.id === "select");
    if (!DESK() && at >= 0) {
      if (at === entries.length - 1) { closeTop(); return; }
      // A sheet over it is closing (a tag or folder action): its step goes once that has settled.
      S.selecting = false; S.sel.clear();
      whenSettled(() => {
        if (S.selecting) return;
        const top = entries[entries.length - 1];
        if (top && top.kind === "mode" && top.id === "select") closeTop(); else endSelecting();
      });
      refresh();
      return;
    }
    endSelecting();
  }
  refresh();
}
/** The search open/closed: a back step of its own (a view change ends it). */
function setSearch(on) {
  if (on === S.searchOpen) { if (on) { const q = $("#q"); if (q) q.focus(); } return; }
  if (on) {
    S.searchOpen = true;
    if (!DESK()) pushEntry({ kind: "mode", id: "search", close: () => endSearchNow() });
    refresh();
    const q = $("#q"); if (q) q.focus();
  } else {
    const at = entries.findIndex((x) => x.kind === "mode" && x.id === "search");
    if (!DESK() && at >= 0) {
      if (at === entries.length - 1) { closeTop(); return; }
      endSearch();
      whenSettled(() => {
        if (S.searchOpen) return;
        const top = entries[entries.length - 1];
        if (top && top.kind === "mode" && top.id === "search") closeTop(); else endSearchNow();
      });
      return;
    }
    endSearchNow();
  }
}
/** The search's state off; the caller refreshes (the view change's refresh draws it). */
function endSearch() {
  S.searchOpen = false; S.search = "";
  const q = $("#q"); if (q) q.value = "";
}
function endSearchNow() {
  if (!S.searchOpen) return;
  endSearch();
  refresh();
}
/** A long press fired and its release (the click) is still to come. Shared by every grid drawn: the long press redraws the
 *  grid, and the card now stays under the finger, so the click lands on a card of the new grid. */
let gridLongFired = false;
function bindGrid() {
  if (DESK()) return deskBindGrid(gridEl); // mouse and keyboard selection (7-desktop.js)
  let timer = null, start = null;
  gridEl.addEventListener("pointerdown", (e) => {
    const card = e.target.closest(".card");
    if (!card) return;
    start = { x: e.clientX, y: e.clientY };
    gridLongFired = false;
    clearTimeout(timer);
    timer = setTimeout(() => {
      gridLongFired = true;
      if (navigator.vibrate) navigator.vibrate(15);
      if (!S.selecting) beginSelecting();
      toggleSel(card.dataset.id);
      refresh();
    }, 450);
  });
  gridEl.addEventListener("pointermove", (e) => { if (start && Math.hypot(e.clientX - start.x, e.clientY - start.y) > 10) clearTimeout(timer); });
  gridEl.addEventListener("pointerup", () => clearTimeout(timer));
  gridEl.addEventListener("pointercancel", () => clearTimeout(timer));
  gridEl.addEventListener("contextmenu", (e) => e.preventDefault());
  gridEl.addEventListener("click", (e) => {
    const card = e.target.closest(".card");
    if (!card || gridLongFired) { gridLongFired = false; return; }
    if (S.selecting) { toggleSel(card.dataset.id); updateSel(); return; }
    openViewer(S.list.findIndex((i) => i.id === card.dataset.id));
  });
}
function toggleSel(id) { if (S.sel.has(id)) S.sel.delete(id); else S.sel.add(id); }

/** An action on the selection (element operations, one commit; "delete" removes for good). */
async function batch(action, extra, msg) {
  const ids = [...S.sel];
  try {
    if (action === "delete") await DS.deleteForever([...ids, ...((extra && extra.more) || [])]);
    else {
      const patch = ({
        trash: { trash: true }, restore: { trash: false }, add_tags: { add_tags: extra.tags || [] },
        add_folder: { add_folders: [extra.folder] }, remove_folder: { remove_folders: [extra.folder] },
        move_folder: { move_folder: extra.folder || "" }, star: { star: extra.star || 0 },
      })[action] || {};
      if (!(await confirmClipLeavesLock(ids, patch))) return;
      await DS.edit(ids, patch);
    }
    if (msg) { toast(msg, "ok"); if (S.selecting) setSelecting(false); else if (!DESK()) S.sel.clear(); }
    refresh();
  } catch (e) { toast(e.message, "err"); }
}
/**
 * The selection's folders (the picker): a folder is on when every picked
 * picture is in it, half-filled when some are. Each tap is written at once:
 * on adds them all, off takes them all out, and half puts back the ones that
 * were in it. Closing the picker after a change ends the phone's selection.
 */
function addSelectionToFolders() {
  const ids = [...S.sel], n = ids.length;
  const inside = new Map(); // folder → the picked pictures in it when the picker opened
  for (const id of ids) for (const f of new Set((entryOf(id) || {}).folders || [])) inside.set(f, [...(inside.get(f) || []), id]);
  const having = (test) => [...inside].filter(([, l]) => test(l.length)).map(([f]) => f);
  const now = (list) => [...new Set(list.map((id) => DS.follow(id)))]; // entries may merge while it is open
  openFolderPicker(having((c) => c === n), async (f, state) => {
    const on = now(state === "mixed" ? inside.get(f) : ids), patch = state === "false" ? { remove_folders: [f] } : { add_folders: [f] };
    if (!(await confirmClipLeavesLock(on, patch))) return false;
    await DS.edit(on, patch);
    return true;
  }, {
    title: t("폴더 선택"), partial: having((c) => c < n),
    onClose: (changes) => {
      if (!changes.length) return;
      const add = changes.some((c) => c.to === "true"), rem = changes.some((c) => c.to === "false");
      toast(!add ? t("폴더에서 뺐습니다") : rem ? t("{0}개의 폴더 지정을 바꿨습니다", n) : t("{0}개를 폴더에 넣었습니다", n), "ok");
      if (!DESK()) setSelecting(false); else refresh();
    },
  });
}
/** Delete on the selection: to the trash, or (in the trash) for good after asking. */
async function trashSelection() {
  if (!S.sel.size) return;
  if (S.view === "trash") {
    const r = await confirmDeleteForever({ ids: [...S.sel], title: t("{0}개를 영구 삭제할까요? 되돌릴 수 없습니다.", S.sel.size) });
    if (r) batch("delete", { more: r.clips }, t("영구 삭제했습니다"));
  }
  else batch("trash", {}, t("휴지통으로 옮겼습니다"));
}

/** The folder password questions on screen, by folder id: a second add to the same folder waits for the one that is there. */
const lockAsks = new Map();
/** Ask for the password of the locked folder `id` and open it (its items have their own key). Resolves true once it is open, false when cancelled. */
function askFolderPassword(id) {
  if (lockAsks.has(id)) return lockAsks.get(id);
  const f = folderOf(id);
  if (!f || !f.locked) return Promise.resolve(false);
  const asked = askText({
    title: t("'{0}' 폴더 비밀번호", f.name), icon: "key", password: true, autocomplete: "current-password", ok: t("열기"), busy: t("여는 중…"),
    check: async (pw) => ((await DS.unlockFolder(id, pw)) ? "" : t("폴더 비밀번호가 틀렸습니다")),
  }).then((pw) => {
    if (!pw) return false;
    toast(t("열었습니다. 앱을 닫으면 다시 잠깁니다"), "ok");
    return true;
  }).finally(() => lockAsks.delete(id));
  lockAsks.set(id, asked);
  return asked;
}
/** Open a locked folder and show it. */
async function unlockFolder(id) {
  if (await askFolderPassword(id)) setView("folder:" + id);
}
/**
 * Before something is put into `folderIds`: the password of each closed locked folder they are or lie in, the outermost
 * first. The view stays. Resolves false when one was cancelled (then nothing is to be added).
 */
async function openLocksFor(folderIds) {
  let asked = false;
  const outermost = (id) => [...lockIdsOf([id])].map(folderOf).filter((f) => !f.open).pop(); // (lockIdsOf goes from the folder up)
  for (const id of folderIds || []) {
    for (let f = outermost(id); f; f = outermost(id)) {
      if (!(await askFolderPassword(f.id))) return false;
      asked = true;
    }
  }
  if (asked) refresh();
  return true;
}

/**
 * Show a view. On the phone a person's navigation keeps a back step (a view
 * entry knows the view it came from); a view change from the back/forward
 * history does not. A view change ends the search.
 */
function setView(v, opts = {}) {
  if (DESK()) { deskNavPush(v); applyView(v); return; } // back/forward history (7-desktop.js)
  if (opts.fromHistory) { applyView(v, opts.scroll | 0); return; }
  const prev = { view: S.view, scroll: window.scrollY || 0 };
  const commit = () => {
    const top = entries[entries.length - 1];
    if (prev.view !== v) {
      if (top && top.kind === "mode") {
        // The search ends with the view; its step becomes this view's step
        // (a view and a mode are never two steps at once).
        if (top.id === "search") endSearch();
        top.kind = "view"; top.id = null; top.view = v; top.prev = prev; top.swallow = null;
        top.close = () => restoreView(prev);
        history.replaceState({ n: top.n, s: SESSION }, "");
      } else {
        pushEntry({ kind: "view", view: v, prev, close: () => restoreView(prev) });
      }
    }
    applyView(v);
  };
  if (layers.length) { closeAll(); whenSettled(commit); } else commit();
}
/** Put a view on screen; `scroll` is the place to keep (back/forward), otherwise the top. */
function applyView(v, scroll) {
  S.view = v;
  localStorage.setItem("view", v);
  if (v === "random") S.seed = Math.random();
  S.sel.clear(); S.selecting = false; S.focus = null; S.anchor = null;
  closeAll(); // the drawer and sheets over the library close with it
  refresh();
  if (scroll) requestAnimationFrame(() => window.scrollTo(0, scroll)); else scrollTop0();
}
function restoreView(prev) {
  const gone = prev.view.startsWith("folder:") && !folderOf(prev.view.slice(7));
  applyView(gone ? "all" : prev.view, prev.scroll);
}

// ------------------------------------------------------------------ back (phone) and layers (desktop)
// On the phone every back destination keeps a history entry of its own: the
// sheets, the viewer and the drawer (a layer), the selection and the search
// (a mode), and a view of the drawer (a folder, a tag, the trash...). The
// desktop has no back button: a plain stack, Esc closes the top.
const layers = [];        // the open layers, bottom first (the desktop's whole stack): { close, swallow, el, scrim, back, drag, top }
const MAX_DEPTH = 4;      // Scrims and sheets use z 60..67, the caption buttons (70) stay above
const entries = [];       // the phone's destinations above the boot entry, oldest first
const SESSION = Date.now().toString(36) + Math.random().toString(36).slice(2, 8);
let depth = 0;            // the current entry's depth: the boot entry is 0, each push one more
let traversing = 0;       // our own history steps still coming back (back / go)
let after = [];           // work waiting for those steps to settle
let collapsing = 0;       // a collapse back to the boot entry is under way
let collapseDone = null;  // its promise (a reloaded page reaches its base first)
let welcomeDepth = 0;     // the first screen's entries (dropped when the library opens)

/** One more back destination on the phone, with a history entry. */
function pushEntry(entry) {
  if (DESK()) return;
  const add = () => {
    entry.n = ++depth;
    entries.push(entry);
    if (entry.kind === "layer") { layers.push(entry.layer); refreshLayers(); }
    history.pushState({ n: entry.n, s: SESSION }, "");
  };
  if (traversing) after.push(add); else add();
}
/**
 * A sheet, a dialog, the viewer, the drawer. Returns the layer. `opts`: `swallow()` (back, Esc and an outside click
 * do not close it: an upload in progress), `el` (its element: inert while a layer is above it), `scrim` (a sheet's
 * own scrim: it gets the z-index of its depth), `back` (the element to focus when it closes), `drag` (a phone sheet's
 * drag: it stops when the layer is no longer the top), `onTop` (a hub: runs each time the layers above it have closed
 * and it is the top again, to draw what a sub-screen may have changed), `soft` (the layer below stays usable: the mood
 * board's library drawer).
 */
function pushLayer(close, opts = {}) {
  const layer = { close, swallow: opts.swallow || null, el: opts.el || null, scrim: opts.scrim || null, back: opts.back || null, drag: opts.drag || null, onTop: opts.onTop || null, soft: !!opts.soft, top: null, warned: false };
  if (DESK()) { layers.push(layer); refreshLayers(); return layer; }
  pushEntry({ kind: "layer", close, swallow: layer.swallow, layer });
  return layer;
}
const APP_KEEP = ".d-caption, .d-startbar, .toast"; // the window's buttons and drag strip, the status line: never inert
let appWatch = null;
/** What the layers imply for the page: depth (z-index, data-depth), `inert` below the top and on the app, a phone sheet's drag. */
function refreshLayers() {
  const n = layers.length;
  layers.forEach((l, i) => {
    const d = i + 1, isTop = i === n - 1;
    if (d > MAX_DEPTH && !l.warned) {
      l.warned = true;
      if (typeof GLEANASH_DEV_CREATE !== "undefined" && GLEANASH_DEV_CREATE) console.warn(`layer depth ${d} is past the limit of ${MAX_DEPTH}`);
    }
    l.depth = d;
    if (l.scrim) { // a sheet: its scrim 60 + 2(d-1), the sheet one above (the fifth and later share 68/69, under the caption buttons)
      const z = 60 + 2 * (Math.min(d, MAX_DEPTH + 1) - 1);
      l.scrim.style.zIndex = z;
      if (l.el) l.el.style.zIndex = z + 1;
    }
    if (l.scrim) l.scrim.dataset.depth = d; // the dim of a scrim goes by its depth (style.css)
    if (l.el) {
      l.el.dataset.depth = d;
      l.el.style.setProperty("--depth", d);
      const under = layers.slice(i + 1).some((x) => !x.soft);
      l.el.inert = under;
      l.el.classList.toggle("under", under); // another layer is above: a lighter shadow; on the phone it stands full height and shrinks
      l.el.style.setProperty("--shrink", (0.94 ** (n - d)).toFixed(4)); // the phone: scale .94 for each layer above
      // A desktop dialog is at least 48px narrower than the one below it: the CSS takes the smaller of its tier and this.
      const below = i > 0 ? layers[i - 1].el : null;
      if (below && below.classList.contains("center") && l.el.classList.contains("center")) l.el.style.setProperty("--max-w", (below.offsetWidth - 48) + "px");
      else l.el.style.removeProperty("--max-w");
    }
    if (!isTop && l.top !== false && l.drag) l.drag.cancel(); // a swipe in progress belongs to the top only
    // A new sheet takes the focus (its fields do so a moment later): what had it went inert.
    if (isTop && l.top === null && l.scrim && l.el && !l.el.contains(document.activeElement)) l.el.focus({ preventScroll: true });
    const revealed = isTop && l.top === false;
    l.top = isTop;
    if (revealed && l.onTop) l.onTop();
  });
  const app = document.getElementById("app");
  if (!app) return;
  const sheets = () => layers.some((l) => l.scrim);
  const apply = () => { const on = sheets(); for (const c of app.children) c.inert = on && !c.matches(APP_KEEP); };
  apply();
  if (!appWatch) { appWatch = new MutationObserver(apply); appWatch.observe(app, { childList: true }); } // a screen drawn while a layer is open
}
/**
 * Layers have just left the stack (`gone`, top first): the lower ones come alive again, and focus goes back to the element that
 * opened the lowest closed one, after the `inert` is lifted (the opener may be in the layer below).
 */
function afterClosed(gone) {
  refreshLayers();
  restoreFocus(gone);
}
function restoreFocus(gone) {
  const a = document.activeElement;
  if (a && a !== document.body && !a.closest(APP_KEEP) && !gone.some((l) => l.el && l.el.contains(a))) return; // focus is somewhere that took it on purpose (the window's buttons do not count: Tab reaches them)
  const b = gone[gone.length - 1].back;
  if (b && b.isConnected && b.focus && !b.closest("[inert]")) b.focus({ preventScroll: true });
  if (document.activeElement && document.activeElement !== document.body) return;
  const top = layers[layers.length - 1];
  if (top && top.el && top.scrim) top.el.focus({ preventScroll: true }); // nothing to go back to: the sheet below
}
/** A close that comes from the user (an outside click, Esc, a mouse button): the top layer, unless it swallows it. */
function dismissTop() {
  const top = layers[layers.length - 1];
  if (top && top.swallow && top.swallow()) return false;
  closeTop();
  return true;
}
function closeTop() {
  if (DESK()) { const layer = layers.pop(); if (layer) { layer.close(); afterClosed([layer]); } return; }
  if (!entries.length) return;
  if (traversing) { after.push(closeTop); return; }
  traversing++; history.back();
}
/**
 * Close this layer (its sheet) wherever it is in the stack: work that ends later (an import, an export) must not
 * close "whatever is on top by then". The top goes the usual way. A layer in the middle closes at once and the top stays.
 * On the phone its history entry stays as an empty step that a back skips (`unwind`).
 */
function closeLayer(ref) {
  if (!DESK() && traversing) { after.push(() => closeLayer(ref)); return; }
  const i = layers.findIndex((l) => l === ref || l.el === ref);
  if (i < 0) return;
  if (i === layers.length - 1) return closeTop();
  const [layer] = layers.splice(i, 1);
  if (!DESK()) { const e = entries.find((x) => x.layer === layer); if (e) e.empty = true; }
  layer.close();
  afterClosed([layer]);
}
/** Every open layer (a view change, an item action); modes and views stay. */
function closeAll() {
  const n = layers.length;
  if (!n) return;
  if (DESK()) { const gone = layers.splice(0).reverse(); for (const l of gone) l.close(); afterClosed(gone); return; }
  if (traversing) { after.push(closeAll); return; }
  traversing++; history.go(-(n + entries.filter((e) => e.empty).length));
}
function whenSettled(fn) { if (traversing) after.push(fn); else fn(); }
/** Back to the entry with depth `n`: close what was opened after it. */
function unwind(n) {
  depth = n; // the entry we are now on (a forward entry's steps cannot be restored)
  const keep = [], gone = [];
  while (entries.length) {
    const top = entries[entries.length - 1];
    if (top.n <= n) break;
    entries.pop();
    if (top.kind === "layer") {
      if (top.empty) continue; // closed already by closeLayer
      const i = layers.lastIndexOf(top.layer);
      if (i >= 0) layers.splice(i, 1);
      if (top.swallow && top.swallow()) { keep.push(top); continue; }
      gone.push(top.layer);
    }
    top.close();
  }
  for (const e of keep) pushEntry(e); // a back swallowed (an upload): the sheet takes a new step
  if (gone.length) afterClosed(gone); else if (keep.length) refreshLayers();
  // A step that a layer closed by `closeLayer` left behind: nothing to show, so the back goes on.
  const top = entries[entries.length - 1];
  if (top && top.empty && top.n === depth) { entries.pop(); traversing++; history.back(); }
}
function flushAfter() { while (!traversing && after.length) after.shift()(); }
window.addEventListener("popstate", (e) => {
  if (DESK()) return;
  const ours = !!(e.state && e.state.s === SESSION);
  if (collapsing) {
    collapsing--;
    if (traversing) traversing--;
    entries.length = 0; layers.length = 0; welcomeDepth = 0; depth = 0;
    history.replaceState({ n: 0, s: SESSION }, "");
    const done = collapseDone; collapseDone = null;
    if (done) done();
    flushAfter();
    return;
  }
  if (traversing) traversing--;
  unwind(ours ? e.state.n | 0 : 0); // an entry from before this page (a reload) is the base
  flushAfter();
});
/** The entry the app started on is the base. A reload at one of ours goes back to it first (no back spent on it). */
function rebaseHistory() {
  const n = (history.state && history.state.n) | 0;
  if (n > 0 && history.length > n) {
    return new Promise((resolve) => {
      collapsing++; traversing++; collapseDone = resolve;
      history.go(-n);
    });
  }
  history.replaceState({ n: 0, s: SESSION }, "");
  depth = 0;
  return Promise.resolve();
}
/** The first screen's entries are behind the library: back to the base, silently. */
function collapseWelcome() {
  if (!welcomeDepth) return;
  const n = welcomeDepth;
  welcomeDepth = 0;
  collapsing++; traversing++;
  history.go(-n);
}
// A keyboard on a phone (a tablet, a Chromebook): Esc closes the top, as on the desktop.
window.addEventListener("keydown", (e) => {
  if (DESK() || e.key !== "Escape" || composing(e) || !entries.length) return;
  e.preventDefault();
  dismissTop();
});
