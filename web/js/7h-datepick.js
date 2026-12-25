// The date filter's calendar section of the filter panel (7-desktop.js `filterPanelHtml`; the desktop popover and the
// phone's filter sheet share it): the [date taken | date added | date modified] mode chips, the two date fields, the
// year and month navigation rows, the 7×6 calendar and the summary line (only for a chosen range, a preview or an
// error, and in the date-taken mode how many items have no date taken; no hint text).
//
// State: S.filters.date = {by: "added"|"modified"|"taken", from: "YYYY-MM-DD"|"", to: "YYYY-MM-DD"|""} | null
// (local calendar days for added/modified, UTC days for taken; "" an open end; listing::DateFilter and the phone's
// select get [from 00:00, day after to 00:00) in ms). The mode is remembered in localStorage.dateBy while no date
// filter is on (a date filter carries its own mode); without one it is added.
//
// A click on a day filters that day at once and remembers its start (`st.anchor`); a second click closes the range;
// a click on a complete range starts a new pick. On the desktop the day under the pointer previews the range from the
// start (a pale band and a dashed ring). Direct input accepts YYYY-MM-DD, YYYY.M.D, YYYY/M/D and YYYYMMDD, applied on
// Enter or when the fields are left: one side alone is an open range, from > to is swapped, both empty clears the
// filter, and a value that is not a day marks its field and shows an error without touching the filter or the list.
//
// The circles: r = 9 + (rmax - 9) * sqrt(min(n / base, 1)); rmax is 18 px on the desktop (42 px rows) and 21 px on the
// phone (48 px rows); 0 items has no circle. base is the 95th percentile of the days with items in the current mode
// (the maximum when fewer than 20 days have items), from DS.dateHist(currentQuery(), by) — the date filter left out,
// cached by the data source. Month navigation is free (empty months and years too), hovering and the summary read only
// that result.
//
// `#fp-date` is built once per panel and `renderFilterPop` never redraws it (only `syncDateSection` updates it), so a
// hover or a value being typed is not lost when the list changes under the panel. Keyboard on the grid: arrows move
// a day or a week, PageUp/PageDown a month, Enter picks, Esc drops the remembered start.

const DP_MIN_R = 9;
/** The calendar mode while no date filter is on (memory when localStorage is closed). */
const DP = {
  by: (() => {
    try {
      const v = localStorage.getItem("dateBy");
      return DATE_BYS.includes(v) ? v : "added";
    } catch (_) { return "added"; }
  })(),
};

