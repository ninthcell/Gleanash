// The colour filter's picker, the last section of the filter panel
// (7-desktop.js `filterPanelHtml`; the desktop popover and the phone's filter sheet share it): a hue ring with a triangle
// inside it, a preview chip with the hex value, and the three range sliders. All of it is OKLCH in 1-core.js's terms
// (`rgbToOkHsv`: h = OKLCH hue, s = chroma / cusp chroma, v = OKLab L): the ring shows each hue's cusp; the triangle
// stays put, with black at the top, white at the bottom and the hue's cusp at the right, so a point with the weights
// (black a, white b, cusp c) has s = c and v = b + c * cusp L. What the ranges leave out is darkened with the rule's own
// functions (`hueInRange`, `satInRange`, `valInRange`). The filter it sets is `S.filters.color` = {h, s, v, dh, ds, dv}.
//
// A drag only previews (thumbs, shapes, chip, hex); the list is asked again (`setFilters`) when the finger is lifted,
// when a slider is let go, after the arrow keys rest, or when a hex value is entered. `#fp-color` is built once per panel
// and `renderFilterPop` never redraws it (it redraws `#fp-main`), so a redraw of the panel in the middle of a drag cannot
// break it; `syncColorSection` takes the stored colour in only when it has changed and nothing is going on here.

const CP_SIZE = 184, CP_RING = 26; // CSS px: the wheel's side, the ring's width
const CP_DIM = [46, 48, 54], CP_DIM_A = 0.72; // what covers the colours outside the ranges
/**
 * The colour (h in degrees, s and v 0..1) and the half-widths the picker shows. Kept when the filter is off. `dhKept`:
 * the hue range from before a grey opened it to all (see `cpPick`), or null.
 */
const CP = { h: 29.234, s: 0.85, v: 0.65, ...COLOR_RANGES, dhKept: null };
let cpRingCache = null; // the ring's pixels for one canvas size: { w, data, at, deg }
let cpTriCache = null; // the triangle's pixels for one canvas size and hue: { key, data, at, s, v }

/** "#abc" or "#aabbcc" (the # may be left out) to [r, g, b], or null. */
function parseHex(s) {
  const m = /^#?([0-9a-f]{3}|[0-9a-f]{6})$/i.exec(String(s).trim());
  if (!m) return null;
  const x = m[1].length === 3 ? [...m[1]].map((c) => c + c).join("") : m[1];
  return [0, 2, 4].map((i) => parseInt(x.slice(i, i + 2), 16));
}

/** The wheel's geometry (CSS px): the ring, and the triangle whose corners touch the ring's inner edge. */
const cpGeo = (() => {
  const c = CP_SIZE / 2, Ro = c - 1, Ri = Ro - CP_RING, Rt = Ri - 2, k = Math.sqrt(3) / 2;
  const A = { x: c - Rt / 2, y: c - Rt * k }, B = { x: c - Rt / 2, y: c + Rt * k }, C = { x: c + Rt, y: c };
  const det = (B.y - C.y) * (A.x - C.x) + (C.x - B.x) * (A.y - C.y);
  return { c, Ro, Ri, Rm: (Ro + Ri) / 2, Rt, A, B, C, det, height: 1.5 * Rt };
})();
/** The weights (black, white, pure hue; sum 1) of a point in the triangle; negative outside it. */
function cpBary(x, y) {
  const { A, B, C, det } = cpGeo;
  const a = ((B.y - C.y) * (x - C.x) + (C.x - B.x) * (y - C.y)) / det;
  const b = ((C.y - A.y) * (x - C.x) + (A.x - C.x) * (y - C.y)) / det;
  return [a, b, 1 - a - b];
}
/** The weights [black, white, cusp] (sum 1) of the colour (s, v) of a hue; one outside the triangle is brought onto it. */
function cpWeights(h, s, v) {
  const b = v - s * okCusp(h).L, w = [1 - b - s, b, s].map((x) => Math.max(0, x)), sum = w[0] + w[1] + w[2] || 1;
  return w.map((x) => x / sum);
}
/** {s, v} of a point of the triangle with those weights. */
const cpSV = (h, [, b, c]) => ({ s: c, v: b + c * okCusp(h).L });
/** Whether the picked colour is a grey to the filter's rule. */
const cpGrey = (h, s) => s * okCusp(h).C < GREY_CHROMA;
/** The filter value of what the picker shows. */
const cpValue = () => cleanColor({ h: CP.h, s: CP.s * 100, v: CP.v * 100, dh: CP.dh, ds: CP.ds, dv: CP.dv });

