// ------------------------------------------------------------------ the mood board screen: editing
// Selection, dragging, the handles, flip / layer order / removal, undo and the batched commit, on top of 8-board.js.
//
// What the screen shows of an element is the last of: `src` (what board_get said), `sent` (being written), `pending`
// (to be written) and `live` (under the pointer right now); null in the last three means removed. An edit goes through
// `boardChange` (one undo step); a gesture shows itself in `live` and calls `boardChange` when it is released. What is
// pending is written as one `board_edit` a second after the last change, when the board closes and when the page is
// hidden. Undo and redo are edits too: they are written like any other.

const BOARD_SAVE_MS = 1000;      // written this long after the last change
const BOARD_UNDO = 200;          // steps kept while the board is open
const BOARD_MIN_W = 40;          // a resize stops here (units: 4 px at 100 %)
const BOARD_MAX_W = 10000000;
const BOARD_MAX_XY = 100000000;
const BOARD_TEXT_SIZE = [10, 100000];
const BOARD_Z = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz"; // in ASCII order
/** Writes of every board, one after the other (a board opened again waits for the last one of the closed one). */
let boardWrites = Promise.resolve();

// ---------------------------------------------------------------- elements
const boardClamp = (v, lo, hi) => Math.min(hi, Math.max(lo, v));
const boardCoord = (v) => boardClamp(Math.round(v), -BOARD_MAX_XY, BOARD_MAX_XY) || 0; // (no -0)
const boardAngle = (r) => ((Math.round(r) % 36000) + 36000) % 36000;
/** An element as board_get gives it: no stamp, no empty fields, keys in one order. */
function boardNorm(e) {
  const out = {};
  for (const k of Object.keys(e).sort()) if (k !== "h" && k !== "del" && e[k]) out[k] = e[k];
  return out;
}
const boardSame = (a, b) => JSON.stringify(a && boardNorm(a)) === JSON.stringify(b && boardNorm(b));
/** The element `eid` as it is now (without what a gesture holds): null when the board has none. */
function boardElement(b, eid) {
  for (const m of [b.pending, b.sent]) if (m.has(eid)) return m.get(eid);
  return b.src.get(eid) || null;
}

// ---------------------------------------------------------------- edits, undo
/**
 * One edit: `changes` maps element ids to the whole new element, or null to remove it. It is shown at once, makes one
 * undo step and is written with the others. The one door for every change of a board (align, text, adding...).
 * False: nothing differed.
 */
function boardChange(b, changes) {
  const step = new Map();
  for (const [eid, next] of changes) {
    const before = boardElement(b, eid), after = next ? boardNorm(next) : null;
    if (!boardSame(before, after)) step.set(eid, { before, after });
  }
  if (!step.size) { boardDraw(b); return false; }
  b.undo.push(step);
  if (b.undo.length > BOARD_UNDO) b.undo.shift();
  b.redo = [];
  boardStep(b, step, "after");
  return true;
}
function boardStep(b, step, side) {
  for (const [eid, s] of step) {
    if (s.before && s.after && !boardElement(b, eid)) continue; // removed on another device since: a move does not bring it back
    b.pending.set(eid, s[side]);
  }
  boardDraw(b);
  boardArm(b);
}
function boardUndo(b) {
  const step = !b.locked && !boardDragging(b) && b.undo.pop();
  if (!step) return;
  b.redo.push(step);
  boardStep(b, step, "before");
}
function boardRedo(b) {
  const step = !b.locked && !boardDragging(b) && b.redo.pop();
  if (!step) return;
  b.undo.push(step);
  boardStep(b, step, "after");
}

