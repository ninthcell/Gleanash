// ------------------------------------------------------------------ the mood board screen: text, grey, canvas lock
// A text is typed in its own node (contenteditable). While it is, the board takes no key, the element sits in `live` so
// that a sync does not move it, and nothing of it is written: the end of the editing is one `boardChange` (a hidden page
// writes what is typed so far and goes on editing). "캔버스 잠금" and "전체 흑백" are how this device looks at a board
// (kept in localStorage, never synced); a selected picture's grey is the element's `gray`.

const BOARD_NEW_TEXT_PX = 20;     // a new text's letters on screen, at the zoom it is added at
const BOARD_TEXT_WRAP = 24;       // a text whose width follows its words wraps at this many ems
const BOARD_TEXT_MAX = 2000;      // characters (core/src/board.rs MAX_TEXT)
const BOARD_ELEMENTS_MAX = 500;   // (core/src/board.rs MAX_ELEMENTS)
const BOARD_MAX_AR = 10000000;
const BOARD_VIEW_KEY = "boardView"; // localStorage: {board id: 1 locked | 2 grey}
/** Names of BOARD_TEXT_COLORS, in order. */
const boardColorNames = () => [t("흰색"), t("빨간색"), t("주황색"), t("노란색"), t("초록색"), t("파란색"), t("보라색"), t("회색")];

// ---------------------------------------------------------------- how this device looks at a board
function boardViewAll() {
  try { return JSON.parse(localStorage.getItem(BOARD_VIEW_KEY)) || {}; } catch (_) { return {}; }
}
function boardViewStore(b) {
  const all = boardViewAll(), bits = (b.locked ? 1 : 0) | (b.gray ? 2 : 0);
  if (bits) all[b.id] = bits; else delete all[b.id];
  try { localStorage.setItem(BOARD_VIEW_KEY, JSON.stringify(all)); } catch (_) { /* private mode: for this opening only */ }
}
/** A board being opened (8-board.js `openBoard`): its lock and grey as left here, the desktop's two buttons, the text strip. */
function boardViewBind(b) {
  const bits = boardViewAll()[b.id] || 0;
  b.locked = !!(bits & 1);
  b.gray = !!(bits & 2);
  b.edit = null; // {id, start: the element when it began, e: with the strip's changes, auto: the width follows the words, node}
  if (DESK()) {
    const btn = (id, icon, label, key) => `<button class="rbtn photo st" id="${id}" aria-label="${label}" title="${label} (${keyHint(key)})" aria-pressed="false">${ico(icon)}</button>`;
    $("#bd-fit", b.root).insertAdjacentHTML("beforebegin", btn("bd-grayall", "contrast", t("전체 흑백"), "Ctrl+Alt+G") + btn("bd-lock", "lock", t("캔버스 잠금"), "Ctrl+R"));
    $("#bd-grayall", b.root).onclick = () => { boardGrayAll(b); b.stage.focus({ preventScroll: true }); };
    $("#bd-lock", b.root).onclick = () => { boardLock(b, !b.locked); b.stage.focus({ preventScroll: true }); };
  }
  const strip = b.styleEl = document.createElement("div");
  strip.className = "bd-style photo";
  strip.setAttribute("role", "toolbar");
  strip.setAttribute("aria-label", t("텍스트 모양"));
  strip.hidden = true;
  const s = (act, label, inner, more = "") => `<button class="st" data-s="${act}" aria-label="${label}" title="${label}" ${more}>${inner}</button>`;
  const names = boardColorNames();
  strip.innerHTML = s("down", t("글자 작게"), "A−") + s("up", t("글자 크게"), "A+") + "<i></i>" +
    BOARD_TEXT_COLORS.map((c, i) => `<button class="dot" data-c="${i}" aria-label="${names[i]}" title="${names[i]}" style="--c:${c}"></button>`).join("") + "<i></i>" +
    s("bg", t("글자 배경"), "<b>가</b>", 'aria-pressed="false"') + s("done", t("완료"), ico("check"));
  b.root.appendChild(strip);
  // A press on the strip leaves the caret (and the phone's keyboard) where it is.
  strip.addEventListener("mousedown", (e) => e.preventDefault());
  strip.addEventListener("click", (e) => boardStripClick(b, e));
  // A new line, or a longer one: the caret stays in sight (above a phone's keyboard).
  b.root.addEventListener("input", (e) => { if (boardInEditor(b, e.target)) boardTextKeep(b); });
  boardViewApply(b);
}
function boardViewApply(b) {
  b.root.classList.toggle("bd-locked", b.locked);
  b.root.classList.toggle("bd-gray", b.gray);
  for (const [id, on] of [["#bd-lock", b.locked], ["#bd-grayall", b.gray]]) {
    const btn = $(id, b.root);
    if (btn) btn.setAttribute("aria-pressed", on);
  }
}
/** "캔버스 잠금": nothing is selected, moved, changed or typed; the camera, the menu and "아이템 열기" still work. */
function boardLock(b, on) {
  boardTextDone(b);
  boardCropDropMode(b, false);
  if (on && b.drawer) closeLayer(b.drawer.el); // nothing new goes on a locked canvas (8d)
  if (b.grab) { b.grab.cancel(); b.grab = null; }
  b.locked = on;
  b.picking = false;
  boardViewStore(b);
  boardViewApply(b);
  boardSelect(b, []);
  if (on) toast(t("캔버스를 잠갔습니다"));
}
/** "전체 흑백": a filter over what is shown, the board itself stays. */
function boardGrayAll(b) {
  b.gray = !b.gray;
  boardViewStore(b);
  boardViewApply(b);
}
/** The selected pictures in grey, or in colour again when all of them already are. */
function boardGraySelected(b) {
  const pics = boardSelected(b).filter((el) => boardKind(el.e).grays);
  if (!pics.length) return;
  const on = !pics.every((el) => el.e.gray);
  boardChange(b, new Map(pics.map((el) => [el.id, { ...el.e, gray: on }])));
}