/** The ring (each angle in the colour of that hue's cusp), made once per canvas size. `at`: its pixels' offsets, `deg`: their hues. */
function cpRingPixels(w) {
  if (cpRingCache && cpRingCache.w === w) return cpRingCache;
  const data = new Uint8ClampedArray(w * w * 4), at = [], deg = [], g = cpGeo, k = w / CP_SIZE;
  const ring = Array.from({ length: 1440 }, (_, i) => okHsvToRgbF(i / 4, 1, okCusp(i / 4).L));
  for (let py = 0; py < w; py++) for (let px = 0; px < w; px++) {
    const x = (px + 0.5) / k - g.c, y = (py + 0.5) / k - g.c, r = Math.hypot(x, y);
    const al = Math.max(0, Math.min(1, g.Ro + 0.5 - r, r - g.Ri + 0.5));
    if (!al) continue;
    const h = ((Math.atan2(-y, x) * 180) / Math.PI + 360) % 360, rgb = ring[Math.round(h * 4) % 1440], o = (py * w + px) * 4;
    data[o] = rgb[0] * 255; data[o + 1] = rgb[1] * 255; data[o + 2] = rgb[2] * 255; data[o + 3] = al * 255;
    at.push(o); deg.push(h);
  }
  cpRingCache = { w, data, at, deg };
  return cpRingCache;
}
/** The triangle of a hue. `at`: its pixels' offsets, `s` and `v`: what each of them stands for. */
function cpTriPixels(w, h) {
  const key = w + " " + h;
  if (cpTriCache && cpTriCache.key === key) return cpTriCache;
  const data = new Uint8ClampedArray(w * w * 4), at = [], s = [], v = [], g = cpGeo, k = w / CP_SIZE, Lc = okCusp(h).L;
  const x0 = Math.max(0, Math.floor(g.A.x * k) - 1), x1 = Math.min(w - 1, Math.ceil(g.C.x * k) + 1);
  const y0 = Math.max(0, Math.floor(g.A.y * k) - 1), y1 = Math.min(w - 1, Math.ceil(g.B.y * k) + 1);
  for (let py = y0; py <= y1; py++) for (let px = x0; px <= x1; px++) {
    const bary = cpBary((px + 0.5) / k, (py + 0.5) / k);
    const al = Math.max(0, Math.min(1, Math.min(...bary) * g.height * k + 0.5));
    if (!al) continue;
    const b = Math.max(0, Math.min(1, bary[1])), c = Math.max(0, Math.min(1, bary[2])), vv = Math.min(1, b + c * Lc);
    const rgb = okHsvToRgbF(h, c, vv), o = (py * w + px) * 4;
    data[o] = rgb[0] * 255; data[o + 1] = rgb[1] * 255; data[o + 2] = rgb[2] * 255; data[o + 3] = al * 255;
    at.push(o); s.push(c); v.push(vv);
  }
  cpTriCache = { key, data, at, s, v };
  return cpTriCache;
}
/** The (s, v) polygon the saturation and value ranges leave of the triangle (its edges are straight there and on screen). */
function cpRangePolygon(range) {
  let poly = [[0, 0], [0, 1], [1, okCusp(range.h).L]]; // [s, v]: black, white, cusp
  /** Keep the side of the line p[i] = lim where sign * (p[i] - lim) <= 0. */
  const cut = (i, lim, sign) => {
    const out = [];
    poly.forEach((p, n) => {
      const q = poly[(n + 1) % poly.length], dp = sign * (p[i] - lim), dq = sign * (q[i] - lim);
      if (dp <= 0) out.push(p);
      if ((dp < 0 && dq > 0) || (dp > 0 && dq < 0)) out.push([0, 1].map((k) => p[k] + (q[k] - p[k]) * (dp / (dp - dq))));
    });
    poly = out;
  };
  if (range.ds < 100) { cut(0, (range.s + range.ds) / 100, 1); cut(0, (range.s - range.ds) / 100, -1); }
  if (range.dv < 100) { cut(1, (range.v + range.dv) / 100, 1); cut(1, (range.v - range.dv) / 100, -1); }
  return poly;
}
/** Draw the ring and the triangle of the hue `h`; `range` (a filter value, null while the filter is off) darkens what it leaves out. */
function cpDraw(cv, h, range) {
  const w = cv.width, k = w / CP_SIZE, g = cpGeo, ctx = cv.getContext("2d");
  const ring = cpRingPixels(w), tri = cpTriPixels(w, h);
  const img = new ImageData(new Uint8ClampedArray(ring.data), w, w), d = img.data;
  const dim = (o) => { for (let i = 0; i < 3; i++) d[o + i] += (CP_DIM[i] - d[o + i]) * CP_DIM_A; };
  if (range && range.dh < 180) ring.at.forEach((o, i) => { if (!hueInRange(range, ring.deg[i], 1)) dim(o); }); // chroma 1: any hue that is not a grey
  tri.at.forEach((o, i) => {
    d[o] = tri.data[o]; d[o + 1] = tri.data[o + 1]; d[o + 2] = tri.data[o + 2]; d[o + 3] = tri.data[o + 3];
    if (range && !(satInRange(range, tri.s[i]) && valInRange(range, tri.v[i]))) dim(o);
  });
  ctx.putImageData(img, 0, 0);
  if (!range) return;
  // The ticks at the ends of the hue range and the outline of the triangle's polygon: a thin white line on a dark one.
  const lines = new Path2D();
  if (range.dh < 180) for (const end of [range.h - range.dh, range.h + range.dh]) {
    const cos = Math.cos((end * Math.PI) / 180), sin = Math.sin((end * Math.PI) / 180);
    lines.moveTo(g.c + g.Ri * cos, g.c - g.Ri * sin);
    lines.lineTo(g.c + g.Ro * cos, g.c - g.Ro * sin);
  }
  if (range.ds < 100 || range.dv < 100) {
    const Lc = okCusp(range.h).L;
    cpRangePolygon(range).forEach(([s, v], n) => {
      const b = v - s * Lc, a = 1 - b - s;
      lines[n ? "lineTo" : "moveTo"](a * g.A.x + b * g.B.x + s * g.C.x, a * g.A.y + b * g.B.y + s * g.C.y);
    });
    lines.closePath();
  }
  ctx.save();
  ctx.scale(k, k);
  ctx.lineJoin = "round";
  for (const [width, style] of [[2.5, "rgba(0, 0, 0, .55)"], [1, "#fff"]]) { ctx.lineWidth = width; ctx.strokeStyle = style; ctx.stroke(lines); }
  ctx.restore();
}