const dpPad2 = (n) => String(n).padStart(2, "0");
const dpLoc = () => (LANG === "zh" ? "zh-CN" : LANG);
let dpFmtLoc = "", dpFmtCache = null;
/** Intl formatters of the current language (year label, month label, day label, full day, weekday). */
function dpIntl() {
  const loc = dpLoc();
  if (dpFmtLoc === loc && dpFmtCache) return dpFmtCache;
  dpFmtLoc = loc;
  dpFmtCache = {
    year: new Intl.DateTimeFormat(loc, { year: "numeric" }),
    month: new Intl.DateTimeFormat(loc, { month: "long" }),
    day: new Intl.DateTimeFormat(loc, { month: "long", day: "numeric" }),
    full: new Intl.DateTimeFormat(loc, { year: "numeric", month: "long", day: "numeric", weekday: "long" }),
    wd: new Intl.DateTimeFormat(loc, { weekday: "short" }),
  };
  return dpFmtCache;
}
const dpKey = (y, m, d) => `${String(y).padStart(4, "0")}-${dpPad2(m + 1)}-${dpPad2(d)}`;
const dpMonthOf = (key) => { const p = parseDay(key); return { y: p.y, m: p.m - 1 }; };
const dpDateAt = (key) => { const p = parseDay(key); return new Date(p.y, p.m - 1, p.d); };
const dpAddDays = (key, n, by = DP.by) => { const p = parseDay(key); return dayKey(dayStart({ y: p.y, m: p.m, d: p.d + n }, by), by); };
function dpAddMonths(y, m, n) {
  const t = y * 12 + m + n;
  return [Math.floor(t / 12), ((t % 12) + 12) % 12];
}
/** The first day of the week in the language: 0 Sunday … 6 Saturday (Intl.Locale weekInfo, else ko/en/ja Sunday, zh Monday). */
function dpWeekStart() {
  try {
    const loc = new Intl.Locale(dpLoc());
    const info = typeof loc.getWeekInfo === "function" ? loc.getWeekInfo() : loc.weekInfo;
    if (info && info.firstDay >= 1 && info.firstDay <= 7) return info.firstDay % 7; // 1 Monday … 7 Sunday; JS 0 Sunday
  } catch (_) { /* the fallback below */ }
  return LANG === "zh" ? 1 : 0;
}
function dpWeekdayNames(start) {
  const f = dpIntl().wd, out = [];
  for (let i = 0; i < 7; i++) out.push(f.format(new Date(2023, 0, 1 + ((start + i) % 7)))); // 2023-01-01 was a Sunday
  return out;
}
/** A typed day as "YYYY-MM-DD", "" when empty, null when it is not a real day. */
function dpParseInput(raw) {
  const s = String(raw == null ? "" : raw).trim();
  if (!s) return "";
  const m = /^(\d{4})[-./](\d{1,2})[-./](\d{1,2})$/.exec(s) || /^(\d{4})(\d{2})(\d{2})$/.exec(s);
  if (!m) return null;
  const key = `${m[1]}-${dpPad2(+m[2])}-${dpPad2(+m[3])}`;
  return parseDay(key) ? key : null;
}
/** The histogram with prefix sums and the radius base (p95 of the days with items; the maximum under 20 such days). */
function dpHistPrepare(raw) {
  const days = raw && Array.isArray(raw.days) ? raw.days.map((n) => Number(n) || 0) : [];
  const pref = [0];
  for (let i = 0; i < days.length; i++) pref.push(pref[i] + days[i]);
  const pos = days.filter((n) => n > 0).sort((a, b) => a - b);
  let base = 0;
  if (pos.length) base = pos.length < 20 ? pos[pos.length - 1] : pos[Math.floor(0.95 * (pos.length - 1))];
  return { from: (raw && raw.from) || "", to: (raw && raw.to) || "", days, pref, base: Math.max(1, base), none: Math.max(0, Number(raw && raw.none) || 0) };
}
function dpCount(st, key) {
  const h = st.h;
  if (!h || !h.from || !h.days.length) return 0;
  const i = daysBetween(h.from, key);
  return i >= 0 && i < h.days.length ? h.days[i] || 0 : 0;
}
/** Sum of the histogram over local days from..to inclusive ("" is the histogram's end on that side). */
function dpSum(st, from, to) {
  const h = st.h;
  if (!h || !h.from || !h.days.length) return 0;
  const lo = from || h.from, hi = to || h.to;
  if (lo > hi) return 0;
  let a = Math.max(0, daysBetween(h.from, lo)), b = Math.min(h.days.length - 1, daysBetween(h.from, hi));
  if (a > b) return 0;
  return h.pref[b + 1] - h.pref[a];
}
const dpClearBad = (st) => { st.inputs.from.classList.remove("bad"); st.inputs.to.classList.remove("bad"); };
function dpCancelBlur(st) { clearTimeout(st.blurTimer); st.blurTimer = 0; st.dirty = {}; }

