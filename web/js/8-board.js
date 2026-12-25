// ------------------------------------------------------------------ the mood board screen (editing: 8a-board-edit.js)
// A board item opens as one full-window overlay (`.mboard`, a layer like the viewer): the elements as DOM nodes in one
// "world" that the camera moves and scales with a CSS transform. Only the elements on or near the screen have a node.
// A picture is drawn with its item's preview; one shown larger than its preview gets the original, which goes again when
// it leaves the screen or shrinks; an original this device does not hold is asked from a peer, one at a time.
// Looking writes nothing; changes of the elements are 8a-board-edit.js, new elements 8d-board-add.js; typing a text, grey
// and the canvas lock 8e-board-text.js.
//
// Coordinates. Board units (integers, 0.1 px at 100 %) become "world px" (units / 10). The camera `cam` puts the world
// point w at the screen point w * cam.s + (cam.x, cam.y). The nodes are laid out at `base` (the camera's scale and the
// point in the middle of the screen when it last came to rest): while the camera moves, the world carries a transform
// from `base` to `cam`; at rest the nodes are laid out again and no scale is left (sharp, and no tile lines).

const BOARD_UNIT = 10;           // board units per world px
const BOARD_PREVIEW = 640;       // the long side of a stored preview
const BOARD_LOD = 1.2;           // the original once a picture shows this much larger than its preview (device px)
const BOARD_ZOOM_MAX = 64;
const BOARD_SETTLE_MS = 140;     // the camera is at rest this long after its last move
const BOARD_LOADS = 2;           // originals opened at the same time
/** Originals held at once (a stack of large pictures could otherwise hold every one of them). */
const boardOrigCap = () => (DESK() ? 24 : 8);
/** Text colours by number (`color`). */
const BOARD_TEXT_COLORS = ["#e8eaee", "#ff8a80", "#ffb74d", "#fff176", "#81c784", "#64b5f6", "#b39ddb", "#9aa0aa"];
/** Picture types whose original a node shows; a GIF stays the still preview. */
const boardHasOriginal = (it) => (it.mime || "").startsWith("image/") && !["gif", "heic", "heif", "tif", "tiff"].includes(it.ext) && !it.clip && !it.pending && !it.board;

/** The board on screen, or null (one at a time: a board holds no boards). */
let BOARD = null;

function openBoard(id) {
  if (BOARD || !id) return;
  const root = document.createElement("div");
  root.className = "mboard";
  root.setAttribute("role", "dialog");
  root.setAttribute("aria-modal", "true");
  root.dataset.state = "loading";
  root.innerHTML = `
    <h2 class="sr-only" id="bd-title"></h2>
    <div class="bd-stage" tabindex="-1" aria-labelledby="bd-title"><div class="bd-world"></div><div class="bd-marquee" hidden></div>
      <div class="bd-frame" hidden>${["nw", "ne", "sw", "se", "rot"].map((h) => `<i class="bd-h" data-h="${h}"></i>`).join("")}</div></div>
    <p class="bd-empty" hidden>${t("이 보드에는 아직 아무것도 없습니다")}<small>${DESK() ? t("＋로 스크랩북에서 넣거나, 파일을 끌어 놓거나, Ctrl+V로 붙여넣으세요") : t("아래의 ＋를 눌러 스크랩북에서 넣거나 사진을 고르세요")}</small></p>${DESK() ? `<div class="bd-drag"></div>` : ""}
    <div class="bd-drophint" hidden><span class="pill photo">${t("보드에 추가")}</span></div>
    <div class="bd-top">
      <button class="rbtn photo st" id="bd-back" aria-label="${DESK() ? t("닫기") : t("뒤로")}">${ico(DESK() ? "close" : "back")}</button>
      <span class="pill photo bd-name"></span><span class="sp"></span>
      <button class="rbtn photo st" id="bd-fit" aria-label="${t("전체 보기")}" title="${t("전체 보기")}">${ico("fit")}</button>
      ${DESK() ? `<button class="rbtn photo st" id="bd-add" aria-label="${t("스크랩북에서 넣기")}" title="${t("스크랩북에서 넣기")}">${ico("plus")}</button>` : ""}
    </div>${DESK() ? "" : `<div class="bd-bar photo" role="toolbar"></div>`}`;
  document.body.appendChild(root);
  document.body.style.overflow = "hidden"; // (as the viewer)
  setThemeColorViewer(true);
  const stage = $(".bd-stage", root);
  const b = BOARD = {
    id, root, stage, world: $(".bd-world", root),
    els: [], nodes: new Map(),           // elements by layer (bottom first); element id -> its node on screen
    cam: { s: 1, x: 0, y: 0 }, base: { s: 1, ox: 0, oy: 0 }, minScale: 0.02,
    whole: null, // the camera that fits all of it, while `cam` is the same object: nobody moved it since
    vw: stage.clientWidth, vh: stage.clientHeight,
    loaded: false, gen: 0, tag: 0,
    loading: 0, queue: [], fetching: null, // originals: opening now / waiting / the one being asked from a peer
    hover: null, touch: matchMedia("(pointer: coarse)").matches, escAt: -1e9,
    loadTimer: 0, settleTimer: 0, frame: 0, anim: 0,
    // editing (8a-board-edit.js)
    src: new Map(), sent: new Map(), pending: new Map(), live: new Map(), // element id -> element (null: removed)
    refs: new Map(), items: new Map(), byId: new Map(),                   // what board_get said each element shows; the items; els by id
    sel: new Set(), picking: false, grab: null, undo: [], redo: [], saveTimer: 0,
    keyC: false, keyV: false, keyShift: false, crop: null, cropBoxEl: null, // cropping pictures (8f-board-crop.js)
    drawer: null, adding: null, // putting pictures on it (8d-board-add.js)
    frameEl: $(".bd-frame", root), marqueeEl: $(".bd-marquee", root), barEl: $(".bd-bar", root), barHtml: "",
  };
  if (DESK()) { dragRegion($(".bd-drag", root)); dragRegion($(".bd-top", root)); } // the overlay covers the toolbar: its top moves the window
  const onKey = (e) => boardKey(b, e);
  const onKeyUp = (e) => boardCropKeyUp(b, e);
  const onBlur = () => boardCropBlur(b);
  const onResize = () => boardResize(b);
  const off = DS.on((ev) => boardEvent(b, ev));
  let deskOff = null; // the window's board mode (7-desktop.js)
  const onHide = (e) => { if (e.type === "pagehide" || document.visibilityState === "hidden") { boardTextSave(b); boardFlush(b); } };
  const close = () => {
    boardCropDropMode(b, true);
    boardTextDone(b);
    boardFlush(b);
    BOARD = null;
    off();
    if (deskOff) deskOff();
    document.removeEventListener("visibilitychange", onHide);
    window.removeEventListener("pagehide", onHide);
    document.removeEventListener("keydown", onKey, true);
    document.removeEventListener("keyup", onKeyUp, true);
    window.removeEventListener("blur", onBlur);
    sizes.disconnect();
    if (window.visualViewport) visualViewport.removeEventListener("resize", onResize);
    clearTimeout(b.loadTimer); clearTimeout(b.settleTimer);
    cancelAnimationFrame(b.frame); cancelAnimationFrame(b.anim);
    b.queue = [];
    for (const eid of [...b.nodes.keys()]) boardUnmount(b, eid);
    if (DESK()) closeMenu();
    if (b.drawer) closeLayer(b.drawer.el);
    root.remove();
    const viewer = !!document.querySelector(".viewer"); // opened from a board slide of the viewer: that one is still there
    setThemeColorViewer(viewer);
    document.body.style.overflow = viewer ? "hidden" : "";
  };
  document.addEventListener("keydown", onKey, true);
  document.addEventListener("keyup", onKeyUp, true);
  window.addEventListener("blur", onBlur);
  const sizes = new ResizeObserver(onResize); // (as a phone turns, WebKit fires the window's `resize` before the stage has its new size)
  sizes.observe(stage);
  if (window.visualViewport) visualViewport.addEventListener("resize", onResize); // (a keyboard over the page: iOS)
  document.addEventListener("visibilitychange", onHide);
  window.addEventListener("pagehide", onHide);
  pushLayer(close, { el: root });
  if (DESK()) deskOff = deskBoard(b);
  boardViewBind(b);
  $("#bd-back", root).onclick = () => closeTop();
  $("#bd-fit", root).onclick = () => boardFit(b, null);
  if (b.barEl) b.barEl.onclick = (e) => boardBarClick(b, e);
  root.classList.toggle("touch", b.touch);
  boardBar(b);
  boardBindPointers(b);
  boardAddBind(b);
  stage.focus({ preventScroll: true });
  boardLoad(b);
}