// ---------------------------------------------------------------- the batched commit
function boardArm(b) {
  clearTimeout(b.saveTimer);
  b.saveTimer = setTimeout(() => (boardDragging(b) ? boardArm(b) : boardCommit(b)), BOARD_SAVE_MS);
}
/** Write what is pending now, as one commit. */
function boardCommit(b) {
  clearTimeout(b.saveTimer);
  if (!b.pending.size) return;
  const batch = b.pending, id = b.id;
  b.pending = new Map();
  for (const [eid, e] of batch) b.sent.set(eid, e);
  boardWrites = boardWrites.then(() => boardSend(b, id, batch)).catch((e) => console.error("board save", e));
}
async function boardSend(b, id, batch) {
  const send = (entries) => {
    const put = {}, del = [];
    for (const [eid, e] of entries) if (e) put[eid] = e; else del.push(eid);
    return DS.boardEdit(id, put, del);
  };
  const failed = new Set();
  try { await send(batch); } catch (e) {
    console.warn("board save", e);
    // One element the board may not take back (an item behind a closed lock, say) must not hold up the others.
    if (batch.size === 1) failed.add([...batch.keys()][0]);
    else for (const one of batch) await send([one]).catch(() => failed.add(one[0]));
  }
  for (const [eid, e] of batch) {
    if (!failed.has(eid)) { if (e) b.src.set(eid, e); else b.src.delete(eid); }
    if (b.sent.get(eid) === e) b.sent.delete(eid);
  }
  if (!DS.ready()) return; // the library closed meanwhile
  if (failed.size) toast(t("보드의 변경 일부를 저장하지 못했습니다"), "err");
  if (BOARD !== b) return;
  b.gen++; // a read that started before the write is out of date
  if (failed.size) boardDraw(b);
  clearTimeout(b.loadTimer);
  b.loadTimer = setTimeout(() => boardLoad(b), 150);
}
/** The board closes or the page is hidden: a drag ends where it is, and everything is written now. */
function boardFlush(b) {
  if (b.grab) { b.grab.end(); b.grab = null; }
  boardCommit(b);
}

// ---------------------------------------------------------------- selection
function boardSelect(b, ids) {
  b.sel = new Set(b.locked ? [] : boardWholeGroups(b.els, boardGroupGet(b), ids)); // a group is selected whole (8b); a locked canvas has no selection, so nothing that acts on one
  boardSelection(b);
}
function boardToggle(b, eid) {
  if (!b.sel.has(eid)) return boardSelect(b, [...b.sel, eid]);
  const whole = new Set(boardWholeGroups(b.els, boardGroupGet(b), [eid]));
  boardSelect(b, [...b.sel].filter((x) => !whole.has(x)));
}
const boardSelectAll = (b) => boardSelect(b, b.els.map((el) => el.id));
/** The selected elements, bottom layer first. */
const boardSelected = (b) => b.els.filter((el) => b.sel.has(el.id));
/** The selection changed: outlines, handles, the phone's bar. */
function boardSelection(b) {
  for (const [eid, node] of b.nodes) node.dom.classList.toggle("bd-on", b.sel.has(eid));
  boardFrame(b);
  boardBar(b);
  boardTextStrip(b);
}
/** The phone's "선택" mode: a tap adds or takes out; the handles come back when it ends. */
function boardPick(b, on) {
  b.picking = on && !b.locked;
  boardSelection(b);
}
/** The frame around the selection, in world px: one element's own (turned) box, or the upright box around several. */
function boardBox(sel) {
  if (sel.length === 1) { const g = sel[0].g; return { cx: g.x + g.w / 2, cy: g.y + g.h / 2, w: g.w, h: g.h, r: g.r }; }
  let x0 = Infinity, y0 = Infinity, x1 = -Infinity, y1 = -Infinity;
  for (const { g } of sel) { x0 = Math.min(x0, g.x0); y0 = Math.min(y0, g.y0); x1 = Math.max(x1, g.x1); y1 = Math.max(y1, g.y1); }
  return { cx: (x0 + x1) / 2, cy: (y0 + y1) / 2, w: x1 - x0, h: y1 - y0, r: 0 };
}
/** The handles, over the pictures and the same size at every zoom (a small selection gets a wider frame, so it can still be dragged). */
function boardFrame(b) {
  const f = b.frameEl, sel = b.sel.size && !b.picking && !b.edit && !b.crop ? boardSelected(b) : [];
  f.hidden = !sel.length;
  if (!sel.length) return;
  const box = boardBox(sel), { s, x, y } = b.cam, min = b.touch ? 64 : 44;
  const w = Math.max(min, box.w * s), h = Math.max(min, box.h * s);
  const st = f.style;
  st.left = box.cx * s + x - w / 2 + "px";
  st.top = box.cy * s + y - h / 2 + "px";
  st.width = w + "px";
  st.height = h + "px";
  st.transform = box.r ? `rotate(${box.r}deg)` : "";
}