/** Build the section's DOM once per panel and tie its handlers to `sec._dp`. */
function buildDateSection(sec, p) {
  const d = S.filters.date || null;
  if (d && DATE_BYS.includes(d.by)) DP.by = d.by;
  const now = new Date(), at = d && (d.from || d.to);
  const m0 = at ? dpMonthOf(at) : { y: now.getFullYear(), m: now.getMonth() };
  sec.innerHTML = `<div class="fp-cap">${t("날짜")}</div>
    <div class="chips dp-mode" role="radiogroup" aria-label="${esc(t("기준 날짜"))}">
      <button class="chip sm st" type="button" role="radio" data-by="taken">${t("찍은 날짜")}</button>
      <button class="chip sm st" type="button" role="radio" data-by="added">${t("추가한 날짜")}</button>
      <button class="chip sm st" type="button" role="radio" data-by="modified">${t("수정한 날짜")}</button>
    </div>
    <div class="dp-inputs">
      <input class="dp-in" data-in="from" type="text" inputmode="numeric" autocomplete="off" spellcheck="false" aria-label="${esc(t("시작 날짜"))}" placeholder="YYYY-MM-DD">
      <span class="dp-dash">–</span>
      <input class="dp-in" data-in="to" type="text" inputmode="numeric" autocomplete="off" spellcheck="false" aria-label="${esc(t("끝 날짜"))}" placeholder="YYYY-MM-DD">
      <button class="copybtn st dp-x" type="button" aria-label="${esc(t("날짜 지우기"))}" title="${esc(t("날짜 지우기"))}">${ico("close")}</button>
    </div>
    <div class="dp-nav dp-ynav">
      <button class="copybtn st" type="button" data-ynav="-1" aria-label="${esc(t("이전 해"))}" title="${esc(t("이전 해"))}">${ico("arrowLeft")}</button>
      <b data-r="year"></b>
      <button class="copybtn st" type="button" data-ynav="1" aria-label="${esc(t("다음 해"))}" title="${esc(t("다음 해"))}">${ico("arrowRight")}</button>
    </div>
    <div class="dp-nav dp-mnav">
      <button class="copybtn st" type="button" data-nav="-1" aria-label="${esc(t("이전 달"))}" title="${esc(t("이전 달"))}">${ico("arrowLeft")}</button>
      <b data-r="month"></b>
      <button class="copybtn st" type="button" data-nav="1" aria-label="${esc(t("다음 달"))}" title="${esc(t("다음 달"))}">${ico("arrowRight")}</button>
    </div>
    <div class="dp-grid" role="grid" aria-label="${esc(t("날짜"))}" aria-rowcount="6" aria-colcount="7"></div>
    <div class="dp-sum" data-r="sum"></div>`;
  const q = (s) => sec.querySelector(s);
  const st = {
    phone: !!(p && p.closest(".fsheet")), y: m0.y, m: m0.m,
    grid: q(".dp-grid"), year: q('[data-r="year"]'), month: q('[data-r="month"]'), sum: q('[data-r="sum"]'),
    inputs: { from: q('[data-in="from"]'), to: q('[data-in="to"]') },
    x: q(".dp-x"), prev: q('[data-nav="-1"]'), next: q('[data-nav="1"]'),
    prevY: q('[data-ynav="-1"]'), nextY: q('[data-ynav="1"]'), modes: [...sec.querySelectorAll("[data-by]")],
    seen: JSON.stringify(d), h: null, hgen: 0, timer: 0, blurTimer: 0,
    anchor: null, hover: null, err: null, focusKey: null, focusWanted: null, dirty: {}, pointerDown: null, touch: null,
  };
  sec._dp = st;
  if (d) { st.inputs.from.value = d.from || ""; st.inputs.to.value = d.to || ""; }

  for (const b of st.modes) b.addEventListener("click", () => { dpCancelBlur(st); setDateMode(sec, b.dataset.by); });
  st.prev.addEventListener("click", () => moveDateMonth(sec, -1));
  st.next.addEventListener("click", () => moveDateMonth(sec, 1));
  st.prevY.addEventListener("click", () => moveDateYear(sec, -1));
  st.nextY.addEventListener("click", () => moveDateYear(sec, 1));
  st.x.addEventListener("click", () => { dpCancelBlur(st); commitDate(sec, null, null); });

  for (const which of ["from", "to"]) {
    const inp = st.inputs[which];
    inp.addEventListener("focus", () => { st.editing = which; st.dirty[which] = false; inp.classList.add("focus"); });
    inp.addEventListener("blur", (e) => {
      inp.classList.remove("focus");
      if (st.editing === which) st.editing = null;
      if (e.relatedTarget === st.inputs[which === "from" ? "to" : "from"]) return; // still in the fields
      if (!st.dirty.from && !st.dirty.to) return;
      clearTimeout(st.blurTimer);
      st.blurTimer = setTimeout(() => { st.blurTimer = 0; if (st.dirty.from || st.dirty.to) applyDateInputs(sec); }, 0);
    });
    inp.addEventListener("input", () => {
      st.dirty[which] = true;
      if (st.err) { st.err = null; dpClearBad(st); }
      paintDateChrome(sec);
    });
    inp.addEventListener("keydown", (e) => {
      if (e.key === "Enter" && !composing(e)) { e.preventDefault(); e.stopPropagation(); clearTimeout(st.blurTimer); st.blurTimer = 0; applyDateInputs(sec); }
      else if (e.key !== "Escape") e.stopPropagation();
    });
    inp.addEventListener("change", () => {
      if (!st.dirty[which]) return;
      clearTimeout(st.blurTimer); st.blurTimer = 0;
      applyDateInputs(sec);
    });
  }

  // A mouse press on a day goes before the blur of a field (so a typed value cannot redraw the grid out from under the
  // click); keyboard and programmatic clicks (`detail` 0) take the click handler. A touch or pen press is picked only
  // when it lifts without moving: dragging a day scrolls the sheet and must not pick that day.
  const guardClick = (key) => {
    st.pointerDown = key;
    setTimeout(() => { if (st.pointerDown === key) st.pointerDown = null; }, 1000);
  };
  st.grid.addEventListener("pointerdown", (e) => {
    if (e.pointerType === "mouse" ? e.button !== 0 : !e.isPrimary) return;
    const c = e.target.closest("[data-day]");
    if (!c || !st.grid.contains(c)) return;
    const key = c.dataset.day;
    guardClick(key);
    if (e.pointerType === "mouse") { selectDateDay(sec, key, true); return; }
    st.touch = { key, id: e.pointerId, x: e.clientX, y: e.clientY };
    try { st.grid.setPointerCapture(e.pointerId); } catch (_) { /* the pointer is already gone */ }
  });
  st.grid.addEventListener("pointermove", (e) => {
    const p = st.touch;
    if (!p || p.id !== e.pointerId) return;
    if (Math.hypot(e.clientX - p.x, e.clientY - p.y) > 8) st.touch = null;
  });
  st.grid.addEventListener("pointerup", (e) => {
    const p = st.touch;
    if (!p || p.id !== e.pointerId) return;
    st.touch = null;
    if (Math.hypot(e.clientX - p.x, e.clientY - p.y) > 8) return;
    guardClick(p.key); // the click after this pointerup must not pick the day again
    selectDateDay(sec, p.key, true);
  });
  const cancelTouch = (e) => { if (st.touch && st.touch.id === e.pointerId) st.touch = null; };
  st.grid.addEventListener("pointercancel", cancelTouch);
  st.grid.addEventListener("lostpointercapture", cancelTouch);
  st.grid.addEventListener("click", (e) => {
    if (e.detail !== 0 && st.pointerDown) { st.pointerDown = null; return; }
    const c = e.target.closest("[data-day]");
    if (!c || !st.grid.contains(c)) return;
    selectDateDay(sec, c.dataset.day, false);
  });
  st.grid.addEventListener("pointerover", (e) => {
    if (!DESK()) return;
    const c = e.target.closest("[data-day]");
    const k = c && st.grid.contains(c) ? c.dataset.day : null;
    if (k === st.hover) return;
    st.hover = k;
    paintDateGrid(sec);
    paintDateSummary(sec);
  });
  st.grid.addEventListener("pointerleave", () => {
    if (!DESK() || st.hover === null) return;
    st.hover = null;
    paintDateGrid(sec);
    paintDateSummary(sec);
  });
  st.grid.addEventListener("keydown", (e) => {
    const c = e.target.closest("[data-day]");
    if (!c) return;
    const k = c.dataset.day;
    const step = { ArrowLeft: -1, ArrowRight: 1, ArrowUp: -7, ArrowDown: 7 }[e.key];
    let next = null;
    if (step) next = dpAddDays(k, step);
    else if (e.key === "PageUp" || e.key === "PageDown") {
      const p = parseDay(k), delta = e.key === "PageUp" ? -1 : 1, dt = new Date(p.y, p.m - 1 + delta, 1);
      const last = new Date(dt.getFullYear(), dt.getMonth() + 1, 0).getDate();
      next = dpKey(dt.getFullYear(), dt.getMonth(), Math.min(p.d, last));
    } else if (e.key === "Enter" || e.key === " ") {
      e.preventDefault(); e.stopPropagation();
      selectDateDay(sec, k, false);
      return;
    } else if (e.key === "Escape" && st.anchor) {
      e.preventDefault(); e.stopPropagation();
      st.anchor = null;
      st.focusWanted = c.dataset.day;
      paintDateSection(sec);
      return;
    }
    if (!next) return;
    e.preventDefault(); e.stopPropagation();
    const mk = dpMonthOf(next);
    st.y = mk.y; st.m = mk.m;
    st.hover = null; st.focusKey = next; st.focusWanted = next;
    paintDateSection(sec);
  });

  paintDateSection(sec);
  scheduleDateHist(sec);
}

