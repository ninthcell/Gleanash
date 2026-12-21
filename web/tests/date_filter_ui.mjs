// The date filter in the filter panel (web/js/7h-datepick.js): the mode chips, the two fields, the year and month
// navigation rows, the 7×6 calendar with its circles and range band, the summary line, and how it reaches the list.
// Part 1 is the phone's filter sheet over a real library (touch input); part 2 is the desktop popover with a fake
// `window.__TAURI__` that answers `list` and `date_hist` (mouse input; checks what the page asks).
//   - a click filters one day at once, a second closes the range, a third starts a new pick; a touch drag on a day
//     scrolls the sheet and picks nothing
//   - the desktop previews the range under the pointer while the start is picked; the phone has no hover
//   - direct input: several formats, bad values show an error and keep the filter and list, one side is an open range,
//     from > to is swapped, Enter or leaving the fields applies
//   - the mode chips (찍은 날짜, 추가한 날짜, 수정한 날짜) change the circles and the counts and keep the range;
//     dateBy is remembered while no date filter is on; taken days are UTC days and the taken summary line says how
//     many items without a date taken are left out
//   - sort menu has the taken orders; the info panel shows the date taken row above date added with its UTC offset
//   - circles: r = 9 + (rmax - 9) * sqrt(min(n / base, 1)), rmax 18 / 21, base p95 (max under 20 days), 0 has none,
//     no circle leaves its cell, out-of-month cells have no circle
//   - the year and month rows move freely: empty months and years can be reached, both at and beyond today's month and
//     before the earliest item month; no arrow stops
//   - the summary line is empty (and hidden) while no date is set; no hint text is shown before or while picking
//   - × clears the date only, 필터 지우기 clears it too; the filter badge counts the date as one filter
//
//   node web/tests/date_filter_ui.mjs [browser.exe] [--port 8862] [--dist <built web dir>] [--shots <folder>]
// `--shots`: the phone sheet with a range, the desktop popover with a range, and the desktop popover in the dark theme.
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const arg = (k, d) => { const i = argv.indexOf("--" + k); return i >= 0 ? argv[i + 1] : d; };
let fails = 0;
const check = (ok, what, got) => {
  console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 600)));
  if (!ok) fails++;
  return ok;
};
const J = JSON.stringify;

const SHOTS = arg("shots", "");
if (SHOTS) fs.mkdirSync(SHOTS, { recursive: true });