// ---------------------------------------------------------------- gestures (the left button, one finger)
const boardWorld = (b, p) => ({ x: (p.x - b.cam.x) / b.cam.s, y: (p.y - b.cam.y) / b.cam.s });
/** Is something being moved, sized, turned or swept right now? */
const boardDragging = (b) => !!(b.grab && b.grab.moved);

/**
 * What a press at `p` takes hold of: {move(p, ev)?, end(), cancel(), moved}. Without `move` a drag pans the camera and
 * only `end` (a tap) is used. `moved` is set by the caller once the pointer left its spot.
 */
function boardGrab(b, e, p) {
  if (b.locked) return null; // a drag pans
  if (b.crop) return boardCropGrab(b, e, p); // the crop mode's handles, frame and pan
  const keyCrop = boardCropKeyGrab(b, e, p); // C + drag, V + drag and Shift+V + drag
  if (keyCrop) return keyCrop;
  const handle = e.target.closest && e.target.closest(".bd-h");
  if (handle) return boardResizeGrab(b, handle.dataset.h, p);
  const hit = boardHit(b, p.x, p.y), add = e.shiftKey || e.ctrlKey || e.metaKey;
  const idle = { moved: false, end() {}, cancel() {} };
  if (b.touch) {
    // A finger moves an element; in "선택" mode only a selected one, so that a drag elsewhere still pans.
    const tap = () => { if (!hit) boardSelect(b, []); else if (b.picking) boardToggle(b, hit.id); else boardSelect(b, [hit.id]); };
    if (!hit || (b.picking && !b.sel.has(hit.id))) return { ...idle, end() { if (!this.moved) tap(); } };
    return boardMoveGrab(b, p, tap, () => { if (!b.sel.has(hit.id)) boardSelect(b, [hit.id]); });
  }
  if (!hit) return boardSweepGrab(b, p, add);
  if (add) {
    boardToggle(b, hit.id);
    if (!b.sel.has(hit.id)) return { ...idle, move() {} };
  } else if (!b.sel.has(hit.id)) boardSelect(b, [hit.id]);
  const grab = boardMoveGrab(b, p, () => { if (!add) boardSelect(b, [hit.id]); });
  grab.out = e.pointerType === "mouse" && !!DS.caps.dragOut; // past the window's edge it takes the files out (below)
  // The shell watches the real pointer and starts the system drag when it leaves the window (7-desktop.js DRAG_OUT).
  const outIds = grab.out ? boardOutIds(b) : [];
  if (outIds.length) {
    Object.assign(DRAG_OUT, { stop: () => { if (b.grab === grab) { grab.cancel(); b.grab = null; } }, over: null, drop: null, note: "", quiet: false });
    DS.dragWatch(outIds);
  }
  return grab;
}
/** A gesture that changes elements: `shape(start, p, ev)` answers the changed ones for the pointer at `p`. */
function boardShapeGrab(b, shape, { tap, begin } = {}) {
  let start = null, done = false;
  return {
    moved: false,
    move(p, ev) {
      if (done) return;
      if (!start) {
        if (begin) begin();
        start = boardSelected(b).map((el) => ({ id: el.id, e: el.e, g: el.g }));
      }
      b.live = shape(start, p, ev);
      boardLive(b);
    },
    end() {
      if (done) return;
      done = true;
      if (!this.moved) { if (tap) tap(); return; }
      const changes = b.live;
      b.live = new Map();
      boardChange(b, changes);
      boardVisible(b);
      boardLod(b);
    },
    cancel() {
      if (done) return;
      done = true;
      if (!b.live.size) return;
      b.live = new Map();
      boardDraw(b);
    },
  };
}
/** The gesture's elements on screen. */
function boardLive(b) {
  for (const [eid, e] of b.live) {
    const el = b.byId.get(eid);
    if (!el) continue;
    el.e = e;
    el.g = boardGeometry(e);
    const node = b.nodes.get(eid);
    if (node) boardApply(b, node);
  }
  boardFrame(b);
}
function boardMoveGrab(b, p0, tap, begin) {
  const w0 = boardWorld(b, p0);
  return boardShapeGrab(b, (start, p) => {
    const w = boardWorld(b, p), dx = Math.round((w.x - w0.x) * BOARD_UNIT), dy = Math.round((w.y - w0.y) * BOARD_UNIT);
    return new Map(start.map(({ id, e }) => [id, { ...e, x: boardCoord((e.x || 0) + dx), y: boardCoord((e.y || 0) + dy) }]));
  }, { tap, begin });
}
/** A handle: a corner sizes the selection about the opposite corner (aspect kept), `rot` turns it about its middle. */
function boardResizeGrab(b, handle, p0) {
  const box = boardBox(boardSelected(b)), w0 = boardWorld(b, p0);
  const rad = (box.r * Math.PI) / 180, cos = Math.cos(rad), sin = Math.sin(rad);
  /** The element moved to the centre (cx, cy), world px, at `k` times its size, with `more` fields. */
  const place = ({ e, g }, cx, cy, k, more) => {
    const w = k === 1 ? e.w : boardClamp(Math.round(e.w * k), 1, BOARD_MAX_W);
    const kind = boardKind(e);
    return { ...e, w, x: boardCoord(cx * BOARD_UNIT - w / 2), y: boardCoord(cy * BOARD_UNIT - (g.h * k * BOARD_UNIT) / 2), ...(k !== 1 && kind.resize ? kind.resize(e, k) : {}), ...more };
  };
  if (handle === "rot") {
    const a0 = Math.atan2(w0.y - box.cy, w0.x - box.cx);
    return boardShapeGrab(b, (start, p, ev) => {
      const w = boardWorld(b, p);
      let turn = ((Math.atan2(w.y - box.cy, w.x - box.cx) - a0) * 180) / Math.PI;
      // Shift: steps of 15° (one element: of its own angle). A finger has no Shift: it catches near a step.
      const base = start.length === 1 ? box.r : 0, to = base + turn, step = Math.round(to / 15) * 15;
      if (ev.shiftKey || (b.touch && Math.abs(to - step) <= 3)) turn = step - base;
      const c = Math.cos((turn * Math.PI) / 180), s = Math.sin((turn * Math.PI) / 180);
      return new Map(start.map((el) => {
        const dx = el.g.x + el.g.w / 2 - box.cx, dy = el.g.y + el.g.h / 2 - box.cy;
        return [el.id, place(el, box.cx + dx * c - dy * s, box.cy + dx * s + dy * c, 1, { r: boardAngle(el.g.r * 100 + turn * 100) })];
      }));
    });
  }
  const sx = handle.includes("e") ? 1 : -1, sy = handle.includes("s") ? 1 : -1;
  const hx = (sx * box.w) / 2, hy = (sy * box.h) / 2;
  const dx = 2 * (hx * cos - hy * sin), dy = 2 * (hx * sin + hy * cos); // from the fixed corner to the dragged one
  const ax = box.cx - dx / 2, ay = box.cy - dy / 2, len = dx * dx + dy * dy || 1;
  const along = (w) => ((w.x - ax) * dx + (w.y - ay) * dy) / len;
  const s0 = along(w0); // (the press is not exactly on the corner)
  return boardShapeGrab(b, (start, p) => {
    let lo = 0, hi = Infinity;
    for (const { e } of start) {
      const kind = boardKind(e), [least, most] = kind.stretch ? kind.stretch(e) : [0, Infinity];
      lo = Math.max(lo, Math.min(1, BOARD_MIN_W / e.w), least);
      hi = Math.min(hi, BOARD_MAX_W / e.w, most);
    }
    const k = boardClamp(1 + along(boardWorld(b, p)) - s0, lo, hi);
    return new Map(start.map((el) => [el.id, place(el, ax + (el.g.x + el.g.w / 2 - ax) * k, ay + (el.g.y + el.g.h / 2 - ay) * k, k)]));
  });
}
/** A mouse drag on empty space: the box takes every element it touches (Shift or Ctrl: added to the selection). */
function boardSweepGrab(b, p0, add) {
  const w0 = boardWorld(b, p0), before = [...b.sel];
  let done = false;
  const hide = () => { done = true; b.marqueeEl.hidden = true; };
  return {
    moved: false,
    move(p) {
      if (done) return;
      const a = { x: w0.x * b.cam.s + b.cam.x, y: w0.y * b.cam.s + b.cam.y }, st = b.marqueeEl.style;
      b.marqueeEl.hidden = false;
      st.left = Math.min(a.x, p.x) + "px";
      st.top = Math.min(a.y, p.y) + "px";
      st.width = Math.abs(p.x - a.x) + "px";
      st.height = Math.abs(p.y - a.y) + "px";
      const w = boardWorld(b, p), rect = [Math.min(w0.x, w.x), Math.min(w0.y, w.y), Math.max(w0.x, w.x), Math.max(w0.y, w.y)];
      boardSelect(b, [...(add ? before : []), ...b.els.filter((el) => boardTouches(el.g, rect)).map((el) => el.id)]);
    },
    end() {
      if (done) return;
      hide();
      if (!this.moved && !add) boardSelect(b, []);
    },
    cancel() { if (!done) { hide(); boardSelect(b, before); } },
  };
}
/** Do the (turned) element and the upright rectangle [x0, y0, x1, y1] overlap? */
function boardTouches(g, [x0, y0, x1, y1]) {
  if (g.x1 < x0 || g.x0 > x1 || g.y1 < y0 || g.y0 > y1) return false;
  if (!g.r) return true;
  const cx = g.x + g.w / 2, cy = g.y + g.h / 2, a = (g.r * Math.PI) / 180, c = Math.cos(a), s = Math.sin(a);
  const corners = [[x0, y0], [x1, y0], [x0, y1], [x1, y1]].map(([x, y]) => [(x - cx) * c + (y - cy) * s, (y - cy) * c - (x - cx) * s]);
  return [[0, g.w / 2], [1, g.h / 2]].every(([i, half]) => Math.min(...corners.map((q) => q[i])) <= half && Math.max(...corners.map((q) => q[i])) >= -half);
}

