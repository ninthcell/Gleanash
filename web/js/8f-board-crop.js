// ------------------------------------------------------------------ the mood board screen: cropping pictures
// `crop = [x, y, w, h]` is the shown part of the picture, with the picture's width and height each taken as
// 10,000, before flip and turn; the whole picture is stored as none. The element's box is always the shown (cropped)
// shape. C + drag takes a rectangle off one picture, the crop mode (Ctrl+Alt+Shift+C, menu, phone) sizes and moves the
// frame over the whole dimmed picture, V + drag moves the picture inside a fixed frame and Shift+V + drag sizes the
// picture inside it. Every finished gesture is one edit in 8a-board-edit.js.

const BOARD_CROP_UNIT = 10000;
const BOARD_CROP_MIN = 100;       // 1 % of a picture side, the smallest crop
const BOARD_CROP_HANDLES = ["nw", "n", "ne", "e", "se", "s", "sw", "w"];

/** Is `el` a picture with a preview (the only kind crop mode and C / V drags work on)? */
const boardCropPicture = (el) => !!(el && el.e && el.e.t === "img" && el.item && el.item.has_thumb && !el.hidden);
/** May the crop mode start now (one picture with a preview selected)? */
function boardCropCanStart(b) {
  if (!b || b.locked || b.edit || b.crop) return false;
  const sel = boardSelected(b);
  return sel.length === 1 && boardCropPicture(sel[0]);
}
/** The element's crop, or the whole picture. */
const boardCropOf = (e) => (e.crop && e.crop.length === 4 ? e.crop.slice() : [0, 0, BOARD_CROP_UNIT, BOARD_CROP_UNIT]);
/** `e` with the crop `rect` (rounded and clamped); the whole picture leaves `crop` out. */
function boardCropField(e, rect) {
  const [x, y, w, h] = rect.map((v) => boardClamp(Math.round(v), 0, BOARD_CROP_UNIT));
  const out = { ...e };
  if (x === 0 && y === 0 && w === BOARD_CROP_UNIT && h === BOARD_CROP_UNIT) delete out.crop;
  else out.crop = [x, y, w, h];
  return out;
}
/** The picture's height ÷ width × 10,000 (without its crop): the item's dimensions, the preview's, else from `ar`. */
function boardCropAspect(b, el) {
  const it = el && el.item, e = el && el.e;
  if (it && it.width > 0 && it.height > 0) return boardClamp(Math.round((it.height * BOARD_CROP_UNIT) / it.width), 1, BOARD_MAX_AR);
  const node = el && b && b.nodes.get(el.id), img = node && node.img;
  if (img && img.naturalWidth > 0 && img.naturalHeight > 0) return boardClamp(Math.round((img.naturalHeight * BOARD_CROP_UNIT) / img.naturalWidth), 1, BOARD_MAX_AR);
  const c = boardCropOf(e), ar = (e && e.ar) || BOARD_CROP_UNIT;
  return boardClamp(Math.round((ar * c[2]) / c[3]), 1, BOARD_MAX_AR);
}
/** The least crop width: 1 % of the picture, and a box at least BOARD_MIN_W wide. */
function boardCropMinWidth(e, g) {
  const c = boardCropOf(e);
  const box = (BOARD_MIN_W / BOARD_UNIT) / Math.max(1e-6, g.w) * c[2]; // world px -> crop units
  return Math.max(BOARD_CROP_MIN, Math.ceil(box));
}
/** Where picture point (u, v) is in world px under `e` and its geometry `g`. */
function boardCropPoint(e, g, u, v) {
  const c = boardCropOf(e), f = e.f || 0;
  let lx = ((u - c[0]) / c[2]) * g.w, ly = ((v - c[1]) / c[3]) * g.h;
  if (f & 1) lx = g.w - lx;
  if (f & 2) ly = g.h - ly;
  const a = (g.r * Math.PI) / 180, cos = Math.cos(a), sin = Math.sin(a), dx = lx - g.w / 2, dy = ly - g.h / 2;
  return { x: g.x + g.w / 2 + dx * cos - dy * sin, y: g.y + g.h / 2 + dx * sin + dy * cos };
}
/** `e` with the new crop `rect`, its box placed and sized so the picture stays where it was on screen. */
function boardCropFit(e, g, rect, picAR) {
  const oc = boardCropOf(e), [nx, ny, nw, nh] = rect.map((v) => Math.round(v));
  const nwW = (g.w * nw) / oc[2];
  const P = boardCropPoint(e, g, nx + nw / 2, ny + nh / 2);
  const w = boardClamp(Math.round(nwW * BOARD_UNIT), 1, BOARD_MAX_W);
  const ar = boardClamp(Math.round((picAR * nh) / nw), 1, BOARD_MAX_AR);
  const hWorld = ((w / BOARD_UNIT) * ar) / BOARD_CROP_UNIT;
  const out = {
    ...e, w, ar,
    x: boardCoord((P.x - w / BOARD_UNIT / 2) * BOARD_UNIT),
    y: boardCoord((P.y - hWorld / 2) * BOARD_UNIT),
  };
  if (nx === 0 && ny === 0 && nw === BOARD_CROP_UNIT && nh === BOARD_CROP_UNIT) delete out.crop;
  else out.crop = [nx, ny, nw, nh];
  return out;
}
/** A pointer `p` in the element's own upright box coordinates (0..W, 0..H, from its top left). */
function boardCropLocal(b, g, p) {
  const w = boardWorld(b, p);
  const dx = w.x - (g.x + g.w / 2), dy = w.y - (g.y + g.h / 2);
  const a = (g.r * Math.PI) / 180, cos = Math.cos(a), sin = Math.sin(a);
  return { x: dx * cos + dy * sin + g.w / 2, y: -dx * sin + dy * cos + g.h / 2 };
}
/** The picture point (u, v) under the box-local point (lx, ly). */
function boardCropLocalToPic(e, g, lx, ly) {
  const c = boardCropOf(e), f = e.f || 0;
  const px = f & 1 ? g.w - lx : lx, py = f & 2 ? g.h - ly : ly;
  return [c[0] + (px / g.w) * c[2], c[1] + (py / g.h) * c[3]];
}