// ---------------------------------------------------------------- a text's box
/** The width and height ratio of the text element `e`; `auto`: the width follows the words (up to BOARD_TEXT_WRAP). */
function boardTextBox(b, e, auto) {
  const x = document.createElement("div"), em = e.size / BOARD_UNIT, words = e.text || " ";
  x.className = "bd-text";
  x.style.visibility = "hidden";
  x.style.fontSize = em + "px";
  x.textContent = words.endsWith("\n") ? words + " " : words; // (an empty last line takes room too)
  b.world.appendChild(x);
  let w = e.w;
  if (auto) {
    x.style.width = "max-content";
    x.style.maxWidth = em * BOARD_TEXT_WRAP + "px";
    // (half an em to spare: another device's font may be a little wider)
    w = boardClamp(Math.ceil((parseFloat(getComputedStyle(x).width) + em / 2) * BOARD_UNIT), 1, BOARD_MAX_W);
    x.style.maxWidth = "";
  }
  x.style.width = w / BOARD_UNIT + "px";
  const h = parseFloat(getComputedStyle(x).height) * BOARD_UNIT;
  x.remove();
  return { w, ar: boardClamp(Math.round((h / w) * 10000), 1, BOARD_MAX_AR) };
}
/** `e` in the box `w`×`ar`, its upper left corner where it was on screen (a turned box turns about its middle). */
function boardReshape(e, w, ar) {
  const g = boardGeometry(e), a = (g.r * Math.PI) / 180, c = Math.cos(a), s = Math.sin(a);
  const nw = w / BOARD_UNIT, nh = ar ? (nw * ar) / 10000 : boardKind(e).height({ ...e, w }, nw);
  const cx = g.x + g.w / 2 + (c * (nw - g.w) - s * (nh - g.h)) / 2, cy = g.y + g.h / 2 + (s * (nw - g.w) + c * (nh - g.h)) / 2;
  return { ...e, w, ...(ar ? { ar } : {}), x: boardCoord((cx - nw / 2) * BOARD_UNIT), y: boardCoord((cy - nh / 2) * BOARD_UNIT) };
}
/** `e` with letters `k` times as large: the box grows with them, the lines stay. */
function boardTextScaled(e, k) {
  const size = boardClamp(Math.round(e.size * k), ...BOARD_TEXT_SIZE);
  return { ...boardReshape(e, boardClamp(Math.round((e.w * size) / e.size), 1, BOARD_MAX_W), e.ar), size };
}

// ---------------------------------------------------------------- adding and typing
/** How many elements the board counts against its limit (removed ones too). */
const boardUsedNow = (b) => (b.used || 0) + [...new Set([...b.sent.keys(), ...b.pending.keys()])].filter((id) => !b.src.has(id)).length;

