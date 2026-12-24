// ------------------------------------------------------------------ mood boards: putting pictures on them
// The ways in: a new board (empty, or of the entries selected in the grid), "보드에 추가…" for a selection, the board
// screen's library drawer (a tap, or a drag onto the board), and files from outside (dropped, pasted, picked), which
// first become ordinary items in the board's own folders and then elements.
// On the board on screen every one of them is one `boardChange` (8a-board-edit.js): undone and written like any edit.
// Two limits are said here before the core refuses: an item behind a lock goes only on a board behind it,
// and a board takes 500 elements, removed ones counted.

const BDADD_WIDTH = 3000;     // units: the width of a picture put on an empty board (as the core's new board)
const BDADD_GAP = 100;        // units between two
const BDADD_PAGE = 60;        // items of the drawer asked at a time

// ---------------------------------------------------------------- what a board takes
/** May the board entry hold the item: is it behind every lock the item is behind? */
function boardAddMayHold(board, it) {
  const have = lockIdsOf((board && board.folders) || []);
  return [...lockIdsOf(it.folders || [])].every((l) => have.has(l));
}
const boardAddLockedText = () => t("잠긴 폴더의 그림은 그 폴더 안의 보드에만 넣을 수 있습니다");
const boardAddFullText = () => t("보드에 넣을 수 있는 수를 넘었습니다({0})", BOARD_ELEMENTS_MAX);
/** Why `n` more do not fit on the board whose content is `c` (board_get), or "". `more`: new elements not written yet. */
function boardAddNoRoom(c, n, more = 0) {
  if (c.used + more + n <= BOARD_ELEMENTS_MAX) return "";
  // Room by what is seen, none by the count: removed elements still take their place.
  return Object.keys(c.elements).length + more + n <= BOARD_ELEMENTS_MAX ? t("보드에서 뺀 것도 수에 들어가 더 넣을 수 없습니다({0}). 새 보드에 넣어 주세요", BOARD_ELEMENTS_MAX) : boardAddFullText();
}
/** What to say of a refused board command (the core's names on the web, the dispatcher's codes on the desktop). */
function boardAddErrorText(e) {
  const code = (e && e.code) || "";
  if (code === "BoardLocked" || code === "board_locked") return boardAddLockedText();
  if (code === "BoardTooBig" || (code === "board_full" && /KiB/.test(e.message))) return t("보드가 너무 커서 더 넣을 수 없습니다");
  if (code === "BoardFull" || code === "board_full") return boardAddFullText();
  return (e && e.message) || String(e);
}
/** The entry as it is now (also one no list holds), or null. */
const boardAddEntry = async (id) => (await DS.item(DS.follow(id))) || DS.get(DS.follow(id)) || null;
/** The entries of `ids` that can go on a board (a board holds no boards). */
const boardAddable = (ids) => ids.map(entryOf).filter((x) => x && !x.board);

// ---------------------------------------------------------------- the new elements
function boardAddId() {
  const A = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_-";
  return [...crypto.getRandomValues(new Uint8Array(12))].map((x) => A[x & 63]).join("");
}
/** Height ÷ width × 10,000, as the core reckons it. */
const boardAddAspect = (it) => (it.width && it.height ? boardClamp(Math.round((it.height * 10000) / it.width), 1, 10000000) : 10000);
/** The width a new picture takes: the middle one of the pictures already there. */
function boardAddWidth(elements) {
  const w = elements.filter((e) => e.t === "img").map((e) => e.w).sort((a, b) => a - b);
  return w.length ? w[w.length >> 1] : BDADD_WIDTH;
}
/** `items` in rows of `cols`, each `w` units wide: {cells: [{it, x, y, ar}], width, height} from the block's top left. */
function boardAddRows(items, w, cols) {
  const cells = [];
  let x = 0, y = 0, row = 0, width = 0;
  items.forEach((it, i) => {
    if (i && i % cols === 0) { y += row + BDADD_GAP; x = 0; row = 0; }
    const ar = boardAddAspect(it);
    cells.push({ it, x, y, ar });
    row = Math.max(row, Math.round((w * ar) / 10000));
    width = Math.max(width, x + w);
    x += w + BDADD_GAP;
  });
  return { cells, width, height: y + row };
}
/** The cells as elements with the block's top left at (x0, y0), each a layer above the last, from the layer `top`. */
function boardAddElements(cells, w, x0, y0, top) {
  let z = top;
  return new Map(cells.map(({ it, x, y, ar }) => [boardAddId(), { t: "img", src: it.id, x: boardCoord(x0 + x), y: boardCoord(y0 + y), w, ar, z: (z = z ? boardZAbove(z) : "a0") }]));
}
const boardAddTop = (elements) => elements.reduce((m, e) => ((e.z || "") > m ? e.z : m), "");