/** Build the section's DOM (once per panel). */
function buildColorSection(sec) {
  const slider = (key, label, max) => `<label class="cp-rng"><span>${label}</span><input class="cp-range cp-${key}" data-key="${key}" type="range" min="0" max="${max}" step="1" aria-label="${esc(label)}"><output></output></label>`;
  sec.innerHTML = `<div class="fp-cap">${t("색상")}</div>
    <div class="cp off">
      <div class="cp-wheel" data-nodrag style="width:${CP_SIZE}px;height:${CP_SIZE}px">
        <canvas class="cp-cv"></canvas>
        <div class="cp-thumb cp-hue" tabindex="0" role="slider" aria-label="${esc(t("색조"))}" aria-valuemin="0" aria-valuemax="360"></div>
        <div class="cp-thumb cp-sv" tabindex="0" role="application" aria-label="${esc(t("채도와 명도"))}"></div>
      </div>
      <div class="cp-side">
        <span class="cp-chip off" aria-hidden="true"></span>
        <input class="cp-hex" type="text" inputmode="text" spellcheck="false" autocomplete="off" autocapitalize="off" maxlength="7" placeholder="#rrggbb" aria-label="${esc(t("색상 값"))}">
        <button class="btn sm ghost st cp-clear" type="button">${t("색상 지우기")}</button>
      </div>
    </div>
    <div class="cp-ranges">${slider("dh", t("색조 범위"), 180)}${slider("ds", t("채도 범위"), 100)}${slider("dv", t("명도 범위"), 100)}</div>`;
  const q = (s) => sec.querySelector(s);
  const st = { on: false, drag: null, timer: 0, editing: false, seen: undefined, drawn: "", box: q(".cp"), wheel: q(".cp-wheel"), cv: q(".cp-cv"), hueEl: q(".cp-hue"), svEl: q(".cp-sv"), chip: q(".cp-chip"), hex: q(".cp-hex"), clear: q(".cp-clear"), ranges: [...sec.querySelectorAll(".cp-range")] };
  sec._cp = st;
  const k = Math.min(2, Math.max(1, window.devicePixelRatio || 1)); // 2 is enough for gradients, and a ring drag draws the triangle anew each step
  st.cv.width = st.cv.height = Math.round(CP_SIZE * k);

  /** The wheel's point under a pointer, in CSS px of the wheel. */
  const local = (e) => { const r = st.wheel.getBoundingClientRect(); return [((e.clientX - r.left) * CP_SIZE) / (r.width || CP_SIZE), ((e.clientY - r.top) * CP_SIZE) / (r.height || CP_SIZE)]; };
  const pick = (e, zone) => {
    const [x, y] = local(e), g = cpGeo;
    if (zone === "hue") cpTurn(st, ((Math.atan2(-(y - g.c), x - g.c) * 180) / Math.PI + 360) % 360);
    else {
      const w = cpBary(x, y).map((v) => Math.max(0, v)), sum = w[0] + w[1] + w[2] || 1;
      const { s, v } = cpSV(CP.h, w.map((x) => x / sum));
      cpPick(st, CP.h, s, v);
    }
    paintColorSection(sec);
  };
  st.wheel.addEventListener("pointerdown", (e) => {
    if (e.button > 0 || st.drag) return;
    const [x, y] = local(e), r = Math.hypot(x - cpGeo.c, y - cpGeo.c);
    if (r > cpGeo.Ro + 8) return; // the square's corners are no part of the wheel
    e.preventDefault();
    clearTimeout(st.timer); st.timer = 0;
    const zone = r >= cpGeo.Ri - 1 ? "hue" : "sv"; // the triangle's corners reach Ri - 2
    st.drag = { id: e.pointerId, zone };
    try { st.wheel.setPointerCapture(e.pointerId); } catch (_) { /* a synthetic pointer */ }
    (zone === "hue" ? st.hueEl : st.svEl).focus({ preventScroll: true });
    pick(e, zone);
  });
  st.wheel.addEventListener("pointermove", (e) => { if (st.drag && e.pointerId === st.drag.id) pick(e, st.drag.zone); });
  const end = (e) => {
    if (!st.drag || e.pointerId !== st.drag.id) return;
    st.drag = null;
    commitColor(sec);
  };
  st.wheel.addEventListener("pointerup", end);
  st.wheel.addEventListener("pointercancel", end);
  // Arrow keys: the ring thumb turns the hue (one degree, Shift or Page keys ten). The triangle's thumb moves the way it
  // looks: left/right is the saturation, up/down the value (up to black, down to white); at the triangle's edge the other
  // of the two gives way.
  const keyed = (e, move) => {
    if (e.altKey || e.ctrlKey || e.metaKey || !move(e)) return;
    e.preventDefault(); e.stopPropagation();
    paintColorSection(sec);
    clearTimeout(st.timer);
    st.timer = setTimeout(() => { st.timer = 0; commitColor(sec); }, 300);
  };
  st.hueEl.addEventListener("keydown", (e) => keyed(e, (e) => {
    const n = e.shiftKey ? 10 : 1, dir = { ArrowRight: n, ArrowUp: n, ArrowLeft: -n, ArrowDown: -n, PageUp: 10, PageDown: -10 }[e.key];
    if (!dir) return false;
    cpTurn(st, (((Math.round(CP.h) + dir) % 360) + 360) % 360);
    return true;
  }));
  st.svEl.addEventListener("keydown", (e) => keyed(e, (e) => {
    const n = e.shiftKey ? 0.1 : 0.02, Lc = okCusp(CP.h).L, clamp = (x, lo, hi) => Math.max(lo, Math.min(hi, x));
    const ds = { ArrowRight: n, ArrowLeft: -n }[e.key], dv = { ArrowDown: n, ArrowUp: -n }[e.key];
    if (ds) {
      const s = clamp(CP.s + ds, 0, 1);
      cpPick(st, CP.h, s, clamp(CP.v, s * Lc, 1 - s * (1 - Lc)));
    } else if (dv) {
      const v = clamp(CP.v + dv, 0, 1);
      cpPick(st, CP.h, clamp(CP.s, 0, Math.min(v / Lc, (1 - v) / (1 - Lc))), v);
    } else return false;
    return true;
  }));
  // The hex field: the other way to a colour (applied when entered or left).
  st.hex.addEventListener("focus", () => { st.editing = true; });
  st.hex.addEventListener("blur", () => { st.editing = false; paintColorSection(sec, true); });
  st.hex.addEventListener("keydown", (e) => { if (e.key !== "Escape") e.stopPropagation(); }); // typing is not a shortcut (Enter makes the field's own change event)
  st.hex.addEventListener("change", () => {
    const rgb = parseHex(st.hex.value);
    if (!rgb) { paintColorSection(sec, true); return; }
    const x = rgbToOkHsv(rgb, CP.h);
    cpPick(st, x.h, x.s, x.v);
    paintColorSection(sec, true);
    commitColor(sec);
  });
  // A slider: `input` redraws the shapes, `change` asks the list again.
  for (const r of st.ranges) {
    const take = () => {
      CP[r.dataset.key] = +r.value;
      if (r.dataset.key === "dh") CP.dhKept = null; // the person's own choice stays
      paintColorSection(sec);
    };
    r.addEventListener("input", take);
    r.addEventListener("change", () => { take(); if (st.on) commitColor(sec); });
  }
  st.clear.addEventListener("click", () => {
    clearTimeout(st.timer); st.timer = 0;
    st.on = false;
    cpRestoreHue();
    paintColorSection(sec, true);
    st.hueEl.focus({ preventScroll: true });
    setFilters({ ...S.filters, color: null });
  });
}

