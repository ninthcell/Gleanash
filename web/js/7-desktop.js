// ------------------------------------------------------------------ the desktop layout (Tauri shell)
// The wide-window variant of the same components: the grid fills the window
// and scrolls in its own pane under floating glass surfaces — the sidebar
// (views, folder tree, tags, the device row), the toolbar (one toggle for both
// sidebars, title and count, add, search, filter, sort), the inspector (the info
// component of 3-sheets.js) and page-drawn caption buttons. Mouse and keyboard
// selection (click, Ctrl, Shift, marquee, arrows, Ctrl+A, Delete, Space/Enter,
// Esc, Ctrl+C/V, F2, Ctrl+F, Ctrl+I), context menus drawn by the page, files
// in (the shell's drop event) and out (drag out of the window, onto folders).
// Everything goes through DS (1g-tauri.js); window operations through
// DS.shell (docs/DESKTOP_IPC.md §11).
const DK = {
  // With nothing stored (the first start) the info panel follows the sidebar, which is open by default:
  // the toolbar's one toggle shows or hides both.
  inspector: (localStorage.getItem("inspector") ?? (localStorage.getItem("sidebar") === "0" ? "0" : "1")) === "1", started: false, win: {}, menu: null, progress: "", bannerKey: "",
  startTimer: 0, dragHint: false,
  // The sidebar can be hidden (Ctrl+B), remembered like the inspector.
  sideOff: localStorage.getItem("sidebar") === "0",
  // Back/forward through the views (Alt+←/→, the mouse's side buttons).
  hist: [], hi: -1, navigating: false,
  pop: null, // the filter popover while open
  demo: false, // the library open is the demo (deleted when closed)
};
/** Folder colours (muted, like the status colours). */
const FOLDER_COLORS = ["", "#8a5a44", "#8a7a3c", "#4d7a4f", "#3f6f86", "#5b5a8e", "#86506f"];
const CAPTION_ICONS = {
  min: '<svg viewBox="0 0 12 12" class="cap"><path d="M1.5 6h9"/></svg>',
  max: '<svg viewBox="0 0 12 12" class="cap"><rect x="1.5" y="1.5" width="9" height="9" rx="1"/></svg>',
  restore: '<svg viewBox="0 0 12 12" class="cap"><rect x="1.5" y="3.5" width="7" height="7" rx="1"/><path d="M3.5 3.5v-2h7v7h-2"/></svg>',
  close: '<svg viewBox="0 0 12 12" class="cap"><path d="m1.5 1.5 9 9m0-9-9 9"/></svg>',
};

// ---------------------------------------------------- the window frame: caption buttons, drag region
function captionHtml() {
  // macOS: the system's traffic lights are the window's three buttons (the shell: Overlay title bar); only the "always on top" mark stays.
  const buttons = MAC ? "" : `
    <button class="cap-btn st" id="w-min" aria-label="${t("최소화")}" title="${t("최소화")}">${CAPTION_ICONS.min}</button>
    <button class="cap-btn st" id="w-max" aria-label="${t("최대화")}" title="${t("최대화")}">${DK.win.maximized ? CAPTION_ICONS.restore : CAPTION_ICONS.max}</button>
    <button class="cap-btn close st" id="w-close" aria-label="${t("닫기")}" title="${t("닫기")}">${CAPTION_ICONS.close}</button>`;
  return `<div class="d-caption" id="d-caption">
    <button class="cap-btn pin st" id="w-pin" aria-label="${t("항상 위에 끄기")}" title="${t("항상 위에 끄기")}" ${DK.win.on_top ? "" : "hidden"}>${ico("pin")}</button>${buttons}</div>`;
}
function bindCaption(root = document) {
  const on = (id, fn) => { const b = $(id, root); if (b) b.onclick = fn; };
  on("#w-min", () => DS.shell("minimize"));
  on("#w-max", () => DS.shell("toggle_maximize").then(winState));
  on("#w-close", () => closeWindow());
  on("#w-pin", () => setOnTop(false));
  const cap = $("#d-caption", root);
  if (cap) cap.addEventListener("contextmenu", (e) => { e.preventDefault(); openWindowMenu(e.clientX, e.clientY); });
}
function winState(s) {
  if (!s) return;
  DK.win = s;
  const b = $("#w-max");
  if (b) { b.innerHTML = s.maximized ? CAPTION_ICONS.restore : CAPTION_ICONS.max; b.setAttribute("aria-label", s.maximized ? t("이전 크기로") : t("최대화")); }
  const pin = $("#w-pin");
  if (pin) pin.hidden = !s.on_top;
  document.documentElement.classList.toggle("on-top", !!s.on_top);
  document.documentElement.classList.toggle("maximized", !!s.maximized);
  document.documentElement.classList.toggle("click-through", !!s.click_through);
  const bp = $("#bd-pin");
  if (bp) bp.setAttribute("aria-pressed", !!s.on_top);
}
/**
 * The caption area (toolbar background, start screen top, the sidebar's top strip, the viewer's top strip): the system's move loop; double-click
 * maximizes; right-click: the window menu. `inZone(e)` narrows the element to part of it (the sidebar: only above its list).
 */
const DRAG_SKIP = "button, input, select, textarea, a, .d-title, .d-search"; // what in a drag area is a control
const DRAG_REGIONS = [];
function dragRegion(el, inZone) {
  const press = (double) => {
    if (double) DS.shell("toggle_maximize").then(winState);
    else DS.shell("drag");
  };
  // Areas of screens that have gone (a closed viewer's strip) leave the list when the next one comes.
  for (let i = DRAG_REGIONS.length - 1; i >= 0; i--) if (!DRAG_REGIONS[i].el.isConnected) DRAG_REGIONS.splice(i, 1);
  DRAG_REGIONS.push({ el, inZone, press });
  el.addEventListener("mousedown", (e) => {
    if (e.button !== 0 || e.target.closest(DRAG_SKIP) || (inZone && !inZone(e))) return;
    press(e.detail === 2);
  });
  el.addEventListener("contextmenu", (e) => {
    if (e.target.closest("button, input, select, textarea, a, .d-search") || (inZone && !inZone(e))) return;
    e.preventDefault();
    openWindowMenu(e.clientX, e.clientY);
  });
}
/**
 * A press on a layer's scrim (a dialog is open): the scrim covers the toolbar and the sidebar, so their drag areas never
 * see it. If the point lies on a drag area (and not on a control of it), the window moves as it would without the
 * dialog; the scrim still takes a plain click and closes the top layer. It is called from the
 * scrim's `pointerdown`: that one is cancelled there (so a field below keeps its focus away), and a cancelled
 * `pointerdown` means the page gets no `mousedown` for the press.
 */
let lastThrough = null;
function dragThrough(e) {
  if (e.button !== 0 || (e.pointerType && e.pointerType !== "mouse")) return;
  const inRect = (r) => e.clientX >= r.left && e.clientX < r.right && e.clientY >= r.top && e.clientY < r.bottom;
  for (const r of DRAG_REGIONS) {
    if (!r.el.isConnected || !inRect(r.el.getBoundingClientRect())) continue;
    if ([...r.el.querySelectorAll(DRAG_SKIP)].some((c) => inRect(c.getBoundingClientRect()))) continue;
    if (r.inZone && !r.inZone(e)) continue;
    // A pointerdown has no click count: a second press close to the first in time and place is the double-click.
    const double = !!lastThrough && e.timeStamp - lastThrough.at < 500 && Math.hypot(e.clientX - lastThrough.x, e.clientY - lastThrough.y) < 6;
    lastThrough = double ? null : { at: e.timeStamp, x: e.clientX, y: e.clientY };
    r.press(double);
    return;
  }
}
/** Keep the window above others (the shell's `on_top`, remembered by it); a pin among the caption buttons while on. */
function setOnTop(on) {
  return DS.shell("on_top", { on }).then(winState, (e) => toast(e.message, "err"));
}
/**
 * The window's menu (the page draws the frame, so there is no system menu):
 * right-click on the caption area or the caption buttons, or Alt+Space.
 */
function openWindowMenu(x, y) {
  const w = DK.win || {}, mark = (on) => (on ? "check" : "");
  const items = [
    [t("최소화"), "", () => DS.shell("minimize")],
    [w.maximized ? t("이전 크기로") : t("최대화"), "", () => DS.shell("toggle_maximize").then(winState)],
    [t("항상 위에"), mark(w.on_top), () => setOnTop(!w.on_top)],
  ];
  if (DK.started && $("#d-side")) items.push("-",
    [t("사이드바"), mark(!DK.sideOff), () => toggleSidebar(), { key: "Ctrl+B" }],
    [t("정보 패널"), mark(DK.inspector), () => toggleInspector(), { key: "Ctrl+I" }]);
  items.push("-", [t("닫기"), "close", () => closeWindow(), { key: MAC ? "Ctrl+W" : "Alt+F4" }]);
  showMenu(x, y, items);
}

// ---------------------------------------------------- the mood board's window
// While a board is open the shell is in board mode: its own "always on top", and click-through on request (Ctrl+T;
// off again with Ctrl+T, the tray menu, or closing the board). The board's bar and the window buttons show while the
// pointer is at the top, Alt+drag moves the window, and the WebView's own keys do nothing.
const BOARD_BAR_MS = 2000;   // the bar hides this long after the pointer left the top
const BOARD_BAR_ZONE = 96;   // px from the top that show it
/** Ctrl + these, and these function keys, are the WebView's (reload, print, find, new window, save, ...). */
const WEBVIEW_CTRL_KEYS = "rpfgnsoujh";
const WEBVIEW_F_KEYS = ["F3", "F5", "F7"];

/** The window calls of the board, one after another (an open and a quick close must not cross). */
let boardShellQ = Promise.resolve();
function boardShell(op, args) {
  return (boardShellQ = boardShellQ.then(() => DS.shell(op, typeof args === "function" ? args() : args)).then((s) => (winState(s), s), (e) => { toast(e.message, "err"); }));
}
function boardOnTop() { return boardShell("on_top", () => ({ on: !DK.win.on_top })); }
function boardClickThrough() {
  if (BOARD) BOARD.hover = null; // the pointer will no longer be seen: Enter must not open what was under it
  return boardShell("click_through", () => ({ on: !DK.win.click_through })).then((s) => {
    if (!s || !s.click_through || localStorage.getItem("clickThroughHint")) return;
    localStorage.setItem("clickThroughHint", "1");
    toast(t("클릭이 창을 통과합니다. 끄려면 이 창을 고른 뒤 Ctrl+T를 누르거나 트레이 메뉴를 쓰세요"), "", 8000);
  });
}
/**
 * The window's opacity on a board: a slider in the bar, 20–100 %, so the picture can be traced through with
 * click-through. Remembered on this device (never synced) and applied when a board opens; outside a board the window
 * is opaque (the shell sees to that). While the slider moves, only the latest value waits for the shell.
 */
const BOARD_OPACITY_KEY = "boardOpacity";
const BOARD_OPACITY_MIN = 20;
function boardOpacityStored() {
  const v = Math.round(Number(localStorage.getItem(BOARD_OPACITY_KEY)));
  return v >= BOARD_OPACITY_MIN && v <= 100 ? v : 100;
}
function boardOpacityBind(b) {
  const pct = boardOpacityStored(), label = t("창 불투명도");
  $("#bd-pin", b.root).insertAdjacentHTML("beforebegin", `<label class="pill photo bd-opacity" title="${label}"><input type="range" id="bd-opacity" min="${BOARD_OPACITY_MIN}" max="100" step="5" value="${pct}" aria-label="${label}"><output>${pct}%</output></label>`);
  const input = $("#bd-opacity", b.root), out = $(".bd-opacity output", b.root);
  let want = null, busy = false;
  const send = () => {
    if (busy || want === null) return;
    const v = want;
    want = null;
    busy = true;
    boardShell("opacity", { value: v / 100 }).finally(() => { busy = false; send(); });
  };
  const set = (v) => { want = v; send(); };
  input.oninput = () => {
    const v = Number(input.value);
    out.textContent = v + "%";
    try { localStorage.setItem(BOARD_OPACITY_KEY, String(v)); } catch (_) { /* private mode: for this opening only */ }
    set(v);
  };
  input.onchange = () => b.stage.focus({ preventScroll: true }); // let go: the board's keys again
  if (pct < 100) set(pct);
}
/** The board menu's two window entries (8-board.js `boardMenu`). */
function deskBoardMenu() {
  return ["-",
    [t("항상 위에"), DK.win.on_top ? "check" : "", boardOnTop, { key: "Ctrl+Shift+A" }],
    [t("클릭 통과"), "through", boardClickThrough, { key: "Ctrl+T" }]];
}
/** A board opened on the desktop (8-board.js `openBoard`); returns what its closing calls. */
function deskBoard(b) {
  const html = document.documentElement;
  $("#bd-fit", b.root).insertAdjacentHTML("beforebegin", `<button class="rbtn photo st" id="bd-pin" aria-label="${t("항상 위에")}" title="${t("항상 위에")} (${keyHint("Ctrl+Shift+A")})" aria-pressed="false">${ico("pin")}</button>
    <button class="rbtn photo st" id="bd-through" aria-label="${t("클릭 통과")}" title="${t("클릭 통과")} (${keyHint("Ctrl+T")})">${ico("through")}</button>`);
  $("#bd-pin", b.root).onclick = () => { boardOnTop(); b.stage.focus({ preventScroll: true }); };
  $("#bd-through", b.root).onclick = () => { boardClickThrough(); b.stage.focus({ preventScroll: true }); };
  boardShell("board_mode", { on: true });
  boardOpacityBind(b); // (after board_mode: the shell takes an opacity only inside a board)

  // The bar: shown at the opening and while the pointer is at the top, gone a moment later.
  let timer = 0, atTop = false;
  const later = () => { clearTimeout(timer); timer = setTimeout(() => html.classList.add("bd-bar-off"), BOARD_BAR_MS); };
  const point = (e) => {
    if (e.clientY < BOARD_BAR_ZONE) { atTop = true; clearTimeout(timer); html.classList.remove("bd-bar-off"); }
    else if (atTop) { atTop = false; later(); }
  };
  const leave = () => { if (atTop) { atTop = false; later(); } };
  later();
  document.addEventListener("pointermove", point, true);
  document.addEventListener("pointerdown", point, true);
  html.addEventListener("pointerleave", leave);

  // Alt + left drag moves the window, wherever it starts (the bar may be hidden).
  b.root.addEventListener("pointerdown", (e) => {
    if (!e.altKey || e.button !== 0 || e.target.closest("button")) return;
    e.preventDefault(); e.stopPropagation();
    DS.shell("drag");
  }, true);

  // First in line (window, capture): Ctrl+T and Ctrl+Shift+A also work with a viewer or a sheet over the board.
  const key = (e) => {
    // (by the letter, or by the key's place when an input method gives no latin letter)
    const letter = /^[a-z]$/i.test(e.key) ? e.key.toLowerCase() : /^Key[A-Z]$/.test(e.code) ? e.code[3].toLowerCase() : "";
    const ctrl = (MAC ? e.metaKey : e.ctrlKey && !e.metaKey) && !e.altKey; // (⌘ on the Mac, where the hints say so)
    if (WEBVIEW_F_KEYS.includes(e.key) || (ctrl && letter && WEBVIEW_CTRL_KEYS.includes(letter))) e.preventDefault(); // (the board's own shortcuts still get it)
    const through = ctrl && !e.shiftKey && letter === "t", top = ctrl && e.shiftKey && letter === "a";
    if (!through && !top) return;
    e.preventDefault(); e.stopPropagation();
    if (!e.repeat) (through ? boardClickThrough : boardOnTop)();
  };
  window.addEventListener("keydown", key, true);

  return () => {
    clearTimeout(timer);
    document.removeEventListener("pointermove", point, true);
    document.removeEventListener("pointerdown", point, true);
    html.removeEventListener("pointerleave", leave);
    window.removeEventListener("keydown", key, true);
    html.classList.remove("bd-bar-off");
    boardShell("board_mode", { on: false }); // the library's "always on top" again, click-through off, opaque
  };
}

// ---------------------------------------------------- start
async function deskStart() {
  document.documentElement.classList.add("desk");
  if (MAC) document.documentElement.classList.add("mac"); // (style.css: the traffic lights' room, no caption buttons)
  winState(await DS.shell("window").catch(() => null));
  // `ready` is what a swapped-in exe tells its update watcher "well" with (docs/DESKTOP_UPDATE.md §3 B): nothing waits for it, and nothing goes before it.
  const readyDone = new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => DS.shell("ready").catch(() => {}).finally(done))));
  // Use the desktop profile's language.
  try {
    const set = await DS.settings();
    if (set.lang && set.lang !== LANG && LANGS[set.lang] && !sessionStorage.getItem("langSynced")) {
      sessionStorage.setItem("langSynced", "1");
      localStorage.setItem("lang", set.lang);
      location.reload();
      return;
    }
  } catch (_) { /* answered below */ }
  DS.on(deskSourceEvent);
  deskUpdateStart(readyDone); // the update status is asked after `ready`, never before it (7e-update.js)
  let st;
  try { st = await DS.status(); } catch (e) { return showFatal(e); }
  if (st.state === "open") return deskEnter();
  // macOS: the last scrapbook folder's disk is out: this screen instead of the first one.
  if (st.missing) return showDeskStart({ mode: "missing", status: st });
  showDeskStart({ status: st });
  deskWaitOpen();
}
/** The shell may still be opening the last library (its key remembered): wait for it a moment. */
function deskWaitOpen() {
  let n = 0;
  clearInterval(DK.startTimer);
  DK.startTimer = setInterval(async () => {
    if (DK.started || ++n > 40) return clearInterval(DK.startTimer);
    try {
      const s = await DS.status();
      if (s.state === "open") { clearInterval(DK.startTimer); deskEnter(); }
      else if (s.state === "locked" && !$("#lf[data-mode=open]")) { clearInterval(DK.startTimer); showDeskStart({ mode: "open", status: s }); }
    } catch (_) { /* keep waiting */ }
  }, 300);
}
/** Events the screens do not handle elsewhere (opened, closed, counts, progress, the shell's). */
function deskSourceEvent(ev) {
  if (ev.t === "opened" && !DK.started) deskEnter();
  // While the exe is swapped the library closes under the page: the screen stays, saying "updating…" (7e-update.js).
  else if (ev.t === "closed" && DK.started && deskUpdateApplying()) return;
  else if (ev.t === "closed" && DK.started) { DK.started = false; DK.demo = false; closeAll(); closeMenu(); closeFilterPop(); showDeskStart({ status: { state: "closed" } }); }
  else if (ev.t === "shell") onShellEvent(ev);
}
async function deskEnter() {
  clearInterval(DK.startTimer);
  try { await DS.loadAll(); } catch (e) { return showFatal(e); }
  DK.started = true;
  DK.hist = [S.view]; DK.hi = 0;
  DK.demo = !!(DS.isDemo && DS.isDemo());
  DK.free = null;
  // Own drags of kept files come back from the keep folder (`isOwnDragPath`).
  DS.settings().then((s) => { DRAG_KEEP_DIR = (s && s.drag_keep_dir) || ""; }, () => {});
  loadOrigFree();
  clearInterval(DK.freeTimer);
  DK.freeTimer = setInterval(loadOrigFree, 15000);
  document.documentElement.classList.toggle("side-off", DK.sideOff);
  document.documentElement.classList.toggle("insp-on", DK.inspector);
  renderShell();
  refresh();
  if (typeof pdfPosSweepSoon === "function") pdfPosSweepSoon(); // reading positions of gone or now locked PDFs
  plainOpened(); // decrypted temp copies that exist (7f-plain.js)
  // Just restored from a backup: what to do next (7c-backup.js).
  if (DK.afterRestore) { const kind = DK.afterRestore; DK.afterRestore = false; setTimeout(() => openRestored(kind), 300); }
}

/** This page runs in the Mac app's window: the desktop shell says "mac" (`MAC`, 0-i18n.js); a native shell may say "macos". */
const deskOnMac = () => MAC || SHELL_PLATFORM === "macos";

/** The "open automatically" option's text: the key is kept for this Windows account (DPAPI) or this Mac user (Keychain). */
function rememberLabel() {
  return deskOnMac() ? t("이 Mac 사용자에서는 자동으로 열기") : t("이 Windows 계정에서는 자동으로 열기");
}

/**
 * The start screen: make a new library in a folder, open a library folder,
 * or join one from another device by its code (the
 * phone's first screen, with folders). `opts`: {mode, status}.
 */