// ---------------------------------------------------------------- dragging out of the window (desktop)
/** The originals are decrypted ahead once a drag comes this near the window's edge (px): a drag inside the board writes none. */
const BOARD_OUT_NEAR = 64;
/** The items of the selected pictures that have a file to hand out (a clip: its original). Texts and groups have none. */
function boardOutIds(b) {
  const has = (it) => !!it && (!!it.clip || (it.file && it.ext !== "url") || isLink(it)); // a link goes as a .url
  return [...new Set(boardSelected(b).filter((el) => has(el.item)).map((el) => el.item.id))];
}
/**
 * Ctrl/⌘+C and the menu's "복사": the selected pictures' originals to the clipboard, as from the grid. The desktop copies
 * the files (`copyItems`, a clip its original); the browser one picture (5b-clipboard.js). False when nothing selected has a file.
 */
function boardCopy(b) {
  const ids = boardOutIds(b);
  if (!ids.length) return false;
  if (DESK()) copyItems(ids);
  else if (ids.length > 1) toast(t("웹에서는 한 번에 한 장만 복사할 수 있습니다"));
  else copyItem(entryOf(ids[0]) || boardSelected(b).find((el) => el.item && el.item.id === ids[0]).item);
  return true;
}
/**
 * A move that left the window with pictures in the selection: they stay where they were and their originals go to the
 * system's drag, as the same items dragged out of the grid (plain copies). True when it did.
 */