/**
 * Take a newly picked colour. A grey passes the filter's hue only when every hue does, so picking one opens the hue range
 * to all (it can be narrowed again); leaving the grey puts the earlier range back, unless the hue slider was moved.
 */
function cpPick(st, h, s, v) {
  const was = st.on && cpGrey(CP.h, CP.s), is = cpGrey(h, s);
  if (is && !was) { CP.dhKept = CP.dh; CP.dh = 180; }
  else if (!is && was) cpRestoreHue();
  Object.assign(CP, { h, s, v });
  st.on = true;
}
function cpRestoreHue() {
  if (CP.dhKept !== null) CP.dh = CP.dhKept;
  CP.dhKept = null;
}
/** Turn the ring: the triangle's thumb keeps its place, so its corner stays the new hue's cusp. */
function cpTurn(st, h) {
  const { s, v } = cpSV(h, cpWeights(CP.h, CP.s, CP.v));
  cpPick(st, h, s, v);
}

/** Show CP (or the "off" look) in the section. `force`: also the hex field, even while it has the focus. */
function paintColorSection(sec, force = false) {
  const st = sec._cp, g = cpGeo;
  const range = st.on ? cpValue() : null, drawn = JSON.stringify([CP.h, range]);
  if (st.drawn !== drawn) { st.drawn = drawn; cpDraw(st.cv, CP.h, range); }
  const rgb = okHsvToRgb(CP.h, CP.s, CP.v), col = hex(rgb), pure = hex(okHsvToRgb(CP.h, 1, okCusp(CP.h).L));
  const place = (el, x, y, bg) => { el.style.left = x + "px"; el.style.top = y + "px"; el.style.background = bg; };
  const [a, b, c] = cpWeights(CP.h, CP.s, CP.v);
  place(st.hueEl, g.c + g.Rm * Math.cos((CP.h * Math.PI) / 180), g.c - g.Rm * Math.sin((CP.h * Math.PI) / 180), pure);
  place(st.svEl, a * g.A.x + b * g.B.x + c * g.C.x, a * g.A.y + b * g.B.y + c * g.C.y, col);
  st.hueEl.setAttribute("aria-valuenow", Math.round(CP.h) % 360);
  st.hueEl.setAttribute("aria-valuetext", Math.round(CP.h) % 360 + "°");
  st.box.classList.toggle("off", !st.on);
  st.chip.classList.toggle("off", !st.on);
  st.chip.style.background = st.on ? col : "";
  if (force || document.activeElement !== st.hex) st.hex.value = st.on ? col : "";
  st.clear.disabled = !st.on;
  for (const r of st.ranges) {
    const value = CP[r.dataset.key], text = value >= +r.max ? t("전체") : "±" + value + (r.dataset.key === "dh" ? "°" : "%");
    r.disabled = !st.on;
    r.value = value;
    r.setAttribute("aria-valuetext", text);
    r.nextElementSibling.textContent = text;
  }
}