function showDeskStart(opts = {}) {
  const mode = opts.mode || "", st = opts.status || {};
  document.documentElement.classList.remove("in-lib");
  DK.pick = DK.pick || "";
  const folderRow = (label) => `<div class="d-pick"><button class="btn st" type="button" id="pick">${ico("folder")}${esc(label)}</button><span class="d-path" id="dir">${esc(DK.pick || "")}</span><button class="copybtn st" id="copy-dir" type="button" aria-label="${t("복사")}" title="${t("복사")}" ${DK.pick ? "" : "hidden"}>${ico("copy")}</button></div>`;
  const remember = `<label class="dlg-toggle"><input type="checkbox" id="remember" checked><span>${rememberLabel()}</span></label>`;
  let body;
  if (mode === "create") {
    body = `<div class="mark">${ico("lock")}</div><h2>${t("새 스크랩북 만들기")}</h2>
      <p class="lead">${t("스크랩북을 둘 빈 폴더를 고르세요. 이 PC가 스크랩북의 보관 기기가 됩니다. 모든 사진 원본이 이 폴더에 저장되고, 휴대폰의 Gleanash Go는 여기서 원본을 가져갑니다.")}</p>
      ${folderRow(t("폴더 고르기…"))}
      <p class="note-line d-free" id="d-free" hidden></p>
      <div class="group"><input id="lib-name" placeholder="${t("스크랩북 이름")}" aria-label="${t("스크랩북 이름")}" autocomplete="off" value="${esc(t("내 스크랩북"))}">
      <input type="password" id="pw" placeholder="${t("새 스크랩북 비밀번호 (8자 이상)")}" aria-label="${t("새 스크랩북 비밀번호 (8자 이상)")}" autocomplete="new-password">
      <input type="password" id="pw2" placeholder="${t("비밀번호 한 번 더")}" aria-label="${t("비밀번호 한 번 더")}" autocomplete="new-password"></div>
      <div class="notice warn">${ico("alert")}<div>${t("이 비밀번호를 잊으면 아무도 스크랩북을 열 수 없습니다. 꼭 따로 적어 두세요.")}</div></div>${remember}
      <button class="btn primary st" type="submit" id="lb">${t("스크랩북 만들기")}</button><div class="err" id="err" role="alert"></div>
      <button class="btn ghost st" type="button" id="w-back">${ico("back")}${t("뒤로")}</button>`;
  } else if (mode === "open") {
    const locked = st.state === "locked" && st.dir;
    if (locked && !DK.pick) DK.pick = st.dir;
    body = `<div class="mark">${ico("unlock")}</div><h2>${t("스크랩북 폴더 열기")}</h2>
      <p class="lead">${locked ? esc(t("'{0}'의 비밀번호를 넣어 주세요", st.name || st.dir)) : t("스크랩북 폴더와 비밀번호")}</p>
      ${folderRow(t("폴더 고르기…"))}
      <input type="password" id="pw" placeholder="${t("스크랩북 비밀번호")}" aria-label="${t("스크랩북 비밀번호")}" autocomplete="current-password">${remember}
      <button class="btn primary st" type="submit" id="lb">${t("열기")}</button><div class="err" id="err" role="alert">${esc(st.error || "")}</div>
      <button class="btn ghost st" type="button" id="w-back">${ico("back")}${t("뒤로")}</button>`;
  } else if (mode === "missing") {
    // macOS: the scrapbook folder of the last session cannot be found (a disk that is not connected, a moved folder).
    const m = st.missing || {};
    const where = m.volume ? `${m.volume}/${m.name || ""}` : (m.name || m.dir || "");
    body = `<div class="mark">${ico("alert")}</div><h2>${t("스크랩북 폴더를 찾을 수 없습니다")}</h2>
      <p class="lead" id="m-lead">${esc(t("'{0}'에 있던 폴더입니다. 디스크를 연결했다면 '다시 시도', 폴더를 옮겼다면 '폴더 다시 고르기', 아니면 '다른 스크랩북 열기'를 누르세요.", where))}</p>
      <div class="stack" style="margin-top:12px"><button class="btn primary st" type="button" id="m-retry">${t("다시 시도")}</button>
      <button class="btn st" type="button" id="m-repick">${ico("folder")}${t("폴더 다시 고르기…")}</button>
      <button class="btn st" type="button" id="m-other">${t("다른 스크랩북 열기")}</button></div>
      <div class="err" id="err" role="alert">${esc(opts.error || "")}</div>`;
  } else if (mode === "join") {
    body = `<div class="mark">${ico("connect")}</div><h2>${t("다른 기기에서 연결하기")}</h2>
      <p class="lead" id="join-hint">${t("스크랩북이 있는 기기에서 '기기 추가'를 누르면 나오는 코드를 넣으세요")}</p>
      <input id="code" class="code-in" placeholder="XXXX-XXXX-XXXX" aria-label="${t("연결 코드")}" autocomplete="off" spellcheck="false" value="${esc(opts.code || "")}">
      ${folderRow(t("스크랩북을 둘 폴더…"))}
      <input type="password" id="pw" placeholder="${t("스크랩북 비밀번호")}" aria-label="${t("스크랩북 비밀번호")}" autocomplete="current-password">${remember}
      <div class="notice d-copynote" id="d-copynote">${ico("info")}<div><b>${t("이 PC에 스크랩북 전체를 복사합니다")}</b><br>${t("기록과 미리보기, 모든 사진 원본을 고른 폴더로 받습니다. 원본이 많으면 몇 시간 걸릴 수 있고, 스크랩북 크기만큼 디스크 공간이 필요합니다.")}<br><span class="d-free" id="d-free" hidden></span></div></div>
      <button class="btn primary st" type="submit" id="lb">${t("연결")}</button><div class="err" id="err" role="alert"></div>
      <button class="btn ghost st" type="button" id="w-back">${ico("back")}${t("뒤로")}</button>`;
  } else if (mode === "restore") {
    // The backup folder and its password first (`backup_probe`), then the day to start from,
    // an empty folder and the new scrapbook's password (7c-restore.js).
    body = `<div class="mark">${ico("restore")}</div><h2>${t("백업으로 새 스크랩북 만들기")}</h2>
      <p class="lead">${t("백업 폴더와 그 스크랩북의 비밀번호를 넣으세요. 백업의 내용으로 새 스크랩북을 만들고, 이 PC가 그 스크랩북의 첫 기기가 됩니다")}</p>
      <div class="d-pick"><button class="btn st" type="button" id="pick-bk">${ico("backup")}${esc(t("백업 폴더 고르기…"))}</button><span class="d-path" id="bk-dir">${esc(DK.pickBk || "")}</span><button class="copybtn st" id="copy-bk" type="button" aria-label="${t("복사")}" title="${t("복사")}" ${DK.pickBk ? "" : "hidden"}>${ico("copy")}</button></div>
      <input type="password" id="pw" placeholder="${t("백업의 스크랩북 비밀번호")}" aria-label="${t("백업의 스크랩북 비밀번호")}" autocomplete="current-password">
      ${restoreStartHtml(folderRow, remember)}
      <button class="btn primary st" type="submit" id="lb">${t("백업 열기")}</button><div class="err" id="err" role="alert"></div>
      <button class="btn ghost st" type="button" id="w-back">${ico("back")}${t("뒤로")}</button>`;
  } else if (mode === "archive") {
    // A new scrapbook made from the archive (E3a: its own password; E3b: none; the
    // first format: the old scrapbook's), with a new scrapbook password of its own.
    body = `<div class="mark">${ico("lock")}</div><h2>${t("아카이브에서 열기")}</h2>
      <p class="lead">${t("Gleanash 아카이브와, 새 스크랩북을 둘 빈 폴더를 고르세요. 아카이브의 내용으로 새 스크랩북이 만들어집니다")}</p>
      <div class="d-pick"><button class="btn st" type="button" id="pick-ar">${ico("lock")}${esc(t("아카이브 고르기…"))}</button><span class="d-path" id="ar-file">${esc(DK.pickAr || "")}</span></div>
      ${folderRow(t("스크랩북을 둘 빈 폴더…"))}
      <p class="note-line" id="ar-plain" hidden>${esc(t("이 아카이브는 비밀번호 없이 열립니다. 새 스크랩북의 비밀번호만 정하세요."))}</p>
      <input type="password" id="pw" placeholder="${esc(DK.arKind === "legacy" ? t("아카이브를 내보낸 때의 스크랩북 비밀번호") : t("아카이브 비밀번호"))}" aria-label="${t("아카이브 비밀번호")}" autocomplete="off">
      <div class="group"><input type="password" id="npw" placeholder="${t("새 스크랩북 비밀번호 (8자 이상)")}" aria-label="${t("새 스크랩북 비밀번호 (8자 이상)")}" autocomplete="new-password">
      <input type="password" id="npw2" placeholder="${t("비밀번호 한 번 더")}" aria-label="${t("비밀번호 한 번 더")}" autocomplete="new-password"></div>${remember}
      <button class="btn primary st" type="submit" id="lb">${t("열기")}</button><div class="err" id="err" role="alert"></div>
      <button class="btn ghost st" type="button" id="w-back">${ico("back")}${t("뒤로")}</button>`;
  } else {
    body = `<h2>Gleanash</h2>
      <p class="lead">${t("나만의 프라이빗 레퍼런스 이미지 스크랩북")}</p>
      ${st.error ? `<p class="notice danger" id="start-err">${esc(st.error)}</p>` : ""}
      <div class="stack" style="margin-top:12px"><button class="btn primary st" type="button" id="w-create">${ico("plus")}${t("새 스크랩북 만들기")}</button>
      <button class="btn st" type="button" id="w-open">${ico("folder")}${t("스크랩북 폴더 열기")}</button>
      <button class="btn st" type="button" id="w-join">${ico("connect")}${t("다른 기기에서 연결하기")}</button>
      ${DS.caps.backup ? `<button class="btn st" type="button" id="w-restore">${ico("restore")}${t("백업으로 새 스크랩북 만들기")}</button>` : ""}
      ${DS.caps.transfer ? `<button class="btn st" type="button" id="w-archive">${ico("lock")}${t("아카이브에서 열기")}</button>` : ""}
      ${DS.caps.demo ? `<button class="btn ghost st" type="button" id="w-demo">${ico("image")}${t("데모 스크랩북 둘러보기")}</button>` : ""}</div>
      <p class="note-line d-archive-note" id="d-archive-note">${t("이 PC는 스크랩북의 보관 기기가 됩니다: 모든 사진 원본을 이 PC에 둡니다.")}</p>`;
  }
  const foot = `<span class="lang-wrap"><select id="lang-pick" class="lang-pick" aria-label="Language">${Object.entries(LANGS).map(([c, n]) => `<option value="${c}" ${c === LANG ? "selected" : ""}>🌐 ${n}</option>`).join("")}</select></span>`;
  document.getElementById("app").innerHTML = `<div class="d-startbar" id="d-startbar"></div>${captionHtml()}<div class="login"><form id="lf" data-mode="${mode || "choose"}">${body}${foot}</form></div><div class="toast" id="toast" role="status" aria-live="polite"></div>`;
  bindCaption();
  dragRegion($("#d-startbar"));
  $("#lang-pick").onchange = (e) => deskSetLang(e.target.value);
  const back = $("#w-back");
  if (back) back.onclick = () => showDeskStart({ status: st });
  if (!mode) {
    $("#w-create").onclick = () => { DK.pick = ""; showDeskStart({ mode: "create", status: st }); };
    $("#w-open").onclick = () => showDeskStart({ mode: "open", status: st });
    $("#w-join").onclick = () => { DK.pick = ""; showDeskStart({ mode: "join", status: st }); };
    const rs = $("#w-restore");
    if (rs) rs.onclick = () => { DK.pick = DK.pickBk = ""; RS.probe = null; showDeskStart({ mode: "restore", status: st }); };
    const ar = $("#w-archive");
    if (ar) ar.onclick = () => { DK.pick = DK.pickAr = DK.arKind = ""; showDeskStart({ mode: "archive", status: st }); };
    const demo = $("#w-demo");
    if (demo) demo.onclick = async () => {
      demo.disabled = true;
      try { await DS.openDemo(); if (!DK.started) deskEnter(); } catch (e) { demo.disabled = false; toast(e.message, "err"); }
    };
    return;
  }
  if (mode === "missing") {
    const again = (m) => showDeskStart({ mode: "missing", status: st, error: m || "" });
    $("#m-retry").onclick = async (e) => {
      e.target.disabled = true;
      let r;
      try { r = await DS.shell("library_retry"); } catch (ex) { return again(ex.message); }
      if (r && r.missing) return again(t("아직 찾을 수 없습니다. 디스크가 연결됐는지 확인하세요."));
      // Found: the shell opens it as at the start (the password, or the key it remembers); wait for that the same way.
      showDeskStart({ status: await DS.status().catch(() => ({ state: "closed" })) });
      deskWaitOpen();
    };
    $("#m-repick").onclick = async () => {
      const p = await DS.pickFolder(t("스크랩북 폴더 열기"));
      if (p) { DK.pick = p; showDeskStart({ mode: "open", status: { state: "closed" } }); }
    };
    $("#m-other").onclick = async () => {
      try { await DS.shell("library_missing_clear"); } catch (_) { /* the first screen shows anyway */ }
      showDeskStart({ status: { state: "closed" } });
    };
    return;
  }
  const err = (m) => { $("#err").textContent = m || ""; };
  // A chosen folder beside its copy button (hidden until there is a path).
  const pathCopy = (btn, span) => { const b = $(btn), s = $(span); if (b && s) b.onclick = () => copyText(s.textContent, b); };
  pathCopy("#copy-dir", "#dir");
  pathCopy("#copy-bk", "#bk-dir");
  // The free space of the chosen folder's drive (create: the drive; connect: the folder). Hidden when unknown.
  const showFree = async (dir) => {
    const el = $("#d-free");
    if (!el) return;
    let free = null;
    try { free = dir ? await DS.diskFree(dir) : null; } catch (_) { /* not shown */ }
    if (dir !== DK.pick || !$("#d-free")) return; // another folder was chosen meanwhile
    el.hidden = free == null;
    el.textContent = free == null ? "" : mode === "join" ? t("고른 폴더의 남은 공간: {0}", deskBytes(free)) : t("이 드라이브의 남은 공간: {0}", deskBytes(free));
  };
  $("#pick").onclick = async () => {
    const p = await DS.pickFolder(mode === "open" ? t("스크랩북 폴더 열기") : mode === "restore" ? t("새 스크랩북을 둘 빈 폴더") : mode === "archive" ? t("스크랩북을 둘 빈 폴더") : t("스크랩북을 둘 폴더"));
    if (p) { DK.pick = p; $("#dir").textContent = p; $("#copy-dir").hidden = false; showFree(p); }
  };
  if (DK.pick) showFree(DK.pick);
  const pbk = $("#pick-bk");
  if (pbk) pbk.onclick = async () => {
    const p = await DS.pickFolder(t("백업 폴더"));
    if (p) { DK.pickBk = p; $("#bk-dir").textContent = p; $("#copy-bk").hidden = false; rsReset(); }
  };
  if (mode === "restore") $("#pw").addEventListener("input", rsReset);
  const par = $("#pick-ar");
  if (par) par.onclick = async () => {
    const p = await xfPickArchive();
    if (p) { DK.pickAr = p; DK.arKind = ""; $("#ar-file").textContent = p; arKind(); }
  };
  // What the chosen archive is: a plain one has no password to ask for.
  async function arKind() {
    if (mode !== "archive") return;
    let kind = DK.arKind || "";
    if (DK.pickAr && !kind) { try { kind = (await DS.archiveHead(DK.pickAr)).kind; } catch (e) { err(e.message); } }
    DK.arKind = kind;
    if (!$("#pw")) return;
    $("#pw").hidden = kind === "plain";
    $("#ar-plain").hidden = kind !== "plain";
    $("#pw").placeholder = kind === "legacy" ? t("아카이브를 내보낸 때의 스크랩북 비밀번호") : t("아카이브 비밀번호");
  }
  if (par) { if (DK.pickAr && !DK.arKind) DK.arKind = ""; arKind(); }
  let ime = false;
  $("#lf").addEventListener("compositionstart", () => (ime = true));
  $("#lf").addEventListener("compositionend", () => (ime = false));
  const busy = (on, label) => { $("#lb").disabled = on; $("#lb").textContent = label; };
  $("#lf").onsubmit = async (e) => {
    e.preventDefault();
    if (ime) return;
    err("");
    const pw = $("#pw").value, dir = DK.pick;
    const label = $("#lb").textContent;
    if (mode === "restore" && !DK.pickBk) return err(t("백업 폴더를 골라 주세요"));
    if (mode === "restore" && !pw) return $("#pw").focus();
    // The first step of a new scrapbook from a backup: open the backup with its password; the form then asks for the rest.
    if (mode === "restore" && !RS.probe) return rsOpen(pw, busy, err);
    if (mode === "archive" && !DK.pickAr) return err(t("아카이브를 골라 주세요"));
    if (!dir && !(mode === "open" && st.state === "locked")) return err(t("스크랩북 폴더를 골라 주세요"));
    if (mode === "create") {
      if (pw.length < 8) return err(t("비밀번호는 8자 이상으로 해 주세요"));
      if (pw !== $("#pw2").value) return err(t("두 비밀번호가 다릅니다"));
    }
    if (mode === "join" && !deskJoinInput($("#code").value).code) return err(t("연결 코드는 12자입니다 (예: K7QM-2XPA-9RTD)"));
    if (mode === "restore" && $("#rs-npw").value && $("#rs-npw").value.length < 8) return err(t("비밀번호는 8자 이상으로 해 주세요"));
    if (mode === "archive") {
      const npw = $("#npw").value;
      if (DK.arKind !== "plain" && !pw) return $("#pw").focus();
      if (npw.length < 8) return err(t("비밀번호는 8자 이상으로 해 주세요"));
      if (npw !== $("#npw2").value) return err(t("두 비밀번호가 다릅니다"));
    } else if (!pw) return $("#pw").focus();
    if (mode !== "restore") busy(true, mode === "join" ? t("코드를 보여 주는 기기를 찾는 중…") : t("암호 키 만드는 중…"));
    try {
      await DS.setSettings({ remember_key: $("#remember").checked }).catch(() => {});
      if (mode === "create") await DS.createLib({ dir, name: $("#lib-name").value.trim() || t("내 스크랩북"), password: pw });
      else if (mode === "open") await DS.openLib({ dir, password: pw });
      else if (mode === "restore") {
        // A new scrapbook made from the backup, opened when it is done.
        // The password was checked by `backup_probe`; nothing is written before it is right.
        await rsCreate(dir, pw, busy);
      } else if (mode === "archive") {
        // A new scrapbook made from the archive and opened when it is done; a wrong archive password writes
        // nothing (it only asks again). A plain archive has no password.
        busy(true, t("아카이브를 푸는 중…"));
        XF.running = "archive-open";
        XF.label = t("아카이브에서 열기");
        try { await DS.archiveOpen(DK.pickAr, DK.arKind === "plain" ? "" : pw, dir, $("#npw").value); } finally { XF.running = ""; showProgress(""); }
      } else { const j = deskJoinInput($("#code").value); await DS.joinLib({ dir, code: j.code, relay: j.relay, password: pw }); }
      DK.pick = "";
      if (!DK.started) deskEnter();
    } catch (ex) {
      DK.afterRestore = false;
      busy(false, label);
      err(ex.code === "wrong_password" ? t("비밀번호가 틀렸습니다") : mode === "join" && ex.code !== "in_use" && ex.code !== "bad_request" ? pairErrorText(ex) : ex.message);
    }
  };
  setTimeout(() => { const f = mode === "join" ? $("#code") : $("#pw"); if (f) f.focus(); }, 50);
}
async function deskSetLang(code) {
  try { await DS.setSettings({ lang: code }); } catch (_) { /* the page's own choice still applies */ }
  sessionStorage.setItem("langSynced", "1");
  setLang(code);
}