// ---------------------------------------------------------------- the elements
/** The board asked from the data source and put on screen; the first time the camera fits all of it. */
async function boardLoad(b) {
  await boardWrites; // an edit being written is read back
  const gen = ++b.gen;
  const stale = () => BOARD !== b || gen !== b.gen;
  let c;
  const items = new Map();
  try {
    c = await DS.boardGet(b.id);
    const ids = [...new Set(Object.values(c.refs))];
    for (let i = 0; i < ids.length && !stale(); i += 32) {
      await Promise.all(ids.slice(i, i + 32).map(async (x) => { const it = DS.get(x) || (await DS.item(x)); if (it) items.set(x, it); }));
    }
  } catch (e) {
    if (stale()) return;
    toast(e.message, "err"); // gone, or its folder was locked again
    closeLayer(b.root);
    return;
  }
  if (stale()) return;
  const name = (DS.get(b.id) || {}).name || (await DS.item(b.id) || {}).name || "";
  if (stale()) return;
  const closed = new Set(c.hidden || []);
  b.src = new Map(Object.entries(c.elements));
  b.used = c.used || 0;
  for (const [eid, e] of b.src) if ((boardKind(e) || {}).item) b.refs.set(eid, { ref: c.refs[eid] || null, hidden: closed.has(eid) });
  for (const [id, it] of items) b.items.set(id, it);
  $("#bd-title", b.root).textContent = name;
  b.root.setAttribute("aria-label", name);
  $(".bd-name", b.root).textContent = name;
  boardDraw(b);
  const all = boardFitCamera(b, b.els);
  b.minScale = Math.min(0.02, all.s / 2);
  if (!b.loaded) {
    b.loaded = true;
    b.cam = b.whole = all;
    boardSettle(b);
  } else boardLod(b);
  b.root.dataset.state = "ready";
}
/** The elements as they are now (8a-board-edit.js): nodes whose picture or words changed are made again, the others moved. */
function boardDraw(b) {
  const els = [];
  for (const eid of new Set([...b.src.keys(), ...b.sent.keys(), ...b.pending.keys(), ...b.live.keys()])) {
    const e = b.live.has(eid) ? b.live.get(eid) : boardElement(b, eid);
    const kind = e && boardKind(e);
    if (!kind) continue;
    let item = null, hidden = false;
    if (kind.item) {
      const known = b.refs.get(eid), ref = known ? known.ref : e.src;
      item = (ref && (b.items.get(ref) || DS.get(ref))) || null;
      hidden = !!(known && known.hidden) || (!!ref && !item);
    }
    els.push({ id: eid, e, g: boardGeometry(e), item, hidden });
  }
  // Layer order: `z`, then the element id (both plain ASCII).
  els.sort((p, q) => { const a = p.e.z || "", z = q.e.z || ""; return a < z ? -1 : a > z ? 1 : p.id < q.id ? -1 : 1; });
  b.byId = new Map();
  els.forEach((el, rank) => {
    const it = el.item, e = el.e;
    el.rank = rank;
    el.sig = JSON.stringify([e.t, boardKind(e).look(e), el.hidden, it && [it.id, it.name, it.ext, it.mime, it.has_thumb, it.deleted, it.width, it.height, it.pending, it.clip]]);
    b.byId.set(el.id, el);
  });
  b.els = els;
  for (const [eid, node] of [...b.nodes]) {
    const el = b.byId.get(eid);
    if (!el || (el.sig !== node.sig && !node.editing)) boardUnmount(b, eid); else { node.el = el; boardApply(b, node); } // (the one typed in stays)
  }
  for (const eid of [...b.sel]) if (!b.byId.has(eid)) b.sel.delete(eid);
  if (b.sel.size) b.sel = new Set(boardWholeGroups(els, boardGroupGet(b), [...b.sel])); // (an undone or synced group)
  $(".bd-empty", b.root).hidden = els.length > 0;
  if (b.loaded) boardVisible(b); // (the first time the camera is placed first)
  boardSelection(b);
}