/** Update the mode chips, year and month navigation, clear button and summary line (no grid rebuild). */
function paintDateChrome(sec) {
  const st = sec._dp, f = dpIntl(), d = S.filters.date || null;
  for (const b of st.modes) {
    const on = b.dataset.by === DP.by;
    b.classList.toggle("on", on);
    b.setAttribute("aria-checked", on ? "true" : "false");
  }
  st.year.textContent = f.year.format(new Date(st.y, st.m, 1));
  st.month.textContent = f.month.format(new Date(st.y, st.m, 1));
  const cur = st.y * 12 + st.m;
  st.prevY.disabled = st.y <= 1;
  st.nextY.disabled = st.y >= 9999;
  st.prev.disabled = cur <= 12;
  st.next.disabled = cur >= 9999 * 12 + 11;
  const hasTyped = !!(st.inputs.from.value.trim() || st.inputs.to.value.trim());
  st.x.disabled = !d && !hasTyped && !st.err;
  paintDateSummary(sec);
}

/** The line under the calendar: the range and its count, the preview while hovering, or the bad-value error. */
function paintDateSummary(sec) {
  const st = sec._dp, f = dpIntl(), d = S.filters.date || null;
  if (st.err) {
    st.sum.innerHTML = `<span class="dp-err">${esc(t("날짜를 알아볼 수 없습니다 · 예: {0}", "2026-12-03"))}</span>`;
    return;
  }
  // In the date-taken mode: how many items have no date taken (left out of the calendar and the filter).
  const none = DP.by === "taken" && st.h && st.h.none > 0
    ? `<span class="dp-none">${esc(t("찍은 날짜가 없는 항목 {0}개는 빠집니다", Number(st.h.none).toLocaleString()))}</span>` : "";
  if (!d) {
    st.sum.innerHTML = none;
    return;
  }
  const count = (n) => esc(t("{0}개 항목", Number(n).toLocaleString()));
  const preview = !!(DESK() && st.anchor && st.hover && st.hover !== st.anchor);
  let from = d.from, to = d.to;
  if (preview) { from = st.anchor < st.hover ? st.anchor : st.hover; to = st.anchor < st.hover ? st.hover : st.anchor; }
  const n = dpSum(st, from || null, to || null);
  const day = (k) => esc(f.day.format(dpDateAt(k)));
  let text;
  if (preview) text = `<b>${day(from)} – ${day(to)}</b>`;
  else if (from && to && from === to) text = `<b>${day(from)}</b>`;
  else if (from && to) text = `<b>${day(from)} – ${day(to)}</b>`;
  else if (from) text = `<b>${day(from)} –</b>`;
  else text = `<b>– ${day(to)}</b>`;
  st.sum.innerHTML = `${text} · ${count(n)}${none}`;
}