/** Put the entries on a board that is not on screen, below what is on it (one commit). Throws what to say. */
async function boardAppend(id, items) {
  await boardWrites;
  const c = await DS.boardGet(id);
  const why = boardAddNoRoom(c, items.length);
  if (why) throw new Error(why);
  const els = Object.values(c.elements), w = boardAddWidth(els), [bx, by, bw, bh] = c.board.bbox;
  // As wide as the board is, or near a square where it is narrow.
  const cols = Math.max(Math.ceil(Math.sqrt(items.length)), Math.min(items.length, Math.floor((bw + BDADD_GAP) / (w + BDADD_GAP))));
  const { cells } = boardAddRows(items, w, cols);
  await DS.boardEdit(id, Object.fromEntries(boardAddElements(cells, w, bx, c.board.n ? by + bh + BDADD_GAP : 0, boardAddTop(els))), []);
}

// ---------------------------------------------------------------- on the board on screen
/** A locked canvas (8e-board-text.js) takes nothing new: said, and true. */
function boardAddShut(b) {
  if (BOARD !== b || !b.locked) return false;
  toast(t("캔버스를 잠근 동안에는 넣을 수 없습니다"));
  return true;
}
/** Is the board (with its drawer) what the keys, a drop and a paste are for? */
function boardFront(b) {
  const topLayer = layers.length ? layers[layers.length - 1] : null, top = topLayer ? topLayer.el : null;
  return BOARD === b && (top === b.root || (!!b.drawer && top === b.drawer.el) || (!!b.crop && topLayer === b.crop.layer));
}
/** Why `n` more do not fit, counting what is not written yet. */
async function boardAddRoom(b, n) {
  await boardWrites;
  const c = await DS.boardGet(b.id);
  const more = [...b.pending].filter(([eid, e]) => e && !c.elements[eid]).length;
  return boardAddNoRoom(c, n, more);
}
/** The middle of what is seen of the board (beside or above the drawer), world px. */
function boardAddCentre(b) {
  let w = b.vw, h = b.vh;
  const d = b.drawer && b.drawer.el.getBoundingClientRect();
  if (d && d.width) { if (d.width >= b.vw - 1) h = d.top; else w = d.left; }
  return boardWorld(b, { x: w / 2, y: h / 2 });
}
/**
 * Put the library entries `items` on the open board, the block centred on the world point `at` (null: the middle of
 * what is seen). One undo step; the new elements are selected. One after the other (the limit is counted each time).
 */
function boardAdd(b, items, at) {
  return (b.adding = (b.adding || Promise.resolve()).then(() => boardAddNow(b, items, at)).catch((e) => toast(boardAddErrorText(e), "err", 5000)));
}
async function boardAddNow(b, items, at) {
  if (boardAddShut(b)) return;
  const board = await boardAddEntry(b.id);
  if (!board) return;
  const may = items.filter((it) => it && !it.board && boardAddMayHold(board, it));
  if (may.length < items.length) toast(boardAddLockedText(), "err", 5000);
  if (!may.length) return;
  if (BOARD !== b) return boardAppend(board.id, may); // closed meanwhile (an upload that took a while)
  const why = await boardAddRoom(b, may.length);
  if (why) return toast(why, "err", 5000);
  if (BOARD !== b) return boardAppend(board.id, may);
  boardTextDone(b); // a text being typed is finished first
  const els = b.els.map((el) => el.e), w = boardAddWidth(els), empty = !els.length;
  const { cells, width, height } = boardAddRows(may, w, Math.ceil(Math.sqrt(may.length)));
  const p = at || boardAddCentre(b);
  let x0 = Math.round(p.x * BOARD_UNIT - width / 2), y0 = Math.round(p.y * BOARD_UNIT - Math.min(height, width * 2) / 2);
  // Not exactly over one put there before (taps in the drawer): a step aside.
  while (!at && els.some((e) => (e.x || 0) === boardCoord(x0) && (e.y || 0) === boardCoord(y0))) { x0 += 2 * BDADD_GAP; y0 += 2 * BDADD_GAP; }
  const add = boardAddElements(cells, w, x0, y0, boardAddTop(els));
  for (const it of may) b.items.set(it.id, it);
  boardChange(b, add);
  boardSelect(b, [...add.keys()]);
  if (empty && !b.drawer && may.length > 1) boardFit(b, null);
  else { boardVisible(b); boardLod(b); }
}