/** Pan the picture inside its fixed box by a box-local world delta (V + drag, phone crop drag). */
function boardCropPanFixed(e, g, dxLocal, dyLocal) {
  const c = boardCropOf(e), f = e.f || 0;
  const du = -(f & 1 ? -1 : 1) * dxLocal * (c[2] / g.w);
  const dv = -(f & 2 ? -1 : 1) * dyLocal * (c[3] / g.h);
  const nx = boardClamp(Math.round(c[0] + du), 0, BOARD_CROP_UNIT - c[2]);
  const ny = boardClamp(Math.round(c[1] + dv), 0, BOARD_CROP_UNIT - c[3]);
  return boardCropField(e, [nx, ny, c[2], c[3]]);
}
/** Zoom the picture inside its fixed box (Shift+V, phone pinch): `s` shrinks or grows the shown part. */
function boardCropZoomFixed(e, g, s) {
  const c = boardCropOf(e), [x, y, w, h] = c, cx = x + w / 2, cy = y + h / 2;
  const maxS = Math.min(BOARD_CROP_UNIT / w, BOARD_CROP_UNIT / h);
  const minS = Math.max(BOARD_CROP_MIN / w, BOARD_CROP_MIN / h);
  s = boardClamp(s, minS, maxS);
  const nw = boardClamp(Math.round(w * s), BOARD_CROP_MIN, BOARD_CROP_UNIT);
  const nh = boardClamp(Math.round(h * s), BOARD_CROP_MIN, BOARD_CROP_UNIT);
  let nx = Math.round(cx - nw / 2), ny = Math.round(cy - nh / 2);
  nx = boardClamp(nx, 0, BOARD_CROP_UNIT - nw);
  ny = boardClamp(ny, 0, BOARD_CROP_UNIT - nh);
  return boardCropField(e, [nx, ny, nw, nh]);
}