/** Draw the 42 day cells (6 weeks): circles, range band, rings, today, the tooltip and the keyboard focus. */
function paintDateGrid(sec) {
  const st = sec._dp;
  const cw = 50, ch = st.phone ? 48 : 42, rmax = Math.min(cw, ch) / 2 - 3;
  const start = dpWeekStart(), wds = dpWeekdayNames(start);
  const first = new Date(st.y, st.m, 1);
  const offset = (first.getDay() - start + 7) % 7;
  const today = dayKey(Date.now()), f = dpIntl(); // today is the local wall-clock day (also in taken mode)
  const d = S.filters.date || null;
  const pv = st.anchor && st.hover && st.hover !== st.anchor
    ? { lo: st.anchor < st.hover ? st.anchor : st.hover, hi: st.anchor < st.hover ? st.hover : st.anchor } : null;
  let band = null, preview = false, selected = null;
  if (d && d.from && d.to && d.from !== d.to) {
    selected = { lo: d.from < d.to ? d.from : d.to, hi: d.from < d.to ? d.to : d.from };
    band = selected;
  } else if (pv) {
    band = pv;
    preview = true;
  }
  const active = document.activeElement;
  const focusedDay = st.grid.contains(active) && active.dataset ? active.dataset.day : null;
  const cells = [];
  for (let i = 0; i < 42; i++) {
    const dt = new Date(st.y, st.m, 1 - offset + i);
    cells.push({ dt, key: dpKey(dt.getFullYear(), dt.getMonth(), dt.getDate()), inMonth: dt.getMonth() === st.m && dt.getFullYear() === st.y });
  }
  const tabKey = (() => {
    if (st.focusKey && cells.some((c) => c.key === st.focusKey)) return st.focusKey;
    if (cells.some((c) => c.key === today)) return today;
    const firstIn = cells.find((c) => c.inMonth);
    return firstIn ? firstIn.key : cells[0].key;
  })();
  const html = cells.map(({ dt, key, inMonth }) => {
    const n = dpCount(st, key);
    let r = 0;
    if (inMonth && n > 0 && st.h && st.h.base > 0) r = DP_MIN_R + (rmax - DP_MIN_R) * Math.sqrt(Math.min(1, n / st.h.base));
    const isEnd = !!d && ((d.from && key === d.from) || (d.to && key === d.to));
    const isPvEnd = !!pv && key === st.hover;
    const inSelected = isEnd || (!!selected && key >= selected.lo && key <= selected.hi);
    let bandHtml = "";
    if (band && key >= band.lo && key <= band.hi) {
      const L = key === band.lo ? "50%" : "0", R = key === band.hi ? "50%" : "0";
      bandHtml = `<i class="dp-band${preview ? " pv" : ""}" style="left:${L};right:${R};height:${ch}px"></i>`;
    }
    const dot = r > 0 ? `<svg class="dp-dot" viewBox="0 0 ${cw} ${ch}" width="${cw}" height="${ch}" aria-hidden="true"><circle cx="${cw / 2}" cy="${ch / 2}" r="${r.toFixed(2)}"/></svg>` : "";
    const ring = isEnd || isPvEnd
      ? `<svg class="dp-ring${isPvEnd && !isEnd ? " pv" : ""}" viewBox="0 0 ${cw} ${ch}" width="${cw}" height="${ch}" aria-hidden="true"><circle cx="${cw / 2}" cy="${ch / 2}" r="${rmax + 1.5}"/></svg>` : "";
    const tip = DESK() && st.hover === key
      ? `<span class="dp-tip">${esc(f.day.format(dt) + " · " + t("{0}개 항목", n.toLocaleString()))}</span>` : "";
    const cls = ["dp-d", inMonth ? "" : "out", isEnd ? "end" : "", key === today ? "today" : "", key > today ? "future" : ""].filter(Boolean).join(" ");
    const aria = f.full.format(dt) + (n > 0 ? ", " + t("{0}개 항목", n.toLocaleString()) : "");
    return `<button type="button" class="${cls}" role="gridcell" data-day="${key}" tabindex="${key === tabKey ? 0 : -1}" aria-label="${esc(aria)}" aria-selected="${inSelected}" style="height:${ch}px">${bandHtml}${dot}${ring}<span class="num">${dt.getDate()}</span>${tip}</button>`;
  }).join("");
  const head = wds.map((w) => `<div class="dp-wd" role="columnheader">${esc(w)}</div>`).join("");
  st.grid.style.gridTemplateColumns = `repeat(7, minmax(0, ${cw}px))`; // (narrower on a phone of 320 points: the circles shrink with their day)
  st.grid.innerHTML = head + html;
  const want = st.focusWanted || focusedDay;
  st.focusWanted = null;
  if (want) {
    const el = st.grid.querySelector(`[data-day="${want}"]`);
    if (el) el.focus({ preventScroll: true });
  }
}