// ---------------------------------------------------------------- the kinds of element
// All that differs by `t`. The rest (selecting, moving, sizing, turning, the layers, removal, undo, the commit, 8a) knows
// only the common box: x, y, w, the height, r, f and z. A new kind (a pen stroke) is an entry
// here and its fields in core/src/board.rs.
//   height(e, w)       world px, for the width `w`
//   look(e)            the fields whose change needs a new node (the box, turn, layer and flip do not)
//   mount(node)        fill `node.dom`;  apply(node): what changes in place;  place(node, s)?: at the zoom `s`
//   thumb(ctx, o)      the card's picture of it, about its centre (8c-board-thumb.js)
//   item?              it shows the library item `src`
//   flips?             it can be mirrored (`f`)
//   resize(e, k)?      fields that change with the width when a handle sizes it by `k`;  stretch(e)?: [least, most] of `k`
//   edits?             its words are typed on the board (8e-board-text.js);  grays?: it can be shown in grey (`gray`)
//   hit(el, x, y)?     inside its box, is (x, y) (world px from the centre, turned back) on it? Default: yes.
const BOARD_KINDS = {
  img: {
    item: true, flips: true, grays: true,
    height: (e, w) => (w * (e.ar || 10000)) / 10000,
    look: () => null,
    mount: boardMountPicture, apply: boardApplyPicture, thumb: boardThumbCell,
  },
  txt: {
    edits: true,
    // A text without a measured ratio: lines × size × 1.4, as the core's summary reckons it.
    height: (e, w) => (e.ar ? (w * e.ar) / 10000 : Math.max(1, String(e.text || "").split("\n").length) * ((e.size || 0) / BOARD_UNIT) * 1.4),
    look: (e) => [e.text, e.color, e.bg],
    mount: boardMountText, apply: boardApplyText, thumb: boardThumbText,
    place: (node, s) => { node.text.style.transform = `scale(${s})`; node.text.style.setProperty("--px", 1 / s + "px"); }, // laid out once in world px: the lines break the same at every zoom
    // Its letters grow with it.
    resize: (e, k) => ({ size: boardClamp(Math.round(e.size * k), ...BOARD_TEXT_SIZE) }),
    stretch: (e) => [BOARD_TEXT_SIZE[0] / e.size, BOARD_TEXT_SIZE[1] / e.size],
  },
};
/** The element's kind, or null: one this app does not draw (a group; a newer app's) is left alone. */
const boardKind = (e) => (Object.prototype.hasOwnProperty.call(BOARD_KINDS, e.t) ? BOARD_KINDS[e.t] : null);

/** An element's box in world px, its rotation (degrees) and the upright box around it. */
function boardGeometry(e) {
  const w = (e.w || 0) / BOARD_UNIT, h = boardKind(e).height(e, w);
  const x = (e.x || 0) / BOARD_UNIT, y = (e.y || 0) / BOARD_UNIT, r = (e.r || 0) / 100;
  const c = Math.abs(Math.cos((r * Math.PI) / 180)), s = Math.abs(Math.sin((r * Math.PI) / 180));
  const bw = w * c + h * s, bh = w * s + h * c;
  return { x, y, w, h, r, x0: x + w / 2 - bw / 2, y0: y + h / 2 - bh / 2, x1: x + w / 2 + bw / 2, y1: y + h / 2 + bh / 2 };
}
/** The topmost element under the screen point (sx, sy), or null. */
function boardHit(b, sx, sy) {
  const wx = (sx - b.cam.x) / b.cam.s, wy = (sy - b.cam.y) / b.cam.s;
  for (let i = b.els.length - 1; i >= 0; i--) {
    const el = b.els[i], g = el.g, kind = boardKind(el.e);
    const dx = wx - (g.x + g.w / 2), dy = wy - (g.y + g.h / 2), a = (g.r * Math.PI) / 180;
    const x = dx * Math.cos(a) + dy * Math.sin(a), y = dy * Math.cos(a) - dx * Math.sin(a);
    if (Math.abs(x) <= g.w / 2 && Math.abs(y) <= g.h / 2 && (!kind.hit || kind.hit(el, x, y))) return el;
  }
  return null;
}
/** Does the element touch the screen widened by `m` screens on every side? */
function boardOnScreen(b, g, m) {
  const { s, x, y } = b.cam;
  return g.x1 * s + x >= -b.vw * m && g.x0 * s + x <= b.vw * (1 + m) && g.y1 * s + y >= -b.vh * m && g.y0 * s + y <= b.vh * (1 + m);
}