function boardDragOut(b, p) {
  const out = p.x < 0 || p.y < 0 || p.x > innerWidth || p.y > innerHeight;
  const near = out || Math.min(p.x, p.y, innerWidth - p.x, innerHeight - p.y) < BOARD_OUT_NEAR;
  if (!near) return false;
  const ids = boardOutIds(b);
  if (!ids.length) return false;
  if (!out) {
    if (!b.grab.prepared) { b.grab.prepared = true; DS.prepareDrag(ids); }
    return false;
  }
  b.grab.cancel();
  b.grab = null;
  DRAG_OUT.stop = null;
  DS.dragTrace("board: the page saw the pointer leave");
  DS.dragWatch(ids, true); // unless the shell's watch already started it; the result comes as an event
  return true;
}

// ---------------------------------------------------------------- flip, layer order, removal
/** Mirror the selected elements that can be (pictures) as seen on screen (a turned one turns the other way). `bit`: 1 left-right, 2 up-down. */
function boardFlip(b, bit) {
  boardChange(b, new Map(boardSelected(b).filter((el) => boardKind(el.e).flips).map((el) => [el.id, { ...el.e, f: (el.e.f || 0) ^ bit, r: boardAngle(36000 - (el.e.r || 0)) }])));
}
/** The selected pictures with a crop: what "자르기 되돌리기" works on. */
const boardCroppedSelected = (b) => boardSelected(b).filter((el) => el.e.t === "img" && el.e.crop);
/**
 * Clear the selected pictures' crop and widen each box to the whole picture, keeping the part shown where it was on
 * screen and at the same size (turned and flipped boxes alike). The whole picture's aspect is `ar × crop w ÷ crop h`;
 * no item is needed, so a deleted or locked cell resets too. One edit, one undo step.
 */