// ---------------------------------------------------------------- files from outside
/** The board's folders, the most locked first: a new file goes into them (a desktop upload takes the first). */
const boardAddFolders = (board) => (board.folders || []).filter((f) => folderOf(f)).sort((a, b) => lockIdsOf([b]).size - lockIdsOf([a]).size);
/** A line over the board while files are being stored (only when it takes a moment). */
function boardAddBusy(b) {
  const el = document.createElement("div");
  el.className = "bd-busy pill photo";
  el.setAttribute("role", "status");
  const timer = setTimeout(() => b.root.appendChild(el), 300);
  return { say: (text) => { el.textContent = text; }, done: () => { clearTimeout(timer); el.remove(); } };
}
/**
 * Add something to the library for the board and put it on it. `n`: how many come (at least), so that a full board
 * adds nothing; `add(folders, busy)`: stores them in the board's folders, resolves to their entry ids.
 */
async function boardImport(b, n, add, at) {
  if (boardAddShut(b)) return; // before anything goes into the library
  const busy = boardAddBusy(b);
  try {
    const board = await boardAddEntry(b.id);
    if (!board) return;
    if ((board.folders || []).some((f) => isClosed(f))) return toast(t("잠긴 폴더를 먼저 열어 주세요"));
    const why = await boardAddRoom(b, n);
    if (why) return toast(why, "err", 5000);
    const ids = await add(boardAddFolders(board), busy);
    const items = [];
    for (const id of ids) { const it = await boardAddEntry(id); if (it) items.push(it); }
    if (!items.length) return;
    if (BOARD === b) await boardAdd(b, items, at);
    else await boardAppend(board.id, items);
  } catch (e) { toast(boardAddErrorText(e), "err", 5000); } finally { busy.done(); }
}
/** Web: what was dropped, pasted or picked (`snap`: 5b-clipboard.js), added as in the library, without its sheets. */
async function boardAddSnapshot(b, snap, at) {
  if (boardAddShut(b) || publicAddRefused()) return;
  const { files, urls } = await pastedContent(snap, () => {
    const busy = boardAddBusy(b);
    busy.say(t("그림 받는 중…"));
    return busy.done;
  });
  const n = files.length || urls.length;
  if (!n) return toast(t("클립보드에 붙여넣을 그림, 파일, 웹 주소가 없습니다"));
  const why = await boardAddRoom(b, n); // (before asking about space and the like)
  if (why) return toast(why, "err", 5000);
  if (!(await confirmTemporaryAdd()) || (files.length && !(await confirmSpaceForAdd(files)))) return;
  await boardImport(b, n, async (folders, busy) => {
    const ids = [];
    let failed = 0, lastErr = null;
    for (let i = 0; i < n; i++) {
      busy.say(t("암호화해서 저장하는 중… {0}/{1} {2}", i + 1, n, ""));
      try { ids.push(files.length ? await DS.addFile(files[i], { folders, tags: [] }) : await DS.addAddress(urls[i], { folders, tags: [] })); }
      catch (e) { failed++; lastErr = e; }
    }
    await DS.reload();
    if (failed) toast(t("{0}개는 올리지 못했습니다", failed) + (lastErr ? ": " + lastErr.message : ""), "err", 5000);
    else if (!files.length && !NATIVE()) toast(t("지금은 주소만 저장했습니다. 그림은 나중에 받아 옵니다"));
    return ids;
  }, at);
}
/** Desktop: the shell stores the files (or the clipboard) and says which entries they are. */
function boardAddByShell(b, n, call, at) {
  return boardImport(b, n, async (folders) => {
    const r = await call(folders[0] || "");
    if (r.message) toast(r.message, "ok");
    if (r.ids.length && folders.length > 1) await DS.edit(r.ids, { add_folders: folders.slice(1) });
    return r.ids;
  }, at);
}
const boardAddPaths = (b, paths, at) => boardAddByShell(b, paths.length, (folder) => DS.uploadAdded(paths, folder), at);
const boardDeskPaste = (b, at) => boardAddByShell(b, 1, (folder) => DS.pasteAdded(folder).catch((e) => {
  throw e.code === "empty" ? new Error(t("클립보드에 붙여넣을 그림, 파일, 웹 주소가 없습니다")) : e;
}), at);
async function boardDeskFiles(b) {
  if (boardAddShut(b)) return;
  const paths = await DS.pickFiles(t("추가할 파일"));
  if (paths.length) await boardAddPaths(b, paths, null);
}
/** Where a drop or a paste at the screen point `p` goes (null: the middle). */
const boardAddAt = (b, p) => (p && p.x >= 0 && p.y >= 0 && p.x <= b.vw && p.y <= b.vh ? boardWorld(b, p) : null);