// ---------------------------------------------------------------- the nodes
/** Nodes for the elements on or near the screen, none for the rest. */
function boardVisible(b) {
  for (const el of b.els) {
    const near = boardOnScreen(b, el.g, 0.5), node = b.nodes.get(el.id);
    if (near && !node) boardMount(b, el);
    else if (!near && node && !node.editing) boardUnmount(b, el.id);
  }
}
function boardMount(b, el) {
  const dom = document.createElement("div");
  dom.className = b.sel.has(el.id) ? "bd-el bd-on" : "bd-el";
  dom.dataset.el = el.id;
  const node = { el, sig: el.sig, dom, pic: null, text: null, img: null, tag: null, orig: null };
  boardKind(el.e).mount(node);
  b.nodes.set(el.id, node);
  boardApply(b, node);
  b.world.appendChild(dom);
  if (node.img) boardThumb(b, node);
}
function boardMountText(node) {
  const { e } = node.el, x = document.createElement("div");
  node.dom.classList.add("bd-txt");
  x.className = "bd-text" + (e.bg ? " bg" : "");
  x.textContent = e.text || "";
  x.style.color = BOARD_TEXT_COLORS[(e.color || 0) % BOARD_TEXT_COLORS.length];
  node.dom.appendChild(x);
  node.text = x;
}
function boardApplyText(node) {
  const { e, g } = node.el;
  if (node.editing) return; // 8e-board-text.js lays it out
  node.text.style.width = g.w + "px";
  node.text.style.minHeight = g.h + "px";
  node.text.style.fontSize = (e.size || 0) / BOARD_UNIT + "px";
}
function boardMountPicture(node) {
  const { el, dom } = node, { item } = el;
  if (!item) {
    // Deleted for good: the cell stays in its shape and says so. Not viewable here (a closed lock): the cell says nothing.
    dom.classList.add(el.hidden ? "bd-hidden" : "bd-gone");
    if (!el.hidden) dom.innerHTML = `<span class="bd-label">${t("삭제된 아이템")}</span>`;
    return;
  }
  const pic = document.createElement("div");
  pic.className = "bd-pic";
  if (item.has_thumb) {
    const img = document.createElement("img");
    img.className = "bd-prev";
    img.alt = ""; img.draggable = false; img.decoding = "async";
    pic.appendChild(img);
    node.img = img;
  } else pic.innerHTML = `<div class="bd-ph">${isAudio(item) ? ico("music") : ""}<b>${esc((item.ext === "url" ? t("링크") : item.ext || t("파일")).toUpperCase())}</b><small>${esc(item.name)}</small></div>`;
  dom.appendChild(pic);
  node.pic = pic;
  // (an audio file without a preview already shows a note in the middle)
  const kind = item.clip ? `${ico("clip")}<span>${esc(fmtClock((item.clip.b - item.clip.a) / 1000))}</span>` : isVideo(item) ? ico("play") : isAudio(item) ? (item.has_thumb ? ico("music") : "") : isPdf(item) ? "PDF" : item.ext === "gif" ? "GIF" : ""; // (HTML)
  dom.insertAdjacentHTML("beforeend", `${kind ? `<span class="bd-badge bd-kind">${kind}</span>` : ""}${item.deleted ? `<span class="bd-badge bd-trash" title="${t("휴지통")}">${ico("trash")}</span>` : ""}`);
}
function boardApplyPicture(node) {
  if (!node.pic) return;
  const { e } = node.el, f = e.f || 0, crop = e.crop;
  node.pic.style.transform = f ? `scale(${f & 1 ? -1 : 1},${f & 2 ? -1 : 1})` : "";
  node.pic.style.filter = e.gray ? "grayscale(1)" : "";
  // A cropped picture lays the whole image behind the box, the shown part filling it (the box's percentages).
  for (const img of node.pic.querySelectorAll("img")) {
    const st = img.style;
    if (crop) {
      const [x, y, w, h] = crop;
      st.left = (-100 * x) / w + "%";
      st.top = (-100 * y) / h + "%";
      st.width = 1000000 / w + "%";
      st.height = 1000000 / h + "%";
    } else {
      st.left = st.top = st.width = st.height = "";
    }
  }
}
/** What may change of an element without a new node: its box, turn and layer, and what its kind says. */
function boardApply(b, node) {
  const { e, g, rank } = node.el, st = node.dom.style;
  st.zIndex = rank + 1;
  st.transform = g.r ? `rotate(${g.r}deg)` : "";
  boardKind(e).apply(node);
  boardPlace(b, node);
}
function boardPlace(b, node) {
  const { g } = node.el, { s, ox, oy } = b.base, st = node.dom.style;
  st.left = (g.x - ox) * s + "px";
  st.top = (g.y - oy) * s + "px";
  st.width = g.w * s + "px";
  st.height = g.h * s + "px";
  const kind = boardKind(node.el.e);
  if (kind.place) kind.place(node, s);
  node.dom.classList.toggle("bd-small", Math.min(g.w, g.h) * s < 56); // no room for the badges and the words
}
function boardUnmount(b, eid) {
  const node = b.nodes.get(eid);
  if (!node) return;
  b.nodes.delete(eid);
  boardRelease(b, node);
  if (node.tag && node.img && !node.img.complete) DS.cancelThumbs([node.tag]);
  node.tag = null;
  node.dom.remove();
}
/** The preview of the node's item (not here yet: the source asks a peer and says `blob` when it came). */
function boardThumb(b, node) {
  const img = node.img, tag = "b" + ++b.tag;
  node.tag = tag;
  const u = DS.thumb(node.el.item, tag);
  if (u && typeof u.then === "function") u.then((x) => { if (x && node.tag === tag) img.src = x; });
  else if (u) img.src = u;
}

// ---------------------------------------------------------------- originals
/** The share of the picture's long side that `crop` keeps (1 without one): the shown part's pixels in the preview too. */
function boardCropShare(item, crop) {
  if (!crop) return 1;
  const [, , cw, ch] = crop;
  if (item.width && item.height) return Math.max((item.width * cw) / 10000, (item.height * ch) / 10000) / Math.max(item.width, item.height);
  return Math.max(cw, ch) / 10000;
}
/** Which pictures should show their original now: ask for the new ones, let the others go. */
function boardLod(b) {
  const dpr = window.devicePixelRatio || 1, want = [];
  for (const node of b.nodes.values()) {
    const { item, g, e } = node.el;
    if (!node.pic || !item || !boardHasOriginal(item) || !boardOnScreen(b, g, 0.1)) continue;
    const long = Math.max(g.w, g.h) * b.cam.s * dpr, px = Math.max(item.width || 0, item.height || 0);
    const prev = item.has_thumb ? Math.min(BOARD_PREVIEW, px || BOARD_PREVIEW) : 0;
    if (px && px <= prev) continue; // the preview is all of it
    // The preview holds this much of its long side in the shown crop: a large crop of a small part gets the original sooner.
    if (long > prev * boardCropShare(item, e.crop) * (node.orig ? 1 : BOARD_LOD)) want.push({ node, area: g.w * g.h, rank: node.el.rank });
  }
  want.sort((p, q) => q.area - p.area || q.rank - p.rank);
  const keep = new Set(want.slice(0, boardOrigCap()).map((w) => w.node));
  for (const node of b.nodes.values()) if (node.orig && !keep.has(node)) boardRelease(b, node);
  b.queue = [...keep].filter((n) => !n.orig);
  boardPump(b);
  boardFetchNext(b);
}
function boardPump(b) {
  while (BOARD === b && b.loading < BOARD_LOADS && b.queue.length) {
    const node = b.queue.shift();
    if (node.orig || b.nodes.get(node.el.id) !== node) continue;
    const tok = node.orig = { open: null, fetch: null, away: false };
    b.loading++;
    DS.original(node.el.item)
      .then((o) => boardShowOriginal(node, tok, o), (e) => { if (e.code === "NotHere") { tok.away = true; boardFetchNext(b); } else console.warn("board original", e); })
      .finally(() => { b.loading--; boardPump(b); });
  }
}
/** `o` ({url, done}) decoded and laid over the preview; given back when the node moved on meanwhile. */
async function boardShowOriginal(node, tok, o) {
  if (!o) return;
  if (node.orig !== tok) return o.done();
  const img = new Image();
  img.className = "bd-orig";
  img.alt = ""; img.draggable = false;
  img.src = o.url;
  try { await img.decode(); } catch (_) { return o.done(); } // the preview stays
  if (node.orig !== tok) return o.done();
  tok.open = o;
  node.pic.appendChild(img);
  boardApplyPicture(node); // (the crop's placement on the original too)
  node.dom.classList.add("bd-full");
}
/** Originals this device does not hold: from a peer, one at a time, the largest first. */
function boardFetchNext(b) {
  if (BOARD !== b || b.fetching) return;
  let node = null;
  for (const n of b.nodes.values()) if (n.orig && n.orig.away && !n.orig.fetch && (!node || n.el.g.w * n.el.g.h > node.el.g.w * node.el.g.h)) node = n;
  if (!node) return;
  const tok = node.orig, item = node.el.item;
  b.fetching = tok;
  const mark = document.createElement("span");
  mark.className = "bd-badge bd-net";
  mark.title = t("원본 받는 중");
  node.dom.appendChild(mark);
  // Waiting for a peer, a direct path or room: the next one may go meanwhile; this one stays asked for.
  const wait = () => {
    mark.classList.add("wait");
    if (b.fetching === tok) { b.fetching = null; setTimeout(() => boardFetchNext(b), 0); }
  };
  const p = tok.fetch = DS.fetchOriginal(item, (state) => { if (node.orig === tok && state !== "fetching") wait(); });
  if (!DS.anyPeer()) wait();
  p.then(async () => { if (node.orig === tok) await boardShowOriginal(node, tok, await DS.original(item)); })
    .catch((e) => console.warn("board fetch", e))
    .finally(() => {
      if (p.cancel) p.cancel();
      mark.remove();
      if (b.fetching === tok) { b.fetching = null; boardFetchNext(b); }
    });
}
/** The node's original (held, opening or asked for) let go: the preview shows again. */
function boardRelease(b, node) {
  const tok = node.orig;
  if (!tok) return;
  node.orig = null;
  if (tok.fetch && tok.fetch.cancel) tok.fetch.cancel();
  if (tok.open) tok.open.done();
  node.dom.classList.remove("bd-full");
  for (const x of node.dom.querySelectorAll(".bd-orig, .bd-net")) x.remove();
  if (b.fetching === tok) b.fetching = null;
}