// ---------------------------------------------------- the library window
function renderDeskShell() {
  document.documentElement.classList.add("in-lib");
  document.getElementById("app").innerHTML = `
    <main id="main" class="d-pane" tabindex="-1"><div id="content"></div><div class="d-marquee" id="d-marquee" hidden></div></main>
    <header class="d-toolbar" id="d-toolbar">
      <button class="d-btn glass st d-sidebtn" id="d-sidebtn" aria-label="${t("사이드바")}" title="${t("사이드바")} (${keyHint("Ctrl+B")})" aria-pressed="${!DK.sideOff}">${ico("side")}</button>
      <div class="d-title glass" id="d-title"></div>
      <div class="d-fill"></div>
      <button class="d-btn accent st" id="d-add" aria-label="${t("추가")}" title="${t("파일 추가…")}">${ico("plus")}</button>
      <label class="d-search glass">${ico("search")}<input id="q" type="search" placeholder="${t("검색")}" aria-label="${t("이름, 태그, 메모, 주소 검색")}" autocomplete="off" value="${esc(S.search)}"></label>
      <button class="d-btn glass st d-searchbtn" id="d-searchbtn" aria-label="${t("검색")}" title="${t("검색")}" aria-expanded="false">${ico("search")}</button>
      <button class="d-btn glass st d-filterbtn" id="d-filter" aria-label="${t("필터")}" title="${t("필터")}" aria-haspopup="dialog">${ico("filter")}<span class="d-badge" id="d-fcount" hidden></span></button>
      <button class="d-btn glass st" id="d-sort" aria-label="${t("보기")}" title="${t("보기")}">${ico("sliders")}</button>
    </header>
    <div class="d-searchbar" id="d-searchbar" hidden>
      <button class="d-btn glass st" id="d-searchback" aria-label="${t("검색 닫기")}" title="${t("검색 닫기")}">${ico("back")}</button>
      <input id="dq" type="search" placeholder="${t("이름, 태그, 메모, 주소 검색")}" aria-label="${t("검색")}" autocomplete="off" enterkeyhint="search" value="${esc(S.search)}">
    </div>
    ${captionHtml()}
    <aside class="d-side glass" id="d-side" aria-label="${t("스크랩북")}"></aside>
    <aside class="d-insp glass" id="d-insp-panel" aria-label="${t("정보")}"></aside>
    <div class="d-insp-top" id="d-insp-top"></div>
    <div class="d-progress" id="d-progress" hidden></div>
    <button class="d-plain st" id="d-plain" hidden></button>
    <div class="toast" id="toast" role="status" aria-live="polite"></div>
    <div class="drop-hint" id="drop-hint"></div>
    <div class="d-ghost" id="d-ghost" hidden></div>`;
  mainEl = $("#main");
  bindCaption();
  const plainBtn = $("#d-plain");
  if (plainBtn) plainBtn.onclick = () => openPlain();
  dragRegion($("#d-toolbar"));
  // The sidebar's top strip (its inset and the library name row) moves the window like the toolbar beside it; the list below does not.
  dragRegion($("#d-side"), (e) => { const list = $("#d-side .d-scroll"); return !list || e.clientY < list.getBoundingClientRect().top; });
  // The inspector's top strip (under the caption buttons) moves the window too, scrolled or not: it is a layer of its own over the
  // panel, so what has scrolled under it (a field, a picture) takes no press; the info itself does not move the window.
  dragRegion($("#d-insp-top"));
  const insp = $("#d-insp-panel");
  insp.addEventListener("scroll", syncInspTop, { passive: true });
  let qt = 0;
  const search = (v) => {
    S.search = v;
    $("#q").value = v;
    $("#dq").value = v;
    clearTimeout(qt);
    qt = setTimeout(() => { refresh(); scrollTop0(); }, 120);
  };
  const searchEscape = (e, close) => {
    if (e.key !== "Escape" || composing(e)) return;
    e.stopPropagation();
    if (e.target.value) search("");
    else close();
  };
  $("#q").addEventListener("input", (e) => search(e.target.value));
  $("#q").addEventListener("keydown", (e) => searchEscape(e, () => e.target.blur()));
  $("#dq").addEventListener("input", (e) => search(e.target.value));
  $("#dq").addEventListener("keydown", (e) => searchEscape(e, closeDeskSearch));
  $("#d-searchbtn").onclick = () => openDeskSearch();
  $("#d-searchback").onclick = () => closeDeskSearch();
  $("#d-sort").onclick = (e) => openSortMenu(e.currentTarget);
  $("#d-add").onclick = (e) => openAddMenu(e.currentTarget);
  $("#d-sidebtn").onclick = () => toggleSidebar();
  $("#d-filter").onclick = (e) => (DK.pop ? closeFilterPop() : openFilterPop(e.currentTarget));
  mainEl.addEventListener("scroll", visibleSoon, { passive: true });
  mainEl.addEventListener("contextmenu", (e) => { if (!e.target.closest(".card")) { e.preventDefault(); openBackgroundMenu(e.clientX, e.clientY); } });
  bindMarquee(mainEl);
  new ResizeObserver(() => layoutGrid()).observe(mainEl);
  // The toolbar's content box says whether the title and the search box still fit (the
  // gallery narrows with the sidebars, so the window's width alone would say it wrong).
  // With the sidebar hidden the toolbar takes the window and the wide layout fits, so the
  // compact one waits until the sidebar comes back.
  const tb = $("#d-toolbar");
  const fitToolbar = () => {
    const cs = getComputedStyle(tb);
    const avail = tb.clientWidth - parseFloat(cs.paddingLeft) - parseFloat(cs.paddingRight);
    const compact = !document.documentElement.classList.contains("side-off") && avail < 600;
    if (compact === document.documentElement.classList.contains("d-compact")) return;
    document.documentElement.classList.toggle("d-compact", compact);
    if (!compact) closeDeskSearch();
  };
  new ResizeObserver(fitToolbar).observe(tb);
  fitToolbar();
}

/** The compact toolbar's search: a bar over the whole top, the round button beats it. */
function openDeskSearch() {
  const bar = $("#d-searchbar");
  if (!bar) return;
  bar.hidden = false;
  $("#dq").value = S.search;
  $("#d-searchbtn").setAttribute("aria-expanded", "true");
  requestAnimationFrame(() => { $("#dq").focus(); $("#dq").select(); });
}
function closeDeskSearch() {
  const bar = $("#d-searchbar");
  if (!bar || bar.hidden) return;
  bar.hidden = true;
  $("#d-searchbtn").setAttribute("aria-expanded", "false");
  $("#d-searchbtn").focus();
}

/** Draw the window from the list as it is (`keep`: only items changed). */
function deskDraw(keep) {
  if (!$("#d-side")) return;
  renderDeskToolbar();
  renderSidebar();
  renderContent();
  mountOrigStrip();
  renderInspector(keep);
}
function renderDeskToolbar() {
  const title = viewName();
  const nf = S.view === "tags" ? 0 : filterCount();
  $("#d-title").innerHTML = `<b>${esc(title)}</b><span>${esc(S.sel.size > 1 ? t("{0}개 선택", S.sel.size) + " · " : "")}${esc(t("{0}개 항목", (S.view === "tags" ? tagCounts().length : LM.total).toLocaleString()))}${nf ? esc(" · " + t("필터 {0}개", nf)) : ""}</span>`;
  const fb = $("#d-filter");
  fb.hidden = S.view === "tags";
  fb.classList.toggle("on", nf > 0);
  fb.setAttribute("aria-label", nf ? t("필터") + " · " + t("필터 {0}개", nf) : t("필터"));
  const fc = $("#d-fcount");
  fc.hidden = !nf;
  fc.textContent = nf || "";
  $("#d-sidebtn").setAttribute("aria-pressed", !DK.sideOff);
  $("#d-searchbtn").classList.toggle("on", !!S.search);
  $("#d-searchbtn").setAttribute("aria-pressed", S.search ? "true" : "false");
  if (DK.pop) renderFilterPop();
  $("#d-add").disabled = S.view === "trash";
}

// ---------------------------------------------------- sidebar: views, folder tree, tags, the device row
function renderSidebar() {
  const side = $("#d-side");
  if (!side || side.contains(document.activeElement) && document.activeElement.tagName === "INPUT") return;
  const cn = DS.counts();
  const keepTop = side.querySelector(".d-scroll")?.scrollTop || 0; // a redraw (counts, sync) keeps the place being looked at
  const row = (v, icon, label, count, extra = "") => `<button class="d-row st ${S.view === v ? "on" : ""}" data-v="${esc(v)}" ${S.view === v ? 'aria-current="true"' : ""} ${extra}>${ico(icon)}<span class="lbl">${esc(label)}</span><span class="cnt">${count === "" ? "" : Number(count).toLocaleString()}</span></button>`;
  const tree = (pid, depth) => childrenOf(pid).map((f) => {
    const kids = childrenOf(f.id).length > 0, open = S.openFolders.has(f.id), closed = f.locked && !f.open;
    const color = folderColorStyle(f.color);
    return `<button class="d-row st ${S.view === "folder:" + f.id ? "on" : ""}" data-folder="${esc(f.id)}" ${closed ? `data-locked="${esc(f.id)}"` : `data-v="folder:${esc(f.id)}"`} style="padding-left:${8 + depth * 20}px">
        <span class="tw ${open ? "open" : ""}" data-tw="${esc(f.id)}" role="button" aria-label="${esc(f.name)}" aria-expanded="${open}" style="visibility:${kids ? "visible" : "hidden"}">${ico("chev")}</span>
        <span class="fi" ${color}>${ico(f.locked ? (closed ? "lock" : "unlock") : "folder")}</span><span class="lbl">${esc(f.name)}</span><span class="cnt">${closed ? t("잠김") : (cn.folders[f.id] || 0).toLocaleString()}</span></button>` +
      (kids && open ? tree(f.id, depth + 1) : "");
  }).join("");
  const tags = cn.tags;
  const sync = DS.sync(), m = DS.member(), memberLine = memberStatusText();
  const devLine = memberLine ? memberLine : sync.s === "ok" ? sync.peers.length === 1 ? t("기기 1대 연결됨") : t("기기 {0}대 연결됨", sync.peers.length) : sync.text;
  const devSub = memberLine ? "" : sync.s === "ok" ? t("모두 동기화됨") : sync.s === "busy" ? t("동기화 중") : sync.s === "idle" ? t("기기 추가로 연결하세요") : "";
  side.innerHTML = `
    <div class="d-lib"><span class="lbl" id="d-libname">${esc(DS.name() || t("스크랩북"))}</span>${DK.demo ? `<span class="d-demo" title="${esc(t("데모 스크랩북은 닫으면 지워집니다"))}">${t("데모")}</span>` : ""}
      <button class="rbtn sm plain st" id="d-settings" aria-label="${t("설정")}" title="${t("설정")}">${ico("gear")}</button></div>
    <div class="d-scroll">
      ${row("all", "all", t("전체"), cn.all)}
      ${row("uncat", "uncat", t("분류되지 않음"), cn.uncat)}
      ${row("untagged", "untag", t("태그 없음"), cn.untagged)}
      ${row("recent", "clock", t("최근 추가"), "")}
      ${row("random", "shuffle", t("무작위"), "")}
      ${row("trash", "trash", t("휴지통"), cn.trash, 'data-trash="1"')}
      <button class="d-row st" id="d-recent">${ico("history")}<span class="lbl">${t("최근 삭제")}</span><span class="cnt"></span></button>
      <div class="d-cap"><span>${t("폴더")}</span><button class="rbtn sm plain st" id="d-newfolder" aria-label="${t("새 폴더")}" title="${t("새 폴더")}">${ico("folderPlus")}</button></div>
      ${tree(null, 0) || `<p class="d-none">${t("폴더가 없습니다")}</p>`}
      ${DS.openVaults() ? `<button class="d-row st" id="d-relock">${ico("lock")}<span class="lbl">${t("열어 둔 잠금 폴더 다시 잠그기")}</span></button>` : ""}
      <div class="d-cap"><span>${t("태그")}</span></div>
      ${tags.length ? tags.map(([tg, n]) => `<button class="d-row st ${S.view === "tag:" + tg ? "on" : ""}" data-v="tag:${esc(tg)}"><span class="tdot" aria-hidden="true"></span><span class="lbl">${esc(tg)}</span><span class="cnt">${n.toLocaleString()}</span></button>`).join("")
        : `<p class="d-none">${t("아직 태그가 없습니다")}</p>`}
    </div>
    ${DK.demo ? "" : `<button class="d-sync st" id="d-sync" data-state="${m.state === "removed" || needsRepair(m) || contestAsking() ? "err" : sync.s}"><span class="dot"></span><span class="txt"><b>${esc(devLine)}</b>${devSub ? `<span>${esc(devSub)}</span>` : ""}</span>${ico("chev")}</button>`}`;
  const sc = side.querySelector(".d-scroll");
  if (sc && keepTop) sc.scrollTop = keepTop;
  side.querySelectorAll("[data-tw]").forEach((tw) => (tw.onclick = (e) => {
    e.stopPropagation();
    const id = tw.dataset.tw;
    if (S.openFolders.has(id)) S.openFolders.delete(id); else S.openFolders.add(id);
    localStorage.setItem("openFolders", JSON.stringify([...S.openFolders]));
    renderSidebar();
  }));
  side.querySelectorAll("[data-v]").forEach((b) => (b.onclick = () => setView(b.dataset.v)));
  side.querySelectorAll("[data-locked]").forEach((b) => (b.onclick = () => unlockFolder(b.dataset.locked)));
  side.querySelectorAll("[data-folder]").forEach((b) => b.addEventListener("contextmenu", (e) => { e.preventDefault(); openFolderMenu(b.dataset.folder, e.clientX, e.clientY); }));
  side.querySelectorAll('[data-v^="tag:"]').forEach((b) => b.addEventListener("contextmenu", (e) => { e.preventDefault(); openTagMenu(b.dataset.v.slice(4), e.clientX, e.clientY); }));
  const tr = side.querySelector("[data-trash]");
  if (tr) tr.addEventListener("contextmenu", (e) => { e.preventDefault(); showMenu(e.clientX, e.clientY, trashMenuItems()); });
  $("#d-recent", side).onclick = () => openRecentlyDeleted();
  $("#d-newfolder", side).onclick = () => newFolderAsk();
  $("#d-settings", side).onclick = () => openDeskSettings();
  const rl = $("#d-relock", side);
  if (rl) rl.onclick = () => relockAllNow();
  const ds = $("#d-sync", side); // not drawn for the demo: it never connects to another device
  if (ds) ds.onclick = () => openDevices();
}
function deskSyncChanged() {
  if ($("#d-side")) renderSidebar();
  renderDevSheet();
  if (DK.started && DS.originalsMissing().count && DK.free == null) loadOrigFree();
  refreshBanners();
  paintOrigBar();
}
function deskMemberChanged() { if ($("#d-side")) renderSidebar(); renderDevSheet(true); }
/** Events only the desktop shows. */
function deskEvent(ev) {
  if (ev.t === "counts") { if ($("#d-side")) { renderSidebar(); renderDeskToolbar(); if (!S.sel.size) renderInspector(true); } refreshBanners(); }
  else if (ev.t === "progress") showProgress(ev.text);
  else if (ev.t === "import") { eagleEvent(ev); xfEvent("import", ev); }
  else if (ev.t === "export") xfEvent("export", ev);
  else if (ev.t === "space") { refreshBanners(); renderDevSheet(); }
  else if (ev.t === "plain") plainChanged(ev);
}
function showProgress(text) {
  const p = $("#d-progress");
  if (!p) return;
  S.progress = text || "";
  p.hidden = !text;
  p.innerHTML = text ? `<span class="spinner sm"></span><span>${esc(text)}</span>` : "";
}

// ---------------------------------------------------- banners over the grid (out of space, a scheduled backup that failed, old folder password, hidden records)
/** What the banners say, as one key: they are drawn again only when it changes. */
const bannerState = () => JSON.stringify([DS.oldKeys(), DS.broken ? DS.broken() : 0, DS.space(), backupBannerKey(), origShape()]);
function deskBannersHtml() {
  const olds = DS.oldKeys(), broken = DS.broken ? DS.broken() : 0;
  DK.bannerKey = bannerState();
  // Records this device cannot open (damaged, or sealed with a key it does not have).
  const bad = broken ? `<div class="notice danger d-banner" role="status" id="d-broken">${ico("alert")}<div>${esc(t("열 수 없는 기록 {0}개 (손상되었거나 다른 키로 암호화됨)", broken.toLocaleString()))}</div></div>` : "";
  return spaceDeskBanner() + backupDeskBanner() + olds.map((o) => `<div class="notice d-banner" role="status">${ico("key")}<div>${esc(t("그림 {0}개가 '{1}' 폴더의 예전 비밀번호로 암호화되어 있습니다", o.items, o.name))}</div><button class="btn sm st" data-oldkey="${esc(o.kid)}">${t("예전 비밀번호 입력…")}</button></div>`).join("") + bad;
}

// ---------------------------------------------------- originals still coming
/** Bytes as the start screen and the band show them: GB with one decimal from 1 GB on. */
function deskBytes(n) {
  const u = ["B", "KB", "MB", "GB", "TB"];
  let i = 0, v = Math.max(0, n);
  while (v >= 1024 && i < u.length - 1) { v /= 1024; i++; }
  return (i ? v.toFixed(1) : String(Math.round(v))) + " " + u[i];
}
/**
 * The originals this device does not hold yet: {m (DS.originalsMissing), total, free, dir}, or null when there
 * is nothing to show. The totals are the most that was missing (the engine reports only what is missing), kept
 * per library folder so that a restart in the middle keeps the "x / N" it had.
 * Originals of closed locked folders are only counted (now, no total). With nothing else missing they show only
 * while one is arriving (total: null): the count may hold links and boards, which never get a file.
 */
function origState() {
  const m = DS.originalsMissing ? DS.originalsMissing() : { count: 0, bytes: 0 };
  const dir = (DS.info() || {}).dir || "", key = "origPeak:" + dir;
  if (!m.count) {
    if (DK.origPeak) { DK.origPeak = null; try { localStorage.removeItem(key); } catch (_) { /* kept */ } }
    return m.locked && m.lockedReceiving ? { m, total: null, free: null, dir } : null;
  }
  let p = DK.origPeak && DK.origPeak.dir === dir ? DK.origPeak : null;
  if (!p) { try { p = { ...JSON.parse(localStorage.getItem(key) || "null"), dir }; } catch (_) { p = { dir }; } }
  const next = { dir, count: Math.max(m.count, p.count || 0), bytes: Math.max(m.bytes, p.bytes || 0) };
  if (next.count !== p.count || next.bytes !== p.bytes) { try { localStorage.setItem(key, JSON.stringify({ count: next.count, bytes: next.bytes })); } catch (_) { /* kept */ } }
  DK.origPeak = next;
  return { m, total: next, free: DK.free == null ? null : DK.free, dir };
}
/** The bytes still to come (what already arrived of a file under way takes its room already). */
const origToCome = (m) => Math.max(0, m.bytes - (m.partial || 0));
/** 0: nothing to show; 1: the band; 2: the band and the "not enough space" warning. */
function origShape() {
  const o = origState();
  return !o ? 0 : o.free != null && o.free < origToCome(o.m) ? 2 : 1;
}
/**
 * The band's two parts: "downloading originals · n / N · x / y" (with a line for those of locked folders) and
 * the warning when the free space is below what is still to come.
 */
function origInner() {
  const o = origState();
  if (!o) return "";
  const wrap = (html) => `<div class="notice d-banner d-orig" role="status" id="d-orig-band"><span class="spinner sm"></span><div>${html}</div></div>`;
  const locked = (o.m.locked || 0).toLocaleString();
  if (!o.total) return wrap(esc(t("잠긴 폴더 원본 최대 {0}개를 받는 중", locked)));
  const done = o.total.count - o.m.count, got = Math.max(0, o.total.bytes - origToCome(o.m));
  const pct = o.total.bytes ? Math.min(100, Math.round((100 * got) / o.total.bytes)) : 0;
  const also = o.m.locked ? `<div id="d-orig-locked">${esc(t("잠긴 폴더 원본 최대 {0}개도 받는 중", locked))}</div>` : "";
  const band = wrap(`${esc(t("원본을 받는 중 · {0} / {1}개 · {2} / {3}", done.toLocaleString(), o.total.count.toLocaleString(), deskBytes(got), deskBytes(o.total.bytes)))}${also}<div class="d-orig-bar" aria-hidden="true"><i style="width:${pct}%"></i></div>`);
  if (o.free == null || o.free >= origToCome(o.m)) return band;
  const drive = (o.dir.match(/^[A-Za-z]:/) || [o.dir])[0].toUpperCase();
  return band + `<div class="notice danger d-banner" role="alert" id="d-orig-warn">${ico("alert")}<div>${esc(t("공간이 모자랍니다. 원본에 {0}가 필요한데 {1} 드라이브에 {2}가 남았습니다. 공간을 비우거나 스크랩북을 다른 드라이브로 옮기세요. 받기는 공간이 생기면 이어집니다.", deskBytes(origToCome(o.m)), drive, deskBytes(o.free)))}</div></div>`;
}
/**
 * The band sits at the top of the content in every view (also an empty one, which draws no banners),
 * put there after each draw. It comes and goes with a redraw (origShape is part of bannerState);
 * its numbers move with every file (paintOrigBar).
 */