function boardDropHint(b, on) {
  const h = $(".bd-drophint", b.root);
  if (h) h.hidden = !on;
}
/** The desktop shell's drag and drop while a board is open (7-desktop.js onShellEvent). */
function boardShellDrag(ev) {
  const b = BOARD, front = boardFront(b);
  if (ev.kind === "drag") {
    const ours = (ev.paths || []).length > 0 && ev.paths.every((p) => isOwnDragPath(p));
    return boardDropHint(b, !!ev.on && !ours && front);
  }
  boardDropHint(b, false);
  const dpr = window.devicePixelRatio || 1; // (the shell says physical pixels)
  // A browser's picture: added by the shell from the bytes it holds under `web.token`
  // (an address alone is one entry too), put where it was dropped.
  if (ev.web) {
    if (front && ev.web.token && !ownEmbedDrop(ev.web)) boardAddByShell(b, Math.max(1, ev.web.count | 0), (folder) => DS.webDrop(ev.web.token, folder), boardAddAt(b, { x: ev.x / dpr, y: ev.y / dpr }));
    return;
  }
  const files = (ev.files || []).filter((p) => !isOwnDragPath(p));
  if (files.length && front) boardAddPaths(b, files, boardAddAt(b, { x: ev.x / dpr, y: ev.y / dpr }));
}
/** The browser's drag and drop onto the board, and the "＋" of the desktop's bar (8-board.js openBoard). */
function boardAddBind(b) {
  const root = b.root, btn = $("#bd-add", root);
  if (btn) btn.onclick = () => { boardDrawer(b); b.stage.focus({ preventScroll: true }); };
  if (DESK()) return; // the shell hands drops over as paths (boardShellDrag)
  let depth = 0;
  const takes = (e) => e.dataTransfer && [...e.dataTransfer.types].some((x) => x === "Files" || x === "text/uri-list" || x === "text/html");
  root.addEventListener("dragenter", (e) => { if (takes(e) && boardFront(b)) { depth++; boardDropHint(b, true); } });
  root.addEventListener("dragover", (e) => { if (takes(e) && boardFront(b)) { e.preventDefault(); e.dataTransfer.dropEffect = "copy"; } });
  root.addEventListener("dragleave", () => { if (depth > 0 && --depth === 0) boardDropHint(b, false); });
  root.addEventListener("drop", (e) => {
    depth = 0;
    boardDropHint(b, false);
    if (!takes(e) || !boardFront(b)) return;
    e.preventDefault();
    const snap = snapshot(e.dataTransfer); // (readable during the event only)
    boardAddSnapshot(b, snap, boardAddAt(b, { x: e.clientX, y: e.clientY })).catch((err) => toast(err.message, "err"));
  });
}
document.addEventListener("paste", (e) => {
  const b = BOARD;
  if (DESK() || !b || isTyping(e.target) || !boardFront(b)) return; // (the desktop: Ctrl+V in boardKey)
  const snap = snapshot(e.clipboardData || new DataTransfer());
  e.preventDefault();
  boardAddSnapshot(b, snap, boardAddAt(b, b.hover)).catch((err) => toast(err.message, "err"));
});
/** The background menu's entries on the desktop (8-board.js boardMenu); (x, y): where a paste goes. */
const boardAddMenu = (b, x, y) => [
  [t("스크랩북에서 넣기"), "plus", () => { if (!b.drawer) boardDrawer(b); }],
  [t("파일 추가…"), "image", () => boardDeskFiles(b)],
  [t("붙여넣기"), "paste", () => boardDeskPaste(b, boardAddAt(b, { x, y })), { key: "Ctrl+V" }],
];