// ---------------------------------------------------------------- the frame (crop handles) and moving it
/** Resize the frame rectangle [u0, v0, u1, v1] in picture units by one of its eight handles. */
function boardCropResizeRect(rect0, pu, pv, handle, ev, opt) {
  const [u0s, v0s, u1s, v1s] = rect0, f = opt.f, minW = opt.minW, minH = opt.minH;
  pu = boardClamp(pu, 0, BOARD_CROP_UNIT);
  pv = boardClamp(pv, 0, BOARD_CROP_UNIT);
  const hx = handle.includes("e") ? "e" : handle.includes("w") ? "w" : "";
  const hy = handle.includes("s") ? "s" : handle.includes("n") ? "n" : "";
  // Which picture edge the handle moves (the picture is flipped inside the box before it is turned).
  const moveU = hx === "w" ? (f & 1 ? "u1" : "u0") : hx === "e" ? (f & 1 ? "u0" : "u1") : "";
  const moveV = hy === "n" ? (f & 2 ? "v1" : "v0") : hy === "s" ? (f & 2 ? "v0" : "v1") : "";
  let u0 = u0s, v0 = v0s, u1 = u1s, v1 = v1s;
  if (moveU === "u0") u0 = boardClamp(pu, 0, Math.max(0, u1 - minW));
  else if (moveU === "u1") u1 = boardClamp(pu, Math.min(BOARD_CROP_UNIT, u0 + minW), BOARD_CROP_UNIT);
  if (moveV === "v0") v0 = boardClamp(pv, 0, Math.max(0, v1 - minH));
  else if (moveV === "v1") v1 = boardClamp(pv, Math.min(BOARD_CROP_UNIT, v0 + minH), BOARD_CROP_UNIT);

  let ratio = 0;
  if (ev && ev.shiftKey && ev.altKey) ratio = opt.picAR / BOARD_CROP_UNIT; // square box
  else if (ev && ev.shiftKey) ratio = (u1s - u0s) / (v1s - v0s); // the frame's present shape
  if (ratio) {
    let w = u1 - u0, h = v1 - v0;
    const w0 = u1s - u0s, h0 = v1s - v0s;
    if (hx && hy) {
      const useW = Math.abs(Math.log(Math.max(1e-6, w / w0))) >= Math.abs(Math.log(Math.max(1e-6, h / h0)));
      if (useW) h = w / ratio; else w = h * ratio;
    } else if (hx) h = w / ratio;
    else if (hy) w = h * ratio;
    if (w < minW) { w = minW; h = w / ratio; }
    if (h < minH) { h = minH; w = h * ratio; }
    if (w > BOARD_CROP_UNIT) { w = BOARD_CROP_UNIT; h = w / ratio; }
    if (h > BOARD_CROP_UNIT) { h = BOARD_CROP_UNIT; w = h * ratio; }
    w = Math.max(1, Math.round(w)); h = Math.max(1, Math.round(h));
    // Hold the opposite edge (or the middle along an edge not dragged).
    let nu0, nu1, nv0, nv1;
    if (hx) {
      if (moveU === "u0") { nu1 = u1s; nu0 = nu1 - w; } else { nu0 = u0s; nu1 = nu0 + w; }
    } else { const mid = (u0s + u1s) / 2; nu0 = Math.round(mid - w / 2); nu1 = nu0 + w; }
    if (hy) {
      if (moveV === "v0") { nv1 = v1s; nv0 = nv1 - h; } else { nv0 = v0s; nv1 = nv0 + h; }
    } else { const mid = (v0s + v1s) / 2; nv0 = Math.round(mid - h / 2); nv1 = nv0 + h; }
    if (nu0 < 0) { nu1 -= nu0; nu0 = 0; }
    if (nu1 > BOARD_CROP_UNIT) { nu0 -= nu1 - BOARD_CROP_UNIT; nu1 = BOARD_CROP_UNIT; }
    if (nv0 < 0) { nv1 -= nv0; nv0 = 0; }
    if (nv1 > BOARD_CROP_UNIT) { nv0 -= nv1 - BOARD_CROP_UNIT; nv1 = BOARD_CROP_UNIT; }
    u0 = boardClamp(nu0, 0, BOARD_CROP_UNIT); u1 = boardClamp(nu1, 0, BOARD_CROP_UNIT);
    v0 = boardClamp(nv0, 0, BOARD_CROP_UNIT); v1 = boardClamp(nv1, 0, BOARD_CROP_UNIT);
  }
  u0 = Math.round(u0); v0 = Math.round(v0); u1 = Math.round(u1); v1 = Math.round(v1);
  // Rounding or a clamp at a picture edge must not go under the least size.
  if (u1 - u0 < minW) {
    if (moveU === "u0") { u0 = Math.max(0, u1 - minW); if (u1 - u0 < minW) u1 = Math.min(BOARD_CROP_UNIT, u0 + minW); }
    else if (moveU === "u1") { u1 = Math.min(BOARD_CROP_UNIT, u0 + minW); if (u1 - u0 < minW) u0 = Math.max(0, u1 - minW); }
    else { const mid = (u0 + u1) / 2; u0 = Math.max(0, Math.round(mid - minW / 2)); u1 = Math.min(BOARD_CROP_UNIT, u0 + minW); if (u1 - u0 < minW) u0 = Math.max(0, u1 - minW); }
  }
  if (v1 - v0 < minH) {
    if (moveV === "v0") { v0 = Math.max(0, v1 - minH); if (v1 - v0 < minH) v1 = Math.min(BOARD_CROP_UNIT, v0 + minH); }
    else if (moveV === "v1") { v1 = Math.min(BOARD_CROP_UNIT, v0 + minH); if (v1 - v0 < minH) v0 = Math.max(0, v1 - minH); }
    else { const mid = (v0 + v1) / 2; v0 = Math.max(0, Math.round(mid - minH / 2)); v1 = Math.min(BOARD_CROP_UNIT, v0 + minH); if (v1 - v0 < minH) v0 = Math.max(0, v1 - minH); }
  }
  return [u0, v0, u1, v1];
}