// ---------------------------------------------------------------- the camera
/** The camera moved: the world follows at once, the nodes are laid out again when it rests. */
function boardCamera(b) {
  b.stage.classList.add("moving");
  boardTransform(b);
  if (!b.frame) b.frame = requestAnimationFrame(() => { b.frame = 0; if (BOARD === b) boardVisible(b); });
  clearTimeout(b.settleTimer);
  b.settleTimer = setTimeout(() => boardSettle(b), BOARD_SETTLE_MS);
}
function boardTransform(b) {
  const { s, x, y } = b.cam, base = b.base;
  const tx = base.ox * s + x, ty = base.oy * s + y, k = s / base.s;
  const dpr = window.devicePixelRatio || 1, snap = (v) => Math.round(v * dpr) / dpr;
  b.world.style.transform = k === 1 ? `translate(${snap(tx)}px,${snap(ty)}px)` : `translate(${tx}px,${ty}px) scale(${k})`;
  boardFrame(b);
  if (b.crop) boardCropPaint(b);
}
function boardSettle(b) {
  if (BOARD !== b) return;
  clearTimeout(b.settleTimer);
  const { s, x, y } = b.cam;
  b.base = { s, ox: (b.vw / 2 - x) / s, oy: (b.vh / 2 - y) / s };
  for (const node of b.nodes.values()) boardPlace(b, node);
  b.stage.classList.remove("moving");
  boardTransform(b);
  boardVisible(b);
  boardLod(b);
}
/** Zoom to scale `s` keeping the screen point (sx, sy) where it is. */
function boardZoomAt(b, s, sx, sy) {
  s = Math.min(BOARD_ZOOM_MAX, Math.max(b.minScale, s));
  const wx = (sx - b.cam.x) / b.cam.s, wy = (sy - b.cam.y) / b.cam.s;
  b.cam = { s, x: sx - wx * s, y: sy - wy * s };
  boardCamera(b);
}
/** The camera that shows `els` whole, under the top bar. */
function boardFitCamera(b, els) {
  if (!els.length) return { s: 1, x: b.vw / 2, y: b.vh / 2 };
  let x0 = Infinity, y0 = Infinity, x1 = -Infinity, y1 = -Infinity;
  for (const { g } of els) { x0 = Math.min(x0, g.x0); y0 = Math.min(y0, g.y0); x1 = Math.max(x1, g.x1); y1 = Math.max(y1, g.y1); }
  const css = getComputedStyle(b.root), room = (side) => parseFloat(css["padding" + side]) || 0; // (a phone's camera, its home indicator)
  const top = $(".bd-top", b.root).getBoundingClientRect().bottom + 8, left = Math.max(16, room("Left"));
  const bottom = 16 + room("Bottom") + (b.barEl ? b.barEl.offsetHeight + 8 : 0);
  const aw = Math.max(1, b.vw - left - Math.max(16, room("Right"))), ah = Math.max(1, b.vh - top - bottom);
  const s = Math.min(BOARD_ZOOM_MAX, aw / Math.max(1e-6, x1 - x0), ah / Math.max(1e-6, y1 - y0));
  return { s, x: left + aw / 2 - ((x0 + x1) / 2) * s, y: top + ah / 2 - ((y0 + y1) / 2) * s };
}
/** Fit the elements `els`, or everything (null, none): the camera glides there. Nothing is written. */
function boardFit(b, els) {
  if (!b.els.length) return;
  const some = els && els.length, to = boardFitCamera(b, some ? els : b.els);
  if (!some) b.whole = to;
  boardGlide(b, to);
}
function boardStop(b) { cancelAnimationFrame(b.anim); b.anim = 0; }
function boardGlide(b, to) {
  boardStop(b);
  if (matchMedia("(prefers-reduced-motion: reduce)").matches) { b.cam = to; return boardSettle(b); }
  const from = b.cam, mx = b.vw / 2, my = b.vh / 2, t0 = performance.now();
  const at = (c) => [(mx - c.x) / c.s, (my - c.y) / c.s]; // the world point in the middle of the screen
  const [ax, ay] = at(from), [bx, by] = at(to);
  const step = (now) => {
    if (BOARD !== b) return;
    const k = Math.min(1, Math.max(0, (now - t0) / 200)), q = 1 - (1 - k) ** 3;
    const s = from.s * (to.s / from.s) ** q;
    b.cam = k < 1 ? { s, x: mx - (ax + (bx - ax) * q) * s, y: my - (ay + (by - ay) * q) * s } : to;
    boardCamera(b);
    b.anim = k < 1 ? requestAnimationFrame(step) : 0;
  };
  b.anim = requestAnimationFrame(step);
}
function boardResize(b) {
  const w = b.stage.clientWidth, h = b.stage.clientHeight;
  if (w !== b.vw || h !== b.vh) {
    // A phone turned, a window resized: a board shown whole stays whole, else the point in the middle stays in the middle.
    // While a text is typed in, a phone's keyboard comes and goes: the top stays, and the text is kept in sight below
    // (8e-board-text.js).
    const whole = b.cam === b.whole && !b.edit, by = [(w - b.vw) / 2, b.edit ? 0 : (h - b.vh) / 2];
    b.vw = w; b.vh = h;
    b.cam = whole ? (b.whole = boardFitCamera(b, b.els)) : { s: b.cam.s, x: b.cam.x + by[0], y: b.cam.y + by[1] };
    boardCamera(b);
  }
  if (b.edit) boardTextKeep(b);
}