function mountOrigStrip() {
  const c = $("#content");
  if (!c) return;
  DK.bannerKey = bannerState();
  let el = $("#d-orig", c);
  if (!origShape()) { if (el) el.remove(); return; }
  if (!el) { c.insertAdjacentHTML("afterbegin", '<div id="d-orig"></div>'); el = $("#d-orig", c); }
  el.innerHTML = origInner();
}
function paintOrigBar() {
  const el = $("#d-orig");
  if (el) keepGridSteady(() => { el.innerHTML = origInner(); });
}
/** The library drive's free space, asked again while originals are still coming. */
async function loadOrigFree() {
  if (!DK.started || !DS.diskFree || DK.freeBusy || Date.now() - (DK.freeAt || 0) < 4000) return;
  const dir = (DS.info() || {}).dir;
  if (!dir || !DS.originalsMissing().count) { DK.free = null; return; }
  DK.freeBusy = true;
  DK.freeAt = Date.now();
  try { DK.free = await DS.diskFree(dir); } catch (_) { DK.free = null; } finally { DK.freeBusy = false; }
  if (DK.started) { if (bannerState() !== DK.bannerKey) refreshBanners(); else paintOrigBar(); }
}
/**
 * Out of space: the drive and how much to free, saving and receiving
 * paused; a change shown but not saved yet; opened read-only (then "다시 열기" once space is freed).
 */
function spaceDeskBanner() {
  const sp = DS.space();
  if (!sp.full && !sp.read_only) return "";
  const sub = sp.unsaved ? `<br><small>${esc(t("변경 하나가 아직 저장되지 않았습니다. 공간이 생기면 저장됩니다"))}</small>` : sp.read_only ? `<br><small>${esc(t("읽기 전용인 동안에는 편집과 동기화를 하지 않습니다"))}</small>` : "";
  return `<div class="notice danger d-banner" role="alert" id="d-space" data-ro="${sp.read_only ? 1 : 0}">${ico("alert")}<div>${esc(sp.text)}${sub}</div>${sp.read_only ? `<button class="btn sm st" id="d-reopen">${t("다시 열기")}</button>` : ""}</div>`;
}
function bindBanners(c) {
  c.querySelectorAll("[data-oldkey]").forEach((b) => (b.onclick = () => oldKeyAsk(b.dataset.oldkey)));
  const ro = $("#d-reopen", c);
  if (ro) ro.onclick = () => reopenLibrary();
  const bk = $("#d-backup-open", c);
  if (bk) bk.onclick = () => openBackup();
}
/** Close the library and open it again (the remembered key; else the start screen asks the password). */
async function reopenLibrary() {
  const dir = (DS.info() || {}).dir;
  try { await DS.closeLib(); } catch (e) { return toast(e.message, "err"); }
  try { await DS.openLib({ dir, password: "" }); if (!DK.started) deskEnter(); } catch (e) {
    showDeskStart({ mode: "open", status: await DS.status().catch(() => ({ state: "closed" })) });
  }
}
function refreshBanners() { if (DK.started && bannerState() !== DK.bannerKey) refresh(); }

// ---------------------------------------------------- selection: mouse
function deskBindGrid(grid) {
  let press = null;
  grid.addEventListener("pointerdown", (e) => {
    const card = e.target.closest(".card");
    if (!card || e.button !== 0) return;
    const id = card.dataset.id;
    // A press on a selected card may become a drag of the whole selection: keep it until release.
    if (S.sel.has(id) && !e.ctrlKey && !e.shiftKey && !e.metaKey) press = { x: e.clientX, y: e.clientY, id, pid: e.pointerId, deferred: true };
    else { clickSelect(id, e); press = { x: e.clientX, y: e.clientY, id, pid: e.pointerId }; }
    if (S.sel.size) DS.prepareDrag([...S.sel]); // decrypt the originals ahead of a drag out
  });
  grid.addEventListener("pointermove", (e) => {
    if (!press || press.dragging || !(e.buttons & 1)) return;
    if (Math.abs(e.clientX - press.x) + Math.abs(e.clientY - press.y) < 8) return;
    press.dragging = true;
    // Hold the pointer: its moves past the window's edge must reach the page, which hands the drag to the system there.
    try { grid.setPointerCapture(e.pointerId); } catch (_) { /* a synthetic pointer (tests) */ }
    startItemDrag(e, [...S.sel]);
  });
  grid.addEventListener("pointerup", (e) => {
    if (press && press.deferred && !press.dragging) clickSelect(press.id, e);
    press = null;
  });
  grid.addEventListener("dblclick", (e) => {
    const card = e.target.closest(".card");
    if (card) openViewer(S.list.findIndex((i) => i.id === card.dataset.id));
  });
  grid.addEventListener("contextmenu", (e) => {
    const card = e.target.closest(".card");
    if (!card) return;
    e.preventDefault();
    e.stopPropagation();
    if (!S.sel.has(card.dataset.id)) { S.sel = new Set([card.dataset.id]); S.focus = S.anchor = card.dataset.id; updateSel(); }
    openItemMenu(e.clientX, e.clientY);
  });
}
/** Click, Ctrl+click (toggle), Shift+click (range from the anchor; with Ctrl added to the selection). */
function clickSelect(id, e) {
  const idx = (x) => S.list.findIndex((i) => i.id === x);
  if (e.shiftKey && S.anchor && idx(S.anchor) >= 0) {
    const a = idx(S.anchor), b = idx(id);
    const range = S.list.slice(Math.min(a, b), Math.max(a, b) + 1).map((i) => i.id);
    S.sel = new Set(e.ctrlKey || e.metaKey ? [...S.sel, ...range] : range);
  } else if (e.ctrlKey || e.metaKey) {
    toggleSel(id);
    S.anchor = id;
  } else {
    S.sel = new Set([id]);
    S.anchor = id;
  }
  S.focus = id;
  updateSel();
}
/** Rubber band on the grid's empty space: every card it touches (Ctrl: added to the selection). */
function bindMarquee(pane) {
  let m = null;
  pane.addEventListener("pointerdown", (e) => {
    if (e.button !== 0 || e.target.closest(".card, button, input, .notice, .empty") || !gridEl) return;
    const r = pane.getBoundingClientRect();
    m = { x: e.clientX, y: e.clientY + pane.scrollTop, base: e.ctrlKey || e.metaKey ? new Set(S.sel) : new Set(), moved: false, r };
    try { pane.setPointerCapture(e.pointerId); } catch (_) { /* a synthetic pointer (tests) */ }
  });
  pane.addEventListener("pointermove", (e) => {
    if (!m) return;
    const y = e.clientY + pane.scrollTop;
    if (!m.moved && Math.abs(e.clientX - m.x) + Math.abs(y - m.y) < 5) return;
    m.moved = true;
    const box = $("#d-marquee");
    const x0 = Math.min(m.x, e.clientX), x1 = Math.max(m.x, e.clientX), y0 = Math.min(m.y, y), y1 = Math.max(m.y, y);
    box.hidden = false;
    box.style.cssText = `left:${x0 - m.r.left}px;top:${y0 - m.r.top}px;width:${x1 - x0}px;height:${y1 - y0}px`;
    // Cards are positioned inside the grid: compare in the grid's coordinates (all of them, not only those drawn).
    const g = gridEl.getBoundingClientRect(), gy = g.top + pane.scrollTop;
    const gx0 = x0 - g.left, gx1 = x1 - g.left, gy0 = y0 - gy, gy1 = y1 - gy;
    const sel = new Set(m.base);
    for (let i = 0; i < pos.length; i++) { const p = pos[i]; if (p.x < gx1 && p.x + p.w > gx0 && p.y < gy1 && p.y + p.h > gy0) sel.add(S.list[i].id); }
    S.sel = sel;
    updateSel();
  });
  const end = () => {
    if (!m) return;
    if (!m.moved && !m.base.size) { S.sel.clear(); S.focus = null; updateSel(); }
    m = null;
    $("#d-marquee").hidden = true;
  };
  pane.addEventListener("pointerup", end);
  pane.addEventListener("pointercancel", end);
}

// ---------------------------------------------------- dragging items: onto a folder or the trash in the sidebar, or out of the window
// A drag of items is the system's drag from its start: the page asks the shell
// (`DS.dragWatch(ids, true)`), which makes the files and starts it with the button still down. The shell tells:
// gl:shell {kind: "drag_out", state: "started"} (the page's own drag ends: `stop`), {kind: "own_drag", x, y} while
// it is over the window (physical pixels; `over`), and {kind: "drag_out", state: "end", result | error, n, x?, y?}:
// "copy" (another program took it), "inside" (dropped on this window: `drop` at x, y, CSS pixels), "none",
// "released" (the button was up before it could start). `note`: added to the "exported" toast (boards left out);
// `quiet`: the page saw the button go up itself (no "released" toast).
const DRAG_OUT = { stop: null, over: null, drop: null, note: "", quiet: false, active: false };
/** Shown once per app run: the notice for an app drop that keeps nothing, and the keep-folder confirmation. */
const DRAG_NOTICE = { appWarned: false, keptShown: false };
function onDragOutEvent(ev) {
  if (ev.kind === "own_drag") {
    const dpr = window.devicePixelRatio || 1;
    if (DRAG_OUT.over) DRAG_OUT.over(ev.x == null ? null : ev.x / dpr, ev.y == null ? null : ev.y / dpr);
    return;
  }
  if (ev.state === "started") {
    DRAG_OUT.active = true;
    const stop = DRAG_OUT.stop;
    DRAG_OUT.stop = null;
    if (stop) stop();
    return;
  }
  if (ev.state !== "end") return;
  DRAG_OUT.active = false;
  const { note, quiet, drop, over } = DRAG_OUT;
  Object.assign(DRAG_OUT, { stop: null, over: null, drop: null, note: "", quiet: false });
  if (over) over(null, null);
  if (ev.error) toast(ev.error, "err");
  else if (ev.result === "copy") {
    const kept = ev.kept | 0;
    const exported = () => toast([t("{0}개를 내보냈습니다", ev.n), note].filter(Boolean).join(" · "), "ok");
    if (ev.target === "app" && kept === 0) {
      if (DRAG_NOTICE.appWarned) exported();
      else {
        DRAG_NOTICE.appWarned = true;
        toast(t("이 프로그램은 파일을 복사하지 않고 위치만 기억할 수 있습니다. 끌어낸 파일은 잠시 뒤 지워집니다. 계속 쓸 파일은 내보내기를 쓰거나 설정에서 보관 폴더를 켜세요."), "", 12000, { label: t("설정 열기"), fn: () => openDeskSettings() });
      }
    } else if (kept > 0) {
      if (DRAG_NOTICE.keptShown) exported();
      else {
        DRAG_NOTICE.keptShown = true;
        toast([t("보관 폴더에 {0}개를 남겼습니다", kept), note].filter(Boolean).join(" · "), "ok");
      }
    } else exported();
  } else if (ev.result === "inside") { if (drop && ev.x != null) drop(ev.x, ev.y); }
  else if (ev.result === "released" && !quiet) toast(t("원본을 준비하는 동안 마우스 버튼을 놓아서 끌어내지 않았습니다"));
}
/**
 * Hand `ids` to the system's drag now (the pointer moved with the button down). Boards are left out (a toast
 * says so when nothing else is left, unless `hooks.quiet`). `hooks`: `stop`, `over`, `drop`. False when
 * nothing goes.
 */
function systemDrag(ids, hooks = {}) {
  if (!DS.caps.dragOut) return false;
  const { files, left } = withoutBoards(ids); // a board is no file
  if (!files.length) { if (left && !hooks.quiet) noBoardFile(); return false; }
  Object.assign(DRAG_OUT, { stop: hooks.stop || null, over: hooks.over || null, drop: hooks.drop || null, note: left, quiet: false });
  DS.dragTrace(`system drag of ${files.length}`);
  DS.dragWatch(files, true);
  return true;
}
/** `el` drags the items `ids()` out (the info panel's preview): ready on press, the system's drag past 8 px. */
function dragSource(el, ids) {
  if (!el || !DS.caps.dragOut) return;
  let press = null;
  el.addEventListener("pointerdown", (e) => {
    if (e.button !== 0 || e.pointerType !== "mouse") return;
    press = { x: e.clientX, y: e.clientY };
    DS.prepareDrag(ids());
  });
  el.addEventListener("pointermove", (e) => {
    if (!press || !(e.buttons & 1) || Math.abs(e.clientX - press.x) + Math.abs(e.clientY - press.y) < 8) return;
    press = null;
    systemDrag(ids(), { stop() {} });
  });
  el.addEventListener("pointerup", () => { press = null; DRAG_OUT.quiet = true; });
}
function startItemDrag(e, ids) {
  if (!ids.length) return;
  const ghost = $("#d-ghost");
  // A clip dragged out of the window is its original, whole; the ghost says so.
  ghost.textContent = ids.some((id) => (entryOf(id) || {}).clip) ? t("{0}개 항목 — 폴더에 놓으세요 · 밖으로 끌면 클립은 원본 전체", ids.length) : t("{0}개 항목 — 폴더에 놓으세요", ids.length);
  ghost.hidden = false;
  const target = (x, y) => { const el = document.elementFromPoint(x, y); return el && el.closest("#d-side [data-folder], #d-side [data-trash]"); };
  let over = null, sys = false, warned = false;
  const mark = (tg) => { if (over !== tg) { if (over) over.classList.remove("drop"); over = tg; if (over) over.classList.add("drop"); } };
  const putIn = async (folder) => { // (a closed locked folder asks for its password first)
    if (!(await openLocksFor([folder]))) return;
    DS.edit(ids, { add_folders: [folder] }).then(() => toast(t("{0}개를 폴더에 넣었습니다", ids.length), "ok"), (er) => toast(er.message, "err"));
  };
  const act = (tg) => {
    if (!tg) return;
    if (tg.dataset.trash) batch("trash", {}, t("휴지통으로 옮겼습니다"));
    else putIn(tg.dataset.folder);
  };
  const move = (ev) => {
    if (sys) return;
    ghost.style.transform = `translate(${ev.clientX + 14}px, ${ev.clientY + 14}px)`;
    mark(target(ev.clientX, ev.clientY));
    // Only boards (no system drag): they cannot leave the window, and why.
    if (!warned && DS.caps.dragOut && (ev.clientX < 0 || ev.clientY < 0 || ev.clientX > innerWidth || ev.clientY > innerHeight) && !withoutBoards(ids).files.length) { warned = true; noBoardFile(); }
  };
  const done = () => {
    document.removeEventListener("pointermove", move, true);
    document.removeEventListener("pointerup", up, true);
    ghost.hidden = true;
  };
  const up = (ev) => {
    // Released before the system's drag began (its files were not ready): the page's own drop, as before.
    done();
    DRAG_OUT.quiet = true;
    DRAG_OUT.stop = null;
    if (!sys) act(target(ev.clientX, ev.clientY));
    mark(null);
  };
  document.addEventListener("pointermove", move, true);
  document.addEventListener("pointerup", up, true);
  move(e);
  // From here it is the system's drag: over the sidebar the shell says where it is, and a drop there is ours.
  systemDrag(ids, {
    quiet: true, // boards alone: said when they leave the window (above)
    stop() { sys = true; done(); },
    over(x, y) { mark(x == null ? null : target(x, y)); },
    drop(x, y) { mark(null); act(target(x, y)); },
  });
}

/** A choice in the macOS app menu that the page answers (the shell sends `gl:shell {kind: "menu", id}`). Not while a dialog or the board has the window. */
function onMacMenu(id) {
  if (!DK.started) return;
  if (id === "settings") { if (!layers.length && !BOARD) openDeskSettings(); return; }
  if (layers.length || BOARD || !$("#d-side")) return;
  if (id === "sidebar") toggleSidebar();
  else if (id === "inspector") toggleInspector();
}