/** A new text at the screen point `at` (else under the mouse, else in the middle) and the caret in it. */
function boardTextAdd(b, at) {
  if (b.locked || !b.loaded) return;
  boardTextDone(b);
  if (boardUsedNow(b) >= BOARD_ELEMENTS_MAX) return toast(t("보드에 넣을 수 있는 수를 넘었습니다({0})", BOARD_ELEMENTS_MAX), "err");
  boardStop(b);
  const point = at || (!b.touch && b.hover);
  const p = point || { x: b.vw / 2, y: b.vh * (b.touch ? 0.3 : 0.45) }; // (a phone's keyboard takes the lower half)
  const size = boardClamp(Math.round((BOARD_NEW_TEXT_PX / b.cam.s) * BOARD_UNIT), ...BOARD_TEXT_SIZE), em = size / BOARD_UNIT;
  const w = boardWorld(b, p), top = b.els[b.els.length - 1], above = top ? boardZAbove(top.e.z || "a0") : "a0";
  const e = {
    t: "txt", size, w: Math.round(em * 8 * BOARD_UNIT), z: above.length > 64 ? top.e.z : above,
    x: boardCoord((w.x - (point ? 0.25 : 3) * em) * BOARD_UNIT), y: boardCoord((w.y - 0.7 * em) * BOARD_UNIT),
  };
  const id = "t" + [...crypto.getRandomValues(new Uint8Array(10))].map((x) => BOARD_Z[x % 62]).join("");
  b.live.set(id, e);
  boardDraw(b);
  boardTextStart(b, id, e, true);
}
/** Type into the text element `id`. */
function boardTextEdit(b, id) {
  if (b.locked || (b.edit && b.edit.id === id)) return;
  boardTextDone(b);
  const el = b.byId.get(id);
  if (!el || !boardKind(el.e).edits) return;
  boardStop(b);
  const e = el.e, fitted = boardTextBox(b, e, true);
  // Its width followed its words so far (nobody set it): it goes on doing that.
  boardTextStart(b, id, e, Math.abs(fitted.w - e.w) <= e.size * 0.6);
}
function boardTextStart(b, id, e, auto) {
  b.picking = false;
  b.edit = { id, start: e, e, auto, node: null };
  b.live.set(id, e); // above what a sync brings
  boardTextView(b, boardGeometry(e), e.size / BOARD_UNIT);
  const node = b.nodes.get(id) || (boardMount(b, b.byId.get(id)), b.nodes.get(id));
  b.edit.node = node;
  node.editing = true;
  const x = node.text;
  try { x.contentEditable = "plaintext-only"; } catch (_) { x.contentEditable = "true"; }
  x.setAttribute("role", "textbox");
  x.setAttribute("aria-multiline", "true");
  x.setAttribute("aria-label", t("텍스트"));
  x.spellcheck = false;
  b.root.classList.add("bd-editing");
  boardSelect(b, [id]);
  boardTextShape(b);
  x.focus({ preventScroll: true });
  const range = document.createRange(); // the caret at the end
  range.selectNodeContents(x);
  range.collapse(false);
  const sel = window.getSelection();
  sel.removeAllRanges();
  sel.addRange(range);
  boardTextKeep(b);
}
/** Letters too small to read are zoomed in on; a text off screen (or where a phone's keyboard comes) is brought up. */
function boardTextView(b, g, em) {
  const small = em * b.cam.s < 11, s = small ? Math.min(BOARD_ZOOM_MAX, 18 / em) : b.cam.s;
  const x = g.x * b.cam.s + b.cam.x, y = g.y * b.cam.s + b.cam.y, low = b.vh * (b.touch ? 0.45 : 0.92);
  if (!small && x >= 0 && x < b.vw * 0.9 && y >= 48 && y + Math.min(g.h * s, 3 * em * s) <= low) return;
  b.cam = { s, x: b.vw / 2 - (g.x + g.w / 2) * s, y: b.vh * (b.touch ? 0.3 : 0.45) - (g.y + Math.min(g.h, 3 * em) / 2) * s };
  boardSettle(b);
}
/**
 * The text being typed in stays in sight: below the strip, above a phone's keyboard (the stage shrinks with it, or, where
 * the keyboard lies over the page, the visual viewport does). A text taller than that room keeps its caret's line in it.
 * Only the camera pans; nothing is written.
 */