// ---------------------------------------------------------------- input
/**
 * Wheel zooms at the pointer; the left button and one finger select, move and size (8a-board-edit.js), the middle and
 * right buttons and a finger on empty space pan; two fingers zoom and pan; a double click or tap fits.
 */
function boardBindPointers(b) {
  const stage = b.stage, pts = new Map();
  let g = null, press = 0, lastTap = null, panned = -1e9;
  // The release that ends a long press raises a click where the finger is (on the new sheet's scrim: it would close it).
  const swallow = (e) => { e.preventDefault(); e.stopPropagation(); unswallow(); };
  const unswallow = () => window.removeEventListener("click", swallow, true);
  const one = (p, moved, button) => ({ kind: "one", sx: p.x, sy: p.y, cx: b.cam.x, cy: b.cam.y, moved, button });
  const drop = () => { if (b.grab) { b.grab.cancel(); b.grab = null; } };
  stage.addEventListener("wheel", (e) => {
    e.preventDefault();
    boardStop(b);
    const d = e.deltaY * (e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? b.vh : 1);
    // (a touchpad's pinch arrives as a wheel with Ctrl and small steps)
    boardZoomAt(b, b.cam.s * Math.exp(Math.max(-1, Math.min(1, -d * (e.ctrlKey ? 0.01 : 0.0015)))), e.clientX, e.clientY);
  }, { passive: false });
  stage.addEventListener("mousedown", (e) => { if (!boardInEditor(b, e.target)) e.preventDefault(); }); // no middle-button autoscroll, no image drag
  stage.addEventListener("pointerdown", (e) => {
    if (e.pointerType === "mouse" && e.button > 2) return; // the side buttons go back
    if (boardInEditor(b, e.target)) return; // the caret and the selection of the text being typed
    boardTextDone(b);
    boardStop(b);
    unswallow();
    b.touch = e.pointerType !== "mouse";
    b.root.classList.toggle("touch", b.touch);
    if (DESK()) closeMenu();
    stage.focus({ preventScroll: true });
    const p = { x: e.clientX, y: e.clientY };
    if (b.crop && !pts.size) {
      const onHandle = !!(e.target.closest && e.target.closest(".bd-ch"));
      if (e.pointerType === "mouse" && e.button !== 0) return;
      if (!onHandle && !boardCropHitBox(b, p)) {
        if (e.pointerType === "mouse") boardCropFinish(b, true); // a press outside the frame ends the crop mode
        return;
      }
    }
    try { stage.setPointerCapture(e.pointerId); } catch (_) { /* a synthetic pointer */ }
    pts.set(e.pointerId, p);
    clearTimeout(press);
    if (pts.size === 1) {
      drop(); // a gesture whose release never came
      g = one(p, false, e.button);
      g.handle = !!(e.target.closest && e.target.closest(".bd-h, .bd-ch")); // (the release goes to the stage, which holds the pointer)
      if (e.ctrlKey && e.button === 0 && !b.touch) g.ctrlSel = [...b.sel]; // (a Mac's Ctrl+click is a right click: see "contextmenu")
      if (e.button === 0) b.grab = boardGrab(b, e, p);
      if (b.touch && !b.crop) press = setTimeout(() => {
        if (!g || g.kind !== "one" || g.moved) return;
        window.addEventListener("click", swallow, true);
        window.addEventListener("pointerup", () => setTimeout(unswallow, 400), { capture: true, once: true });
        if (navigator.vibrate) navigator.vibrate(15);
        pts.clear(); g = null; lastTap = null; // the sheet takes over: this finger is done
        drop();
        boardContext(b, p.x, p.y);
      }, 450);
    } else if (pts.size === 2) {
      drop(); // the first finger's element goes back: these are two fingers on the camera
      const [u, v] = [...pts.values()];
      lastTap = null;
      if (b.crop) {
        const st = b.crop;
        g = { kind: "croppinch", d: Math.hypot(u.x - v.x, u.y - v.y) || 1, e: st.e, g: boardGeometry(st.e) };
      } else {
        const mx = (u.x + v.x) / 2, my = (u.y + v.y) / 2;
        g = { kind: "pinch", d: Math.hypot(u.x - v.x, u.y - v.y) || 1, s: b.cam.s, wx: (mx - b.cam.x) / b.cam.s, wy: (my - b.cam.y) / b.cam.s };
      }
    }
  });
  stage.addEventListener("pointermove", (e) => {
    if (e.pointerType === "mouse") b.hover = { x: e.clientX, y: e.clientY };
    if (!pts.has(e.pointerId) || !g) return;
    const p = { x: e.clientX, y: e.clientY };
    pts.set(e.pointerId, p);
    if (g.kind === "pinch") {
      if (pts.size < 2) return;
      const [u, v] = [...pts.values()];
      const s = Math.min(BOARD_ZOOM_MAX, Math.max(b.minScale, (g.s * Math.hypot(u.x - v.x, u.y - v.y)) / g.d));
      b.cam = { s, x: (u.x + v.x) / 2 - g.wx * s, y: (u.y + v.y) / 2 - g.wy * s };
      return boardCamera(b);
    }
    if (g.kind === "croppinch") {
      if (pts.size < 2 || !b.crop) return;
      const [u, v] = [...pts.values()];
      const d = Math.hypot(u.x - v.x, u.y - v.y) || 1;
      return boardCropApply(b, boardCropZoomFixed(g.e, g.g, g.d / d));
    }
    if (g.kind === "idle") return;
    const dx = p.x - g.sx, dy = p.y - g.sy;
    if (!g.moved && Math.hypot(dx, dy) <= (b.touch ? 8 : 4)) return;
    g.moved = true;
    clearTimeout(press);
    if (b.grab) {
      b.grab.moved = true;
      if (b.grab.out && boardDragOut(b, p)) { pts.clear(); g = null; return; } // the system's drag has the pointer now
      if (b.grab.move) return b.grab.move(p, e);
    }
    stage.classList.add("panning");
    b.cam = { s: b.cam.s, x: g.cx + dx, y: g.cy + dy };
    boardCamera(b);
  });
  const end = (e) => {
    if (!pts.delete(e.pointerId)) return;
    clearTimeout(press);
    if (!pts.size) stage.classList.remove("panning");
    if (!g) return;
    if (g.kind === "pinch") { g = pts.size ? one([...pts.values()][0], true, 1) : null; return; }
    if (g.kind === "croppinch") { g = pts.size ? { kind: "idle" } : null; return; }
    if (g.kind === "idle") { g = pts.size ? g : null; return; }
    if (g.moved && g.button === 2) panned = performance.now(); // the context menu event of this release is not wanted
    const tapped = e.type === "pointerup" && !g.moved;
    const menuAt = tapped && g.menuAt; // a context menu that came with the press (see "contextmenu"): now that it was no drag
    if (b.grab) {
      if (e.type === "pointerup") b.grab.end(); else b.grab.cancel();
      b.grab = null;
      if (b.pending.size) boardArm(b); // a second from this release
    }
    if (tapped && b.touch && !b.picking && !b.crop && !g.handle) {
      const now = e.timeStamp; // when the finger lifted (a busy page may get to the two taps far apart)
      if (lastTap && now - lastTap.t < 300 && Math.hypot(e.clientX - lastTap.x, e.clientY - lastTap.y) < 32) {
        lastTap = null;
        boardDouble(b, boardHit(b, e.clientX, e.clientY));
      } else lastTap = { t: now, x: e.clientX, y: e.clientY };
    }
    g = null;
    if (menuAt) boardContext(b, menuAt.x, menuAt.y);
  };
  stage.addEventListener("pointerup", end);
  stage.addEventListener("pointercancel", end);
  stage.addEventListener("pointerleave", () => { if (!pts.size) b.hover = null; });
  stage.addEventListener("dblclick", (e) => {
    if (b.crop || b.touch || e.button !== 0 || e.shiftKey || e.ctrlKey || e.metaKey || boardInEditor(b, e.target)) return;
    boardDouble(b, boardHit(b, e.clientX, e.clientY));
  });
  stage.addEventListener("contextmenu", (e) => {
    if (boardInEditor(b, e.target)) return; // the system's menu: copy, paste
    e.preventDefault();
    if (b.crop) return;
    if (b.touch || performance.now() - panned < 300 || (g && g.moved)) return;
    // On a Mac (and Linux) the browser raises this with the press of the right button (and of Ctrl+click, a right click there), not
    // with its release as on Windows: the press may still become a pan, so the menu waits for the release without a move. A
    // Ctrl+click is no Ctrl-select there: what the press did to the selection and the grab is taken back.
    if (g && g.kind === "one" && pts.size) {
      if (g.ctrlSel) { drop(); boardSelect(b, g.ctrlSel); }
      g.menuAt = { x: e.clientX, y: e.clientY };
      return;
    }
    pts.clear(); g = null;
    drop();
    boardContext(b, e.clientX, e.clientY);
  });
}
/** A right click or a long press: the element there is selected (unless it already is), then the menu. */
function boardContext(b, x, y) {
  const el = boardHit(b, x, y);
  if (el && !b.sel.has(el.id)) boardSelect(b, b.picking ? [...b.sel, el.id] : [el.id]);
  boardMenu(b, el, x, y);
}
/** An element's (with the selection's) or the background's menu: the desktop's menu at the pointer, the phone's sheet. */
function boardMenu(b, el, x, y) {
  boardTextDone(b);
  const sel = boardSelected(b), n = sel.length, locked = b.locked;
  const undo = [
    [t("실행 취소"), "undo", () => boardUndo(b), { key: "Ctrl+Z", disabled: locked || !b.undo.length }],
    [t("다시 실행"), "redo", () => boardRedo(b), { key: "Ctrl+Shift+Z", disabled: locked || !b.redo.length }],
  ];
  const pics = el ? boardOutIds(b).length : 0; // the selected pictures with a file to copy
  const copy = pics ? [[pics > 1 ? t("복사 ({0})", pics) : t("복사"), "copy", () => boardCopy(b), { key: "Ctrl+C" }]] : [];
  const items = [
    ...(el && locked ? [ // a locked canvas: looking only
      ...(el.item ? [[t("아이템 열기"), "eye", () => boardOpenItem(b, el), { key: "Enter" }]] : []),
      ...copy,
      [t("여기에 맞추기"), "fit", () => boardFit(b, [el])],
      "-",
    ] : el ? [
      ...(el.item ? [[t("아이템 열기"), "eye", () => boardOpenItem(b, el), { key: "Enter" }]] : []),
      ...copy,
      [t("여기에 맞추기"), "fit", () => boardFit(b, boardSelected(b)), { key: "Space" }],
      ...boardTextEntries(b, el),
      "-",
      [t("맨 앞으로"), "toFront", () => boardOrder(b, true)],
      [t("맨 뒤로"), "toBack", () => boardOrder(b, false)],
      ...boardLayoutItems(b, x, y),
      ...(sel.some((x) => boardKind(x.e).flips) ? [
        [t("좌우로 뒤집기"), "flipH", () => boardFlip(b, 1), { key: "Alt+Shift+H" }],
        [t("상하로 뒤집기"), "flipV", () => boardFlip(b, 2), { key: "Alt+Shift+V" }],
      ] : []),
      [n > 1 ? t("보드에서 빼기 ({0})", n) : t("보드에서 빼기"), "remove", () => boardRemove(b), { key: "Delete" }],
      "-",
    ] : []),
    ...(!el && !locked && DESK() ? [...boardAddMenu(b, x, y), [t("텍스트 추가"), "textAdd", () => boardTextAdd(b, { x, y }), { key: "Ctrl+N" }], "-"] : []),
    ...undo,
    "-",
    [t("모두 선택"), "selectAll", () => boardSelectAll(b), { key: "Ctrl+A", disabled: locked || !b.els.length }],
    ...(DESK() || b.picking ? [] : [[t("선택"), "select", () => boardPick(b, true), { disabled: locked || !b.els.length }]]),
    ...(n ? [[t("선택 해제"), "close", () => { boardPick(b, false); boardSelect(b, []); }, DESK() ? { key: "Esc" } : {}]] : []),
    [t("전체 보기"), "fit", () => boardFit(b, null), n ? {} : { key: "Space" }],
    ...boardViewEntries(b),
    ...(DESK() ? deskBoardMenu() : []),
    "-",
    [t("보드 닫기"), "close", () => closeLayer(b.root)],
  ];
  if (DESK()) showMenu(x, y, items);
  else menuSheet(n > 1 && el ? t("{0}개 선택", n) : (el && el.item && el.item.name) || $("#bd-title", b.root).textContent || t("보드"), items);
}
/** The element's item in the viewer; arrows and swipes there walk the board's items, top to bottom. */
function boardOpenItem(b, el) {
  if (BOARD !== b || !el || !el.item) return;
  const seen = new Set(), list = [];
  for (const x of [...b.els].sort((p, q) => p.g.y - q.g.y || p.g.x - q.g.x)) if (x.item && !seen.has(x.item.id)) { seen.add(x.item.id); list.push(x.item); }
  openViewer(list.findIndex((i) => i.id === el.item.id), { list });
}
function boardKey(b, e) {
  if (!boardFront(b)) return; // a viewer or a sheet over the board has the keys
  if (DESK() && DK.menu) return;
  if (b.edit) return boardTextKey(b, e);
  if (isTyping(e.target) && (e.key !== "Escape" || e.target.value)) return; // the drawer's search field (Esc clears it first)
  const onButton = e.target.closest && e.target.closest("button");
  const ctrl = e.ctrlKey || e.metaKey;
  // (a layout without Latin letters, a Korean input method: by the key's place)
  const is = (c) => e.key.toLowerCase() === c || (!/^[a-z]$/i.test(e.key) && e.code === "Key" + c.toUpperCase());
  b.keyShift = e.shiftKey;
  if (b.crop) { // the crop mode takes Enter (done) and Esc (cancel) only
    let run = null;
    if (e.key === "Enter" && !onButton && !composing(e)) run = () => boardCropFinish(b, true);
    else if (e.key === "Escape" && !composing(e)) run = () => boardCropFinish(b, false);
    if (!run) return;
    e.preventDefault();
    e.stopPropagation();
    run();
    return;
  }
  // C, V and Shift+V held for a drag (no Ctrl: copy and paste stay as they are)
  if (!ctrl && !e.altKey && !e.metaKey) {
    if (!e.shiftKey && is("c")) { b.keyC = true; e.preventDefault(); return; }
    if (is("v")) { b.keyV = true; e.preventDefault(); return; }
  }
  let run = null;
  if (ctrl && !e.altKey && is("z")) run = () => (e.shiftKey ? boardRedo(b) : boardUndo(b));
  else if (ctrl && !e.altKey && !e.shiftKey && is("a")) run = () => boardSelectAll(b);
  else if (ctrl && !e.altKey && is("g")) run = () => { if (!e.repeat) (e.shiftKey ? boardUngroup : boardGroup)(b); };
  else if (boardLayoutKey(e, is)) run = () => { if (!e.repeat) boardLayout(b, boardLayoutKey(e, is)); };
  else if (!ctrl && e.altKey && e.shiftKey && (e.code === "KeyH" || e.code === "KeyV")) run = () => { if (!e.repeat) boardFlip(b, e.code === "KeyH" ? 1 : 2); };
  else if (!ctrl && !e.altKey && (e.key === "Delete" || e.key === "Backspace")) run = () => boardRemove(b);
  else if (ctrl && e.altKey && e.shiftKey && is("c") && boardCropCanStart(b)) run = () => { if (!e.repeat) boardCropStart(b); };
  else if (ctrl && !e.altKey && e.shiftKey && is("c") && boardCroppedSelected(b).length) run = () => { if (!e.repeat) boardResetCrop(b); };
  else if (ctrl && !e.altKey && !e.shiftKey && is("c") && boardOutIds(b).length) run = () => { if (!e.repeat) boardCopy(b); }; // (inside the key press: the browser asks for it)
  else if (DESK() && ctrl && !e.altKey && !e.shiftKey && is("v")) run = () => { if (!e.repeat) boardDeskPaste(b, boardAddAt(b, b.hover)); }; // (the browser: its paste event)
  else if (e.key === " " && !onButton && !ctrl && !e.altKey) run = () => { if (!e.repeat) boardFit(b, boardSelected(b)); };
  else if (e.key === "Enter" && !onButton && !composing(e)) run = () => boardEnter(b);
  else if (e.key === "Escape" && !composing(e)) {
    // Esc first gives up a drag, then the drawer, then the selection; the desktop's board closes on the second one after that.
    if (boardDragging(b)) run = () => b.grab.cancel();
    else if (b.drawer) run = () => closeLayer(b.drawer.el);
    else if (b.sel.size || b.picking) run = () => { b.escAt = -1e9; b.picking = false; boardSelect(b, []); };
    else if (DESK()) run = () => {
      if (e.repeat) return;
      if (performance.now() - b.escAt < 2500) return closeTop();
      b.escAt = performance.now();
      toast(t("Esc를 한 번 더 누르면 보드를 닫습니다"), "", 2400);
    };
  }
  run = run || boardTextShortcut(b, e, is);
  if (!run) return;
  e.preventDefault();
  e.stopPropagation();
  run();
}
/** A change of the library (sync, another screen) draws the board again; a preview that came is put on its nodes. */
function boardEvent(b, ev) {
  if (BOARD !== b) return;
  if (ev.t === "library") {
    for (const [a, c] of ev.replaced || []) if (a === b.id) { b.id = c; boardViewStore(b); }
    clearTimeout(b.loadTimer);
    b.loadTimer = setTimeout(() => boardLoad(b), 150);
  } else if (ev.t === "blob") {
    for (const node of b.nodes.values()) {
      const it = node.el.item;
      if (node.img && it && (it.id === ev.id || (it.members || []).includes(ev.id))) boardThumb(b, node);
    }
  } else if (ev.t === "closed") closeLayer(b.root);
}