// ---------------------------------------------------------------- crop mode
/** The working element is shown on screen and in `live` (nothing written until the mode ends with a commit). */
function boardCropApply(b, next) {
  const st = b.crop;
  if (!st) return;
  st.e = next;
  b.live.set(st.id, next);
  const el = b.byId.get(st.id);
  if (el) {
    el.e = next; el.g = boardGeometry(next);
    const node = b.nodes.get(st.id);
    if (node) { node.el = el; boardApply(b, node); }
  }
  boardCropPaint(b);
}
/** Start the crop mode on the one selected picture with a preview. */
function boardCropStart(b) {
  if (b.crop || !boardCropCanStart(b)) return false;
  boardTextDone(b);
  if (!boardCropCanStart(b)) return false;
  const el = boardSelected(b)[0], e = el.e;
  b.picking = false;
  b.keyC = b.keyV = false;
  const stage = b.stage, root = b.root;
  const full = document.createElement("div");
  full.className = "bd-cropfull";
  const fi = document.createElement("img");
  fi.alt = ""; fi.draggable = false;
  const node = b.nodes.get(el.id);
  if (node && node.img && node.img.src) fi.src = node.img.src;
  full.appendChild(fi);
  stage.insertBefore(full, stage.firstChild);
  const frame = document.createElement("div");
  frame.className = "bd-cropframe";
  frame.innerHTML = BOARD_CROP_HANDLES.map((h) => `<i class="bd-ch" data-ch="${h}"></i>`).join("");
  stage.appendChild(frame);
  const bar = document.createElement("div");
  bar.className = "bd-cropbar photo";
  bar.innerHTML = `<button type="button" class="crop-btn" data-crop="cancel">${t("취소")}</button><span class="bd-crophint">${t("모서리를 끌어 자르고 Enter로 끝냅니다")}</span><button type="button" class="crop-btn primary" data-crop="done">${t("완료")}</button>`;
  bar.addEventListener("click", (ev) => {
    const btn = ev.target.closest("[data-crop]");
    if (!btn) return;
    boardCropFinish(b, btn.dataset.crop === "done");
  });
  root.appendChild(bar);
  const st = b.crop = { id: el.id, e, ui: { full, img: fi, frame, bar }, layer: null };
  root.classList.add("bd-cropping");
  st.layer = pushLayer(() => { if (b.crop === st) boardCropFinish(b, false); }, { soft: true }); // (the board stays usable under it)
  boardSelection(b);
  boardCropPaint(b);
  return true;
}
/** End the crop mode: commit the working crop once, or put the picture back as it was. */
function boardCropFinish(b, commit) {
  const st = b.crop;
  if (!st) return;
  b.crop = null;
  st.ui.full.remove(); st.ui.frame.remove(); st.ui.bar.remove();
  b.root.classList.remove("bd-cropping");
  if (b.live.has(st.id)) b.live.delete(st.id);
  if (st.layer) closeLayer(st.layer);
  if (commit) {
    boardChange(b, new Map([[st.id, st.e]]));
    if (BOARD === b) { boardVisible(b); boardLod(b); }
  } else if (BOARD === b) boardDraw(b);
  if (BOARD === b) boardSelection(b);
}
/** Draw the dimmed whole picture, the handle frame and the drag box in screen coordinates. */
function boardCropPaint(b) {
  if (!b.crop) {
    if (b.cropBoxEl) b.cropBoxEl.hidden = true;
    return;
  }
  const st = b.crop, ui = st.ui, s = b.cam.s, x = b.cam.x, y = b.cam.y;
  const g = boardGeometry(st.e);
  const el = b.byId.get(st.id);
  const picAR = boardCropAspect(b, { id: st.id, e: st.e, item: el && el.item });
  const fullE = boardCropFit(st.e, g, [0, 0, BOARD_CROP_UNIT, BOARD_CROP_UNIT], picAR);
  const fg = boardGeometry(fullE);
  ui.full.style.left = fg.x * s + x + "px";
  ui.full.style.top = fg.y * s + y + "px";
  ui.full.style.width = fg.w * s + "px";
  ui.full.style.height = fg.h * s + "px";
  ui.full.style.transform = fg.r ? `rotate(${fg.r}deg)` : "";
  ui.img.style.transform = st.e.f ? `scale(${st.e.f & 1 ? -1 : 1},${st.e.f & 2 ? -1 : 1})` : "";
  ui.frame.style.left = g.x * s + x + "px";
  ui.frame.style.top = g.y * s + y + "px";
  ui.frame.style.width = g.w * s + "px";
  ui.frame.style.height = g.h * s + "px";
  ui.frame.style.transform = g.r ? `rotate(${g.r}deg)` : "";
}
/** Is the screen point `p` inside the crop frame (its turned box)? */
function boardCropHitBox(b, p) {
  const st = b.crop;
  if (!st) return false;
  const g = boardGeometry(st.e), l = boardCropLocal(b, g, p);
  return l.x >= 0 && l.x <= g.w && l.y >= 0 && l.y <= g.h;
}
/** A gesture in crop mode: `shape(start, p, ev)` gives the new working element; changes stay live until the mode ends. */
function boardCropGesture(b, begin, shape) {
  let done = false, start = null;
  return {
    moved: false,
    move(p, ev) {
      if (done) return;
      if (!start) {
        const st = b.crop;
        if (!st) return;
        start = { id: st.id, e: st.e, g: boardGeometry(st.e) };
        if (begin) begin(start);
      }
      const next = shape(start, p, ev);
      if (next) boardCropApply(b, next);
    },
    end() { done = true; },
    cancel() { if (done) return; done = true; if (start && b.crop) boardCropApply(b, start.e); },
  };
}
function boardCropHandleGrab(b, handle, p0) {
  let rect = null, picAR = BOARD_CROP_UNIT, minW = BOARD_CROP_MIN, f = 0;
  return boardCropGesture(b, (start) => {
    const c = boardCropOf(start.e);
    rect = [c[0], c[1], c[0] + c[2], c[1] + c[3]];
    const el = b.byId.get(start.id);
    picAR = boardCropAspect(b, { id: start.id, e: start.e, item: el && el.item });
    minW = boardCropMinWidth(start.e, start.g);
    f = start.e.f || 0;
  }, (start, p, ev) => {
    const l = boardCropLocal(b, start.g, p);
    const [pu, pv] = boardCropLocalToPic(start.e, start.g, l.x, l.y);
    const r = boardCropResizeRect(rect, pu, pv, handle, ev, { f, minW, minH: BOARD_CROP_MIN, picAR });
    return boardCropFit(start.e, start.g, [r[0], r[1], r[2] - r[0], r[3] - r[1]], picAR);
  });
}
/** Crop mode: drag inside the frame moves the frame (desktop) or the picture under it (phone). */
function boardCropMoveGrab(b, p0) {
  let l0 = null, picAR = BOARD_CROP_UNIT;
  return boardCropGesture(b, (start) => {
    l0 = boardCropLocal(b, start.g, p0);
    const el = b.byId.get(start.id);
    picAR = boardCropAspect(b, { id: start.id, e: start.e, item: el && el.item });
  }, (start, p) => {
    const l = boardCropLocal(b, start.g, p), c = boardCropOf(start.e), f = start.e.f || 0;
    const du = (f & 1 ? -1 : 1) * (l.x - l0.x) * (c[2] / start.g.w);
    const dv = (f & 2 ? -1 : 1) * (l.y - l0.y) * (c[3] / start.g.h);
    const nx = boardClamp(Math.round(c[0] + du), 0, BOARD_CROP_UNIT - c[2]);
    const ny = boardClamp(Math.round(c[1] + dv), 0, BOARD_CROP_UNIT - c[3]);
    return boardCropFit(start.e, start.g, [nx, ny, c[2], c[3]], picAR);
  });
}
function boardCropPanGrab(b, p0) {
  let l0 = null;
  return boardCropGesture(b, (start) => { l0 = boardCropLocal(b, start.g, p0); }, (start, p) => {
    const l = boardCropLocal(b, start.g, p);
    return boardCropPanFixed(start.e, start.g, l.x - l0.x, l.y - l0.y);
  });
}
/** What the pointer takes hold of in crop mode (8a-board-edit.js `boardGrab`). */
function boardCropGrab(b, e, p) {
  const hEl = e.target.closest && e.target.closest(".bd-ch");
  if (hEl) return boardCropHandleGrab(b, hEl.dataset.ch, p);
  if (!boardCropHitBox(b, p)) return { moved: false, move() {}, end() {}, cancel() {} };
  return b.touch ? boardCropPanGrab(b, p) : boardCropMoveGrab(b, p);
}