function boardTextKeep(b) {
  const ed = b.edit;
  if (!ed || !ed.node) return;
  const vv = window.visualViewport, st = b.stage.getBoundingClientRect();
  const over = b.styleEl && !b.styleEl.hidden ? b.styleEl : $(".bd-top", b.root);
  const top = Math.max(st.top, over ? over.getBoundingClientRect().bottom : 0, vv ? vv.offsetTop : 0) + 8;
  const bottom = Math.min(st.bottom, vv ? vv.offsetTop + vv.height : innerHeight) - 8;
  if (bottom - top < 24) return; // (no room to speak of: a phone on its side with the keyboard up)
  const x = ed.node.text, box = x.getBoundingClientRect(), sel = window.getSelection();
  let span = box;
  if (box.height > bottom - top && sel.rangeCount && x.contains(sel.focusNode)) {
    const r = sel.getRangeAt(0).cloneRange();
    r.collapse(false);
    const c = r.getBoundingClientRect();
    if (c.height) span = c;
  }
  const dy = span.top < top ? top - span.top : span.bottom > bottom ? Math.max(bottom - span.bottom, top - span.top) : 0;
  if (Math.abs(dy) < 1) return;
  boardStop(b);
  b.cam = { ...b.cam, y: b.cam.y + dy };
  boardCamera(b);
}
/** The look of the node being typed in. */
function boardTextShape(b) {
  const { node, e, auto, start } = b.edit, x = node.text, em = e.size / BOARD_UNIT;
  x.style.fontSize = em + "px";
  x.style.color = BOARD_TEXT_COLORS[(e.color || 0) % BOARD_TEXT_COLORS.length];
  x.classList.toggle("bg", !!e.bg);
  x.style.minHeight = 1.4 * em + "px";
  x.style.width = auto ? "max-content" : (start.w * e.size) / start.size / BOARD_UNIT + "px";
  x.style.maxWidth = auto ? em * BOARD_TEXT_WRAP + "px" : "";
}
/** What the editing holds now as an element, or null when there are no words. */
function boardTextRead(b) {
  const ed = b.edit;
  let text = ed.node.text.innerText.replace(/\r/g, "").replace(/\s+$/, "");
  if (!text) return null;
  const chars = Array.from(text);
  if (chars.length > BOARD_TEXT_MAX) {
    text = chars.slice(0, BOARD_TEXT_MAX).join("");
    toast(t("텍스트는 {0}자까지입니다", BOARD_TEXT_MAX), "err");
  }
  const now = boardElement(b, ed.id), base = now || ed.start; // (moved on another device meanwhile: stays moved)
  const { size, color, bg } = ed.e, was = ed.start;
  // Nothing done here: what the board has now stands (newer words of another device, or its removal).
  if (was.text === text && was.size === size && (was.color || 0) === (color || 0) && !!was.bg === !!bg) return now;
  const e = { ...base, text, size, color, bg };
  const box = boardTextBox(b, { ...e, w: boardClamp(Math.round((base.w * size) / base.size), 1, BOARD_MAX_W) }, ed.auto);
  return { ...boardReshape(base, box.w, box.ar), text, size, color, bg };
}
/** The page is hidden: what is typed so far is an edit (written with the rest), and the typing goes on. */
function boardTextSave(b) {
  const next = b.edit && boardTextRead(b);
  if (!next) return;
  b.edit.start = b.edit.e = next;
  b.live.set(b.edit.id, next);
  boardChange(b, new Map([[b.edit.id, next]]));
}
/** The editing ends: one edit (a text without words is taken off the board). */
function boardTextDone(b) {
  const ed = b.edit;
  if (!ed) return;
  ed.node.text.blur(); // an input method puts down the syllable it holds
  const next = boardTextRead(b);
  b.edit = null;
  b.live.delete(ed.id);
  b.root.classList.remove("bd-editing");
  window.getSelection().removeAllRanges();
  boardUnmount(b, ed.id); // (made again from the element)
  if (!next) b.sel.delete(ed.id);
  boardChange(b, new Map([[ed.id, next]]));
  boardSelection(b);
}
const boardInEditor = (b, target) => !!(b.edit && b.edit.node.text.contains(target));
/** Keys while typing are the text's. Esc or Ctrl+Enter ends it; during an input method's composition nothing does. */
function boardTextKey(b, e) {
  if (composing(e)) return;
  const ctrl = e.ctrlKey || e.metaKey;
  if (e.key === "Escape" || (e.key === "Enter" && ctrl)) {
    e.preventDefault();
    e.stopPropagation();
    boardTextDone(b);
    b.stage.focus({ preventScroll: true });
  } else if (ctrl && !e.altKey && ["KeyR", "KeyP", "KeyG"].includes(e.code)) e.preventDefault(); // (no reload, print or find)
}