/** Make the filter of the picked colour (a list asked again), unless it is the one already set. */
function commitColor(sec) {
  const st = sec._cp;
  clearTimeout(st.timer); st.timer = 0;
  const next = cpValue(), key = JSON.stringify(next);
  if (key === JSON.stringify(S.filters.color)) return;
  st.seen = key; // already shown: the redraw that follows takes nothing back
  setFilters({ ...S.filters, color: next });
}

/** The panel was drawn (again): build the section the first time, then show the stored colour when it is a new one and no drag, key or hex entry is under way. */
function syncColorSection(p) {
  const sec = p.querySelector("#fp-color");
  if (!sec) return;
  if (!sec._cp) buildColorSection(sec);
  const st = sec._cp;
  if (st.drag || st.timer || st.editing) return;
  const c = cleanColor(S.filters.color), key = JSON.stringify(c);
  if (key === st.seen) return;
  st.seen = key;
  if (c) {
    // The stored (h, s, v) as they are, not by way of rgb: the picked colour, and a grey's ring hue, come back.
    if (JSON.stringify(cpValue()) !== key) {
      Object.assign(CP, { h: c.h, s: c.s / 100, v: c.v / 100, dh: c.dh, ds: c.ds, dv: c.dv });
      CP.dhKept = cpGrey(CP.h, CP.s) && CP.dh >= 180 ? COLOR_RANGES.dh : null;
    }
  } else cpRestoreHue();
  st.on = !!c;
  paintColorSection(sec);
}