// ---------------------------------------------------- files in: the shell's drop, the add button, the clipboard
// Our own drag out: its files are the `drag` copies (and the clipboard's `copy` ones) of src/plaincopies.rs:
// `%TEMP%\gleanash-plain\<instance>\drag\<item id>\<name>`.
const OWN_DRAG_PATH = /[\\/]gleanash-plain[\\/][^\\/]+[\\/](?:drag|copy)[\\/]/i;
/** The keep folder last told by `settings` (`drag_keep_dir`; "" when off): an own drag comes back from here. */
let DRAG_KEEP_DIR = "";
/** Whether `p` is `dir` or inside it (Windows paths: `/` or `\`, any case). */
function pathUnderDir(p, dir) {
  if (!dir) return false;
  const norm = (s) => String(s).replace(/\//g, "\\").replace(/\\+$/, "").toLowerCase();
  const d = norm(dir), x = norm(p);
  return d !== "" && (x === d || x.startsWith(d + "\\"));
}
/**
 * A file of our own drag out: a temp copy, or a file in the keep folder while our drag runs (a file dragged
 * from that folder by hand, in Explorer, is a normal add and not ours).
 */
function isOwnDragPath(p) {
  return OWN_DRAG_PATH.test(p) || (DRAG_OUT.active && pathUnderDir(p, DRAG_KEEP_DIR));
}
function onShellEvent(ev) {
  if (ev.kind === "drag_out" || ev.kind === "own_drag") return onDragOutEvent(ev);
  if (ev.kind === "window") winState(ev);
  // The Mac's app menu (shell: mac.rs): the choices the page answers.
  else if (ev.kind === "menu") onMacMenu(ev.id);
  // The shell's snap-layout sink lies over the maximize button (DESKTOP_IPC.md §11.3): its hover drawn here.
  else if (ev.kind === "caption") { const b = $("#w-max"); if (b) b.classList.toggle("hover", !!ev.hover); }
  // A mood board on screen takes them itself (8d-board-add.js).
  else if (BOARD && (ev.kind === "drag" || ev.kind === "drop")) boardShellDrag(ev);
  // Files dragged over the window (DESKTOP_IPC.md §11.5): the hint while they are over it.
  // Our own drag out passing back over the window is not an add.
  else if (ev.kind === "drag") {
    const ours = (ev.paths || []).length > 0 && ev.paths.every((p) => isOwnDragPath(p));
    showDrop(!!ev.on && DK.started && !ours && S.view !== "trash" && !layers.length);
  } else if (ev.kind === "drop") {
    showDrop(false);
    // A browser's picture: the shell holds its bytes under a token; the library takes it
    // at once (as files: not in the trash, a closed locked folder asks for its password) and the original is looked for afterwards.
    if (ev.web) {
      if (!ev.web.token || !DK.started || ownEmbedDrop(ev.web)) return;
      deskAddHere((folder) => DS.webDrop(ev.web.token, folder).then((r) => r.message && toast(r.message, "ok"), (e) => toast(e.message, "err")));
      return;
    }
    // Our own drag out coming back in: those files are already in the scrapbook.
    const files = (ev.files || []).filter((p) => !isOwnDragPath(p));
    if (!files.length || !DK.started) return;
    deskAddHere((folder) => DS.upload(files, folder).then((m) => m && toast(m, "ok"), (e) => toast(e.message, "err")));
  }
}
/**
 * A drag that began in a player of our own window (a link item's embedded video, 4-viewer.js `startEmbed`) reaches the
 * shell as a browser's drag: its picture or link. The shell cannot tell; the page can: it is the player's own video
 * (its canonical address, or its id in the picture's address: a `ytimg.com/vi/<id>/` thumbnail) that is dragged.
 */
function ownEmbedDrop(web) {
  const urls = [web.url, web.src].filter(Boolean);
  return urls.length > 0 && [...document.querySelectorAll(".lk-media.playing iframe[data-canon]")].some((f) =>
    urls.some((u) => (embedLink(u) || {}).canonical === f.dataset.canon || (f.dataset.vid.length >= 8 && u.includes(f.dataset.vid))));
}
function showDrop(on) {
  const h = $("#drop-hint");
  if (!h) return;
  if (on) h.textContent = S.view.startsWith("folder:") ? t("'{0}' 폴더에 추가", viewName()) : t("스크랩북에 추가");
  h.classList.toggle("on", on);
  DK.dragHint = on;
}
const currentFolder = () => (S.view.startsWith("folder:") ? S.view.slice(7) : "");
/**
 * Add to the view on screen: `add(folder)` with its folder ("" outside one). Refused in the trash; a closed locked folder
 * asks for its password first, and a cancelled question adds nothing.
 */
async function deskAddHere(add) {
  if (S.view === "trash") return toast(t("휴지통에는 붙여넣을 수 없습니다"));
  const folder = currentFolder(); // (the view may change while the password is typed)
  if (await openLocksFor(folder ? [folder] : [])) await add(folder);
}
const deskPickFiles = () => deskAddHere(async (folder) => {
  const paths = await DS.pickFiles(t("추가할 파일"));
  if (paths.length) DS.upload(paths, folder).then((m) => m && toast(m, "ok"), (e) => toast(e.message, "err"));
});
const deskPaste = () => deskAddHere((folder) => {
  DS.paste(folder).then((m) => m && toast(m, "ok"), (e) => toast(e.code === "empty" ? t("클립보드에 붙여넣을 그림, 파일, 웹 주소가 없습니다") : e.message, e.code === "empty" ? "" : "err"));
});
const importUrlAsk = () => deskAddHere(async (folder) => {
  const url = await askText({ title: t("웹 주소에서 가져오기"), placeholder: "https://", icon: "link", ok: t("가져오기"),
    check: async (v) => (/^https?:\/\//i.test(v.trim()) ? "" : t("http:// 또는 https://로 시작하는 주소를 넣어 주세요")) });
  if (url) DS.importUrl(url.trim(), folder).then((m) => toast(m || t("가져왔습니다"), "ok"), (e) => toast(e.message, "err"));
});
function openAddMenu(anchor) {
  if (DK.menu && DK.menu.anchor === anchor) return closeMenu();
  const r = anchor.getBoundingClientRect();
  showMenu(r.right, r.bottom + 6, [
    [t("파일 추가…"), "plus", deskPickFiles],
    [t("붙여넣기"), "paste", deskPaste, { key: "Ctrl+V" }],
    [t("웹 주소에서 가져오기…"), "link", importUrlAsk],
    [t("새 보드"), "board", () => boardCreate()],
    ...(eagleOn() ? ["-", [t("Eagle 라이브러리 가져오기…"), "download", eagleImportStart]] : []),
    ...(transferOn() ? [[t("미디어 폴더 가져오기…"), "folder", folderImportStart], [t("Gleanash 아카이브 가져오기…"), "lock", archiveImportStart]] : []),
  ], { alignRight: true, anchor });
}

// ---------------------------------------------------- context menus (drawn by the page, §6)
/**
 * A menu at (x, y). `items`: [label, icon, action, {danger, key, disabled}] or "-"
 * (a line) or {stars: n, onStar} / {colors, onColor} (a row of choices) or
 * {title, chips: [label], current, onChip} (a titled row of chips, one of them chosen).
 * `opts.anchor`: the button that toggles this menu; a press on it is left to its click.
 */
function showMenu(x, y, items, opts = {}) {
  closeMenu();
  const m = document.createElement("div");
  m.className = "d-menu";
  m.setAttribute("role", "menu");
  m.innerHTML = items.map((it, i) => {
    if (it === "-") return `<div class="sep" role="separator"></div>`;
    if (it.stars !== undefined) return `<div class="mrow stars" role="group" aria-label="${t("별점")}">${[1, 2, 3, 4, 5].map((k) => `<button class="${it.stars >= k ? "on" : ""}" data-star="${k}" aria-label="${t("별 {0}개", k)}">${ico("star")}</button>`).join("")}<button class="clear" data-star="0" aria-label="${t("별점 지우기")}">${ico("close")}</button></div>`;
    if (it.colors) return `<div class="mrow colors" role="group" aria-label="${t("색")}">${FOLDER_COLORS.map((c) => `<button data-color="${c}" aria-label="${c || t("없음")}" class="${it.current === c ? "on" : ""}" style="--c:${c || "transparent"}"></button>`).join("")}</div>`;
    if (it.chips) return `<div class="mcap" aria-hidden="true">${esc(it.title)}</div><div class="mchips chips wrap" role="group" aria-label="${esc(it.title)}">${it.chips.map((l, k) => `<button class="chip sm st ${it.current === k ? "on" : ""}" role="menuitemradio" aria-checked="${it.current === k}" data-chip="${k}">${esc(l)}</button>`).join("")}</div>`;
    const [label, icon, , o = {}] = it;
    return `<button class="mi st ${o.danger ? "danger" : ""}" role="menuitem" data-i="${i}" ${o.disabled ? "disabled" : ""}>${icon ? ico(icon) : '<span class="ic"></span>'}<span class="lbl">${esc(label)}</span>${o.key ? `<span class="key">${esc(keyHint(o.key))}</span>` : ""}</button>`;
  }).join("");
  document.body.appendChild(m);
  const W = m.offsetWidth, H = m.offsetHeight;
  let left = opts.alignRight ? x - W : x, top = y;
  if (left + W > innerWidth - 6) left = innerWidth - W - 6;
  if (top + H > innerHeight - 6) top = Math.max(6, y - H);
  m.style.left = Math.max(6, left) + "px";
  m.style.top = top + "px";
  m.querySelectorAll("[data-i]").forEach((b) => (b.onclick = () => { const f = items[+b.dataset.i][2]; closeMenu(); f(); }));
  const st = items.find((x) => x && x.stars !== undefined), co = items.find((x) => x && x.colors), ch = items.find((x) => x && x.chips);
  m.querySelectorAll("[data-star]").forEach((b) => (b.onclick = () => { closeMenu(); st.onStar(+b.dataset.star); }));
  m.querySelectorAll("[data-color]").forEach((b) => (b.onclick = () => { closeMenu(); co.onColor(b.dataset.color); }));
  m.querySelectorAll("[data-chip]").forEach((b) => (b.onclick = () => { closeMenu(); ch.onChip(+b.dataset.chip); }));
  DK.menu = m;
  m.anchor = opts.anchor;
  const first = m.querySelector("button:not(:disabled)");
  if (first) first.focus({ preventScroll: true });
  setTimeout(() => document.addEventListener("pointerdown", menuOutside, true), 0);
}
function menuOutside(e) { if (DK.menu && !DK.menu.contains(e.target) && !DK.menu.anchor?.contains(e.target)) closeMenu(); }
function closeMenu() {
  if (!DK.menu) return;
  DK.menu.remove();
  DK.menu = null;
  document.removeEventListener("pointerdown", menuOutside, true);
}
/** The selection's menu (right-click on an item). */
function openItemMenu(x, y) {
  const ids = [...S.sel], n = ids.length, one = n === 1 ? entryOf(ids[0]) : null;
  const inFolder = S.view.startsWith("folder:") ? S.view.slice(7) : "";
  // Any item with a web address; opening and export only where there is an original.
  const source = one && webUrl(one.url) ? [[t("원본 링크에서 보기"), "link", () => openSource(one.url)]] : [];
  const originals = ids.map(entryOf).some((x) => x && !isLink(x));
  if (S.view === "trash") return showMenu(x, y, [
    ...source,
    [t("복원 ({0})", n), "restore", () => batch("restore", {}, t("복원했습니다"))],
    [t("영구 삭제…"), "trash", () => trashSelection(), { danger: true }],
  ]);
  // A clip has no file of its own: copy, export and "open with the default app" carry its original, whole, and the menu says so.
  const clips = ids.map(entryOf).filter((x) => x && x.clip).length, only = one && one.clip ? one : null;
  showMenu(x, y, [
    ...(one ? [[t("크게 보기"), "eye", () => openViewer(S.list.findIndex((i) => i.id === one.id)), { key: "Space" }],
      ...(only ? [[t("원본 열기"), "clip", () => openClipOriginal(only)]] : []),
      ...(!isLink(one) && openableItem(one) ? [[only ? clipOutLabel(only, "open") : t("기본 앱으로 열기"), "openExternal", () => openExternalItem(one)]] : []),
      ...source] : []),
    [only ? clipOutLabel(only, "copy") : n > 1 ? t("복사 ({0})", n) : t("복사"), "copy", () => copySelection(), { key: "Ctrl+C" }],
    "-",
    [t("폴더에 추가…"), "folderPlus", () => addSelectionToFolders()],
    ...(inFolder ? [[t("이 폴더에서 빼기"), "folderMinus", () => batch("remove_folder", { folder: inFolder }, t("폴더에서 뺐습니다"))]] : []),
    [t("태그 추가…"), "tag", () => openTagSheet(ids)],
    ...boardGridMenu(ids), // 8d-board-add.js
    { stars: one ? one.star : 0, onStar: (s) => DS.edit(ids, { star: s }).catch((e) => toast(e.message, "err")) },
    "-",
    ...(originals ? [[only ? clipOutLabel(only, "export") : clips ? t("내보내기… (클립은 원본 전체)") : t("내보내기…"), "upload", () => exportItems(ids)]] : []),
    [n > 1 ? t("휴지통으로 ({0})", n) : t("휴지통으로"), "trash", () => batch("trash", {}, t("휴지통으로 옮겼습니다")), { key: "Delete" }],
  ]);
}
function openBackgroundMenu(x, y) {
  const items = [
    [t("파일 추가…"), "plus", deskPickFiles],
    [t("붙여넣기"), "paste", deskPaste, { key: "Ctrl+V" }],
    [t("웹 주소에서 가져오기…"), "link", importUrlAsk],
    [t("새 폴더"), "folderPlus", () => newFolderAsk()],
    [t("새 보드"), "board", () => boardCreate()],
    "-",
    [t("모두 선택"), "selectAll", () => selectAll(), { key: "Ctrl+A" }],
    [t("이 목록 내보내기 ({0})…", S.list.length.toLocaleString()), "upload", () => exportList(), { disabled: !S.list.length }],
    "-",
    [t("뒤로"), "arrowLeft", () => deskNav(-1), { key: "Alt+←", disabled: DK.hi <= 0 }],
    [t("앞으로"), "arrowRight", () => deskNav(1), { key: "Alt+→", disabled: DK.hi >= DK.hist.length - 1 }],
  ];
  if (S.view === "trash") items.push("-", [t("휴지통 비우기"), "trash", () => emptyTrashAsk(), { danger: true }]);
  showMenu(x, y, items);
}
/** Export every item of the list as it is shown (view, search, filters), after asking when it is long. */
async function exportList() {
  const ids = S.list.map((i) => i.id);
  if (!ids.length) return;
  if (ids.length > 200 && !(await askConfirm({ title: t("{0}개를 내보낼까요?", ids.length.toLocaleString()), body: t("고른 폴더에 원본 파일로 씁니다. 이 기기에 없는 원본은 연결된 기기에서 받아 옵니다."), ok: t("내보내기…") }))) return;
  exportItems(ids);
}
/**
 * The menus of the sidebar's rows, as showMenu's items. The desktop shows them on a right-click, the phone's drawer
 * as a sheet on a long press (menuSheet, 5f-tabs.js): the same actions on both.
 */
/** A folder's items (null when it is gone). */
function folderMenuItems(id) {
  const f = folderOf(id);
  if (!f) return null;
  const closed = f.locked && !f.open;
  return [
    ...(closed ? [[t("열기…"), "unlock", () => unlockFolder(id)]] : [
      [t("하위 폴더 만들기"), "folderPlus", async () => { const n = await askText({ title: t("새 폴더 이름"), icon: "folderPlus", ok: t("새 폴더") }); if (n && n.trim()) DS.createFolder(n, id).then(() => { S.openFolders.add(id); refresh(); }, (e) => toast(e.message, "err")); }],
      [t("이름 바꾸기"), "edit", async () => { const n = await askText({ title: t("폴더 이름"), value: f.name, icon: "edit" }); if (n && n.trim() && n.trim() !== f.name) DS.updateFolder(id, { name: n.trim() }).catch((e) => toast(e.message, "err")); }],
      [t("옮기기…"), "folderMove", () => moveFolderAsk(id)],
      ...(f.parent ? [[t("맨 위로 옮기기"), "levelUp", () => DS.updateFolder(id, { parent: null }).catch((e) => toast(e.message, "err"))]] : []),
      { colors: true, current: f.color || "", onColor: (c) => DS.updateFolder(id, { color: c }).catch((e) => toast(e.message, "err")) },
      "-",
      ...(f.locked ? [[t("지금 잠그기"), "lock", () => DS.relockFolder(id).then(relockToast)],
        [t("비밀번호 바꾸기…"), "key", () => openLockFolder(id)],
        [t("비밀번호 없애기"), "unlock", () => DS.removeLock(id).then(() => toast(t("폴더 비밀번호를 없앴습니다"), "ok"), (e) => toast(e.message, "err"))]]
        : [[t("비밀번호 걸기…"), "key", () => openLockFolder(id)]]),
    ]),
    "-",
    [t("폴더 삭제"), "trash", async () => {
      if (!(await askConfirm({ title: t("'{0}' 폴더를 삭제할까요?", f.name), body: t("폴더 안의 그림은 지워지지 않고 스크랩북에 남습니다. 하위 폴더는 한 단계 위로 올라갑니다."), ok: t("폴더 삭제"), danger: true }))) return;
      DS.deleteFolder(id).then(() => toast(t("폴더를 삭제했습니다"), "ok"), (e) => toast(e.message, "err"));
    }, { danger: true }],
  ];
}
/** A tag's items: rename, delete. */
const tagMenuItems = (tag) => [
  [t("이름 바꾸기"), "edit", () => renameTagAsk(tag)],
  "-",
  [t("태그 삭제"), "trash", () => deleteTagAsk(tag), { danger: true }],
];
/** The trash's items. */
const trashMenuItems = () => [[t("최근 삭제…"), "history", () => openRecentlyDeleted()], "-", [t("휴지통 비우기"), "trash", () => emptyTrashAsk(), { danger: true }]];
/** A folder's menu (right-click in the sidebar). */
function openFolderMenu(id, x, y) {
  const items = folderMenuItems(id);
  if (items) showMenu(x, y, items);
}
/** A tag's menu (right-click in the sidebar). */
function openTagMenu(tag, x, y) { showMenu(x, y, tagMenuItems(tag)); }
/** The entries that carry `tag`, also those in the trash (a restored one must not bring the old tag back). */
async function tagEntryIds(tag) {
  const ids = new Set();
  for (const q of [{ view: "tag:" + tag }, { view: "trash", filters: { ...noFilters(), tags: [tag] } }]) {
    for (let off = 0, total = 1; off < total; off += 1000) {
      const p = await DS.list(q, off, 1000);
      total = p.total;
      for (const it of p.items) ids.add(it.id);
    }
  }
  return [...ids];
}
/** A tag on the entries' lists changed: the open view or filter that named it follows. */
function followTag(from, to) {
  if (S.filters.tags.includes(from)) setFilters({ ...S.filters, tags: [...new Set(S.filters.tags.map((x) => (x === from ? to : x)).filter(Boolean))] });
  if (S.view === "tag:" + from) setView(to ? "tag:" + to : "all");
}
/** Rename a tag on every picture that carries it (one commit); a name already in use merges the two. */
async function renameTagAsk(tag) {
  const raw = await askText({ title: t("태그 이름"), value: tag, icon: "edit" });
  const to = raw ? cleanTag(raw) : "";
  if (!to || to === tag) return;
  const clash = tagCounts().some(([x]) => x === to);
  if (clash && !(await askConfirm({ title: t("'{0}' 태그가 이미 있습니다", to), body: t("두 태그가 하나로 합쳐집니다. 되돌리려면 태그를 다시 나눠야 합니다."), ok: t("합치기") }))) return;
  try {
    const ids = await tagEntryIds(tag);
    if (!ids.length) return toast(t("이 태그가 붙은 그림을 찾지 못했습니다"), "err");
    await DS.edit(ids, { add_tags: [to], remove_tags: [tag] });
    followTag(tag, to);
    toast(t("태그 이름을 바꿨습니다"), "ok");
  } catch (e) { toast(e.message, "err"); }
}
/** Take a tag off every picture that carries it (one commit); the pictures stay. */
async function deleteTagAsk(tag) {
  if (!(await askConfirm({ title: t("'{0}' 태그를 삭제할까요?", tag), body: t("이 태그가 붙은 그림에서 태그만 빠집니다. 그림은 지워지지 않고 스크랩북에 남습니다."), ok: t("태그 삭제"), danger: true }))) return;
  try {
    const ids = await tagEntryIds(tag);
    if (!ids.length) return toast(t("이 태그가 붙은 그림을 찾지 못했습니다"), "err");
    await DS.edit(ids, { remove_tags: [tag] });
    followTag(tag, "");
    toast(t("태그를 삭제했습니다"), "ok");
  } catch (e) { toast(e.message, "err"); }
}
/** Move a folder under another (or to the top): the folder picker with one choice. */
function moveFolderAsk(id) {
  const f = folderOf(id);
  const sh = openSheet(`<h3>${esc(t("'{0}' 옮기기", f.name))}</h3><div class="list" id="mv-list"></div>`, null, { label: t("옮기기") });
  const below = new Set([id]);
  for (let grew = true; grew;) { grew = false; for (const x of DS.folders()) if (x.parent && below.has(x.parent) && !below.has(x.id)) { below.add(x.id); grew = true; } }
  const rows = [[null, 0, t("맨 위")]];
  const walk = (pid, d) => childrenOf(pid).forEach((x) => { if (!below.has(x.id)) { rows.push([x.id, d, x.name]); walk(x.id, d + 1); } });
  walk(null, 1);
  $("#mv-list", sh).innerHTML = rows.map(([fid, d, name]) => `<button class="nav st ${(f.parent || null) === fid ? "on" : ""}" data-to="${esc(fid || "")}" style="padding-left:${14 + d * 20}px">${ico(fid ? "folder" : "levelUp")}<span class="lbl">${esc(name)}</span></button>`).join("");
  sh.querySelectorAll("[data-to]").forEach((b) => (b.onclick = () => { closeTop(); DS.updateFolder(id, { parent: b.dataset.to || null }).catch((e) => toast(e.message, "err")); }));
}
/** The view button's menu (toolbar), in the sections of the phone's sheet (3-sheets.js openViewSheet). A second press closes it. */
function openSortMenu(anchor) {
  if (DK.menu && DK.menu.anchor === anchor) return closeMenu();
  const r = anchor.getBoundingClientRect();
  const mark = (on) => (on ? "check" : "");
  showMenu(r.right, r.bottom + 6, [
    ...sortOptions().map(([k, l]) => [l, mark(S.sort === k), () => { setSort(k, S.desc); refresh(); }]), // 3-sheets.js
    "-",
    ...sortDirOptions().map(([d, l]) => [l, mark(S.desc === d), () => { setSort(S.sort, d); refresh(); }]),
    "-",
    { title: t("썸네일 크기"), chips: [t("작게"), t("보통"), t("크게")], current: S.size, onChip: (i) => { S.size = i; localStorage.setItem("size", i); layoutGrid(); } },
    "-",
    [t("이름 표시"), mark(S.names), () => { S.names = !S.names; localStorage.setItem("names", S.names ? "1" : "0"); refresh(); }],
    [t("별점과 상태 표시"), mark(S.badges), () => { S.badges = !S.badges; localStorage.setItem("badges", S.badges ? "1" : "0"); renderVisible(); }],
  ], { alignRight: true, anchor });
}

// ---------------------------------------------------- the sidebars can be hidden (Ctrl+B; remembered)
// One toggle for both: the left button (and Ctrl+B) shows or hides the library sidebar and the
// info panel together. Ctrl+I still opens or closes the info panel on its own.
function toggleSidebar() {
  glideGrid(); // 2-main.js: the grid changes width at once, the cards travel (no relayout per frame)
  DK.sideOff = !DK.sideOff;
  localStorage.setItem("sidebar", DK.sideOff ? "0" : "1");
  document.documentElement.classList.toggle("side-off", DK.sideOff);
  if ($("#d-sidebtn")) $("#d-sidebtn").setAttribute("aria-pressed", !DK.sideOff);
  // The info panel follows the sidebar; the grid's width changes with both (no resize event).
  setInspector(!DK.sideOff);
}

// ---------------------------------------------------- back and forward through the views
/** setView (2-main.js) records each view; going back or forward does not. */
function deskNavPush(v) {
  if (DK.navigating || !DK.started) return;
  if (DK.hist[DK.hi] === v) return;
  DK.hist = DK.hist.slice(0, DK.hi + 1);
  DK.hist.push(v);
  if (DK.hist.length > 100) DK.hist.shift();
  DK.hi = DK.hist.length - 1;
}
/** One step back (-1) or forward (+1); views of folders that are gone are skipped. */
function deskNav(step) {
  let i = DK.hi + step;
  const ok = (v) => !v.startsWith("folder:") || folderOf(v.slice(7));
  while (i >= 0 && i < DK.hist.length && !ok(DK.hist[i])) i += step;
  if (i < 0 || i >= DK.hist.length) return false;
  DK.hi = i;
  DK.navigating = true;
  try { setView(DK.hist[i]); } finally { DK.navigating = false; }
  return true;
}
// The mouse's side buttons (3 = back, 4 = forward): a layer (viewer, dialog) closes first.
document.addEventListener("mouseup", (e) => {
  if (!DESK() || !DK.started || (e.button !== 3 && e.button !== 4)) return;
  e.preventDefault();
  if (DK.menu) closeMenu();
  if (e.button === 3 && layers.length) dismissTop();
  else if (!layers.length) deskNav(e.button === 3 ? -1 : 1);
});
// WebView2 would otherwise go through the page's own history on these buttons.
for (const ev of ["mousedown", "auxclick"]) document.addEventListener(ev, (e) => { if (DESK() && (e.button === 3 || e.button === 4)) e.preventDefault(); });
// No browser menu (Back, Reload, Save as, Print, …) anywhere in the desktop app: it means nothing here. Our own menus
// have already cancelled the event by the time it reaches the document; text fields keep the system's menu (copy, paste).
document.addEventListener("contextmenu", (e) => {
  if (!DESK() || e.defaultPrevented) return;
  if (e.target instanceof Element && e.target.closest("input, textarea, [contenteditable]:not([contenteditable=false])")) return;
  e.preventDefault();
});

// ---------------------------------------------------- the filter popover
// Tags (all of them), folders (any, with their sub-folders), shapes (any), the
// least rating, file types (any); combined. Applied as they are picked; the
// query goes to the data source (`filters`: listing::Filters on the desktop,
// the same rules in memory on the phone). Remembered on this device.
function openFilterPop(anchor) {
  closeMenu();
  closeFilterPop();
  const p = document.createElement("div");
  p.className = "d-pop";
  p.id = "d-filterpop";
  p.setAttribute("role", "dialog");
  p.setAttribute("aria-label", t("필터"));
  p.innerHTML = filterPanelHtml();
  document.body.appendChild(p);
  const r = anchor.getBoundingClientRect();
  p.style.top = r.bottom + 8 + "px";
  p.style.left = Math.max(8, Math.min(innerWidth - p.offsetWidth - 8, r.left - 12)) + "px";
  DK.pop = p;
  bindFilterPanel(p);
  renderFilterPop();
  const first = p.querySelector("button:not(:disabled)");
  if (first) first.focus({ preventScroll: true });
  setTimeout(() => document.addEventListener("pointerdown", popOutside, true), 0);
}
/** The panel the popover (desktop) and the filter sheet (phone, 3-sheets.js) share: its markup and its fixed handlers. */
function filterPanelHtml() {
  return `<div class="fp-head"><b>${t("필터")}</b><span class="fp-n" id="fp-n"></span><button class="btn sm ghost st" id="fp-clear">${t("필터 지우기")}</button></div>
    <div class="fp-body" id="fp-body"><div id="fp-main"></div><div class="fp-sec fp-date" id="fp-date"></div><div class="fp-sec" id="fp-color"></div></div>
    <div class="fp-find">${ico("search")}<input id="fp-q" type="search" placeholder="${t("태그·폴더 찾기")}" aria-label="${t("태그·폴더 찾기")}" autocomplete="off" spellcheck="false"></div>
    <div class="fp-lists" id="fp-lists"></div>`;
}
function bindFilterPanel(p) {
  $("#fp-clear", p).onclick = () => setFilters(noFilters());
  $("#fp-q", p).addEventListener("input", () => renderFilterLists(p));
  $("#fp-q", p).addEventListener("keydown", (e) => { if (e.key === "Escape" && !composing(e) && e.target.value) { e.stopPropagation(); e.preventDefault(); e.target.value = ""; renderFilterLists(p); } });
}
function popOutside(e) { if (DK.pop && !DK.pop.contains(e.target) && !e.target.closest("#d-filter")) closeFilterPop(); }
function closeFilterPop() {
  if (!DK.pop) return;
  DK.pop.remove();
  DK.pop = null;
  document.removeEventListener("pointerdown", popOutside, true);
}
/** Change the filters: remembered, the list asked again, the popover drawn again. */
function setFilters(f) {
  S.filters = f;
  localStorage.setItem("filters", JSON.stringify(f));
  refresh();
  scrollTop0();
}
const toggled = (arr, v) => (arr.includes(v) ? arr.filter((x) => x !== v) : [...arr, v]);
/** Draw the panel again (`p`: the popover, or the phone's sheet). */
function renderFilterPop(p = DK.pop) {
  if (!p) return;
  const refocus = keepFocus(p);
  const f = S.filters, n = filterCount();
  $("#fp-n", p).textContent = t("{0}개 항목", LM.total.toLocaleString());
  $("#fp-clear", p).disabled = !n;
  const shapes = [["landscape", t("가로")], ["portrait", t("세로")], ["square", t("정사각형")], ["panorama", t("파노라마")]];
  const kinds = [["image", t("이미지")], ["video", t("동영상")], ["audio", t("오디오")], ["link", t("링크")]];
  const exts = (DS.counts().exts || []).filter(([e]) => e && e !== "url");
  const chip = (attr, v, label, on, count) => `<button class="chip sm st ${on ? "on" : ""}" ${attr}="${esc(v)}" aria-pressed="${on}">${esc(label)}${count !== undefined ? `<span class="n">${Number(count).toLocaleString()}</span>` : ""}</button>`;
  $("#fp-main", p).innerHTML = `
    <div class="fp-sec"><div class="fp-cap">${t("별점")}</div>
      <div class="fp-stars" role="group" aria-label="${t("별점")}">${[1, 2, 3, 4, 5].map((k) => `<button class="st ${f.min_star >= k ? "on" : ""}" data-min="${k}" aria-label="${esc(t("별 {0}개 이상", k))}" title="${esc(t("별 {0}개 이상", k))}">${ico("star")}</button>`).join("")}
        <span class="fp-hint">${f.min_star ? esc(t("별 {0}개 이상", f.min_star)) : t("모두")}</span></div></div>
    <div class="fp-sec"><div class="fp-cap">${t("종류")}</div><div class="chips wrap">${kinds.map(([k, l]) => chip("data-kind", k, l, f.kind === k)).join("")}</div></div>
    <div class="fp-sec"><div class="fp-cap">${t("모양")}</div><div class="chips wrap">${shapes.map(([k, l]) => chip("data-shape", k, l, f.shapes.includes(k))).join("")}</div></div>
    ${exts.length ? `<div class="fp-sec"><div class="fp-cap">${t("파일 형식")}</div><div class="chips wrap">${exts.map(([e, c]) => chip("data-ext", e, e.toUpperCase(), f.exts.includes(e), c)).join("")}</div></div>` : ""}`;
  p.querySelectorAll("[data-min]").forEach((b) => (b.onclick = () => setFilters({ ...S.filters, min_star: S.filters.min_star === +b.dataset.min ? 0 : +b.dataset.min })));
  p.querySelectorAll("[data-kind]").forEach((b) => (b.onclick = () => setFilters({ ...S.filters, kind: S.filters.kind === b.dataset.kind ? "" : b.dataset.kind })));
  p.querySelectorAll("[data-shape]").forEach((b) => (b.onclick = () => setFilters({ ...S.filters, shapes: toggled(S.filters.shapes, b.dataset.shape) })));
  p.querySelectorAll("[data-ext]").forEach((b) => (b.onclick = () => setFilters({ ...S.filters, exts: toggled(S.filters.exts, b.dataset.ext) })));
  renderFilterLists(p);
  syncDateSection(p); // the calendar (7h-datepick.js) is not drawn again: hover and a value being typed stay
  syncColorSection(p); // the colour picker (7g-colorpick.js) is not drawn again: a drag in it goes on
  refocus();
}
/** The chip that had the focus before the popover was drawn again gets it back (keyboard use). */
function keepFocus(p) {
  const a = document.activeElement;
  if (!a || !p.contains(a) || a.tagName === "INPUT") return () => {};
  const attr = ["data-min", "data-kind", "data-shape", "data-ext", "data-ftag", "data-ffolder", "data-day", "data-by", "data-nav", "data-ynav"].find((x) => a.hasAttribute(x));
  const id = a.id, val = attr ? a.getAttribute(attr) : null;
  return () => {
    const b = attr ? [...p.querySelectorAll(`[${attr}]`)].find((x) => x.getAttribute(attr) === val) : id ? p.querySelector("#" + id) : null;
    if (b && !b.disabled) b.focus({ preventScroll: true });
  };
}
/** Tags and folders: the chosen ones first, then the most used (or those matching the search). */
function renderFilterLists(p = DK.pop) {
  if (!p) return;
  const low = (s) => s.toLowerCase().normalize("NFC"); // as the search of items: a name may be stored with its letters apart
  const f = S.filters, q = low($("#fp-q", p).value.trim()).replace(/^#/, "");
  const cn = DS.counts();
  const LIMIT = 40;
  const tagAll = (cn.tags || []).filter(([tg]) => !f.tags.includes(tg) && (!q || low(tg).includes(q))).sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0], "ko"));
  const tagRows = [...f.tags.map((tg) => [tg, (cn.tags.find((x) => x[0] === tg) || [tg, 0])[1], true]), ...tagAll.slice(0, LIMIT).map(([tg, c]) => [tg, c, false])];
  const path = (fo) => { const names = [fo.name]; let x = fo; for (let i = 0; i < 8 && x.parent; i++) { x = folderOf(x.parent); if (!x) break; names.unshift(x.name); } return names.join(" / "); };
  const folders = DS.folders().filter((fo) => !isClosed(fo.id));
  const folAll = folders.filter((fo) => !f.folders.includes(fo.id) && (!q || low(path(fo)).includes(q))).sort((a, b) => (cn.folders[b.id] || 0) - (cn.folders[a.id] || 0) || a.name.localeCompare(b.name, "ko"));
  const folRows = [...f.folders.map((id) => [id, folderOf(id) ? path(folderOf(id)) : t("삭제된 폴더"), true]), ...folAll.slice(0, LIMIT).map((fo) => [fo.id, path(fo), false])];
  const more = (n) => (n > LIMIT ? `<span class="fp-more">${esc(t("{0}개 더 · 찾아서 고르세요", (n - LIMIT).toLocaleString()))}</span>` : "");
  $("#fp-lists", p).innerHTML = `
    <div class="fp-sec"><div class="fp-cap">${t("태그")}<small>${t("모두 있는 것")}</small></div>
      <div class="chips wrap">${tagRows.length ? tagRows.map(([tg, c, on]) => `<button class="chip sm st ${on ? "on" : ""}" data-ftag="${esc(tg)}" aria-pressed="${on}"><span class="ct">#${esc(tg)}</span><span class="n">${c.toLocaleString()}</span></button>`).join("") : `<span class="fp-none">${q ? t("맞는 태그가 없습니다") : t("아직 태그가 없습니다")}</span>`}${more(tagAll.length)}</div></div>
    <div class="fp-sec"><div class="fp-cap">${t("폴더")}<small>${t("어느 하나에 있는 것")}</small></div>
      <div class="chips wrap">${folRows.length ? folRows.map(([id, label, on]) => `<button class="chip sm st ${on ? "on" : ""}" data-ffolder="${esc(id)}" aria-pressed="${on}">${ico("folder")}<span class="ct">${esc(label)}</span></button>`).join("") : `<span class="fp-none">${q ? t("맞는 폴더가 없습니다") : t("폴더가 없습니다")}</span>`}${more(folAll.length)}</div></div>`;
  p.querySelectorAll("[data-ftag]").forEach((b) => (b.onclick = () => setFilters({ ...S.filters, tags: toggled(S.filters.tags, b.dataset.ftag) })));
  p.querySelectorAll("[data-ffolder]").forEach((b) => (b.onclick = () => setFilters({ ...S.filters, folders: toggled(S.filters.folders, b.dataset.ffolder) })));
}

// ---------------------------------------------------- keyboard
document.addEventListener("keydown", (e) => {
  if (!DESK()) return;
  if (!MAC && e.altKey && e.key === " ") { e.preventDefault(); closeMenu(); openWindowMenu(DK.sideOff ? 16 : 248, 40); return; }
  if (!DK.started) return;
  if (DK.pop && e.key === "Escape" && !composing(e)) { e.preventDefault(); closeFilterPop(); const b = $("#d-filter"); if (b) b.focus(); return; }
  if (e.altKey && !e.ctrlKey && (e.key === "ArrowLeft" || e.key === "ArrowRight")) {
    e.preventDefault();
    if (layers.length && e.key === "ArrowLeft") dismissTop(); else if (!layers.length) deskNav(e.key === "ArrowLeft" ? -1 : 1);
    return;
  }
  if (DK.menu) {
    if (e.key === "Escape") { e.preventDefault(); closeMenu(); }
    else if (e.key === "ArrowDown" || e.key === "ArrowUp" || ((e.key === "ArrowLeft" || e.key === "ArrowRight") && document.activeElement?.matches(".d-menu .chip"))) {
      e.preventDefault();
      const bs = [...DK.menu.querySelectorAll("button.mi:not(:disabled), button.chip")], i = bs.indexOf(document.activeElement);
      const n = bs[(i + (e.key === "ArrowDown" || e.key === "ArrowRight" ? 1 : -1) + bs.length) % bs.length]; if (n) n.focus();
    }
    return;
  }
  // The viewer and dialogs are layers: the viewer takes its own keys first (capture), Esc closes the top one.
  if (layers.length) { if (e.key === "Escape" && !composing(e)) { e.preventDefault(); dismissTop(); } return; }
  const typing = isTyping(e.target), ctrl = e.ctrlKey || e.metaKey, k = e.key;
  if (ctrl && k.toLowerCase() === "f") {
    e.preventDefault();
    if (document.documentElement.classList.contains("d-compact")) openDeskSearch();
    else { $("#q").focus(); $("#q").select(); }
    return;
  }
  if (ctrl && k.toLowerCase() === "i") { e.preventDefault(); toggleInspector(); return; }
  if (ctrl && k.toLowerCase() === "b" && !e.shiftKey) { e.preventDefault(); toggleSidebar(); return; }
  if (typing) return;
  // A text selection is the person's: let the browser copy it (a value in the
  // inspector — file line, path, id, error — is selectable, style.css §2).
  // Without this, Ctrl+C copies the selected pictures instead, and Ctrl+A or
  // Delete act on them while the text stays selected.
  const sel = window.getSelection();
  if (sel && !sel.isCollapsed && sel.toString() && (k === "Delete" || (ctrl && ["a", "c", "v"].includes(k.toLowerCase())))) return;
  if (ctrl && k.toLowerCase() === "a") { e.preventDefault(); selectAll(); }
  else if (ctrl && k.toLowerCase() === "c") { e.preventDefault(); copySelection(); }
  else if (ctrl && k.toLowerCase() === "v") { e.preventDefault(); deskPaste(); }
  else if (k === "Delete") { e.preventDefault(); trashSelection(); }
  else if (k === "Escape") { if (S.sel.size) { S.sel.clear(); updateSel(); } }
  else if ((k === " " || k === "Enter") && S.focus) { e.preventDefault(); openViewer(S.list.findIndex((i) => i.id === S.focus)); }
  else if (k === "F2" && S.sel.size === 1) { e.preventDefault(); if (!DK.inspector) toggleInspector(); setTimeout(() => { const n = $("#d-insp-panel #i-name"); if (n) { n.focus(); n.select(); } }, 30); }
  else if (k.startsWith("Arrow") || k === "Home" || k === "End" || k === "PageDown" || k === "PageUp") { e.preventDefault(); moveFocus(k, e.shiftKey, ctrl); }
});
/** Arrow keys over the masonry: left/right by list order, up/down to the nearest card in the column above/below. */
function moveFocus(key, extend, ctrl) {
  if (!S.list.length) return;
  let i = S.focus ? S.list.findIndex((x) => x.id === S.focus) : -1;
  if (i < 0) i = 0;
  else if (key === "ArrowRight") i = Math.min(S.list.length - 1, i + 1);
  else if (key === "ArrowLeft") i = Math.max(0, i - 1);
  else if (key === "Home") i = 0;
  else if (key === "End") i = S.list.length - 1;
  else {
    const p = pos[i], down = key === "ArrowDown" || key === "PageDown";
    const reach = key.startsWith("Page") ? (scroller().clientHeight - 80) : 1;
    const cx = p.x + p.w / 2, cy = down ? p.y + p.h + reach - 1 : p.y - reach;
    let best = -1, bd = Infinity;
    for (let j = 0; j < pos.length; j++) {
      const q = pos[j];
      if (j === i || (down ? q.y + q.h / 2 <= p.y + p.h / 2 : q.y + q.h / 2 >= p.y + p.h / 2)) continue;
      const dy = down ? Math.max(0, q.y - cy) : Math.max(0, cy - (q.y + q.h)), dx = Math.abs(q.x + q.w / 2 - cx);
      const d = dy * 3 + dx;
      if (d < bd) { bd = d; best = j; }
    }
    if (best >= 0) i = best;
  }
  const id = S.list[i].id;
  if (extend && S.anchor) {
    const a = S.list.findIndex((x) => x.id === S.anchor);
    S.sel = new Set(S.list.slice(Math.min(a, i), Math.max(a, i) + 1).map((x) => x.id));
  } else if (!ctrl) { S.sel = new Set([id]); S.anchor = id; }
  S.focus = id;
  scrollToItem(i);
  updateSel();
}
function scrollToItem(i) {
  const sc = scroller(), p = pos[i];
  if (!sc || !p || !gridEl) return;
  const top = gridEl.offsetTop + p.y, pad = 80;
  if (top < sc.scrollTop + pad) sc.scrollTop = top - pad;
  else if (top + p.h > sc.scrollTop + sc.clientHeight - 16) sc.scrollTop = top + p.h - sc.clientHeight + 16;
  renderVisible();
}
function selectAll() { S.sel = new Set(S.list.map((i) => i.id)); updateSel(); }
function copySelection() {
  if (!S.sel.size) return;
  copyItems([...S.sel]);
}
/** The selection changed: the toolbar's count, the inspector. */
function deskSelChanged() {
  renderDeskToolbar();
  renderInspector(false);
}

// ---------------------------------------------------- the inspector (a column of its own; open on the first start)
/** Show or hide the info panel (Ctrl+I, the window menu; the toolbar's one toggle drives both sidebars). */
function setInspector(on) {
  DK.inspector = !!on;
  localStorage.setItem("inspector", DK.inspector ? "1" : "0");
  glideGrid(); // 2-main.js: one layout at the new width, the cards travel to it
  document.documentElement.classList.toggle("insp-on", DK.inspector);
  renderDeskToolbar();
  renderInspector(false);
  layoutGrid(); // the board is narrower now: lay the cards out again in the new width
}
function toggleInspector() { setInspector(!DK.inspector); }
/** The strip over the inspector blurs what scrolls under it, only once the info is scrolled. */
function syncInspTop() {
  const p = $("#d-insp-panel"), top = $("#d-insp-top");
  if (p && top) top.classList.toggle("scrolled", p.scrollTop > 0);
}
/** `keep`: a library change — redraw only when what it shows changed and nobody is typing in it. */
function renderInspector(keep) {
  const p = $("#d-insp-panel");
  if (!p || !DK.inspector) return;
  const ids = [...S.sel];
  const it = ids.length === 1 ? entryOf(DS.follow(ids[0])) : null;
  const sig = it ? JSON.stringify(it) : ids.length > 1 ? "n" + ids.length : "v" + S.view + LM.total + JSON.stringify(DS.counts().all) + bannerState() + filterCount();
  if (keep && p.dataset.sig === sig) return;
  if (keep && p.contains(document.activeElement) && /INPUT|TEXTAREA/.test(document.activeElement.tagName)) return;
  p.dataset.sig = sig;
  if (it) {
    p.innerHTML = `<div class="d-insp-in">${infoHtml(it, true)}</div>`;
    bindInfo(p, it, () => {});
    return;
  }
  if (ids.length > 1) {
    const items = ids.map(entryOf).filter(Boolean);
    const size = items.reduce((a, x) => a + (x.size || 0), 0);
    p.innerHTML = `<div class="d-insp-in"><div class="d-stack">${items.slice(0, 4).map((x, i) => `<img data-k="${i}" alt="" draggable="false">`).join("")}</div>
      <div class="ih"><div class="t"><b class="title">${esc(t("{0}개 선택", ids.length))}</b><span class="file">${esc(fmtSize(size))}</span></div></div>
      <div class="stack">${S.view === "trash" ? `<button class="btn sm st" id="m-restore">${ico("restore")}${t("복원")}</button><button class="btn sm danger st" id="m-del">${ico("trash")}${t("영구 삭제")}</button>`
        : `<button class="btn sm st" id="m-tag">${ico("tag")}${t("태그 추가…")}</button><button class="btn sm st" id="m-folder">${ico("folderPlus")}${t("폴더에 추가…")}</button>${items.some((x) => !isLink(x)) ? `<button class="btn sm st" id="m-export">${ico("upload")}${t("내보내기…")}</button>` : ""}<button class="btn sm st" id="m-trash">${ico("trash")}${t("휴지통으로")}</button>`}</div></div>`;
    p.querySelectorAll("[data-k]").forEach((img) => { const x = items[+img.dataset.k]; const u = x && DS.thumb(x, "m" + x.id); if (u) img.src = u; else img.remove(); });
    const on = (s, fn) => { const b = $(s, p); if (b) b.onclick = fn; };
    on("#m-tag", () => openTagSheet(ids));
    on("#m-folder", () => addSelectionToFolders());
    on("#m-export", () => exportItems(ids));
    on("#m-trash", () => batch("trash", {}, t("휴지통으로 옮겼습니다")));
    on("#m-restore", () => batch("restore", {}, t("복원했습니다")));
    on("#m-del", () => trashSelection());
    return;
  }
  // Nothing selected: the view.
  const hidden = DS.hidden ? DS.hidden() : 0, broken = DS.broken ? DS.broken() : 0, nf = filterCount();
  p.innerHTML = `<div class="d-insp-in"><div class="ih"><div class="t"><b class="title">${esc(viewName())}</b><span class="file">${esc(t("{0}개 항목", LM.total.toLocaleString()))}${nf ? esc(" · " + t("필터 {0}개", nf)) : ""}</span></div></div>
    <div class="group">
      ${S.view.startsWith("folder:") ? `<button class="row st" id="v-fset"><span>${t("폴더")}</span><span class="v"><span>${esc(viewName())}</span>${ico("chev")}</span></button>` : ""}
      ${hidden ? `<div class="row"><span>${t("잠긴 폴더 안")}</span><span class="v">${hidden.toLocaleString()}</span></div>` : ""}
      ${broken ? `<div class="row"><span>${t("열 수 없는 기록")}</span><span class="v" style="color:var(--danger)">${broken.toLocaleString()}</span></div>` : ""}
      <div class="row"><span>${t("스크랩북")}</span><span class="v"><span>${esc(DS.name())}</span></span></div>
      ${(DS.info() || {}).dir ? `<div class="row wrap"><span>${t("폴더")}</span><span class="v"><span class="path" id="v-dir">${esc(DS.info().dir)}</span></span><button class="copybtn st" id="v-copy-dir" type="button" aria-label="${t("복사")}" title="${t("복사")}">${ico("copy")}</button></div>` : ""}
    </div>
    ${S.view !== "tags" && LM.total ? `<div class="stack"><button class="btn sm st" id="v-export">${ico("upload")}${t("이 목록 내보내기 ({0})…", LM.total.toLocaleString())}</button></div>` : ""}
    <p class="note-line">${t("항목을 고르면 여기에 정보가 보입니다")}</p></div>`;
  const ex = $("#v-export", p);
  if (ex) ex.onclick = () => exportList();
  const fs = $("#v-fset", p);
  if (fs) fs.onclick = (e) => { const r = e.currentTarget.getBoundingClientRect(); openFolderMenu(S.view.slice(7), r.left, r.bottom); };
  const cd = $("#v-copy-dir", p);
  if (cd) cd.onclick = () => copyText($("#v-dir", p).textContent, cd);
}

// ---------------------------------------------------- the viewer on the desktop
function deskViewerMenu(it, anchor, h) {
  const r = anchor.getBoundingClientRect();
  showMenu(r.right, r.bottom + 6, [
    [t("정보"), "info", () => openDeskInfo(it)],
    ...(h.original ? [[t("원본 열기"), "clip", h.original]] : []),
    ...(it.board ? [] : [ // a board is no file
      ...(!isLink(it) && openableItem(it) ? [[it.clip ? clipOutLabel(it, "open") : t("기본 앱으로 열기"), "openExternal", () => openExternalItem(it)]] : []),
      [it.clip ? clipOutLabel(it, "copy") : t("복사"), "copy", () => copyItems([it.id]), { key: "Ctrl+C" }],
      ...(isLink(it) ? [] : [[it.clip ? clipOutLabel(it, "export") : t("내보내기…"), "upload", () => exportItems([it.id])]]),
    ]),
    [it.deleted ? t("복원") : t("휴지통으로"), it.deleted ? "restore" : "trash", h.trash, { key: "Delete" }],
  ], { alignRight: true });
}
/** The info component as a dialog over the viewer. */
function openDeskInfo(it) {
  const sh = openSheet(`<div class="d-insp-in">${infoHtml(it, true)}</div>`, () => { if (S.viewerInfoClosed) S.viewerInfoClosed(); }, { cls: "wide d-infodlg", label: t("정보") });
  bindInfo(sh, it, () => closeAll());
}
/** Back from the viewer: the picture it showed last is the selection. */
function deskViewerClosed(it) {
  if (!it || !$("#d-side")) return;
  S.sel = new Set([it.id]); S.focus = S.anchor = it.id;
  const i = S.list.findIndex((x) => x.id === it.id);
  if (i >= 0) scrollToItem(i);
  updateSel();
}

/**
 * The viewer's controls hide like the board's bar: back / counter / more, previous / next, the clip's pill, the
 * source link, the player bar, a PDF's bar and the window buttons show at the opening and while the pointer is at an edge of the window
 * (or on one of them), and go BOARD_BAR_MS after it left. The keyboard's focus on one of them, or a menu or dialog over
 * the viewer (`covered()`), keeps them. `player()`: the bar of the video on screen or null; it also shows by itself for
 * a moment after what it does (4c-player.js). `chrome-off` on the viewer hides them (style.css).
 */
function deskViewerUi(v, { player, covered }) {
  const html = document.documentElement;
  let timer = 0, near = false, shown = true;
  const set = (on) => {
    if (on === shown) return;
    shown = on;
    v.classList.toggle("chrome-off", !on);
    if (player()) player().held(on);
  };
  const later = () => {
    clearTimeout(timer);
    timer = setTimeout(() => {
      if (near || covered() || document.querySelector(".viewer :focus-visible, .d-caption :focus-visible")) later(); else set(false);
    }, BOARD_BAR_MS);
  };
  const poke = () => { set(true); later(); };
  const away = () => { if (near) { near = false; later(); } };
  const edge = (x, y) => x < BOARD_BAR_ZONE || y < BOARD_BAR_ZONE || x >= innerWidth - BOARD_BAR_ZONE || y >= innerHeight - BOARD_BAR_ZONE;
  const point = (e) => {
    if (!edge(e.clientX, e.clientY) && !e.target.closest?.(".vtop, .v-orig, .v-src, .v-side, .vbar, .v-pdf, .v-pdf-find, .v-pdf-toc, .d-caption")) return away();
    near = true;
    poke();
  };
  // (a site's player takes the pointer's events with it: entering one is leaving the edge)
  const over = (e) => { if (e.target.tagName === "IFRAME") away(); };
  const focus = (e) => { if (e.target.matches?.(":focus-visible") && e.target.closest(".viewer, .d-caption")) poke(); };
  // After a mouse click the keys are the viewer's again; a button left focused would count as the keyboard's on the next key.
  v.addEventListener("click", (e) => { if (e.detail > 0) e.target.closest("button, a")?.blur(); });
  document.addEventListener("pointermove", point, true);
  document.addEventListener("pointerdown", point, true);
  document.addEventListener("pointerover", over, true);
  document.addEventListener("focusin", focus);
  html.addEventListener("pointerleave", away);
  later();
  return {
    shown: () => shown,
    /** Show them now; they go BOARD_BAR_MS later as usual (a PDF's find bar or contents opened). */
    poke,
    /** The pointer is at (x, y) over a PDF's frame (whose events stay in the frame; 4e-pdf.js `onPointer`). */
    pointAt(x, y) {
      if (!edge(x, y)) return away();
      near = true;
      poke();
    },
    destroy() {
      clearTimeout(timer);
      document.removeEventListener("pointermove", point, true);
      document.removeEventListener("pointerdown", point, true);
      document.removeEventListener("pointerover", over, true);
      document.removeEventListener("focusin", focus);
      html.removeEventListener("pointerleave", away);
    },
  };
}

// ---------------------------------------------------- settings (the shell's own and the library's)
// The main relay has said no `welcome` for 30 minutes (`relay_down_min` of the settings): a status line under the relay field and a fold-out "What can I do?". The text is in the app on
// purpose: the official service may be down together with the relay, and a help page on the web with it.
/** The public repository of the relay (the `relay/` folder as a repository of its own), where "make your own relay" starts. The one place the address is written. */
const RELAY_REPO_URL = "https://github.com/ninthcell/Gleanash-relay";
function relayDownHtml(set) {
  const code = (x) => esc(x).replace(/`([^`]+)`/g, "<code>$1</code>");
  // The address is a link that opens in the default browser (the window itself never follows links: `data-open-url`, bound in openDeskSettings).
  const repo = (x) => code(x).replace("@@REPO@@", `<a href="${esc(RELAY_REPO_URL)}" class="s-link" data-open-url="${esc(RELAY_REPO_URL)}">${esc(RELAY_REPO_URL.replace(/^https:\/\//, ""))}</a>`);
  const go = set.web_origin || t("웹 앱 주소");
  return `<div class="row wrap s-down" id="s-down" ${set.relay_down_min == null && !set.relay_cap && !deskRelayResting() ? "hidden" : ""}><span class="lbl">
      <span class="s-down-n" id="s-down-n" role="status"></span>
      <details class="s-how" id="s-how"><summary>${t("어떻게 하나요?")}</summary>
        <ol class="s-how-l">
          <li>${code(t("다른 PC에서 이미 릴레이를 바꿨다면, 그 PC의 동기화 설정에서 링크를 복사해 이 칸에 붙여 넣으세요"))}</li>
          <li>${code(t("공식 릴레이가 멈췄다면 개인 릴레이를 만들 수 있습니다(무료)"))}
            <ol>
              <li>${repo(t("릴레이 프로젝트({0})를 받아(내려받기 또는 `git clone`) 그 폴더에서 `npm install`, `npx wrangler login`을 실행합니다", "@@REPO@@"))}</li>
              <li>${code(t("`wrangler.toml`의 `ALLOWED_ORIGINS`에 {0}을(를) 넣습니다", go))}</li>
              <li>${code(t("`npx wrangler deploy`로 올립니다"))}</li>
              <li>${code(t("나온 `https://…workers.dev` 주소의 `https://`를 `wss://`로 바꿉니다"))}</li>
              <li>${code(t("그 주소를 위 릴레이 주소 칸에 넣고 저장합니다. 다른 기기는 연결되면 따라옵니다. 휴대폰은 이 화면의 QR을 스캔하세요"))}</li>
            </ol></li>
          <li>${code(t("잠깐 멈춘 것일 수 있습니다(공식 릴레이의 하루 한도 등). 기다리면 다시 이어지고, 데이터는 잃지 않습니다"))}</li>
        </ol></details></span></div>`;
}
/**
 * The relay QR and its link: `<web origin>/#r=<relay>&m=<tag>`, `r` always there,
 * made by the app from the library's key (`relay_link` of the settings). A phone that lost its relay scans the QR; another PC
 * pastes the link into its relay field.
 */
function relayQrHtml(set) {
  return `<div class="row wrap s-qr" id="s-qr-row" ${set.relay_link ? "" : "hidden"}><span class="lbl"><b>${t("릴레이 QR")}</b>
      <small class="s-qr-note">${t("연결이 끊긴 Gleanash Go에서 이 QR을 스캔하면 릴레이 주소를 받습니다")}</small>
      <span class="qr-wrap" id="s-qr">${set.relay_link ? HQR.svg(set.relay_link, 180) : ""}</span>
      <span class="pair-link" id="s-qr-link">${esc(set.relay_link || "")}</span>
      <span class="s-qr-act"><button class="btn st" type="button" id="s-copy-link">${ico("copy")}<span>${t("링크 복사")}</span></button>
      <small>${t("다른 PC의 릴레이 주소 칸에 이 링크를 붙여 넣으면 같은 릴레이로 옮깁니다")}</small></span></span></div>`;
}
function paintRelayQr(sh, set) {
  const row = $("#s-qr-row", sh);
  if (!row) return;
  row.hidden = !set.relay_link;
  $("#s-qr", sh).innerHTML = set.relay_link ? HQR.svg(set.relay_link, 180) : "";
  $("#s-qr-link", sh).textContent = set.relay_link || "";
}
/** The engine leaves the main relay alone for an hour: it said "another running copy holds this device id" more often than it rotates for. */
const deskRelayResting = () => !!((DS.sync && DS.sync()) || {}).relayResting;
function paintRelayDown(sh, set) {
  const row = $("#s-down", sh);
  if (!row) return;
  const min = set.relay_down_min, cap = set.relay_cap, rest = deskRelayResting();
  row.hidden = min == null && !cap && !rest;
  // The relay said why it turns this device away (room full, daily limit) or the engine rests it: their own words, no "What can I do?".
  const how = $("#s-how", sh);
  if (how) how.hidden = !!cap || (rest && min == null);
  if (cap) $("#s-down-n", sh).textContent = relayCapText(cap);
  else if (rest) $("#s-down-n", sh).textContent = t("다른 곳에서 이 기기로 연결되어 있어 잠시 이 릴레이를 쓰지 않습니다");
  else if (min != null) $("#s-down-n", sh).textContent = t("릴레이({0})에 {1}분째 연결할 수 없습니다", set.relay_down_host || set.relay || "", min);
}

/**
 * What the start screen's code field holds: a typed code, or a whole pairing link (`…#j=<code>&r=<relay>[&m=…]`, §3.9.5 of
 * docs): `{ code, relay }`, the relay "" for a code. This device has no library key yet, so `m` is not looked at
 * (the pairing key authenticates the session, §5.2 step 4).
 */
function deskJoinInput(raw) {
  const s = String(raw || "").trim();
  if (!/[#?&]j=/.test(s)) return { code: HNet.normalizeCode(s), relay: "" };
  const p = new URLSearchParams(s.slice(s.indexOf("#") + 1));
  const r = p.get("r");
  return { code: HNet.normalizeCode(p.get("j") || ""), relay: r ? HNet.relayFromQr(r) || "" : "" };
}
/** A relay address as the settings show it: no scheme, no trailing slash. */
const deskRelayHost = (r) => String(r || "").replace(/^[a-z]+:\/\//i, "").replace(/\/+$/, "");
/** The same relay under two spellings (what `relaymove::same_relay` does: scheme and host in lower case, no trailing slash). */
const deskSameRelay = (a, b) => HNet.relayQrForm(a || "") !== null && HNet.relayQrForm(a) === HNet.relayQrForm(b || "");
/**
 * "Erase Gleanash from this PC": what goes, what the person may add (the library folder, the
 * program), and what deleting the library folder costs. The backend does the work and ends the program after the answer.
 */
async function openEraseSheet() {
  let info;
  try { info = await DS.eraseInfo(); } catch (e) { return toast(e.message, "err"); }
  const hasLib = !!info.library_dir;
  const size = hasLib ? fmtSize(info.library_bytes || 0) + (info.library_bytes_complete === false ? "+" : "") : "";
  // Deleting the folder is only safe when another device holds everything: this PC is not the only archive and nothing is only here.
  // A library that is not open cannot say, so it counts as unknown.
  const risky = info.sole_archive !== false || (info.local_only || 0) > 0;
  const word = info.library_name || t("지우기");
  const sw = (id, label, sub) => `<label class="row d-switch"><span class="lbl">${esc(label)}<br><small>${esc(sub)}</small></span><input type="checkbox" id="${id}"></label>`;
  // The Mac: no "delete the program too" (the person moves the app to the Trash), no helper, and the
  // program does not end at once: the end screen says what is left to do.
  const mac = deskOnMac();
  const title = mac ? t("이 Mac에서 Gleanash 지우기") : t("이 PC에서 Gleanash 지우기");
  let erased = false; // the Mac's end screen is shown: nothing but [Quit] is left to do, so the sheet cannot be dismissed
  const sh = openSheet(`<div class="dialog"><span class="dlg-ic danger">${ico("alert")}</span><h3>${title}</h3>
    <p class="body-text">${esc(mac ? t("이 Mac에 남은 설정, 자동 열기 키(키체인), 로그인 항목, 창 데이터와 복호화된 임시 파일을 지웁니다. 다른 기기와 스크랩북은 그대로입니다.") : t("이 PC에 남은 설정, 자동 열기 키, 자동 시작 항목, 창 데이터와 복호화된 임시 파일을 지우고 Gleanash를 끝냅니다. 다른 기기와 스크랩북은 그대로입니다."))}</p>
    <div class="list">
      ${hasLib ? sw("er-lib", t("스크랩북 폴더도 지우기"), `${info.library_dir} · ${size}`) : ""}
      ${info.exe && !mac ? sw("er-exe", t("Gleanash 프로그램도 지우기"), info.exe) : ""}
    </div>
    <p class="gate-body" id="er-risk" hidden><b class="warn-text" id="er-risk-t"></b></p>
    <label class="row" id="er-confirm-row" hidden><span class="lbl">${esc(t("지우려면 «{0}»을(를) 입력하세요", word))}</span><input id="er-confirm" autocomplete="off" aria-label="${esc(t("지우려면 «{0}»을(를) 입력하세요", word))}"></label>
    <p class="wipe-hint">${esc(mac ? t("이 Mac은 다른 기기의 기기 목록에 그대로 남습니다. 목록에서 빼려면 다른 기기에서 이 Mac의 '연결 끊기'를 하세요. 백업과 내보내기로 만든 사본은 지우지 않습니다.") : t("이 PC는 다른 기기의 기기 목록에 그대로 남습니다. 목록에서 빼려면 다른 기기에서 이 PC의 '연결 끊기'를 하세요. 백업과 내보내기로 만든 사본은 지우지 않습니다."))}</p>
    <div class="err" id="er-err" role="alert"></div>
    <div class="actions"><button class="btn st" id="er-no">${t("취소")}</button><button class="btn danger strong st" id="er-yes">${ico("trash")}${mac ? t("지우기") : t("지우고 끝내기")}</button></div></div>`, null, { cls: "dlg ask", label: title, swallow: () => erased });
  sh.id = "erase-sheet";
  let busy = false;
  const lib = () => !!($("#er-lib", sh) && $("#er-lib", sh).checked);
  const sync = () => {
    const need = lib() && risky;
    const parts = [];
    if (need) {
      if (info.sole_archive === true) parts.push(t("이 PC가 이 스크랩북의 유일한 보관 기기입니다. 폴더를 지우면 원본을 되찾을 수 없습니다."));
      else if (info.sole_archive == null) parts.push(t("스크랩북이 열려 있지 않아 다른 기기에 사본이 있는지 알 수 없습니다. 폴더를 지우면 되찾을 수 없을 수 있습니다."));
      if ((info.local_only || 0) > 0) parts.push(t("다른 기기로 아직 넘어가지 않은 항목 {0}개도 함께 사라집니다.", info.local_only));
    }
    $("#er-risk", sh).hidden = !parts.length;
    $("#er-risk-t", sh).innerHTML = parts.map(esc).join("<br>");
    $("#er-confirm-row", sh).hidden = !need;
    $("#er-yes", sh).disabled = busy || (need && $("#er-confirm", sh).value.trim() !== word);
  };
  sh.addEventListener("input", sync);
  sh.addEventListener("change", sync);
  $("#er-no", sh).onclick = () => { if (!busy) closeTop(); };
  $("#er-yes", sh).onclick = async () => {
    busy = true;
    sync();
    $("#er-err", sh).textContent = t("지우는 중…");
    try {
      await DS.erase({ library: lib(), exe: !mac && !!($("#er-exe", sh) && $("#er-exe", sh).checked) });
      if (mac) { erased = true; return deskEraseDoneMac(sh); }
      $("#er-err", sh).textContent = t("지웠습니다. Gleanash를 끝냅니다.");
    } catch (e) { busy = false; $("#er-err", sh).textContent = e.message; sync(); }
  };
  sync();
}

/**
 * The Mac's end screen of "erase from this Mac": everything of the app is gone but the program, which cannot delete itself (it is
 * an app in the Applications folder). [Quit] ends the program; the backend then removes the last of its data (the app data
 * folder) and the window's website data.
 */
function deskEraseDoneMac(sh) {
  sh.innerHTML = `<div class="grab" aria-hidden="true"></div><div class="dialog"><span class="dlg-ic">${ico("check")}</span><h3>${t("지웠습니다")}</h3>
    <p class="body-text" id="er-done-t">${esc(t("Gleanash를 응용 프로그램 폴더에서 휴지통으로 옮기세요. 그러면 이 Mac에는 Gleanash가 남지 않습니다."))}</p>
    <div class="actions"><button class="btn primary strong st" id="er-quit">${t("끝내기")}</button></div></div>`;
  $("#er-quit", sh).onclick = () => DS.quit().catch(() => {});
  $("#er-quit", sh).focus();
}

/**
 * "Close library", confirmed over the settings. `auto`: the library opens automatically on this Windows account now,
 * so offer to stop that (off by default): on a shared account the next person would open it without the password.
 */
async function closeLibraryAsk(auto) {
  const forget = { value: false };
  const toggle = auto ? { label: deskOnMac() ? t("이 Mac 사용자에서 다음에 자동으로 열지 않기(다음에 열 때 비밀번호를 묻습니다)") : t("이 Windows 계정에서 다음에 자동으로 열지 않기(다음에 열 때 비밀번호를 묻습니다)"), state: forget } : null;
  if (!(await askConfirm({ title: t("스크랩북 닫기"), ok: t("스크랩북 닫기"), toggle }))) return;
  closeAll();
  try { await DS.closeLib(forget.value); } catch (e) { toast(e.message, "err"); }
}

async function openDeskSettings() {
  let set;
  try { set = await DS.settings(); } catch (e) { return toast(e.message, "err"); }
  DRAG_KEEP_DIR = set.drag_keep_supported ? (set.drag_keep_dir || "") : "";
  const theme = themeChoice();
  const sw = (id, on, label, sub = "") => `<label class="row d-switch"><span class="lbl">${esc(label)}${sub ? `<br><small>${esc(sub)}</small>` : ""}</span><input type="checkbox" id="${id}" ${on ? "checked" : ""}></label>`;
  let offUpd = null; // the update status' subscription, ended the same way
  let off = null; // the library events' subscription (the name arrives with one), ended when the settings closes
  let offEvents = () => {};
  const sh = openSheet(`<h3>${t("설정")}</h3>
    <div class="caption"><span id="s-libname">${esc(DS.name())}</span></div>
    <div class="temp-slot"></div>
    <div class="list">
      ${updateRowHtml()}
      <button class="nav st" id="s-rename">${ico("edit")}<span class="lbl">${t("스크랩북 이름 바꾸기")}</span></button>
      <button class="nav st" id="s-pass">${ico("key")}<span class="lbl">${t("스크랩북 비밀번호 바꾸기")}</span></button>
      ${DK.demo ? "" : `<button class="nav st" id="s-devices">${ico("devices")}<span class="lbl">${t("기기")}</span>${ico("chev")}</button>`}
      ${backupOn() ? `<button class="nav st" id="s-backup">${ico("backup")}<span class="lbl">${t("백업")}</span><span class="cnt">${esc(backupStatusShort())}</span>${ico("chev")}</button>` : ""}
      <button class="nav st" id="s-recent">${ico("history")}<span class="lbl">${t("최근 삭제")}</span>${ico("chev")}</button>
      ${xfImportFormats().length ? `<button class="nav st" id="s-import">${ico("download")}<span class="lbl">${t("스크랩북 가져오기…")}</span></button>` : ""}
      ${transferOn() ? `<button class="nav st" id="s-export">${ico("upload")}<span class="lbl">${t("스크랩북 내보내기…")}</span></button>` : ""}
      ${!DK.demo && newLibOn() ? `<button class="nav st" id="s-moveto">${ico("upload")}<span class="lbl">${t("새 스크랩북으로 옮기기…")}</span></button>` : ""}
      <button class="nav st" id="s-close">${ico("logout")}<span class="lbl">${t("스크랩북 닫기")}</span></button>
    </div>
    <div class="caption"><span>${t("화면")}</span></div>
    <div class="list">
      <div class="row"><span class="lbl">${t("화면 테마")}</span><span class="chips" role="group" aria-label="${t("화면 테마")}">${[["system", t("시스템")], ["light", t("밝게")], ["dark", t("어둡게")]].map(([k, l]) => `<button class="chip st ${theme === k ? "on" : ""}" data-theme="${k}" aria-pressed="${theme === k}">${l}</button>`).join("")}</span></div>
      <div class="row"><span class="lbl">${LANG === "en" ? "Language" : t("언어") + " · Language"}</span><span class="lang-wrap"><select id="s-lang" class="lang-pick">${Object.entries(LANGS).map(([c, n]) => `<option value="${c}" ${c === LANG ? "selected" : ""}>${n}</option>`).join("")}</select></span></div>
    </div>
    <div class="caption"><span>${t("이 컴퓨터")}</span></div>
    <div class="list">
      ${sw("s-autostart", set.autostart, deskOnMac() ? t("로그인할 때 시작") : t("Windows 시작 시 실행"))}
      ${sw("s-keep", set.keep_running, t("백그라운드에서 계속 실행"), deskOnMac() ? t("창을 닫아도 메뉴 막대에서 동기화를 계속합니다") : t("창을 닫아도 트레이에서 동기화를 계속합니다"))}
      ${sw("s-opencopy", set.open_copy !== false, t("열린 사본 찾기"), t("출판사에서 PDF를 받지 못하면 논문의 DOI를 OpenAlex에 보냅니다. OpenAlex에서 열린 사본(arXiv·기관 보관처)을 찾고, 있으면 그 PDF를 받습니다. 끄면 보내지 않습니다."))}
      ${set.dpapi ? sw("s-remember", set.remember_key, rememberLabel()) : ""}
      ${set.drag_keep_supported ? sw("s-dragkeep-on", !!set.drag_keep_dir, t("끌어낸 파일 보관"), t("다른 프로그램(After Effects 등)에 끌어 놓은 파일을 이 폴더에 남겨 지우지 않습니다. 남긴 파일은 암호화되지 않은 사본입니다")) + `<div class="row" id="s-dragkeep-cur"><span class="lbl">${t("보관 폴더")}<br><small id="s-dragkeep-path"></small></span><button class="btn sm st" id="s-dragkeep-pick">${t("폴더 바꾸기")}</button></div>` : ""}
      <button class="nav danger st" id="s-erase">${ico("trash")}<span class="lbl">${deskOnMac() ? t("이 Mac에서 Gleanash 지우기…") : t("이 PC에서 Gleanash 지우기…")}</span></button>
    </div>
    ${deskUpdateGroupHtml()}
    <div class="caption" ${DK.demo ? "hidden" : ""}><span>${t("동기화 설정")}</span></div>
    <div class="group d-fields" ${DK.demo ? "hidden" : ""}>
      <label class="row"><span>${t("릴레이 주소")}</span><input id="s-relay" value="${esc(set.relay || "")}" placeholder="wss://"></label>
      ${relayDownHtml(set)}
      ${relayQrHtml(set)}
      <label class="row"><span>${t("웹 앱 주소")}</span><input id="s-web" value="${esc(set.web_origin || "")}" placeholder="https://"></label>
      ${sw("s-direct", set.direct, t("직접 연결 사용"))}
      ${sw("s-pairbuild", set.pair_build_relay !== false, t("코드만 입력하는 기기도 연결"), t("이 스크랩북이 다른 릴레이를 쓰면, 기기 추가 코드를 공식 릴레이({0})에도 10분 동안 올려 둡니다. 끄면 공식 릴레이는 이 스크랩북의 연결 방을 보지 못하고, 코드만 입력하는 기기는 연결하지 못합니다. QR과 링크는 어느 쪽이든 됩니다", deskRelayHost(set.build_relay)))}
      <div class="row" id="s-move" hidden><span class="lbl"><span id="s-move-n"></span><br><small id="s-move-left"></small></span></div>
    </div>
    <div class="err" id="s-err"></div>
    <div class="actions"><button class="btn st" id="s-quit">${t("끝내기")}</button><button class="btn primary st" id="s-save" ${DK.demo ? "hidden" : ""}>${t("동기화 설정 저장")}</button></div>
    <p class="build-id" id="s-build" style="padding:10px 4px 0">${deskVersionLine()} · ${buildInfoHtml()}<br>${legalLinksHtml()}</p>${feedbackHtml()}`, () => { offEvents(); if (offUpd) offUpd(); }, { cls: "wide", label: t("설정"), onTop: () => paint() }); // onTop: back from a sub-screen the settings draws what it changed
  sh.id = "settings";
  const on = (s, fn) => { const b = $(s, sh); if (b) b.onclick = fn; };
  // Every sub-screen opens over the settings; when it closes the settings is the top again and
  // draws what it showed of it (the library's name, the backup's state). Closing the library and starting an import or
  // an export close every layer (the screen changes, or the work has its own progress dialog at depth 1).
  const paint = () => {
    const n = $("#s-libname", sh), b = $("#s-backup .cnt", sh);
    if (n) n.textContent = DS.name();
    if (b) b.textContent = backupStatusShort();
    paintTempNotices();
  };
  paintTempNotices();
  // While the library moves to another relay: "devices on the new relay n/m", and who is left.
  const paintMove = (m) => {
    const row = $("#s-move", sh);
    if (!row) return;
    row.hidden = !m;
    if (!m) return;
    $("#s-move-n", sh).textContent = t("새 릴레이로 옮긴 기기 {0}/{1}", m.moved, m.total);
    $("#s-move-left", sh).textContent = (m.left || []).join(", ");
  };
  paintMove(set.relay_move);
  paintRelayDown(sh, set);
  bindLegalLinks(sh);
  sh.querySelectorAll("[data-open-url]").forEach((a) => (a.onclick = (e) => {
    e.preventDefault();
    DS.openUrl(a.dataset.openUrl).catch(() => toast(a.dataset.openUrl));
  }));
  $("#s-copy-link", sh).onclick = async () => {
    const link = $("#s-qr-link", sh).textContent;
    if (!link) return;
    try { await navigator.clipboard.writeText(link); toast(t("복사했습니다")); } catch (_) { toast(link); }
  };
  // The "also on the official relay" switch matters only for a library that is not on the build's relay.
  const paintPair = (x) => { const row = $("#s-pairbuild", sh); if (row) row.closest(".row").hidden = !x.build_relay || deskSameRelay(x.relay, x.build_relay); };
  paintPair(set);
  let moveAt = 0, capCode = set.relay_cap ? set.relay_cap.code : 0, lastSet = set, wasResting = deskRelayResting();
  const refreshMove = () => {
    // The status events come often: ask again at most every 3 seconds.
    if (Date.now() - moveAt < 3000 || !$("#s-move", sh)) return;
    moveAt = Date.now();
    DS.settings().then((x) => { lastSet = x; capCode = x.relay_cap ? x.relay_cap.code : 0; paintMove(x.relay_move); paintRelayDown(sh, x); }).catch(() => {});
  };
  // The outage shows (and goes) with no status event of its own: look again now and then (U9).
  const downTimer = setInterval(() => { moveAt = 0; refreshMove(); }, 15000);
  offEvents = () => { clearInterval(downTimer); if (off) off(); };
  off = DS.on((ev) => { if (ev.t === "library") paint(); else if (ev.t === "sync") { if ((((DS.sync() || {}).relayCap || {}).code || 0) !== capCode) moveAt = 0; if (deskRelayResting() !== wasResting) { wasResting = !wasResting; paintRelayDown(sh, lastSet); } refreshMove(); } });
  bindUpdateRow(sh);
  if ($("#s-upd", sh)) offUpd = deskUpdateBindGroup(sh);
  on("#s-rename", () => renameLibraryAsk(() => { renderSidebar(); paint(); }));
  on("#s-pass", () => openChangePassword());
  on("#s-devices", () => openDevices());
  on("#s-import", () => openImport());
  on("#s-export", () => openExport());
  on("#s-backup", () => openBackup());
  on("#s-moveto", () => openMoveToNew());
  on("#s-recent", () => openRecentlyDeleted());
  on("#s-erase", () => openEraseSheet());
  on("#s-close", () => closeLibraryAsk(!DK.demo && !!($("#s-remember", sh) || {}).checked));
  on("#s-quit", () => DS.quit().catch(() => {}));
  sh.querySelectorAll("[data-theme]").forEach((b) => (b.onclick = () => {
    setTheme(b.dataset.theme);
    sh.querySelectorAll("[data-theme]").forEach((x) => { x.classList.toggle("on", x === b); x.setAttribute("aria-pressed", x === b); });
  }));
  $("#s-lang", sh).onchange = (e) => deskSetLang(e.target.value);
  const flag = (id, key) => { const x = $(id, sh); if (x) x.onchange = () => DS.setSettings({ [key]: x.checked }).catch((e) => { x.checked = !x.checked; toast(e.message, "err"); }); };
  flag("#s-autostart", "autostart");
  flag("#s-keep", "keep_running");
  flag("#s-opencopy", "open_copy");
  flag("#s-remember", "remember_key");
  flag("#s-direct", "direct");
  flag("#s-pairbuild", "pair_build_relay");
  // "끌어낸 파일 보관": the keep folder (`drag_keep_dir`; Windows only: `drag_keep_supported`).
  if (set.drag_keep_supported) {
    const keepOn = $("#s-dragkeep-on", sh), keepCur = $("#s-dragkeep-cur", sh), keepPath = $("#s-dragkeep-path", sh);
    const paintKeep = () => {
      keepOn.checked = !!DRAG_KEEP_DIR;
      keepCur.hidden = !DRAG_KEEP_DIR;
      keepPath.textContent = DRAG_KEEP_DIR;
    };
    const keepSave = async (dir) => {
      try {
        const r = await DS.setSettings({ drag_keep_dir: dir });
        DRAG_KEEP_DIR = (r && r.drag_keep_dir) || "";
      } catch (e) { toast(e.message, "err"); }
      paintKeep();
    };
    const pickKeep = async () => {
      try { return await DS.pickFolder(t("끌어낸 파일 보관 폴더")); } catch (e) { toast(e.message, "err"); return ""; }
    };
    keepOn.onchange = async () => {
      if (!keepOn.checked) return keepSave(null);
      const dir = set.drag_keep_default || (await pickKeep());
      if (dir) await keepSave(dir); else paintKeep();
    };
    on("#s-dragkeep-pick", async () => {
      const dir = await pickKeep();
      if (dir) await keepSave(dir);
    });
    paintKeep();
  }
  on("#s-save", async () => {
    const err = $("#s-err", sh), btn = $("#s-save", sh);
    err.textContent = "";
    // A changed relay address is checked first (up to 10 s): a failed check refuses the save, with the reason (`relay_check`).
    btn.disabled = true;
    try {
      const r = await DS.setSettings({ relay: $("#s-relay", sh).value.trim(), web_origin: $("#s-web", sh).value.trim() });
      $("#s-relay", sh).value = r.relay || "";
      paintMove(r.relay_move);
      paintRelayDown(sh, r);
      paintRelayQr(sh, r);
      paintPair(r);
      toast(t("저장했습니다"), "ok");
    } catch (e) { err.textContent = e.message; } finally { btn.disabled = false; }
  });
}

// ---------------------------------------------------- the IME's composition, marked
// WebView2 draws nothing under the syllable the Microsoft Korean IME is still
// composing (see results/ime/). The
// page marks it itself: on every compositionupdate the composing range of the
// focused field (the `data.length` characters before the caret) is measured in
// a mirror of the field and an accent underline is laid under it.
const IMEMARK = { el: null, bar: null, on: false };
function imeMark(e) {
  const f = e.target;
  if (!DESK() || !f || !/^(INPUT|TEXTAREA)$/.test(f.tagName) || f.type === "password") return;
  const data = e.data || "";
  IMEMARK.on = e.type !== "compositionend" && !!data;
  if (!IMEMARK.on) return imeUnmark();
  // compositionupdate comes before the field holds the new text: measure once it does.
  requestAnimationFrame(() => { if (IMEMARK.on && document.activeElement === f) imeMeasure(f, data); });
}
function imeMeasure(f, data) {
  const end = f.selectionEnd ?? f.value.length, start = Math.max(0, end - data.length);
  const cs = getComputedStyle(f), r = f.getBoundingClientRect();
  if (!IMEMARK.el) {
    IMEMARK.el = document.createElement("div");
    IMEMARK.el.setAttribute("aria-hidden", "true");
    IMEMARK.el.style.cssText = "position:fixed;visibility:hidden;left:0;top:0;overflow:hidden;pointer-events:none";
    IMEMARK.bar = document.createElement("div");
    IMEMARK.bar.className = "ime-mark";
    document.body.append(IMEMARK.el, IMEMARK.bar);
  }
  const m = IMEMARK.el;
  for (const k of ["fontFamily", "fontSize", "fontWeight", "letterSpacing", "lineHeight", "paddingLeft", "paddingRight", "paddingTop", "paddingBottom", "borderLeftWidth", "borderRightWidth", "borderTopWidth", "borderBottomWidth", "boxSizing", "textIndent", "wordBreak", "tabSize"]) m.style[k] = cs[k];
  m.style.whiteSpace = f.tagName === "TEXTAREA" ? "pre-wrap" : "pre";
  m.style.overflowWrap = f.tagName === "TEXTAREA" ? "break-word" : "normal";
  m.style.width = r.width + "px";
  m.style.borderStyle = "solid";
  m.textContent = f.value.slice(0, start);
  const span = document.createElement("span");
  span.textContent = f.value.slice(start, end) || data;
  m.appendChild(span);
  const mr = m.getBoundingClientRect();
  // The span's lines (a syllable may wrap in a textarea: the last line is the one being typed).
  const rects = [...span.getClientRects()];
  const s = rects[rects.length - 1];
  if (!s) return imeUnmark();
  const x = r.left + (s.left - mr.left) - f.scrollLeft, y = r.top + (s.bottom - mr.top) - f.scrollTop - 1;
  const inside = x >= r.left - 1 && x <= r.right && y >= r.top && y <= r.bottom + 2;
  IMEMARK.bar.style.cssText = inside ? `left:${x}px;top:${y}px;width:${Math.max(4, s.width)}px` : "display:none";
}
function imeUnmark() { if (IMEMARK.bar) IMEMARK.bar.style.cssText = "display:none"; }
for (const ev of ["compositionstart", "compositionupdate", "compositionend"]) document.addEventListener(ev, imeMark, true);
document.addEventListener("focusout", imeUnmark, true);
document.addEventListener("scroll", imeUnmark, true);

/** Tests and measurements drive the desktop window through this (CDP only; desktop-tauri/tools/e2e.mjs). */
window.HMUI = {
  get S() { return S; }, LM, DK, get nodes() { return nodes; }, get pos() { return pos; },
  select: (ids) => { S.sel = new Set(ids); S.focus = S.anchor = ids[ids.length - 1] || null; updateSel(); },
  openViewer: (id) => openViewer(S.list.findIndex((i) => i.id === id)),
  toggleInspector, setView, refresh, toggleSidebar, deskNav, setFilters, openFilterPop: () => openFilterPop($("#d-filter")), closeFilterPop,
  openWindowMenu, exportList, get pool() { return pool; },
  /** Measurements: the card pool's size (0 = no re-use). */
  setPoolMax: (n) => { POOL_MAX = n; dropNodes(); layoutGrid(); },
};