// ---------------------------------------------------------------- the strip: size, colour, background
const boardTextsSelected = (b) => {
  const sel = boardSelected(b);
  return sel.length && sel.every((el) => boardKind(el.e).edits) ? sel : [];
};
/** Shown while typing, and when only texts are selected. */
function boardTextStrip(b) {
  const strip = b.styleEl;
  if (!strip) return;
  const e = b.edit ? b.edit.e : !b.picking && b.sel.size ? (boardTextsSelected(b)[0] || {}).e : null;
  strip.hidden = !e;
  if (!e) return;
  for (const dot of strip.querySelectorAll("[data-c]")) dot.setAttribute("aria-pressed", +dot.dataset.c === (e.color || 0));
  $('[data-s="bg"]', strip).setAttribute("aria-pressed", !!e.bg);
  $('[data-s="done"]', strip).hidden = !b.edit;
}
/** `change(e)` on the text being typed, else on every selected text. */
function boardTextStyle(b, change) {
  const ed = b.edit;
  if (!ed) return boardChange(b, new Map(boardTextsSelected(b).map((el) => [el.id, change(el.e)])));
  ed.e = change(ed.e);
  boardTextShape(b);
  boardTextStrip(b);
  ed.node.text.focus({ preventScroll: true });
}
function boardStripClick(b, ev) {
  const btn = ev.target.closest("button");
  if (!btn || b.locked) return;
  const act = btn.dataset.s;
  if (act === "done") { boardTextDone(b); return b.stage.focus({ preventScroll: true }); }
  if (act === "bg") {
    const on = btn.getAttribute("aria-pressed") !== "true";
    return boardTextStyle(b, (e) => ({ ...e, bg: on }));
  }
  if (act) return boardTextStyle(b, (e) => boardTextScaled(e, act === "up" ? 1.25 : 0.8));
  boardTextStyle(b, (e) => ({ ...e, color: +btn.dataset.c }));
}

// ---------------------------------------------------------------- the board's keys, menu and pointer (8-board.js)
/** A double click or tap: a text is typed in, a PDF opens in the viewer, anything else (and everything on a locked canvas) is zoomed to. */
function boardDouble(b, hit) {
  if (hit && hit.item && isPdf(hit.item)) boardOpenItem(b, hit);
  else if (hit && boardKind(hit.e).edits && !b.locked) boardTextEdit(b, hit.id);
  else boardFit(b, hit && [hit]);
}
/** Enter: the selected text is typed in, a picture's item opens (a locked canvas has no selection: the one under the mouse). */
function boardEnter(b) {
  const el = b.locked ? b.hover && boardHit(b, b.hover.x, b.hover.y) : boardPrimary(b);
  if (el && boardKind(el.e).edits && !b.locked) boardTextEdit(b, el.id);
  else boardOpenItem(b, el);
}
/** What the key does of text, grey and lock, or null. (Alt and Ctrl+Alt by the key's place: some layouts give letters of their own.) */
function boardTextShortcut(b, e, is) {
  const ctrl = e.ctrlKey || e.metaKey, once = (f) => () => { if (!e.repeat) f(); };
  if (e.altKey && !e.shiftKey && e.code === "KeyG") return once(() => (ctrl ? boardGrayAll(b) : boardGraySelected(b)));
  if (e.altKey || e.shiftKey) return null;
  if (ctrl && is("r")) return once(() => boardLock(b, !b.locked));
  if (ctrl && is("n")) return once(() => boardTextAdd(b));
  if (!ctrl && !DESK() && is("t")) return once(() => boardTextAdd(b)); // (a browser keeps Ctrl+N)
  return null;
}
/** The menu's entries about the elements under it (`el`: the one pointed at; in a group it is not the whole selection). */
function boardTextEntries(b, el) {
  const sel = boardSelected(b), pics = sel.filter((el) => boardKind(el.e).grays), cropped = boardCroppedSelected(b);
  return [
    ...(boardKind(el.e).edits ? [[t("텍스트 고치기"), "edit", () => boardTextEdit(b, el.id), { key: "Enter" }]] : []),
    ...(boardCropCanStart(b) ? [[t("그림 자르기"), "crop", () => boardCropStart(b), { key: "Ctrl+Alt+Shift+C" }]] : []),
    ...(pics.length ? [[t("흑백"), pics.every((el) => el.e.gray) ? "check" : "contrast", () => boardGraySelected(b), { key: "Alt+G" }]] : []),
    ...(cropped.length ? [[t("자르기 되돌리기"), "restore", () => boardResetCrop(b), { key: "Ctrl+Shift+C" }]] : []),
  ];
}
/** The menu's two view entries. */
const boardViewEntries = (b) => [
  [t("전체 흑백"), b.gray ? "check" : "contrast", () => boardGrayAll(b), { key: "Ctrl+Alt+G" }],
  [t("캔버스 잠금"), b.locked ? "check" : "lock", () => boardLock(b, !b.locked), { key: "Ctrl+R" }],
];