// ---------------------------------------------------------------- C + drag, V + drag, Shift+V + drag
function boardCropBoxAt(b) {
  if (!b.cropBoxEl) {
    b.cropBoxEl = document.createElement("div");
    b.cropBoxEl.className = "bd-cropbox";
    b.cropBoxEl.hidden = true;
    b.stage.appendChild(b.cropBoxEl);
  }
  return b.cropBoxEl;
}
/** The rectangle on screen while C + dragging, in the picture's own upright box coordinates. */
function boardCropShowBox(b, g, rect) {
  const box = boardCropBoxAt(b), { x0, y0, x1, y1 } = rect, cam = b.cam;
  const lx = (x0 + x1) / 2 - g.w / 2, ly = (y0 + y1) / 2 - g.h / 2;
  const a = (g.r * Math.PI) / 180, cos = Math.cos(a), sin = Math.sin(a);
  const wx = g.x + g.w / 2 + lx * cos - ly * sin, wy = g.y + g.h / 2 + lx * sin + ly * cos;
  const rw = x1 - x0, rh = y1 - y0;
  box.hidden = false;
  box.style.left = wx * cam.s + cam.x - (rw * cam.s) / 2 + "px";
  box.style.top = wy * cam.s + cam.y - (rh * cam.s) / 2 + "px";
  box.style.width = rw * cam.s + "px";
  box.style.height = rh * cam.s + "px";
  box.style.transform = g.r ? `rotate(${g.r}deg)` : "";
}
function boardCropHideBox(b) { if (b.cropBoxEl) b.cropBoxEl.hidden = true; }
/** C held: drag a rectangle over one picture and crop to the part that touches it, keeping it where it was. */
function boardCropSelectGrab(b, el, p0) {
  const start = { id: el.id, e: el.e, g: el.g, picAR: boardCropAspect(b, el) };
  const l0 = boardCropLocal(b, start.g, p0);
  const [uS, vS] = boardCropLocalToPic(start.e, start.g, l0.x, l0.y);
  const minW = boardCropMinWidth(start.e, start.g), minH = BOARD_CROP_MIN;
  let next = null, done = false;
  return {
    moved: false,
    move(p) {
      if (done) return;
      const l = boardCropLocal(b, start.g, p), g = start.g;
      const x0 = boardClamp(Math.min(l0.x, l.x), 0, g.w), x1 = boardClamp(Math.max(l0.x, l.x), 0, g.w);
      const y0 = boardClamp(Math.min(l0.y, l.y), 0, g.h), y1 = boardClamp(Math.max(l0.y, l.y), 0, g.h);
      boardCropShowBox(b, g, { x0, y0, x1, y1 });
      const [ua, va] = boardCropLocalToPic(start.e, g, x0, y0), [ub, vb] = boardCropLocalToPic(start.e, g, x1, y1);
      let u0 = Math.min(ua, ub), u1 = Math.max(ua, ub), v0 = Math.min(va, vb), v1 = Math.max(va, vb);
      const grow = (lo, hi, s, min) => {
        if (hi - lo >= min) return [lo, hi];
        if (s <= lo) { lo = s; hi = Math.min(BOARD_CROP_UNIT, s + min); if (hi - lo < min) lo = Math.max(0, hi - min); }
        else if (s >= hi) { hi = s; lo = Math.max(0, s - min); if (hi - lo < min) hi = Math.min(BOARD_CROP_UNIT, lo + min); }
        else { const mid = (lo + hi) / 2; lo = Math.max(0, Math.round(mid - min / 2)); hi = Math.min(BOARD_CROP_UNIT, lo + min); if (hi - lo < min) lo = Math.max(0, hi - min); }
        return [lo, hi];
      };
      [u0, u1] = grow(u0, u1, uS, minW);
      [v0, v1] = grow(v0, v1, vS, minH);
      u0 = Math.round(u0); u1 = Math.round(u1); v0 = Math.round(v0); v1 = Math.round(v1);
      if (u1 - u0 < minW) u1 = Math.min(BOARD_CROP_UNIT, u0 + minW);
      if (v1 - v0 < minH) v1 = Math.min(BOARD_CROP_UNIT, v0 + minH);
      next = boardCropFit(start.e, start.g, [u0, v0, u1 - u0, v1 - v0], start.picAR);
    },
    end() {
      if (done) return;
      done = true;
      boardCropHideBox(b);
      if (!this.moved || !next) return;
      boardChange(b, new Map([[start.id, next]]));
      boardVisible(b); boardLod(b);
    },
    cancel() { if (done) return; done = true; boardCropHideBox(b); },
  };
}
/** V held (or Shift+V): change one picture live and commit once on release. */
function boardVCropGrab(b, el, p0, zoom) {
  const start = { id: el.id, e: el.e, g: el.g }, l0 = boardCropLocal(b, start.g, p0);
  let done = false;
  return {
    moved: false,
    move(p) {
      if (done) return;
      const next = zoom
        ? boardCropZoomFixed(start.e, start.g, Math.exp(-(p.x - p0.x) / Math.max(80, start.g.w * b.cam.s)))
        : (() => { const l = boardCropLocal(b, start.g, p); return boardCropPanFixed(start.e, start.g, l.x - l0.x, l.y - l0.y); })();
      b.live = new Map([[el.id, next]]);
      boardLive(b);
    },
    end() {
      if (done) return;
      done = true;
      if (!this.moved) { b.live = new Map(); return; }
      const changes = b.live;
      b.live = new Map();
      if (changes.size) boardChange(b, changes);
      boardVisible(b); boardLod(b);
    },
    cancel() {
      if (done) return;
      done = true;
      if (b.live.size) { b.live = new Map(); boardDraw(b); }
    },
  };
}
/** C / V / Shift+V with the left button down: the gesture for the picture under the pointer, or null. */
function boardCropKeyGrab(b, e, p) {
  if (b.touch || e.pointerType !== "mouse") return null;
  if (!b.keyC && !b.keyV) return null;
  const hit = boardHit(b, p.x, p.y);
  if (!boardCropPicture(hit)) return null;
  if (b.keyC) return boardCropSelectGrab(b, hit, p);
  if (!(b.sel.size === 1 && b.sel.has(hit.id))) boardSelect(b, [hit.id]);
  const el = b.byId.get(hit.id) || hit;
  return boardVCropGrab(b, el, p, !!(b.keyShift || e.shiftKey));
}
/** Key up of C / V / Shift (the pointer can be anywhere). */
function boardCropKeyUp(b, e) {
  const is = (c) => e.key.toLowerCase() === c || (!/^[a-z]$/i.test(e.key) && e.code === "Key" + c.toUpperCase());
  b.keyShift = e.shiftKey;
  if (is("c")) b.keyC = false;
  if (is("v")) b.keyV = false;
}
/** The window lost focus: no crop key stays held. */
function boardCropBlur(b) {
  b.keyC = b.keyV = b.keyShift = false;
}
/** Delete the crop of the selected pictures (8a-board-edit.js) while a crop mode is not open. */
function boardCropDropMode(b, commit) {
  if (b.crop) boardCropFinish(b, commit);
}