// ---------------------------------------------------------------- the library drawer
/**
 * The library beside the board (under it on a narrow screen): search, a tap puts an item in the middle, a drag puts
 * it where it is let go. A layer that leaves the board alive (`soft`): back and Esc close it first.
 */
function boardDrawer(b) {
  if (b.drawer) return closeLayer(b.drawer.el);
  if (boardAddShut(b)) return;
  const el = document.createElement("div");
  el.className = "bd-drawer";
  el.setAttribute("role", "dialog");
  el.setAttribute("aria-label", t("스크랩북"));
  const files = DESK() ? t("파일 추가…") : t("사진·동영상 선택…");
  const btn = (act, icon, label) => `<button class="rbtn sm plain st" data-d="${act}" aria-label="${label}" title="${label}">${ico(icon)}</button>`;
  el.innerHTML = `<div class="bd-dh"><label class="bd-dq">${ico("search")}<input type="search" placeholder="${t("검색")}" aria-label="${t("이름, 태그, 메모, 주소 검색")}" autocomplete="off" enterkeyhint="search"></label>
      ${btn("files", "image", files)}${btn("paste", "paste", t("붙여넣기"))}${btn("close", "close", t("닫기"))}</div>
    <div class="bd-items"></div><p class="bd-none" hidden></p>${DESK() ? "" : `<input type="file" accept="image/*,video/*,audio/*,application/pdf,.pdf" multiple hidden>`}`;
  b.root.appendChild(el);
  b.root.classList.add("drawer-open");
  const d = b.drawer = { el, list: $(".bd-items", el), q: "", offset: 0, total: 0, gen: 0, loading: false, nodes: new Map(), items: new Map(), board: null, tag: 0, timer: 0, ghost: null };
  const off = DS.on((ev) => {
    if (ev.t === "library") { clearTimeout(d.timer); d.timer = setTimeout(() => boardDrawerLoad(b, d), 200); }
    else if (ev.t === "blob") { const n = d.nodes.get(ev.id); if (n) boardDrawerThumb(d, n, d.items.get(ev.id)); }
  });
  // A phone's keyboard (the search) covers the bottom of the page: the drawer under the board moves up by that much.
  const vv = window.visualViewport;
  const lift = () => el.style.setProperty("--kb", Math.max(0, Math.round(innerHeight - vv.height - vv.offsetTop)) + "px");
  if (vv && !DESK()) { vv.addEventListener("resize", lift); vv.addEventListener("scroll", lift); }
  pushLayer(() => {
    if (vv) { vv.removeEventListener("resize", lift); vv.removeEventListener("scroll", lift); }
    off();
    clearTimeout(d.timer);
    if (d.ghost) d.ghost.remove();
    el.remove();
    b.root.classList.remove("drawer-open");
    if (b.drawer === d) b.drawer = null;
  }, { el, soft: true });
  const q = $(".bd-dq input", el), picker = $('input[type="file"]', el);
  q.addEventListener("input", () => { d.q = q.value.trim(); clearTimeout(d.timer); d.timer = setTimeout(() => { d.offset = 0; d.list.scrollTo(0, 0); boardDrawerLoad(b, d); }, 150); });
  q.addEventListener("keydown", (e) => { if (e.key === "Escape" && !composing(e) && q.value) { e.preventDefault(); e.stopPropagation(); q.value = ""; q.dispatchEvent(new Event("input")); } });
  if (picker) picker.onchange = () => { const list = [...picker.files]; picker.value = ""; if (list.length) boardAddSnapshot(b, { files: list }, null).catch((e) => toast(e.message, "err")); };
  el.addEventListener("click", (e) => {
    const act = e.target.closest("[data-d]");
    if (!act) return;
    if (act.dataset.d === "close") closeLayer(el);
    else if (act.dataset.d === "files") {
      if (APP()) DS.pickPhotos().then((files) => files.length && boardAddSnapshot(b, { files }, null)).catch((e) => toast(e.message, "err"));
      else if (picker) picker.click();
      else boardDeskFiles(b);
    }
    else if (DESK()) boardDeskPaste(b, null);
    else pasteInto((snap) => boardAddSnapshot(b, snap, null)); // (read inside the tap itself)
  });
  el.addEventListener("contextmenu", (e) => { if (!e.target.closest("input")) e.preventDefault(); });
  d.list.addEventListener("scroll", () => {
    const l = d.list;
    if (l.scrollTop + l.clientHeight > l.scrollHeight - 200 && l.scrollLeft + l.clientWidth > l.scrollWidth - 400) boardDrawerLoad(b, d, true);
  }, { passive: true });
  boardDrawerDrag(b, d);
  boardDrawerLoad(b, d);
}
/** The items, a page at a time; again (as many as shown) when the library or the search changed. */
async function boardDrawerLoad(b, d, more) {
  if (more && (d.loading || d.offset >= d.total)) return;
  const gen = more ? d.gen : ++d.gen, at = more ? d.offset : 0;
  d.loading = true;
  let page, board;
  try {
    board = await boardAddEntry(b.id);
    page = await DS.list({ view: "all", search: d.q, sort: "added", seed: 0, filters: noFilters() }, at, more ? BDADD_PAGE : Math.max(BDADD_PAGE, d.offset));
  } catch (e) { if (b.drawer === d) toast(e.message, "err"); return; } finally { if (gen === d.gen) d.loading = false; }
  if (b.drawer !== d || gen !== d.gen) return;
  d.board = board;
  d.offset = at + page.items.length;
  d.total = page.total;
  if (!more) { d.items = new Map(); }
  const keep = [];
  for (const it of page.items) {
    if (it.board) continue;
    d.items.set(it.id, it);
    keep.push(boardDrawerCell(d, it));
  }
  if (more) d.list.append(...keep);
  else {
    for (const [id, n] of d.nodes) if (!d.items.has(id)) { d.nodes.delete(id); n.remove(); }
    const top = d.list.scrollTop, left = d.list.scrollLeft;
    d.list.replaceChildren(...keep);
    d.list.scrollTo(left, top);
  }
  const none = $(".bd-none", d.el);
  none.hidden = d.list.children.length > 0 || d.offset < d.total;
  none.textContent = d.q ? t("검색 결과가 없습니다") : t("아직 항목이 없습니다");
  if (d.offset < d.total && d.list.children.length < BDADD_PAGE / 2) boardDrawerLoad(b, d, true); // (a page of boards)
}
function boardDrawerThumb(d, node, it) {
  const img = $("img", node);
  if (!img || !it) return;
  const u = DS.thumb(it, "bl" + ++d.tag);
  if (u && typeof u.then === "function") u.then((x) => { if (x) img.src = x; });
  else if (u) img.src = u;
}
function boardDrawerCell(d, it) {
  const no = !boardAddMayHold(d.board, it);
  const sig = [it.name, it.has_thumb, it.ext, no].join("|");
  let n = d.nodes.get(it.id);
  if (n && n._sig === sig) return n;
  n = document.createElement("button");
  n.type = "button";
  n.className = "bd-item st" + (no ? " no" : "");
  n.dataset.id = it.id;
  n.title = no ? it.name + " · " + boardAddLockedText() : it.name;
  n.setAttribute("aria-label", n.title);
  n._sig = sig;
  const mark = it.clip ? ico("clip") : isVideo(it) ? ico("play") : isAudio(it) ? ico("music") : isPdf(it) ? "PDF" : it.ext === "gif" ? "GIF" : "";
  n.innerHTML = (it.has_thumb ? `<img alt="" draggable="false" decoding="async" loading="lazy">` : `<span class="ph">${esc((it.ext === "url" || it.pending ? t("링크") : it.ext || t("파일")).toUpperCase())}<small>${esc(it.name)}</small></span>`)
    + (mark ? `<span class="bd-mark">${mark}</span>` : "") + (no ? `<span class="bd-no">${ico("lock")}</span>` : "");
  d.nodes.set(it.id, n);
  boardDrawerThumb(d, n, it);
  return n;
}
/** A drag out of the drawer. A finger scrolls the list along its own direction (CSS touch-action) and drags across it. */
function boardDrawerDrag(b, d) {
  let press = null, dragged = false;
  const drop = () => { if (d.ghost) d.ghost.remove(); d.ghost = null; press = null; };
  const over = (e) => { const r = d.el.getBoundingClientRect(); return e.clientX >= r.left && e.clientX <= r.right && e.clientY >= r.top && e.clientY <= r.bottom; };
  d.list.addEventListener("mousedown", (e) => e.preventDefault()); // no text selection, no image drag
  d.list.addEventListener("pointerdown", (e) => {
    const cell = e.target.closest(".bd-item");
    drop();
    dragged = false;
    if (!cell || e.button !== 0) return;
    press = { id: cell.dataset.id, cell, x: e.clientX, y: e.clientY, pid: e.pointerId, far: e.pointerType === "mouse" ? 5 : 10 };
    try { cell.setPointerCapture(e.pointerId); } catch (_) { /* a synthetic pointer */ }
  });
  d.list.addEventListener("pointermove", (e) => {
    if (!press || e.pointerId !== press.pid) return;
    if (!d.ghost) {
      if (Math.hypot(e.clientX - press.x, e.clientY - press.y) < press.far) return;
      const img = $("img", press.cell);
      d.ghost = document.createElement("div");
      d.ghost.className = "bd-ghost";
      if (img && img.src) { const c = new Image(); c.alt = ""; c.src = img.src; d.ghost.appendChild(c); } else d.ghost.textContent = (d.items.get(press.id) || {}).name || "";
      b.root.appendChild(d.ghost);
    }
    d.ghost.style.left = e.clientX + "px";
    d.ghost.style.top = e.clientY + "px";
    d.ghost.classList.toggle("back", over(e));
  });
  d.list.addEventListener("pointerup", (e) => {
    if (!press || e.pointerId !== press.pid) return;
    const id = press.id, was = !!d.ghost;
    drop();
    if (!was) return; // a tap: the click
    dragged = true;
    if (!over(e)) boardAdd(b, [d.items.get(id)], boardWorld(b, { x: e.clientX, y: e.clientY }));
  });
  d.list.addEventListener("pointercancel", drop); // the finger scrolls the list
  d.list.addEventListener("click", (e) => {
    const cell = e.target.closest(".bd-item");
    if (!cell || dragged) { dragged = false; return; }
    const it = d.items.get(cell.dataset.id);
    if (it) boardAdd(b, [it], null);
  });
}