function paintDateSection(sec) {
  paintDateChrome(sec);
  paintDateGrid(sec);
}

/** Ask the data source for the whole-period histogram (debounced 60 ms, as loadCounts); the date filter is left out. */
function scheduleDateHist(sec) {
  const st = sec._dp;
  if (!st) return;
  clearTimeout(st.timer);
  const gen = ++st.hgen;
  st.timer = setTimeout(() => {
    st.timer = 0;
    if (gen !== st.hgen || !sec.isConnected) return;
    const by = DP.by;
    Promise.resolve().then(() => DS.dateHist(currentQuery(), by)).then((raw) => {
      if (gen !== st.hgen || !sec.isConnected || DP.by !== by) return;
      st.h = dpHistPrepare(raw);
      paintDateSection(sec);
    }).catch((e) => { if (e && e.code !== "no_library") console.warn("date histogram", e); });
  }, 60);
}

/** Show the stored filter, keeping what is being typed or hovered; rebuild from scratch the first time. */
function syncDateSection(p) {
  const sec = p.querySelector("#fp-date");
  if (!sec) return;
  if (!sec._dp) { buildDateSection(sec, p); return; }
  const st = sec._dp, d = S.filters.date || null;
  if (d && DATE_BYS.includes(d.by) && DP.by !== d.by) {
    DP.by = d.by;
    try { localStorage.setItem("dateBy", d.by); } catch (_) { /* private mode */ }
  }
  const key = JSON.stringify(d);
  if (key !== st.seen) {
    st.seen = key;
    st.anchor = null;
    st.err = null;
    st.hover = null;
    st.dirty = {};
    dpClearBad(st);
    st.inputs.from.value = d ? d.from || "" : "";
    st.inputs.to.value = d ? d.to || "" : "";
    if (d) { const mk = dpMonthOf(d.from || d.to); st.y = mk.y; st.m = mk.m; st.focusKey = null; st.focusWanted = null; }
  }
  paintDateSection(sec);
  scheduleDateHist(sec);
}