// ---------------------------------------------------------------- the fixture
// All days are relative to today (local time): a fixture month (this month once it has enough past days, else the one
// before) with 23 days that have items and 5 without, one day with 10 (the outlier), four days with 2 and the rest
// with 1; one day at the end of the month before (2 items) and one on the 1st of the next month (1 item, an
// out-of-month cell in the fixture month's grid). "modified" has five days only ([1, 2, 4, 8, 16]) so its base is
// the maximum (under 20 days), while "added" has 25 days with items so its base is the 95th percentile (= 2).
const pad2 = (n) => String(n).padStart(2, "0");
const keyOf = (y, m0, d) => `${y}-${pad2(m0 + 1)}-${pad2(d)}`;
const tsNoon = (y, m0, d) => new Date(y, m0, d, 12, 0, 0, 0).getTime();
const now = new Date();
const todayY = now.getFullYear(), todayM = now.getMonth(), todayD = now.getDate();
let TY = todayY, TM = todayM;
if (todayD < 15) { const p = new Date(todayY, todayM - 1, 1); TY = p.getFullYear(); TM = p.getMonth(); }
const monthDiff = (todayY * 12 + todayM) - (TY * 12 + TM); // 0 or 1
const PY = new Date(TY, TM - 1, 1).getFullYear(), PM = new Date(TY, TM - 1, 1).getMonth();
const NY = new Date(TY, TM + 1, 1).getFullYear(), NM = new Date(TY, TM + 1, 1).getMonth();
const D = (d) => keyOf(TY, TM, d);
const OLD = (() => { const e = new Date(PY, PM + 1, 0); return keyOf(e.getFullYear(), e.getMonth(), e.getDate()); })();
const NEXT1 = keyOf(NY, NM, 1);
const added = new Map(), modified = new Map();
for (let d = 1; d <= 28; d++) {
  if (d % 5 === 0) continue; // 0 items: no circle
  added.set(D(d), d === 12 ? 10 : [3, 8, 17, 22].includes(d) ? 2 : 1);
}
added.set(OLD, 2);
added.set(NEXT1, 1);
for (const [d, n] of [[2, 1], [6, 2], [9, 4], [12, 8], [14, 16]]) modified.set(D(d), n);
const dayList = (map) => { const out = []; for (const [k, n] of map) for (let i = 0; i < n; i++) out.push(k); return out; };
const addedDays = dayList(added), modifiedDays = dayList(modified);
const TOTAL = addedDays.length;
const ITEM_SPECS = [];
for (let i = 0; i < TOTAL; i++) {
  const parts = addedDays[i].split("-").map(Number);
  const mk = modifiedDays[i] || null;
  const mp = mk ? mk.split("-").map(Number) : null;
  ITEM_SPECS.push({ name: "date-" + pad2(i), id: "it" + i, added: tsNoon(parts[0], parts[1] - 1, parts[2]), modified: mp ? tsNoon(mp[0], mp[1] - 1, mp[2]) : 0, taken: 0, taken_off: null, day: addedDays[i] });
}
// Three items of added day 12 carry a date taken (floating wall clock written as UTC); the rest have none.
// Two straddle a UTC midnight: 23:30 on day 11 (day 11 UTC) and 00:30 on day 12 (day 12 UTC), so a local-day
// calendar would place them on the wrong cells in any non-UTC time zone.
const TAKEN_SPECS = ITEM_SPECS.filter((s) => s.day === D(12)).slice(0, 3);
TAKEN_SPECS[0].taken = Date.UTC(TY, TM, 11, 23, 30); TAKEN_SPECS[0].taken_off = 540;
TAKEN_SPECS[1].taken = Date.UTC(TY, TM, 12, 0, 30); TAKEN_SPECS[1].taken_off = -300;
TAKEN_SPECS[2].taken = Date.UTC(TY, TM, 12, 12, 0); TAKEN_SPECS[2].taken_off = null;
const TAKEN_A = TAKEN_SPECS[0], TAKEN_B = TAKEN_SPECS[1], TAKEN_C = TAKEN_SPECS[2];
const TAKEN_NONE = TOTAL - TAKEN_SPECS.length;
const NO_TAKEN = ITEM_SPECS.find((s) => !s.taken);
const takenNoneLabel = (n) => "찍은 날짜가 없는 항목 " + new Intl.NumberFormat("ko").format(n) + "개는 빠집니다";
const fmtTakenUtc = (ms) => { const d = new Date(ms); return `${d.getUTCFullYear()}/${pad2(d.getUTCMonth() + 1)}/${pad2(d.getUTCDate())} ${pad2(d.getUTCHours())}:${pad2(d.getUTCMinutes())}`; };
const offSuffix = (off, local) => off == null || off === local ? "" : ` (UTC${off < 0 ? "-" : "+"}${pad2(Math.floor(Math.abs(off) / 60))}:${pad2(Math.abs(off) % 60)})`;
const ITEMS = ITEM_SPECS.map((s, i) => ({
  id: s.id, name: s.name, ext: "png", mime: "image/png", size: 1000, width: 300, height: 200, tags: [], folders: [], annotation: "", url: "", star: 0, palette: [], palette_w: [],
  added: s.added, modified: s.modified, taken: s.taken, taken_off: s.taken_off, deleted: false, has_thumb: false, members: [], file: true,
}));
const sumMap = (map, lo, hi) => { let s = 0; for (const [k, n] of map) if ((!lo || k >= lo) && (!hi || k <= hi)) s += n; return s; };
const positive = (map) => [...map.values()].sort((a, b) => a - b);
const baseOf = (v) => (v.length < 20 ? v[v.length - 1] : v[Math.floor(0.95 * (v.length - 1))]);
const BASE_ADDED = baseOf(positive(added)), BASE_MOD = baseOf(positive(modified));
const radius = (n, base, rmax) => 9 + (rmax - 9) * Math.sqrt(Math.min(1, n / base));
const near = (a, b, eps = 0.08) => Math.abs(a - b) <= eps;
const fmtDay = (key) => new Intl.DateTimeFormat("ko", { month: "long", day: "numeric" }).format(new Date(...key.split("-").map((x, i) => (i === 1 ? +x - 1 : +x))));
const monthLabel = (y, m) => new Intl.DateTimeFormat("ko", { year: "numeric", month: "long" }).format(new Date(y, m, 1));
const yearLabel = (y) => new Intl.DateTimeFormat("ko", { year: "numeric" }).format(new Date(y, 0, 1));
const monthOnly = (m) => new Intl.DateTimeFormat("ko", { month: "long" }).format(new Date(2026, m, 1));
const shiftMonth = (y, m, n) => { const dt = new Date(y, m + n, 1); return [dt.getFullYear(), dt.getMonth()]; };
const itemCount = (n) => new Intl.NumberFormat("ko").format(n) + "개 항목";
const RADIUS_ADDED_18 = radius(1, BASE_ADDED, 18), RADIUS_ADDED_21 = radius(1, BASE_ADDED, 21);

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-datefilter-"));
let OUT = arg("dist", "");
if (!OUT) {
  OUT = path.join(tmp, "dist");
  const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${OUT}`], { encoding: "utf8" });
  if (r.status !== 0) { console.error(r.stderr || r.stdout); process.exit(1); }
}
const srv = await serveDist(OUT, +arg("port", 0) || 0);
let br = null;

/** Set an input's value as typing would and send `input`. */
const typeIn = (tab, which, v) => tab.js(`(() => { const i = document.querySelector("#fp-date [data-in=${which}]"); i.focus(); i.value = ${J(v)}; i.dispatchEvent(new Event("input", { bubbles: true })); })()`);
const blurInput = (tab, which) => tab.js(`document.querySelector("#fp-date [data-in=${which}]").blur()`);
const key = async (tab, k, code) => {
  await tab.s("Input.dispatchKeyEvent", { type: "rawKeyDown", key: k, code: k, windowsVirtualKeyCode: code });
  await tab.s("Input.dispatchKeyEvent", { type: "keyUp", key: k, code: k, windowsVirtualKeyCode: code });
};
const dt = (tab) => tab.js(`S.filters.date`);
const dtKey = async (tab) => tab.js(`JSON.stringify(S.filters.date)`);
const total = (tab) => tab.js(`LM.total`);
const yearShown = (tab) => tab.js(`document.querySelector("#fp-date [data-r=year]").textContent`);
const monthShown = (tab) => tab.js(`document.querySelector("#fp-date [data-r=month]").textContent`);
const viewShown = async (tab) => `${await yearShown(tab)} ${await monthShown(tab)}`;
const clickJs = (tab, sel) => tab.js(`document.querySelector(${J(sel)}).click()`);

/** Scroll an element into view and return its centre in page coordinates. */
const centreOf = (tab, sel) => tab.js(`(() => {
  const e = document.querySelector(${J(sel)});
  if (!e) return null;
  const r0 = e.getBoundingClientRect();
  if (r0.top < 8 || r0.bottom > innerHeight - 8) e.scrollIntoView({ block: "center" });
  const r = e.getBoundingClientRect();
  return [r.left + r.width / 2, r.top + r.height / 2];
})()`);
const touchAt = async (tab, [x, y]) => {
  await tab.s("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x, y, id: 0 }] });
  await tab.s("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
};
const tapCell = async (tab, keyName) => {
  const p = await centreOf(tab, `#fp-date [data-day="${keyName}"]`);
  await touchAt(tab, p);
};
/** Drag a finger from a day cell: a scroll gesture, not a tap. */
const dragCell = async (tab, keyName, dy) => {
  const p = await centreOf(tab, `#fp-date [data-day="${keyName}"]`);
  await tab.s("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: p[0], y: p[1], id: 0 }] });
  for (let i = 1; i <= 8; i++) {
    await tab.s("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x: p[0], y: p[1] + (dy * i) / 8, id: 0 }] });
    await wait(15);
  }
  await tab.s("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  await wait(150);
};
const mouse = (tab, type, [x, y], extra = {}) => tab.s("Input.dispatchMouseEvent", { type, x, y, button: "left", buttons: type === "mousePressed" ? 1 : 0, clickCount: 1, ...extra });
const moveToCell = async (tab, keyName) => {
  const p = await centreOf(tab, `#fp-date [data-day="${keyName}"]`);
  await mouse(tab, "mouseMoved", p, { buttons: 0 });
  return p;
};
const clickCell = async (tab, keyName) => {
  const p = await moveToCell(tab, keyName);
  await mouse(tab, "mousePressed", p);
  await mouse(tab, "mouseReleased", p);
};
/** Circle radii of the days in the current month view: {day: r} (no circle: absent). */
const radiiIn = (tab) => tab.js(`(() => {
  const out = {};
  for (const c of document.querySelectorAll("#fp-date .dp-d:not(.out)")) {
    const dot = c.querySelector(".dp-dot circle");
    if (dot) out[c.dataset.day] = +dot.getAttribute("r");
  }
  return out;
})()`);
const waitDots = (tab) => tab.until(`document.querySelectorAll("#fp-date .dp-dot").length > 0`, 5000);

try {
  br = await browser({ exe: EXE, profile: path.join(tmp, "profile"), base: srv.base });

  // ================================================================== 1. the phone's sheet (touch)
  console.log("1: the phone's filter sheet");
  const t = await br.tab();
  await t.s("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
  await t.s("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  await t.s("Page.bringToFront");
  await t.go("/");
  await t.js(`createLibrary("date filter test", "date filter password 1")`);
  check(await t.until(`!!L.store && !!S.lib`, 40000), "library created");
  await t.js(`enterLibrary()`);
  check(await t.until(`!!document.querySelector("#b-more")`, 20000), "the phone shell is up");
  await t.js(`(async () => { for (const n of ${J(ITEM_SPECS.map((s) => s.name))}) await DS.addAddress("https://example.com/" + n + ".png", { name: n }); await DS.reload(); })()`);
  check(await t.until(`S.lib && S.lib.items.length === ${TOTAL}`, 20000), `the library has ${TOTAL} items`, await t.js(`S.lib && S.lib.items.length`));
  // Give each item the fixture's added/modified stamps (the filter and the histogram read them from memory).
  await t.js(`(() => {
    const S_ = ${J(ITEM_SPECS.map((s) => ({ name: s.name, added: s.added, modified: s.modified, taken: s.taken, taken_off: s.taken_off })))};
    for (const x of S_) { const it = S.lib.items.find((i) => i.name === x.name); it.added = x.added; it.modified = x.modified; it.taken = x.taken; it.taken_off = x.taken_off; }
    refresh();
  })()`);
  check(await t.until(`LM.total === ${TOTAL}`, 5000), `all ${TOTAL} items listed`, await total(t));

  await clickJs(t, "#b-filter");
  check(await t.until(`!!document.querySelector(".fsheet .fp-date .dp-d")`, 4000), "the filter sheet has the date section");
  await wait(300);
  check(await t.js(`(() => { const s = document.querySelector("#fp-body").children; return s.length === 3 && s[0].id === "fp-main" && s[1].id === "fp-date" && s[2].id === "fp-color"; })()`), "the date section is between the file types (fp-main) and the colour section (fp-color)");
  check(await t.js(`document.querySelector("#fp-date .fp-cap").textContent === "날짜"`), "its caption is 날짜");
  check(await t.js(`(() => { const m = [...document.querySelectorAll("#fp-date .dp-mode [data-by]")]; return m.length === 3 && m.map((b) => b.textContent).join("|") === "찍은 날짜|추가한 날짜|수정한 날짜" && m[0].getAttribute("aria-checked") === "false" && m[1].getAttribute("aria-checked") === "true" && m[2].getAttribute("aria-checked") === "false" && document.querySelector("#fp-date .dp-mode").getAttribute("aria-label") === "기준 날짜"; })()`), "three mode chips (taken, added, modified; added on), a radiogroup named 기준 날짜");
  check(await t.js(`(() => { const i = [...document.querySelectorAll("#fp-date .dp-in")]; return i.length === 2 && i.every((x) => x.placeholder === "YYYY-MM-DD" && x.value === "") && i.map((x) => x.getAttribute("aria-label")).join("|") === "시작 날짜|끝 날짜"; })()`), "two empty fields with YYYY-MM-DD and their labels");
  check(await t.js(`(() => {
    const b = document.querySelector("#fp-date .dp-x");
    const rows = [["dp-ynav", "data-ynav", "이전 해", "다음 해"], ["dp-mnav", "data-nav", "이전 달", "다음 달"]];
    const ok = rows.every(([cls, attr, l, r]) => {
      const x = [...document.querySelectorAll("#fp-date ." + cls + " .copybtn")];
      return x.length === 2 && x.map((e) => e.getAttribute(attr)).join("|") === "-1|1" && x.map((e) => e.getAttribute("aria-label")).join("|") === l + "|" + r && x.map((e) => e.getAttribute("title")).join("|") === l + "|" + r && x.map((e) => e.querySelector("svg").dataset.i).join("|") === "arrowLeft|arrowRight";
    });
    return b.getAttribute("aria-label") === "날짜 지우기" && b.disabled && ok;
  })()`), "the clear × (disabled) and separate year and month rows with labelled arrows");
  check(await t.js(`document.querySelector("#fp-date [data-r=sum]").textContent === "" && getComputedStyle(document.querySelector("#fp-date [data-r=sum]")).display === "none"`), "the summary line is empty and hidden while no date is set (no instruction text)");
  check(await t.js(`(() => { const wd = [...document.querySelectorAll("#fp-date .dp-wd")].map((x) => x.textContent); return wd.length === 7 && wd[0] === "일" && wd[6] === "토" && document.querySelectorAll("#fp-date .dp-d").length === 42 && dpWeekStart() === 0; })()`), "weekday headers from Intl (Sunday first in ko) and 42 day cells", await t.js(`[...document.querySelectorAll("#fp-date .dp-wd")].map((x) => x.textContent)`));
  check(await t.js(`document.querySelector("#fp-date .dp-grid").getAttribute("role") === "grid" && document.querySelector("#fp-date .dp-d").getAttribute("role") === "gridcell"`), "the grid and its cells carry the grid roles");

  // --- navigation: today's month first; year and month arrows move freely (empty months, future and past)
  const nowLabel = monthLabel(todayY, todayM);
  check(await viewShown(t) === nowLabel && await yearShown(t) === yearLabel(todayY) && await monthShown(t) === monthOnly(todayM), "the calendar opens on today's month, in separate year and month rows", [await viewShown(t), await yearShown(t), await monthShown(t)]);
  check(await t.js(`(() => { const b = [...document.querySelectorAll("#fp-date .dp-nav .copybtn")]; return b.length === 4 && b.every((x) => !x.disabled); })()`), "all four arrows are enabled in today's month");
  await waitDots(t);
  const [fy1, fm1] = shiftMonth(todayY, todayM, 1);
  await clickJs(t, "#fp-date [data-nav='1']");
  await wait(80);
  check(await viewShown(t) === monthLabel(fy1, fm1) && await t.js(`[...document.querySelectorAll("#fp-date .dp-nav .copybtn")].every((x) => !x.disabled)`), "next month moves past today's month without stopping", await viewShown(t));
  const [fy2, fm2] = shiftMonth(todayY, todayM, 2);
  await clickJs(t, "#fp-date [data-nav='1']");
  await wait(160);
  check(await viewShown(t) === monthLabel(fy2, fm2) && await t.js(`document.querySelectorAll("#fp-date .dp-dot").length === 0 && document.querySelectorAll("#fp-date .dp-d").length === 42 && [...document.querySelectorAll("#fp-date .dp-nav .copybtn")].every((x) => !x.disabled)`), "an empty future month (0 items) opens, keeps its grid and has no circles", [await viewShown(t), await t.js(`document.querySelectorAll("#fp-date .dp-dot").length`)]);
  await clickJs(t, "#fp-date [data-nav='-1']"); await wait(80);
  await clickJs(t, "#fp-date [data-nav='-1']"); await wait(80);
  check(await viewShown(t) === nowLabel, "prev comes back to today's month", await viewShown(t));
  for (let i = 0; i < monthDiff; i++) { await clickJs(t, "#fp-date [data-nav='-1']"); await wait(80); }
  const targetLabel = monthLabel(TY, TM);
  check(await viewShown(t) === targetLabel, "prev moves to the fixture month", [await viewShown(t), targetLabel]);
  await clickJs(t, "#fp-date [data-nav='-1']");
  await wait(80);
  const oldLabel = monthLabel(PY, PM);
  check(await viewShown(t) === oldLabel && await t.js(`[...document.querySelectorAll("#fp-date .dp-nav .copybtn")].every((x) => !x.disabled)`), "prev goes on to the earliest item month without a stop", [await viewShown(t), oldLabel]);
  await clickJs(t, "#fp-date [data-nav='-1']");
  await wait(160);
  const [emptyY, emptyM] = shiftMonth(PY, PM, -1);
  check(await viewShown(t) === monthLabel(emptyY, emptyM) && await t.js(`document.querySelectorAll("#fp-date .dp-dot").length === 0 && [...document.querySelectorAll("#fp-date .dp-nav .copybtn")].every((x) => !x.disabled)`), "prev goes on into an empty month before the earliest item (no stop, no circles)", [await viewShown(t), await t.js(`document.querySelectorAll("#fp-date .dp-dot").length`)]);
  await clickJs(t, "#fp-date [data-ynav='-1']");
  await wait(80);
  check(await viewShown(t) === monthLabel(emptyY - 1, emptyM) && await yearShown(t) === yearLabel(emptyY - 1) && await monthShown(t) === monthOnly(emptyM), "the year row moves a whole year and keeps the month", [await viewShown(t), await yearShown(t), await monthShown(t)]);
  await clickJs(t, "#fp-date [data-ynav='1']");
  await wait(80);
  check(await viewShown(t) === monthLabel(emptyY, emptyM), "the next-year arrow returns to the same month", await viewShown(t));
  await clickJs(t, "#fp-date [data-nav='1']"); await wait(80);
  await clickJs(t, "#fp-date [data-nav='1']"); await wait(120);
  check(await viewShown(t) === targetLabel, "back on the fixture month", await viewShown(t));

  // --- taken mode: UTC days (items straddling a UTC midnight), the omitted count in the summary, dateBy
  await clickJs(t, '#fp-date [data-by="taken"]');
  check(await t.until(`!!document.querySelector('#fp-date [data-day="${D(11)}"] .dp-dot') && !document.querySelector('#fp-date [data-day="${D(1)}"] .dp-dot')`, 4000), "the taken chip switches the calendar to UTC days (23:30Z lands on day 11, 00:30Z and 12:00Z on day 12)", await t.js(`(() => { const c = (k) => document.querySelector('#fp-date [data-day="' + k + '"]'); return [!!c("${D(11)}")?.querySelector(".dp-dot"), !!c("${D(1)}")?.querySelector(".dp-dot")]; })()`));
  check(await t.js(`document.querySelector("#fp-date [data-by=taken]").getAttribute("aria-checked") === "true" && document.querySelector("#fp-date [data-by=added]").getAttribute("aria-checked") === "false" && localStorage.getItem("dateBy") === "taken"`), "the taken chip is on and remembered in dateBy");
  const radiiTakenPh = await radiiIn(t);
  check(near(radiiTakenPh[D(11)], radius(1, 2, 21), 0.06) && near(radiiTakenPh[D(12)], 21) && radiiTakenPh[D(10)] === undefined, "taken circles: day 11 has one item, day 12 two (base 2, rmax 21); other days none", [radiiTakenPh[D(11)], radiiTakenPh[D(12)], radius(1, 2, 21)]);
  check(await t.js(`document.querySelector("#fp-date .dp-none")?.textContent === ${J(takenNoneLabel(TAKEN_NONE))}`), "the taken summary says how many items without a date taken are left out", await t.js(`document.querySelector("#fp-date .dp-none")?.textContent`));
  check(await t.js(`document.querySelector("#fp-date [data-r=sum]").textContent === ${J(takenNoneLabel(TAKEN_NONE))}`), "while no date filter is on, the notice is the whole summary (no hint text)", await t.js(`document.querySelector("#fp-date [data-r=sum]").textContent`));
  await tapCell(t, D(12));
  check(await t.until(`S.filters.date && S.filters.date.by === "taken" && S.filters.date.from === "${D(12)}" && S.filters.date.to === "${D(12)}"`, 3000), "a tap in taken mode filters that UTC day", await dt(t));
  check(await total(t) === 2 && await t.js(`document.querySelector("#fp-date [data-r=sum]").textContent.includes(${J(fmtDay(D(12)) + " · " + itemCount(2))}) && document.querySelector("#fp-date .dp-none")?.textContent === ${J(takenNoneLabel(TAKEN_NONE))}`), "…2 items (00:30Z and 12:00Z on day 12) and the omitted notice stays in the summary", [await total(t), await t.js(`document.querySelector("#fp-date [data-r=sum]").textContent`)]);
  await clickJs(t, "#fp-date .dp-x");
  check(await t.until(`S.filters.date === null && LM.total === ${TOTAL}`, 4000), "× clears the taken date filter", await dt(t));
  await clickJs(t, '#fp-date [data-by="added"]');
  check(await t.until(`localStorage.getItem("dateBy") === "added" && !!document.querySelector('#fp-date [data-day="${D(1)}"] .dp-dot')`, 4000) && await t.js(`!document.querySelector("#fp-date .dp-none")`), "back to added mode: its circles return and the omitted notice is gone");
  check(await t.js(`document.querySelector("#fp-date [data-by=added]").getAttribute("aria-checked") === "true" && document.querySelector("#fp-date [data-by=taken]").getAttribute("aria-checked") === "false"`), "the added chip is on again");

  // --- circles (phone: rmax 21, base p95 = 2 in added mode)
  await waitDots(t);
  const radiiPh = await radiiIn(t);
  const badR = [];
  for (let d = 1; d <= 28; d++) {
    const k = D(d), n = added.get(k) || 0;
    if (!n) { if (radiiPh[k] !== undefined) badR.push([k, 0, radiiPh[k]]); }
    else if (!near(radiiPh[k], radius(n, BASE_ADDED, 21), 0.06)) badR.push([k, n, radiiPh[k], radius(n, BASE_ADDED, 21)]);
  }
  check(badR.length === 0, "phone circles follow the p95 rule (base 2, rmax 21); days with 0 items have none", badR.slice(0, 5));
  check(near(radiiPh[D(9)], RADIUS_ADDED_21) && near(radiiPh[D(12)], 21) && near(radiiPh[D(8)], 21), "a 1-item day is smaller than the maximum; 2 and 10 are full size", [radiiPh[D(9)], radiiPh[D(12)], radiiPh[D(8)], RADIUS_ADDED_21]);
  check(await t.js(`!document.querySelector('#fp-date [data-day="${NEXT1}"]').querySelector(".dp-dot") && document.querySelector('#fp-date [data-day="${NEXT1}"]').classList.contains("out")`), "an out-of-month cell (with an item) draws no circle");
  const fitPh = await t.js(`(() => {
    let worst = -Infinity;
    for (const c of document.querySelectorAll("#fp-date .dp-d")) {
      const cr = c.getBoundingClientRect();
      for (const circle of c.querySelectorAll(".dp-dot circle")) {
        const b = circle.getBoundingClientRect();
        worst = Math.max(worst, cr.left - b.left, b.right - cr.right, cr.top - b.top, b.bottom - cr.bottom);
      }
    }
    return worst;
  })()`);
  check(fitPh <= 0.5, "no circle reaches outside its own cell (phone)", fitPh);
  const cellPh = await t.js(`(() => { const r = document.querySelector("#fp-date [data-day='${D(12)}']").getBoundingClientRect(); return [Math.round(r.width), Math.round(r.height)]; })()`);
  check(cellPh[0] === 50 && cellPh[1] === 48, "phone cells are 50×48 px", cellPh);

  // --- a drag on a day scrolls the sheet and picks nothing (touch scroll, not a tap)
  await t.js(`document.querySelector("#fp-date").scrollIntoView({ block: "start" })`);
  await wait(200);
  const scroll0 = await t.js(`document.querySelector(".fsheet").scrollTop`);
  await dragCell(t, D(14), -140);
  const scroll1 = await t.js(`document.querySelector(".fsheet").scrollTop`);
  check(scroll1 > scroll0 && await t.js(`S.filters.date === null && document.querySelector("#fp-date")._dp.anchor === null && !document.querySelector("#fp-date .dp-ring")`), "a touch drag on a day scrolls the sheet and does not pick that day", [scroll0, scroll1, await dt(t)]);

  // --- a tap picks one day at once; a second closes the range; a third starts again
  await t.js(`document.querySelector("#fp-date").scrollIntoView({ block: "start" })`);
  await wait(200);
  await tapCell(t, D(12));
  check(await t.until(`S.filters.date && S.filters.date.by === "added" && S.filters.date.from === "${D(12)}" && S.filters.date.to === "${D(12)}"`, 3000), "the first tap filters that one day", await dt(t));
  check(await total(t) === 10, "…and the list has that day's 10 items", await total(t));
  check(await t.js(`S.filters.date && document.querySelector("#fp-date [data-in=from]").value === "${D(12)}" && document.querySelector("#fp-date [data-in=to]").value === "${D(12)}"`), "both fields show that day");
  check(await t.js(`document.querySelector("#fp-date [data-r=sum]").textContent === ${J(fmtDay(D(12)) + " · " + itemCount(10))}`), "the summary shows the day and its count, with no hint text", await t.js(`document.querySelector("#fp-date [data-r=sum]").textContent`));
  check(await t.js(`document.querySelector("#fp-date [data-day='${D(12)}']").classList.contains("end") && !!document.querySelector("#fp-date [data-day='${D(12)}'] .dp-ring:not(.pv)") && document.querySelector("#fp-date")._dp.anchor === "${D(12)}"`), "the picked day has the solid ring and is remembered as the start");
  check(await t.js(`JSON.parse(localStorage.getItem("filters")).date.from === "${D(12)}" && JSON.parse(localStorage.getItem("filters")).date.to === "${D(12)}"`), "the date filter is remembered with the filters");
  check(await t.js(`document.querySelector("#b-filter .d-badge")?.textContent === "1" && filterCount() === 1`), "the toolbar badge counts the date as one filter");
  check(await t.js(`!document.querySelector("#fp-date .dp-band.pv")`), "no hover preview happens on a tap");

  await tapCell(t, D(14));
  check(await t.until(`S.filters.date.from === "${D(12)}" && S.filters.date.to === "${D(14)}"`, 3000), "the second tap makes the range", await dt(t));
  check(await total(t) === 12, "…and the list has the 12 items of 12–14", await total(t));
  check(await t.js(`document.querySelector("#fp-date [data-in=from]").value === "${D(12)}" && document.querySelector("#fp-date [data-in=to]").value === "${D(14)}" && document.querySelector("#fp-date")._dp.anchor === null`), "the fields show the range and picking is finished");
  check(await t.js(`document.querySelector("#fp-date [data-r=sum]").textContent === ${J(fmtDay(D(12)) + " – " + fmtDay(D(14)) + " · " + itemCount(12))}`), "the summary shows the range and its count", await t.js(`document.querySelector("#fp-date [data-r=sum]").textContent`));
  check(await t.js(`(() => { const c = (k) => document.querySelector("#fp-date [data-day='" + k + "']"); return c("${D(12)}").classList.contains("end") && c("${D(14)}").classList.contains("end") && ${J([12, 13, 14].map(D))}.every((k) => !!c(k).querySelector(".dp-band")) && !c("${D(11)}").querySelector(".dp-band"); })()`), "both ends have the ring and the band covers 12–14 only");
  const sumBeforeThird = await t.js(`document.querySelector("#fp-date [data-r=sum]").textContent`);
  await tapCell(t, D(8));
  check(await t.until(`S.filters.date.from === "${D(8)}" && S.filters.date.to === "${D(8)}"`, 3000), "a tap on a complete range starts a new pick (one day)", await dt(t));
  check(await total(t) === 2 && await t.js(`document.querySelector("#fp-date")._dp.anchor === "${D(8)}" && document.querySelector("#fp-date [data-r=sum]").textContent === ${J(fmtDay(D(8)) + " · " + itemCount(2))} && !document.querySelector("#fp-date .dp-band")`), "…its list and start remembered; no hint is added; the old band is gone", [await total(t), sumBeforeThird]);

  // --- direct input: formats, Enter, one side, swap, bad value, blur
  await tapCell(t, D(12)); // pick 12 again so the range starts from a known single day
  await t.until(`S.filters.date.from === "${D(12)}" && S.filters.date.to === "${D(12)}"`, 3000);
  await typeIn(t, "from", `${TY}.${TM + 1}.9`);
  await typeIn(t, "to", `${TY}/${TM + 1}/14`);
  await key(t, "Enter", 13);
  check(await t.until(`S.filters.date.from === "${D(9)}" && S.filters.date.to === "${D(14)}"`, 3000), "dotted and slashed dates are read and applied on Enter", await dt(t));
  check(await t.js(`document.querySelector("#fp-date [data-in=from]").value === "${D(9)}" && document.querySelector("#fp-date [data-in=to]").value === "${D(14)}"`) && await total(t) === sumMap(added, D(9), D(14)), "…as YYYY-MM-DD in the fields, with the 14 items of 9–14", await total(t));

  // compact form, one side only -> open end
  await typeIn(t, "from", `${TY}${pad2(TM + 1)}12`);
  await typeIn(t, "to", "");
  await key(t, "Enter", 13);
  check(await t.until(`S.filters.date.from === "${D(12)}" && S.filters.date.to === ""`, 3000), "YYYYMMDD with an empty end is an open range (from that day on)", await dt(t));
  check(await total(t) === sumMap(added, D(12), null) && await t.js(`document.querySelector("#fp-date [data-r=sum]").textContent.includes(${J(fmtDay(D(12)) + " – · " + itemCount(sumMap(added, D(12), null)))})`), "…the list and summary show the open range to the latest day", [await total(t), await t.js(`document.querySelector("#fp-date [data-r=sum]").textContent`)]);

  // a bad end: error, bad border, filter and list stay; the bad text stays in the field
  const beforeBad = { d: await dtKey(t), n: await total(t), names: await t.js(`S.list.map((i) => i.name).sort().join()`) };
  await typeIn(t, "to", "2026-13-40");
  await key(t, "Enter", 13);
  await wait(100);
  check(await t.js(`document.querySelector("#fp-date [data-in=to]").classList.contains("bad") && !document.querySelector("#fp-date [data-in=from]").classList.contains("bad") && document.querySelector("#fp-date [data-in=to]").value === "2026-13-40"`), "a bad end value marks that field and keeps the typed text", await t.js(`[...document.querySelectorAll("#fp-date .dp-in")].map((x) => [x.value, x.className])`));
  check(await t.js(`document.querySelector("#fp-date .dp-err")?.textContent === "날짜를 알아볼 수 없습니다 · 예: 2026-12-03"`), "the summary shows the error with its example", await t.js(`document.querySelector("#fp-date [data-r=sum]").textContent`));
  check(await dtKey(t) === beforeBad.d && await total(t) === beforeBad.n && await t.js(`S.list.map((i) => i.name).sort().join()`) === beforeBad.names, "…and neither the filter nor the list changed", [await dtKey(t), await total(t)]);
  await typeIn(t, "from", "");
  await typeIn(t, "to", `${TY}-${pad2(TM + 1)}-9`);
  await key(t, "Enter", 13);
  check(await t.until(`S.filters.date.from === "" && S.filters.date.to === "${D(9)}"`, 3000) && await total(t) === sumMap(added, null, D(9)), "an empty start with a day is an open range (until that day)", [await dt(t), await total(t)]);
  check(await t.js(`!document.querySelector("#fp-date .dp-err") && !document.querySelector("#fp-date .dp-in.bad")`), "a good value clears the error");

  // from > to is swapped
  await typeIn(t, "from", D(14));
  await typeIn(t, "to", D(9));
  await key(t, "Enter", 13);
  check(await t.until(`S.filters.date.from === "${D(9)}" && S.filters.date.to === "${D(14)}"`, 3000) && await t.js(`document.querySelector("#fp-date [data-in=from]").value === "${D(9)}" && document.querySelector("#fp-date [data-in=to]").value === "${D(14)}"`), "from > to is swapped in the filter and the fields", await dt(t));

  // leaving the fields applies (blur)
  await typeIn(t, "from", D(12));
  await typeIn(t, "to", "");
  await blurInput(t, "to");
  await wait(120);
  check(await t.js(`S.filters.date.from === "${D(12)}" && S.filters.date.to === ""`), "leaving the fields applies the typed dates", await dt(t));
  // both empty and Enter clears the date
  await typeIn(t, "from", "");
  await key(t, "Enter", 13);
  check(await t.until(`S.filters.date === null`, 3000) && await total(t) === TOTAL && await t.js(`!document.querySelector("#b-filter .d-badge")`), "empty fields clear the date filter and its badge", [await dt(t), await total(t)]);

  // --- mode switch keeps the range; the circles and counts follow the mode
  await typeIn(t, "from", D(9));
  await typeIn(t, "to", D(14));
  await key(t, "Enter", 13);
  await t.until(`S.filters.date.from === "${D(9)}" && S.filters.date.to === "${D(14)}"`, 3000);
  await wait(150);
  check(await total(t) === sumMap(added, D(9), D(14)), "range 9–14 in added mode: 14", await total(t));
  await clickJs(t, '#fp-date [data-by="modified"]');
  check(await t.until(`S.filters.date && S.filters.date.by === "modified"`, 3000), "the modified chip switches the mode", await dt(t));
  check(await dt(t).then((d) => d.from === D(9) && d.to === D(14)) && await total(t) === sumMap(modified, D(9), D(14)), "…keeping the range, with that mode's count (28)", await total(t));
  check(await t.js(`document.querySelector("#fp-date [data-by=modified]").getAttribute("aria-checked") === "true" && document.querySelector("#fp-date [data-by=added]").getAttribute("aria-checked") === "false" && document.querySelector("#fp-date [data-in=from]").value === "${D(9)}" && document.querySelector("#fp-date [data-in=to]").value === "${D(14)}" && localStorage.getItem("dateBy") === "modified"`), "the chips, fields and dateBy show the modified mode");
  check(await t.until(`!document.querySelector('#fp-date [data-day="${D(8)}"] .dp-dot')`, 4000), "the circles are redrawn for modified (day 8 has no items there)");
  const radiiMod = await radiiIn(t);
  check(near(radiiMod[D(14)], radius(16, BASE_MOD, 21), 0.06) && near(radiiMod[D(9)], radius(4, BASE_MOD, 21), 0.06) && radiiMod[D(9)] < 21, "modified uses its own base (max 16, under 20 days): day 14 is full size, day 9 smaller", [radiiMod[D(14)], radiiMod[D(9)], BASE_MOD]);
  // clearing keeps the mode; it is remembered while no date filter is on
  await clickJs(t, "#fp-date .dp-x");
  check(await t.until(`S.filters.date === null`, 3000) && await total(t) === TOTAL && await t.js(`document.querySelector("#fp-date [data-by=modified]").classList.contains("on") && localStorage.getItem("dateBy") === "modified" && document.querySelector("#fp-date [data-in=from]").value === "" && document.querySelector("#fp-date [data-in=to]").value === ""`), "× clears the date only; the modified mode stays and is remembered", await dt(t));
  await t.js(`document.querySelector("#fp-date").scrollIntoView({ block: "start" })`);
  await clickJs(t, "#fp-date .dp-x"); // (disabled; no effect)
  await t.js(`closeTop()`);
  await t.until(`!document.querySelector(".fsheet")`, 4000);
  await clickJs(t, "#b-filter");
  check(await t.until(`!!document.querySelector(".fsheet .fp-date .dp-d")`, 4000) && await t.js(`document.querySelector("#fp-date [data-by=modified]").classList.contains("on") && !document.querySelector("#fp-date [data-by=added]").classList.contains("on")`), "opening the sheet again shows the remembered mode");
  await wait(300);
  await waitDots(t);

  // --- range crossing a month: the band continues into the out-of-month cells; no circles there
  await clickJs(t, '#fp-date [data-by="added"]');
  await t.until(`!S.filters.date || S.filters.date.by === "added"`, 3000);
  // put the range from the fixture month day 26 into next month day 1 (26..28 and NEXT1), then look at the fixture month
  const beforeCross = D(26);
  await typeIn(t, "from", beforeCross);
  await typeIn(t, "to", NEXT1);
  await key(t, "Enter", 13);
  check(await t.until(`S.filters.date && S.filters.date.from === "${beforeCross}" && S.filters.date.to === "${NEXT1}"`, 3000), "a range may cross into the next month");
  await wait(120);
  check(await viewShown(t) === targetLabel, "the view stays at the start date's month", await viewShown(t));
  check(await t.js(`(() => { const c = (k) => document.querySelector("#fp-date [data-day='" + k + "']"); const o = c("${NEXT1}"); return o && o.classList.contains("out") && !!o.querySelector(".dp-band") && !o.querySelector(".dp-dot") && !!c("${D(28)}").querySelector(".dp-band") && !!c("${D(26)}").querySelector(".dp-band"); })()`), "the band continues over the out-of-month days (with no circles); both in-month ends are on the band");
  // screenshot: phone sheet with a range selected
  if (SHOTS) {
    await typeIn(t, "from", D(9));
    await typeIn(t, "to", D(14));
    await key(t, "Enter", 13);
    await t.until(`S.filters.date && S.filters.date.from === "${D(9)}" && S.filters.date.to === "${D(14)}"`, 3000);
    await wait(150);
    await t.js(`document.querySelector("#fp-date").scrollIntoView({ block: "start" }); document.activeElement && document.activeElement.blur()`);
    await wait(500);
    const r = await t.s("Page.captureScreenshot", { format: "png" });
    const file = path.join(SHOTS, "date-phone-range.png");
    fs.writeFileSync(file, Buffer.from(r.result.data, "base64"));
    console.log("  shot " + file);
  }

  // --- 필터 지우기 clears the date too
  await clickJs(t, ".fsheet #fp-clear");
  check(await t.until(`S.filters.date === null && LM.total === ${TOTAL}`, 4000), "the panel's 필터 지우기 clears the date filter", [await dt(t), await total(t)]);
  check(await t.js(`document.querySelector("#fp-date [data-in=from]").value === "" && document.querySelector("#fp-date [data-in=to]").value === "" && !document.querySelector("#b-filter .d-badge") && !document.querySelector("#fp-date .dp-x:not(:disabled)")`), "…the fields empty and the badge gone");
  console.log(t.errors.length ? "page errors:\n  " + t.errors.slice(0, 5).join("\n  ") : "no page errors");
  if (t.errors.length) fails++;
  await t.close();

  // ================================================================== 2. the desktop popover (mouse, fake shell)
  console.log("2: the desktop popover");
  const TRANSPORT = `
if (!sessionStorage.__seen) { localStorage.removeItem("filters"); localStorage.removeItem("dateBy"); localStorage.removeItem("theme"); sessionStorage.__seen = "1"; }
window.__queries = [];
window.__dhist = [];
window.__listeners = {};
window.__items = ${J(ITEMS)};
window.__TAURI__ = {
  core: {
    invoke: async (cmd, payload) => {
      if (cmd !== "gl") return { maximized: false, on_top: false, focused: true, demo: false };
      const env = JSON.parse(new TextDecoder().decode(payload));
      const items = window.__items;
      const answer = () => {
        switch (env.cmd) {
          case "status": return { state: "open", name: "내 스크랩북", demo: false };
          case "folders": return [];
          case "counts": return { all: items.length, uncat: items.length, untagged: items.length, trash: 0, tags: [], exts: [["png", items.length]], folders: {} };
          case "info": return { device: "DESKTOP", dir: "C:\\\\Pictures\\\\Gleanash", hidden: 0, broken: 0, needs_key: [] };
          case "sync_status": return { relay: true, running: true, role: "archive", local_only: 0, wanted: 0, parked: 0, error: "", diverged: false, transfers: [], peers: [] };
          case "settings": return { lang: "ko", relay: "", keep_running: true, dpapi: true, remember_key: true, direct: true };
          case "space": return { full: null, read_only: false, unsaved: false, text: "" };
          case "devices": case "members": case "recently_deleted": case "missing_originals": return [];
          case "member_state": return { me: "m1" };
          case "backup": return { dest: "", every: "off", last: null, archives_unseen: [] };
          case "item": return { id: env.id, original_here: true, local_only: false };
          case "list": {
            const q = env.query || {}, f = q.filters || {};
            window.__queries.push(JSON.parse(JSON.stringify(q)));
            let sel = items.filter((x) => !f.color || colorMatches(f.color, x.palette));
            if (f.date) {
              const d = f.date, ts = (x) => (d.by === "taken" ? x.taken : d.by === "modified" ? x.modified : x.added) || 0;
              sel = sel.filter((x) => { const v = ts(x); return v !== 0 && (d.from == null || v >= d.from) && (d.to == null || v < d.to); });
            }
            return { rev: 1, total: sel.length, offset: env.offset || 0, items: sel.slice(env.offset || 0, (env.offset || 0) + env.limit) };
          }
          case "date_hist": {
            const mode = env.by === "taken" ? "taken" : env.by === "modified" ? "modified" : "added";
            window.__dhist.push(JSON.parse(JSON.stringify({ query: env.query, by: env.by, bounds: env.bounds })));
            const all = items.map((x) => (mode === "modified" ? x.modified : mode === "taken" ? x.taken : x.added) || 0);
            const none = all.filter((x) => x === 0).length;
            const stamps = all.filter((x) => x !== 0).sort((a, b) => a - b);
            const min = stamps.length ? stamps[0] : null, max = stamps.length ? stamps[stamps.length - 1] : null;
            let counts = null;
            if (env.bounds) {
              const b = env.bounds;
              counts = new Array(Math.max(0, b.length - 1)).fill(0);
              if (b.length >= 2 && stamps.length) {
                let k = 0; const last = b[b.length - 1];
                for (const ts of stamps) { if (ts < b[0]) continue; if (ts >= last) break; while (ts >= b[k + 1]) k++; counts[k]++; }
              }
            }
            return { rev: 1, min, max, none, counts };
          }
          default: return null;
        }
      };
      return new TextEncoder().encode(JSON.stringify({ v: 1, id: env.id, ok: true, result: answer() }));
    },
  },
  event: { listen: async (name, fn) => { (window.__listeners[name] = window.__listeners[name] || []).push(fn); return () => {}; } },
};
`;
  const d = await br.tab();
  await d.s("Emulation.setDeviceMetricsOverride", { width: 1200, height: 900, deviceScaleFactor: 1, mobile: false });
  await d.s("Page.addScriptToEvaluateOnNewDocument", { source: TRANSPORT });
  await d.go("/");
  check(await d.until(`S.list.length === ${TOTAL} && !!document.querySelector("#d-filter")`, 30000), `the desktop layout lists ${TOTAL} items`, await d.js(`[S.list.length, LM.total, window.__queries.length]`));

  // --- sort options and the info panel's date taken row
  const sortTail = await d.js(`sortOptions().slice(-1)`);
  check(J(sortTail) === J([["taken", "찍은 날짜"]]), "the sort fields end with the date taken (its direction is the menu's own)", sortTail);
  const rowsOf = (id) => d.js(`(() => { const box = document.createElement("div"); box.innerHTML = infoHtml(DS.get(${J(id)}), true); return [...box.querySelectorAll(".row")].map((r) => [r.children[0].textContent, r.children[1].textContent]); })()`);
  {
    const rowOf = async (s) => (await rowsOf(s.id)).find((r) => r[0] === "찍은 날짜");
    const aRow = await rowOf(TAKEN_A), bRow = await rowOf(TAKEN_B), cRow = await rowOf(TAKEN_C);
    const expA = fmtTakenUtc(TAKEN_A.taken) + offSuffix(TAKEN_A.taken_off, await d.js(`takenLocalOffset(${TAKEN_A.taken})`));
    const expB = fmtTakenUtc(TAKEN_B.taken) + offSuffix(TAKEN_B.taken_off, await d.js(`takenLocalOffset(${TAKEN_B.taken})`));
    const expC = fmtTakenUtc(TAKEN_C.taken);
    check(aRow && bRow && cRow && aRow[1] === expA && bRow[1] === expB && cRow[1] === expC, "the date taken row shows the wall clock (UTC getters) and appends (UTC±HH:MM) only when taken_off differs from this device's offset", [aRow, bRow, cRow, expA, expB, expC]);
    const aRows = await rowsOf(TAKEN_A.id);
    check(aRows.findIndex((r) => r[0] === "찍은 날짜") >= 0 && aRows.findIndex((r) => r[0] === "찍은 날짜") === aRows.findIndex((r) => r[0] === "추가한 날짜") - 1, "the date taken row sits just above date added", aRows.map((r) => r[0]));
    const noRows = await rowsOf(NO_TAKEN.id);
    check(!noRows.some((r) => r[0] === "찍은 날짜") && noRows.some((r) => r[0] === "추가한 날짜"), "an item without a date taken has no date taken row", noRows.map((r) => r[0]));
    if (SHOTS) {
      await d.js(`S.sel = new Set([${J(TAKEN_B.id)}]); updateSel();`);
      await wait(400);
      const r = await d.s("Page.captureScreenshot", { format: "png" });
      const file = path.join(SHOTS, "date-desktop-taken-prop.png");
      fs.writeFileSync(file, Buffer.from(r.result.data, "base64"));
      console.log("  shot " + file);
      await d.js(`S.sel = new Set(); updateSel();`);
      await wait(150);
    }
  }

  await d.js(`document.querySelector("#d-filter").click()`);
  check(await d.until(`!!document.querySelector(".d-pop .fp-date .dp-d")`, 4000), "the popover has the date section");
  check(await d.js(`(() => { const s = document.querySelector(".d-pop #fp-body").children; return s.length === 3 && s[0].id === "fp-main" && s[1].id === "fp-date" && s[2].id === "fp-color"; })()`), "between the file types and the colour picker");
  await wait(150);
  await waitDots(d);
  check(await d.js(`window.__dhist.length >= 2 && window.__dhist[0].bounds === undefined && Array.isArray(window.__dhist[1].bounds) && window.__dhist.every((e) => !(e.query.filters && e.query.filters.date))`), "date_hist: first without bounds, then with local day edges, the date filter left out", await d.js(`window.__dhist.map((e) => [e.by, !!e.bounds, e.query.filters && e.query.filters.date])`));
  check(await viewShown(d) === nowLabel, "the desktop calendar opens on today's month", await viewShown(d));

  // navigation: year and month arrows move freely (empty months and years too) and ask no new histogram call
  const dhistBeforeNav = await d.js(`window.__dhist.length`);
  const [dfy1, dfm1] = shiftMonth(todayY, todayM, 1);
  await clickJs(d, ".d-pop #fp-date [data-nav='1']");
  await wait(80);
  check(await viewShown(d) === monthLabel(dfy1, dfm1) && await d.js(`[...document.querySelectorAll(".d-pop #fp-date .dp-nav .copybtn")].every((x) => !x.disabled)`), "next month moves past today's month without stopping", await viewShown(d));
  const [dfy2, dfm2] = shiftMonth(todayY, todayM, 2);
  await clickJs(d, ".d-pop #fp-date [data-nav='1']");
  await wait(160);
  check(await viewShown(d) === monthLabel(dfy2, dfm2) && await d.js(`document.querySelectorAll(".d-pop #fp-date .dp-dot").length === 0 && [...document.querySelectorAll(".d-pop #fp-date .dp-nav .copybtn")].every((x) => !x.disabled)`), "an empty future month opens with no circles", await viewShown(d));
  await clickJs(d, ".d-pop #fp-date [data-nav='-1']"); await wait(80);
  await clickJs(d, ".d-pop #fp-date [data-nav='-1']"); await wait(80);
  for (let i = 0; i < monthDiff; i++) { await clickJs(d, ".d-pop #fp-date [data-nav='-1']"); await wait(80); }
  check(await viewShown(d) === targetLabel, "prev moves to the fixture month", await viewShown(d));
  await clickJs(d, ".d-pop #fp-date [data-nav='-1']");
  await wait(80);
  check(await viewShown(d) === oldLabel && await d.js(`[...document.querySelectorAll(".d-pop #fp-date .dp-nav .copybtn")].every((x) => !x.disabled)`), "prev goes on to the earliest item month without a stop", await viewShown(d));
  await clickJs(d, ".d-pop #fp-date [data-nav='-1']");
  await wait(160);
  const [dEmptyY, dEmptyM] = shiftMonth(PY, PM, -1);
  check(await viewShown(d) === monthLabel(dEmptyY, dEmptyM) && await d.js(`document.querySelectorAll(".d-pop #fp-date .dp-dot").length === 0 && [...document.querySelectorAll(".d-pop #fp-date .dp-nav .copybtn")].every((x) => !x.disabled)`), "prev goes on into an empty month before the earliest item (no stop, no circles)", await viewShown(d));
  await clickJs(d, ".d-pop #fp-date [data-ynav='-1']");
  await wait(80);
  check(await viewShown(d) === monthLabel(dEmptyY - 1, dEmptyM) && await d.js(`document.querySelector(".d-pop #fp-date [data-r=year]").textContent === ${J(yearLabel(dEmptyY - 1))} && document.querySelector(".d-pop #fp-date [data-r=month]").textContent === ${J(monthOnly(dEmptyM))}`), "the year row moves a whole year and keeps the month", await viewShown(d));
  await clickJs(d, ".d-pop #fp-date [data-ynav='1']");
  await wait(80);
  check(await viewShown(d) === monthLabel(dEmptyY, dEmptyM), "the next-year arrow returns to the same month", await viewShown(d));
  await clickJs(d, ".d-pop #fp-date [data-nav='1']"); await wait(80);
  await clickJs(d, ".d-pop #fp-date [data-nav='1']"); await wait(120);
  check(await viewShown(d) === targetLabel, "back on the fixture month", await viewShown(d));
  check(await d.js(`window.__dhist.length`) === dhistBeforeNav, "moving months and years asks no new histogram", [dhistBeforeNav, await d.js(`window.__dhist.length`)]);
  await d.js(`document.querySelector(".d-pop #fp-date").scrollIntoView({ block: "start" })`);
  await wait(150);

  // circles (desktop: rmax 18, base 2)
  const radiiD = await radiiIn(d);
  const badD = [];
  for (let dd = 1; dd <= 28; dd++) {
    const k = D(dd), n = added.get(k) || 0;
    if (!n) { if (radiiD[k] !== undefined) badD.push([k, 0, radiiD[k]]); }
    else if (!near(radiiD[k], radius(n, BASE_ADDED, 18), 0.06)) badD.push([k, n, radiiD[k], radius(n, BASE_ADDED, 18)]);
  }
  check(badD.length === 0, "desktop circles follow the p95 rule (base 2, rmax 18); 0 has none", badD.slice(0, 5));
  check(near(radiiD[D(9)], RADIUS_ADDED_18) && near(radiiD[D(12)], 18), "desktop 1-item and 10-item radii", [radiiD[D(9)], radiiD[D(12)], RADIUS_ADDED_18]);
  const fitD = await d.js(`(() => {
    let worst = -Infinity;
    for (const c of document.querySelectorAll(".d-pop #fp-date .dp-d")) {
      const cr = c.getBoundingClientRect();
      for (const circle of c.querySelectorAll(".dp-dot circle")) {
        const b = circle.getBoundingClientRect();
        worst = Math.max(worst, cr.left - b.left, b.right - cr.right, cr.top - b.top, b.bottom - cr.bottom);
      }
    }
    return worst;
  })()`);
  check(fitD <= 0.5, "no desktop circle reaches outside its own cell", fitD);
  check(await d.js(`(() => { const r = document.querySelector(".d-pop #fp-date [data-day='${D(12)}']").getBoundingClientRect(); return Math.round(r.width) === 50 && Math.round(r.height) === 42; })()`), "desktop cells are 50×42 px");
  check(await d.js(`!document.querySelector('.d-pop #fp-date [data-day="${NEXT1}"]').querySelector(".dp-dot") && document.querySelector('.d-pop #fp-date [data-day="${NEXT1}"]').classList.contains("out")`), "an out-of-month cell draws no circle");

  // --- mouse: one click, hover preview, second click, third click
  await d.js(`window.__sfCount = window.__queries.length`);
  await clickCell(d, D(12));
  check(await d.until(`S.filters.date && S.filters.date.by === "added" && S.filters.date.from === "${D(12)}" && S.filters.date.to === "${D(12)}"`, 4000), "the first click filters that day", await dt(d));
  check(await d.until(`LM.total === 10`, 4000) && await d.js(`document.querySelectorAll(".card").length === 10`), "the grid shows the day's 10 items", await d.js(`[LM.total, document.querySelectorAll(".card").length]`));
  check(await d.js(`(() => { const last = window.__queries.at(-1); return JSON.stringify(last.filters.date) === JSON.stringify(dateBounds({ by: "added", from: "${D(12)}", to: "${D(12)}" })); })()`), "the list is asked with filters.date as ms bounds [from 00:00, day after to 00:00)", await d.js(`window.__queries.at(-1).filters.date`));
  check(await d.js(`JSON.stringify(window.__dhist.at(-1).query.filters.date || null) === "null"`), "the histogram query leaves the date filter out");
  check(await d.js(`document.querySelector("#d-fcount")?.textContent === "1" && filterCount() === 1 && document.querySelector("#d-filter").classList.contains("on") && document.querySelector("#d-filter").getAttribute("aria-label").includes("필터 1개")`), "the toolbar badge shows 1 and the button is on");
  check(await d.js(`document.querySelector(".d-pop #fp-date [data-in=from]").value === "${D(12)}" && document.querySelector(".d-pop #fp-date [data-in=to]").value === "${D(12)}" && document.querySelector(".d-pop #fp-date [data-r=sum]").textContent === ${J(fmtDay(D(12)) + " · " + itemCount(10))}`), "fields and the day's summary after the first click, with no hint text");
  const qAfterClick = await d.js(`window.__queries.length`);
  const histAfterClick = await d.js(`window.__dhist.length`);
  // hover another day: preview only (no filter or list change)
  await moveToCell(d, D(14));
  await wait(120);
  check(await d.js(`S.filters.date.from === "${D(12)}" && S.filters.date.to === "${D(12)}" && LM.total === 10`), "hovering shows a preview without changing the filter or the list", await dt(d));
  check(await d.js(`(() => { const c = (k) => document.querySelector(".d-pop #fp-date [data-day='" + k + "']"); return ${J([12, 13, 14].map(D))}.every((k) => !!c(k).querySelector(".dp-band.pv")) && !!c("${D(14)}").querySelector(".dp-ring.pv") && !c("${D(12)}").querySelector(".dp-ring.pv"); })()`), "a pale preview band spans 12–14 and the day under the pointer has the dashed ring");
  check(await d.js(`document.querySelector(".d-pop #fp-date [data-r=sum]").textContent.includes(${J(fmtDay(D(12)) + " – " + fmtDay(D(14)) + " · " + itemCount(12))})`), "the summary shows the preview range and its count", await d.js(`document.querySelector(".d-pop #fp-date [data-r=sum]").textContent`));
  check(await d.js(`(() => { const t = document.querySelector('.d-pop #fp-date [data-day="${D(14)}"] .dp-tip'); return t && t.textContent === ${J(fmtDay(D(14)) + " · " + itemCount(1))}; })()`), "a tooltip shows the hovered day and its count", await d.js(`document.querySelector('.d-pop #fp-date [data-day="${D(14)}"] .dp-tip')?.textContent`));
  check(await d.js(`window.__queries.length`) === qAfterClick, "hovering asks no list", [qAfterClick, await d.js(`window.__queries.length`)]);
  await moveToCell(d, D(13));
  await wait(100);
  check(await d.js(`document.querySelector(".d-pop #fp-date [data-r=sum]").textContent.includes(${J(fmtDay(D(12)) + " – " + fmtDay(D(13)) + " · " + itemCount(11))}) && !!document.querySelector('.d-pop #fp-date [data-day="${D(13)}"] .dp-ring.pv') && !document.querySelector('.d-pop #fp-date [data-day="${D(14)}"] .dp-band')`), "moving to 13 shrinks the preview to 12–13", await d.js(`document.querySelector(".d-pop #fp-date [data-r=sum]").textContent`));
  // the panel drawn again (a list refresh) keeps the hover preview and a value being typed
  await moveToCell(d, D(14));
  await wait(100);
  await d.js(`renderFilterPop(DK.pop)`);
  check(await d.js(`!!document.querySelector(".d-pop #fp-date .dp-band.pv") && !!document.querySelector('.d-pop #fp-date [data-day="${D(14)}"] .dp-ring.pv') && document.querySelector(".d-pop #fp-date")._dp.anchor === "${D(12)}" && S.filters.date.to === "${D(12)}"`), "renderFilterPop keeps the hover preview and the start", await d.js(`document.querySelector(".d-pop #fp-date [data-r=sum]").textContent`));
  await typeIn(d, "to", "2026-12-3");
  await d.js(`renderFilterPop(DK.pop)`);
  check(await d.js(`document.querySelector(".d-pop #fp-date [data-in=to]").value === "2026-12-3" && document.activeElement === document.querySelector(".d-pop #fp-date [data-in=to]")`), "renderFilterPop keeps a value being typed");
  await typeIn(d, "to", "");
  await blurInput(d, "to");
  await wait(100);
  // leaving the fields with both empty clears the date; set the day again for the second click
  await clickCell(d, D(12));
  await d.until(`S.filters.date && S.filters.date.from === "${D(12)}" && S.filters.date.to === "${D(12)}"`, 4000);
  await moveToCell(d, D(14));
  await wait(100);
  const qAfterPreview = await d.js(`window.__queries.length`);
  await clickCell(d, D(14));
  check(await d.until(`S.filters.date.from === "${D(12)}" && S.filters.date.to === "${D(14)}"`, 4000), "the second click closes the range", await dt(d));
  check(await d.until(`LM.total === 12`, 4000) && await d.js(`document.querySelector(".d-pop #fp-date")._dp.anchor === null`), "…with its 12 items and no start remembered", await total(d));
  check(await d.js(`document.querySelector(".d-pop #fp-date [data-r=sum]").textContent === ${J(fmtDay(D(12)) + " – " + fmtDay(D(14)) + " · " + itemCount(12))} && !document.querySelector(".d-pop #fp-date .dp-band.pv")`), "the summary shows the range; no preview band", await d.js(`document.querySelector(".d-pop #fp-date [data-r=sum]").textContent`));
  check(await d.js(`!!document.querySelector('.d-pop #fp-date [data-day="${D(12)}"] .dp-ring:not(.pv)') && !!document.querySelector('.d-pop #fp-date [data-day="${D(14)}"] .dp-ring:not(.pv)')`), "both ends have the solid ring");
  check(await d.js(`window.__queries.length > ${qAfterPreview}`), "the second click asks the list again (the preview did not)");
  await clickCell(d, D(8));
  check(await d.until(`S.filters.date.from === "${D(8)}" && S.filters.date.to === "${D(8)}" && LM.total === 2`, 4000), "a third click starts a new pick (one day)", [await dt(d), await total(d)]);
  check(await d.js(`document.querySelector(".d-pop #fp-date")._dp.anchor === "${D(8)}" && document.querySelector(".d-pop #fp-date [data-r=sum]").textContent === ${J(fmtDay(D(8)) + " · " + itemCount(2))}`), "…single day and its start remembered, with its summary and no hint text");
  check(await d.js(`document.querySelector("#d-fcount")?.textContent === "1"`), "the date is one filter in the badge throughout");

  // --- direct input on the desktop (bad value keeps the list; swap; blur applies)
  await typeIn(d, "from", D(9));
  await typeIn(d, "to", `${TY}.${TM + 1}.14`);
  await key(d, "Enter", 13);
  check(await d.until(`S.filters.date.from === "${D(9)}" && S.filters.date.to === "${D(14)}" && LM.total === ${sumMap(added, D(9), D(14))}`, 4000), "typed dates apply on Enter (dotted form)", [await dt(d), await total(d)]);
  const beforeD = { d: await dtKey(d), n: await total(d), names: await d.js(`S.list.map((i) => i.name).sort().join()`) };
  await typeIn(d, "to", "2026-02-30");
  await key(d, "Enter", 13);
  await wait(100);
  check(await d.js(`document.querySelector(".d-pop #fp-date [data-in=to]").classList.contains("bad") && document.querySelector(".d-pop #fp-date .dp-err")?.textContent === "날짜를 알아볼 수 없습니다 · 예: 2026-12-03"`), "a bad end (Feb 30) shows the error and marks the field");
  check(await dtKey(d) === beforeD.d && await total(d) === beforeD.n && await d.js(`S.list.map((i) => i.name).sort().join()`) === beforeD.names, "…and the filter and list stay");
  await typeIn(d, "from", D(14));
  await typeIn(d, "to", D(9));
  await key(d, "Enter", 13);
  check(await d.until(`S.filters.date.from === "${D(9)}" && S.filters.date.to === "${D(14)}"`, 4000), "from > to is swapped on the desktop too", await dt(d));
  await typeIn(d, "from", D(6));
  await typeIn(d, "to", "");
  await blurInput(d, "to");
  await wait(120);
  check(await d.js(`S.filters.date.from === "${D(6)}" && S.filters.date.to === ""`) && await d.until(`LM.total === ${sumMap(added, D(6), null)}`, 4000), "leaving the fields applies an open range (from day 6 on)", [await dt(d), await total(d)]);

  // --- mode switch + persistence across a reload
  await typeIn(d, "from", D(9));
  await typeIn(d, "to", D(14));
  await key(d, "Enter", 13);
  await d.until(`S.filters.date.from === "${D(9)}" && S.filters.date.to === "${D(14)}" && LM.total === 14`, 4000);
  const modChip = await centreOf(d, '.d-pop #fp-date [data-by="modified"]');
  await mouse(d, "mouseMoved", modChip, { buttons: 0 });
  await mouse(d, "mousePressed", modChip);
  await mouse(d, "mouseReleased", modChip);
  check(await d.until(`S.filters.date && S.filters.date.by === "modified" && LM.total === ${sumMap(modified, D(9), D(14))}`, 4000), "the modified chip switches the mode and keeps the range (28 items)", [await dt(d), await total(d)]);
  check(await d.js(`window.__queries.at(-1).filters.date.by === "modified" && window.__queries.at(-1).filters.date.from === dateBounds({ by: "modified", from: "${D(9)}", to: "${D(14)}" }).from`), "the list is asked with the modified bounds");
  check(await d.until(`!document.querySelector('.d-pop #fp-date [data-day="${D(8)}"] .dp-dot')`, 4000), "the circles redraw for modified");
  const radiiD2 = await radiiIn(d);
  check(near(radiiD2[D(14)], radius(16, BASE_MOD, 18), 0.06) && near(radiiD2[D(9)], radius(4, BASE_MOD, 18), 0.06) && radiiD2[D(9)] < 18, "desktop modified base is its max (16): day 14 full, day 9 smaller", [radiiD2[D(14)], radiiD2[D(9)]]);
  // reload: the filter and list come back as the first query
  await d.s("Page.reload");
  check(await d.until(`S.list.length === ${sumMap(modified, D(9), D(14))} && !!document.querySelector("#d-filter")`, 30000), "after a reload the list is still the modified range", await d.js(`[S.list.length, LM.total]`));
  check(await d.js(`(() => { const f = window.__queries[0].filters.date; return f && f.by === "modified" && JSON.stringify(f) === JSON.stringify(dateBounds({ by: "modified", from: "${D(9)}", to: "${D(14)}" })) && filterCount() === 1 && document.querySelector("#d-fcount")?.textContent === "1"; })()`), "the first list asked has the date filter; the badge shows 1");
  await d.js(`document.querySelector("#d-filter").click()`);
  check(await d.until(`!!document.querySelector(".d-pop .fp-date .dp-d")`, 4000), "the popover opens again");
  await wait(120);
  await waitDots(d);
  check(await d.js(`document.querySelector(".d-pop #fp-date [data-in=from]").value === "${D(9)}" && document.querySelector(".d-pop #fp-date [data-in=to]").value === "${D(14)}" && document.querySelector(".d-pop #fp-date [data-by=modified]").classList.contains("on") && document.querySelector(".d-pop #fp-date [data-r=year]").textContent + " " + document.querySelector(".d-pop #fp-date [data-r=month]").textContent === ${J(targetLabel)} && document.querySelector(".d-pop #fp-date [data-r=sum]").textContent.includes(${J(fmtDay(D(9)) + " – " + fmtDay(D(14)) + " · " + itemCount(sumMap(modified, D(9), D(14))))})`), "…showing the fields, the modified mode, its year and month and the summary", await d.js(`document.querySelector(".d-pop #fp-date [data-r=sum]").textContent`));

  // --- screenshots: desktop range (added) then dark theme
  if (SHOTS) {
    await clickJs(d, '.d-pop #fp-date [data-by="added"]');
    await d.until(`S.filters.date && S.filters.date.by === "added"`, 4000);
    await wait(200);
    // A taller window for the picture so the whole popover (head, date section and colour) is visible at once.
    await d.s("Emulation.setDeviceMetricsOverride", { width: 1200, height: 1250, deviceScaleFactor: 1, mobile: false });
    await wait(300);
    await d.js(`document.querySelector(".d-pop").scrollTop = 0; document.activeElement && document.activeElement.blur()`);
    await wait(500);
    let r = await d.s("Page.captureScreenshot", { format: "png" });
    let file = path.join(SHOTS, "date-desktop-range.png");
    fs.writeFileSync(file, Buffer.from(r.result.data, "base64"));
    console.log("  shot " + file);
    await d.js(`setTheme("dark")`);
    await wait(400);
    r = await d.s("Page.captureScreenshot", { format: "png" });
    file = path.join(SHOTS, "date-desktop-dark.png");
    fs.writeFileSync(file, Buffer.from(r.result.data, "base64"));
    console.log("  shot " + file);
    await d.js(`setTheme("light")`);
    await d.s("Emulation.setDeviceMetricsOverride", { width: 1200, height: 900, deviceScaleFactor: 1, mobile: false });
    await wait(300);
  }

  // --- × clears the date only and keeps the mode; 필터 지우기 clears it too
  const modeBeforeClear = await d.js(`document.querySelector(".d-pop #fp-date [data-by].on").dataset.by`);
  await clickJs(d, ".d-pop #fp-date .dp-x");
  check(await d.until(`S.filters.date === null && LM.total === ${TOTAL}`, 4000), "× clears the date filter", [await dt(d), await total(d)]);
  check(await d.js(`document.querySelector(".d-pop #fp-date [data-by=${modeBeforeClear}]").classList.contains("on") && document.querySelector(".d-pop #fp-date [data-in=from]").value === "" && document.querySelector(".d-pop #fp-date [data-in=to]").value === "" && !document.querySelector("#d-fcount")?.textContent && document.querySelector(".d-pop #fp-date [data-r=sum]").textContent === "" && getComputedStyle(document.querySelector(".d-pop #fp-date [data-r=sum]")).display === "none"`), "…the mode stays, fields empty, badge gone, the summary line empty and hidden (no instruction text)", modeBeforeClear);
  await typeIn(d, "from", D(12));
  await typeIn(d, "to", D(12));
  await key(d, "Enter", 13);
  await d.until(`S.filters.date && LM.total === 10`, 4000);
  await clickJs(d, ".d-pop #fp-clear");
  check(await d.until(`S.filters.date === null && LM.total === ${TOTAL}`, 4000) && await d.js(`document.querySelector(".d-pop #fp-date [data-in=from]").value === "" && !document.querySelector("#d-fcount")?.textContent`), "the panel's 필터 지우기 clears the date filter too", await dt(d));

  // --- keyboard on the grid: arrows, Enter, Esc (cancels only the start; the popover stays), PageDown
  await d.js(`document.querySelector('.d-pop #fp-date [data-day="${D(12)}"]').focus()`);
  await key(d, "ArrowRight", 39);
  check(await d.js(`document.activeElement?.dataset?.day === "${D(13)}"`), "ArrowRight moves the focus to the next day", await d.js(`document.activeElement?.dataset?.day`));
  await key(d, "ArrowDown", 40);
  check(await d.js(`document.activeElement?.dataset?.day === "${keyOf(TY, TM, 20)}"`), "ArrowDown moves a week (to the same weekday)", await d.js(`document.activeElement?.dataset?.day`));
  await key(d, "Enter", 13);
  check(await d.until(`S.filters.date && S.filters.date.from === "${D(20)}" && S.filters.date.to === "${D(20)}"`, 4000), "Enter picks the focused day", await dt(d));
  await key(d, "Escape", 27);
  check(await d.js(`!!document.querySelector(".d-pop") && document.querySelector(".d-pop #fp-date")._dp.anchor === null && S.filters.date.from === "${D(20)}" && S.filters.date.to === "${D(20)}"`), "Esc drops the remembered start only; the popover stays and the one-day filter remains", await d.js(`[!!document.querySelector(".d-pop"), document.querySelector(".d-pop #fp-date")?._dp?.anchor]`));
  await d.js(`document.querySelector('.d-pop #fp-date [data-day="${D(20)}"]').focus()`);
  await key(d, "PageDown", 34);
  const nextMonth = new Date(TY, TM + 1, 1);
  check(await viewShown(d) === monthLabel(nextMonth.getFullYear(), nextMonth.getMonth()) && await d.js(`document.activeElement?.dataset?.day === "${keyOf(nextMonth.getFullYear(), nextMonth.getMonth(), 20)}"`), "PageDown goes to the same day in the next month", [await viewShown(d), await d.js(`document.activeElement?.dataset?.day`)]);
  await key(d, "PageUp", 33);
  check(await viewShown(d) === targetLabel && await d.js(`document.activeElement?.dataset?.day === "${D(20)}"`), "PageUp comes back to the same day", [await viewShown(d), await d.js(`document.activeElement?.dataset?.day`)]);

  // --- taken mode on the desktop: UTC-day circles, the omitted count, a click sends taken bounds
  await clickJs(d, ".d-pop #fp-date .dp-x");
  check(await d.until(`S.filters.date === null && LM.total === ${TOTAL}`, 4000), "× clears the day filter before the taken-mode checks", await dt(d));
  await wait(100);
  await clickJs(d, '.d-pop #fp-date [data-by="taken"]');
  check(await d.until(`!!document.querySelector('.d-pop #fp-date [data-day="${D(11)}"] .dp-dot') && !document.querySelector('.d-pop #fp-date [data-day="${D(1)}"] .dp-dot')`, 4000), "desktop taken mode draws the UTC-day circles (days 11 and 12, not day 1)", await d.js(`(() => { const c = (k) => document.querySelector(".d-pop #fp-date [data-day='" + k + "']"); return [!!c("${D(11)}")?.querySelector(".dp-dot"), !!c("${D(12)}")?.querySelector(".dp-dot"), !!c("${D(1)}")?.querySelector(".dp-dot")]; })()`));
  const radiiTakenD = await radiiIn(d);
  check(near(radiiTakenD[D(11)], radius(1, 2, 18), 0.06) && near(radiiTakenD[D(12)], 18), "desktop taken circles: day 11 one item, day 12 two (base 2, rmax 18)", [radiiTakenD[D(11)], radiiTakenD[D(12)], radius(1, 2, 18)]);
  check(await d.js(`document.querySelector(".d-pop #fp-date .dp-none")?.textContent === ${J(takenNoneLabel(TAKEN_NONE))} && document.querySelector(".d-pop #fp-date [data-by=taken]").classList.contains("on") && localStorage.getItem("dateBy") === "taken"`), "the desktop taken summary shows the omitted count and dateBy remembers taken", await d.js(`document.querySelector(".d-pop #fp-date .dp-none")?.textContent`));
  await clickCell(d, D(12));
  check(await d.until(`S.filters.date && S.filters.date.by === "taken" && S.filters.date.from === "${D(12)}" && S.filters.date.to === "${D(12)}" && LM.total === 2`, 4000), "a desktop click in taken mode filters UTC day 12 (2 items)", [await dt(d), await total(d)]);
  check(await d.js(`JSON.stringify(window.__queries.at(-1).filters.date) === JSON.stringify(dateBounds({ by: "taken", from: "${D(12)}", to: "${D(12)}" }))`), "the query carries taken bounds at UTC midnights", await d.js(`window.__queries.at(-1).filters.date`));
  check(await d.js(`document.querySelector(".d-pop #fp-date [data-r=sum]").textContent.includes(${J(fmtDay(D(12)) + " · " + itemCount(2))}) && document.querySelector(".d-pop #fp-date .dp-none")?.textContent === ${J(takenNoneLabel(TAKEN_NONE))}`), "the desktop summary shows the taken day's count and keeps the omitted notice", await d.js(`document.querySelector(".d-pop #fp-date [data-r=sum]").textContent`));
  if (SHOTS) {
    await mouse(d, "mouseMoved", [10, 10], { buttons: 0 });
    await wait(150);
    await d.s("Emulation.setDeviceMetricsOverride", { width: 1200, height: 1250, deviceScaleFactor: 1, mobile: false });
    await wait(250);
    await d.js(`document.querySelector(".d-pop").scrollTop = 0; document.activeElement && document.activeElement.blur();`);
    await wait(400);
    const r = await d.s("Page.captureScreenshot", { format: "png" });
    const file = path.join(SHOTS, "date-desktop-taken.png");
    fs.writeFileSync(file, Buffer.from(r.result.data, "base64"));
    console.log("  shot " + file);
    await d.s("Emulation.setDeviceMetricsOverride", { width: 1200, height: 900, deviceScaleFactor: 1, mobile: false });
    await wait(250);
  }

  console.log(d.errors.length ? "page errors:\n  " + d.errors.slice(0, 5).join("\n  ") : "no page errors");
  if (d.errors.length) fails++;
} catch (e) {
  console.error(e);
  fails++;
} finally {
  if (br) await br.close();
  srv.close();
  await rmrf(tmp);
}
console.log(fails ? `\n${fails} FAILED` : "\nall passed");
process.exit(fails ? 1 : 0);