// ---------------------------------------------------------------- from the grid: a new board, "보드에 추가…"
/** The folder a new board goes into: the one on screen, if any. */
const boardAddHere = () => (S.view.startsWith("folder:") && !isClosed(S.view.slice(7)) ? S.view.slice(7) : "");
/** The grid's selection is done with (the phone leaves its selection mode). */
const boardAddSelected = () => { if (!DESK() && S.selecting) setSelecting(false); };
/** A board just made of entries: the core's rows become the best fill of the window (§2.2; "최적 배치", 8b-board-layout.js). */
async function boardAddArrange(id) {
  // By layer, the order they were picked in: pictures of one size keep it (the screen arranges in this order too).
  const els = Object.entries((await DS.boardGet(id)).elements).sort(([, p], [, q]) => (p.z < q.z ? -1 : p.z > q.z ? 1 : 0));
  if (els.length < 2) return;
  const moves = boardArrange(els.map(([, e]) => boardGeometry(e)), "optimal", { aspect: innerWidth / Math.max(1, innerHeight) });
  const moved = (e, [dx, dy]) => ({ ...e, x: boardCoord((e.x || 0) + Math.round(dx * BOARD_UNIT)), y: boardCoord((e.y || 0) + Math.round(dy * BOARD_UNIT)) });
  await DS.boardEdit(id, Object.fromEntries(els.map(([eid, e], i) => [eid, moved(e, moves[i])])), []);
}
/** Ask for a name, make the board with the entries `ids` on it (none: empty) in the folder on screen, and open it. */
async function boardCreate(ids = []) {
  if (!DS.ready()) return;
  const items = boardAddable(ids);
  if (ids.length && !items.length) return toast(t("보드는 보드에 넣을 수 없습니다"), "err");
  if (items.length > BOARD_ELEMENTS_MAX) return toast(boardAddFullText(), "err", 5000);
  const folder = boardAddHere();
  if (!items.every((it) => boardAddMayHold({ folders: folder ? [folder] : [] }, it))) return toast(boardAddLockedText() + ". " + t("그 폴더를 연 화면에서 새 보드를 만드세요"), "err", 6000);
  const name = await askText({ title: t("새 보드 이름"), value: t("새 보드"), icon: "board", ok: t("만들기") });
  if (!name || !name.trim()) return;
  try {
    const id = await DS.boardNew(name.trim(), folder || null, items.map((it) => it.id));
    if (S.view.startsWith("tag:")) await DS.edit([id], { add_tags: [S.view.slice(4)] }); // it shows where it was made
    if (items.length > 1) await boardAddArrange(id).catch((e) => console.warn("board arrange", e)); // (else the core's rows stay)
    boardAddSelected();
    whenSettled(() => openBoard(id));
  } catch (e) { toast(boardAddErrorText(e), "err", 5000); }
}
/** "보드에 추가…": the library's boards, one tap puts the selected entries on it. */
async function openBoardPicker(ids) {
  const items = boardAddable(ids);
  if (!items.length) return toast(t("보드는 보드에 넣을 수 없습니다"), "err");
  let boards;
  try { boards = (await DS.list({ view: "all", search: "", sort: "modified", seed: 0, filters: { ...noFilters(), kind: "board" } }, 0, 1000)).items.filter((x) => x.board); }
  catch (e) { return toast(e.message, "err"); }
  const may = new Map(boards.map((x) => [x.id, items.every((it) => boardAddMayHold(x, it))]));
  const title = t("{0}개를 보드에 추가", items.length);
  const sh = openSheet(`<h3>${esc(title)}</h3><div class="list">
    <button class="nav st" data-new>${ico("plus")}<span class="lbl">${t("새 보드")}</span></button>
    ${boards.map((x) => `<button class="nav st bd-row${may.get(x.id) ? "" : " no"}" data-b="${esc(x.id)}" aria-disabled="${!may.get(x.id)}"><span class="bd-pickthumb" data-bthumb="${esc(x.id)}">${boardThumbInner(x)}</span><span class="lbl">${esc(x.name)}${may.get(x.id) ? "" : `<small>${esc(boardAddLockedText())}</small>`}</span><span class="cnt">${x.board.n}</span></button>`).join("")}
    </div>`, null, { label: title });
  sh.id = "board-picker";
  for (const x of boards) boardThumbWant(x.id);
  $("[data-new]", sh).onclick = () => { closeLayer(sh); whenSettled(() => boardCreate(ids)); };
  sh.querySelectorAll("[data-b]").forEach((row) => (row.onclick = () => {
    const board = boards.find((x) => x.id === row.dataset.b);
    if (!may.get(board.id)) return toast(boardAddLockedText(), "err", 5000);
    closeLayer(sh);
    whenSettled(async () => {
      try {
        await boardAppend(board.id, items);
        boardAddSelected();
        toast(t("'{0}' 보드에 {1}개를 넣었습니다", board.name, items.length), "ok", 5000, { label: t("열기"), fn: () => openBoard(DS.follow(board.id)) });
      } catch (e) { toast(boardAddErrorText(e), "err", 5000); }
    });
  }));
}
/** The grid's entries for a selection (the desktop's item menu, the phone's sheet). */
const boardGridMenu = (ids) => (boardAddable(ids).length ? [
  [t("새 보드로"), "board", () => boardCreate(ids)],
  [t("보드에 추가…"), "board", () => openBoardPicker(ids)],
] : []);