/** Apply the filter (or clear it with null) and remember the new anchor (a day starting a pick, or null). */
function commitDate(sec, next, anchor) {
  const st = sec._dp;
  const norm = next ? { by: next.by, from: next.from || "", to: next.to || "" } : null;
  const key = JSON.stringify(norm);
  st.anchor = anchor === undefined ? null : anchor;
  st.err = null;
  dpClearBad(st);
  st.dirty = {};
  st.inputs.from.value = norm ? norm.from : "";
  st.inputs.to.value = norm ? norm.to : "";
  st.seen = key;
  if (JSON.stringify(S.filters.date || null) !== key) setFilters({ ...S.filters, date: norm });
  scheduleDateHist(sec);
  paintDateSection(sec);
}

function applyDateInputs(sec) {
  const st = sec._dp;
  dpCancelBlur(st);
  const a = dpParseInput(st.inputs.from.value), b = dpParseInput(st.inputs.to.value);
  if (a === null || b === null) {
    st.err = { from: a === null, to: b === null };
    st.inputs.from.classList.toggle("bad", st.err.from);
    st.inputs.to.classList.toggle("bad", st.err.to);
    paintDateChrome(sec);
    return;
  }
  st.err = null;
  dpClearBad(st);
  let from = a, to = b;
  if (from && to && from > to) [from, to] = [to, from];
  if (!from && !to) { st.anchor = null; commitDate(sec, null, null); return; }
  const mk = dpMonthOf(from || to);
  st.y = mk.y; st.m = mk.m; st.focusKey = null; st.focusWanted = null;
  commitDate(sec, { by: DP.by, from, to }, null);
}

function selectDateDay(sec, key, fromPointer) {
  const st = sec._dp;
  dpCancelBlur(st);
  const mk = dpMonthOf(key);
  st.y = mk.y; st.m = mk.m;
  st.focusKey = key; st.focusWanted = key;
  st.hover = fromPointer ? key : null;
  if (st.anchor) {
    const lo = st.anchor <= key ? st.anchor : key, hi = st.anchor <= key ? key : st.anchor;
    commitDate(sec, { by: DP.by, from: lo, to: hi }, null);
  } else commitDate(sec, { by: DP.by, from: key, to: key }, key);
}

function setDateMode(sec, by) {
  const st = sec._dp, d = S.filters.date || null;
  if (!DATE_BYS.includes(by)) return;
  if (DP.by === by && (!d || d.by === by)) return;
  DP.by = by;
  try { localStorage.setItem("dateBy", by); } catch (_) { /* private mode */ }
  if (d) {
    const next = { by, from: d.from, to: d.to };
    st.seen = JSON.stringify(next);
    setFilters({ ...S.filters, date: next });
  }
  scheduleDateHist(sec);
  paintDateSection(sec);
}

function dpSetMonth(sec, delta) {
  const st = sec._dp;
  dpCancelBlur(st);
  let [y, m] = dpAddMonths(st.y, st.m, delta);
  if (y < 1) { y = 1; m = 0; } else if (y > 9999) { y = 9999; m = 11; }
  st.y = y; st.m = m;
  st.hover = null; st.focusKey = null; st.focusWanted = null;
  paintDateSection(sec);
}

function moveDateMonth(sec, delta) { dpSetMonth(sec, delta); }

function moveDateYear(sec, delta) { dpSetMonth(sec, delta * 12); }