function boardResetCrop(b) {
  if (b.locked || b.edit || b.crop) return false;
  const els = boardCroppedSelected(b);
  if (!els.length) return false;
  const changes = els.map((el) => {
    const e = el.e, g = el.g, f = e.f || 0, [cx, cy, cw, ch] = e.crop;
    const ar = e.ar || 10000, nw = boardClamp(Math.round((e.w * 10000) / cw), 1, BOARD_MAX_W);
    const nar = boardClamp(Math.round((ar * cw) / ch), 1, BOARD_MAX_AR);
    const nwW = nw / BOARD_UNIT, nwH = (nwW * nar) / 10000;
    // The shown part's middle in the new box (its own axes): flipped when the box is, before the box's turn.
    const fx = f & 1 ? 1 - (cx + cw / 2) / 10000 : (cx + cw / 2) / 10000;
    const fy = f & 2 ? 1 - (cy + ch / 2) / 10000 : (cy + ch / 2) / 10000;
    const lx = (fx - 0.5) * nwW, ly = (fy - 0.5) * nwH;
    const a = (g.r * Math.PI) / 180, cos = Math.cos(a), sin = Math.sin(a);
    const dx = lx * cos - ly * sin, dy = lx * sin + ly * cos; // the old middle from the new box's middle
    const next = {
      ...e, w: nw, ar: nar,
      x: boardCoord((g.x + g.w / 2 - dx - nwW / 2) * BOARD_UNIT),
      y: boardCoord((g.y + g.h / 2 - dy - nwH / 2) * BOARD_UNIT),
    };
    delete next.crop;
    return [el.id, next];
  });
  return boardChange(b, new Map(changes));
}
/** A layer key above `z`, and one below it (null: there is none). Keys are letters and digits, compared as text. */
function boardZAbove(z) {
  for (let i = z.length - 1; i >= 0; i--) { const d = BOARD_Z.indexOf(z[i]); if (d < 61) return z.slice(0, i) + BOARD_Z[d + 1]; }
  return z + "1";
}
function boardZBelow(z) {
  for (let i = z.length - 1; i >= 0; i--) { const d = BOARD_Z.indexOf(z[i]); if (d > 1) return z.slice(0, i) + BOARD_Z[d - 1]; }
  const one = z.indexOf("1");
  if (one >= 0) return z.slice(0, one) + "0V";
  return z.length > 1 ? z.slice(0, -1) : null;
}
/** The selection to the front or to the back, its own order kept; only the selected elements are written. */
function boardOrder(b, front) {
  const sel = boardSelected(b), rest = b.els.filter((el) => !b.sel.has(el.id)), n = sel.length;
  if (!n || !rest.length || (front ? b.els.slice(-n) : b.els.slice(0, n)).every((el) => b.sel.has(el.id))) return;
  let z = (front ? rest[rest.length - 1] : rest[0]).e.z || "a0";
  const keyed = (front ? sel : [...sel].reverse()).map((el) => [el, (z = z && (front ? boardZAbove(z) : boardZBelow(z)))]);
  let changes = keyed.map(([el, key]) => [el.id, { ...el.e, z: key }]);
  // No key left below, or one too long: every element gets a new one.
  if (keyed.some(([, key]) => !key || key.length > 64)) {
    const order = front ? [...rest, ...sel] : [...sel, ...rest];
    changes = order.map((el, i) => [el.id, { ...el.e, z: "m" + [3844, 62, 1].map((d) => BOARD_Z[Math.floor(i / d) % 62]).join("") }]);
  }
  boardChange(b, new Map(changes));
}
/** Take the selection off the board (the items stay in the library). */
function boardRemove(b) {
  if (!b.sel.size) return;
  const ids = [...b.sel];
  boardSelect(b, []);
  boardChange(b, new Map(ids.map((eid) => [eid, null])));
}

// ---------------------------------------------------------------- the phone's bar
/** Under the board on the phone and in a browser (the desktop app has the keys and the menu): a text, undo, redo, what the selection can do; locked, the way out. */
function boardBar(b) {
  const bar = b.barEl;
  if (!bar) return;
  const sel = b.sel.size ? boardSelected(b) : [], one = sel.length === 1 && sel[0].item, text = sel.length === 1 && boardKind(sel[0].e).edits;
  const pics = sel.filter((el) => boardKind(el.e).grays);
  const btn = (act, icon, label, off) => `<button class="rbtn plain st" data-act="${act}" aria-label="${label}" title="${label}" ${off ? "disabled" : ""}>${ico(icon)}</button>`;
  const html = b.locked ? btn("unlock", "lock", t("잠금 해제")) + btn("more", "more", t("더 보기")) :
    (sel.length || b.picking ? "" : btn("add", "plus", t("스크랩북에서 넣기")) + btn("text", "textAdd", t("텍스트 추가"))) +
    btn("undo", "undo", t("실행 취소"), !b.undo.length) + btn("redo", "redo", t("다시 실행"), !b.redo.length) +
    (sel.length > 1 ? btn("layout", "arrange", t("정렬·배치")) : "") +
    (boardCanGroup(b, sel) ? btn("group", "group", t("그룹으로 묶기")) : boardHasGroup(b, sel) ? btn("ungroup", "ungroup", t("그룹 풀기")) : "") + // (one group more: the menu has both)
    (pics.length ? btn("gray", "contrast", t("흑백")) : "") +
    (sel.length ? btn("front", "toFront", t("맨 앞으로")) + btn("back", "toBack", t("맨 뒤로")) + btn("remove", "remove", t("보드에서 빼기")) : "") +
    (one ? btn("open", "eye", t("아이템 열기")) : text ? btn("edit", "edit", t("텍스트 고치기")) : "") +
    btn("more", "more", t("더 보기")) +
    (b.picking ? btn("done", "check", t("완료")) : sel.length ? btn("clear", "close", t("선택 해제")) : "");
  if (b.barHtml === html) return;
  b.barHtml = html;
  bar.innerHTML = html;
}
function boardBarClick(b, e) {
  const act = e.target.closest("[data-act]");
  if (!act) return;
  const run = {
    add: () => boardDrawer(b),
    text: () => boardTextAdd(b), edit: () => boardTextEdit(b, boardPrimary(b).id), gray: () => boardGraySelected(b), unlock: () => boardLock(b, false),
    undo: () => boardUndo(b), redo: () => boardRedo(b), front: () => boardOrder(b, true), back: () => boardOrder(b, false), remove: () => boardRemove(b),
    open: () => boardOpenItem(b, boardPrimary(b)), more: () => boardMenu(b, boardPrimary(b), 0, 0), done: () => boardPick(b, false), clear: () => boardSelect(b, []),
    layout: () => boardLayoutMenu(b, 0, 0), group: () => boardGroup(b), ungroup: () => boardUngroup(b),
  }[act.dataset.act];
  if (run) run();
}
/** The element "아이템 열기" and the menu speak of: the only selected one, the selected one under the pointer, else the topmost. */
function boardPrimary(b) {
  const sel = boardSelected(b);
  if (sel.length < 2) return sel[0] || null;
  const under = b.hover && boardHit(b, b.hover.x, b.hover.y);
  return sel.find((el) => under && el.id === under.id) || [...sel].reverse().find((el) => el.item) || sel[sel.length - 1];
}
