// The colour filter in the filter panel (web/js/7g-colorpick.js): a hue ring with a triangle (OKLCH), the
// preview chip and hex field, the three range sliders and the shapes they draw, the clear button. Part 1 is the phone's filter sheet over the page's own
// library (the in-memory selection, touch input); part 2 is the desktop popover with a fake `window.__TAURI__` that
// answers `list` (mouse input; checks what the page asks).
//   - a drag only previews: the filter (and the list) changes when the finger is lifted
//   - the panel drawn again in the middle of a drag does not break the drag
//   - arrow keys, the hex field, the sliders (their `change`, not `input`), the clear button, the panel's "필터 지우기"
//   - a grey opens the hue range to all; the picked colour is the same after the panel or the window is opened again
//   - the remembered filters keep the colour; a drag in the picker does not drag the phone's sheet away
//
//   node web/tests/color_filter_ui.mjs [browser.exe] [--port 8861] [--dist <built web dir>] [--shots <folder>]
// `--shots`: the phone's sheet and the desktop's popover with the default ranges, the hue only, and a grey.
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
  console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 500)));
  if (!ok) fails++;
  return ok;
};
const J = JSON.stringify;

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-colorfilter-"));
let OUT = arg("dist", "");
if (!OUT) {
  OUT = path.join(tmp, "dist");
  const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${OUT}`], { encoding: "utf8" });
  if (r.status !== 0) { console.error(r.stderr || r.stdout); process.exit(1); }
}
const srv = await serveDist(OUT, +arg("port", 0) || 0);
let br = null;

// Palettes chosen against a pure blue (0, 0, 255: hue 264, saturation 100, value 45) with the default ranges (±30°, ±35%,
// ±35%): Blue and Lilac are inside; Navy (saturation 49) and Sky (saturation 27, value 87) are not, nor is Red (hue).
const PALETTES = { Blue: [[0, 0, 250]], Lilac: [[40, 40, 255]], Navy: [[0, 0, 96]], Sky: [[190, 215, 255]], Red: [[250, 10, 10]], Grey: [[128, 128, 128]] };

/** The wheel's points in page coordinates (the picker's own geometry, scaled by what is on screen). */
const where = (t, expr) => t.js(`(() => { const w = document.querySelector(".cp-wheel"), r = w.getBoundingClientRect(), g = cpGeo, k = r.width / CP_SIZE, p = ${expr}; return [r.left + p[0] * k, r.top + p[1] * k]; })()`);
const hueAt = (deg) => `[g.c + g.Rm * Math.cos(${deg} * Math.PI / 180), g.c - g.Rm * Math.sin(${deg} * Math.PI / 180)]`;
/** Record the wheel's pointer events in the page (printed when a drag check fails: which event ended it). */
const LOG = `(() => { const w = document.querySelector(".cp-wheel"); window.__pe = []; for (const n of ["pointerdown", "pointermove", "pointerup", "pointercancel", "lostpointercapture", "gotpointercapture"]) w.addEventListener(n, (e) => window.__pe.push(n + ":" + e.pointerType + ":" + Math.round(e.clientX) + "," + Math.round(e.clientY)), true); })()`;
const VERTEX = `[g.C.x, g.C.y]`; // the hue's cusp
const CENTRE = `[(g.A.x + g.B.x + g.C.x) / 3, (g.A.y + g.B.y + g.C.y) / 3]`;
/** The point of the triangle for (s, v) of the shown hue (expression in the page). */
const atSV = (s, v) => `(() => { const Lc = okCusp(CP.h).L, c = ${s}, b = ${v} - c * Lc, a = 1 - b - c; return [a * g.A.x + b * g.B.x + c * g.C.x, a * g.A.y + b * g.B.y + c * g.C.y]; })()`;
/** The canvas's pixels at the wheel's points (CSS px). */
const pixels = (t, points) => t.js(`(() => { const cv = document.querySelector(".cp-cv"), c = cv.getContext("2d"), k = cv.width / CP_SIZE, g = cpGeo; return Object.fromEntries(Object.entries(${points}).map(([n, p]) => [n, [...c.getImageData(Math.round(p[0] * k), Math.round(p[1] * k), 1, 1).data]])); })()`);
const lum = (p) => 0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2];
/** Set a range slider ("dh", "ds", "dv") and send `input` or `change`. */
const slide = (t, key, v, ev) => t.js(`(() => { const r = document.querySelector(".cp-${key}"); r.value = ${v}; r.dispatchEvent(new Event("${ev}", { bubbles: true })); })()`);
const outputs = (t) => t.js(`[...document.querySelectorAll(".cp-rng output")].map((o) => o.textContent)`);
const near = (a, b, eps = 0.5) => Math.abs(a - b) <= eps;
const SHOTS = arg("shots", "");
if (SHOTS) fs.mkdirSync(SHOTS, { recursive: true });
const hexIn = (t, v) => t.js(`(() => { const i = document.querySelector(".cp-hex"); i.focus(); i.value = ${J(v)}; i.dispatchEvent(new Event("change", { bubbles: true })); i.blur(); })()`);
/** The report's shots: the default ranges, the hue only, a grey. */
async function shots(t, name) {
  if (!SHOTS) return;
  const shoot = async (state) => {
    await t.js(`(document.activeElement && document.activeElement.blur()); document.querySelector("#fp-color").scrollIntoView({ block: "end" })`);
    await wait(600);
    const r = await t.s("Page.captureScreenshot", { format: "png" });
    const file = path.join(SHOTS, `${name}-${state}.png`);
    fs.writeFileSync(file, Buffer.from(r.result.data, "base64"));
    console.log("  shot " + file);
  };
  await t.js(`document.querySelector(".cp-clear").click()`);
  await hexIn(t, "#c8643c");
  for (const [k, v] of [["dh", 30], ["ds", 35], ["dv", 35]]) await slide(t, k, v, "change");
  await shoot("default");
  await slide(t, "ds", 100, "change");
  await slide(t, "dv", 100, "change");
  await shoot("hue-only");
  await slide(t, "ds", 35, "change");
  await slide(t, "dv", 35, "change");
  await hexIn(t, "#808080");
  await shoot("grey");
}

try {
  br = await browser({ exe: EXE, profile: path.join(tmp, "profile"), base: srv.base });

  // ================================================================== 1. the phone's sheet (touch)
  console.log("1: the phone's filter sheet");
  const t = await br.tab();
  await t.s("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
  await t.s("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  await t.s("Page.bringToFront");
  await t.go("/");
  await t.js(`createLibrary("colour filter test", "colour filter password 1")`);
  check(await t.until(`!!L.store && !!S.lib`, 40000), "library created");
  await t.js(`enterLibrary()`);
  check(await t.until(`!!document.querySelector("#b-more")`, 20000), "the phone shell is up");
  await t.js(`(async () => { for (const n of ${J(Object.keys(PALETTES))}) await DS.addAddress("https://example.com/" + n + ".png", { name: n }); await DS.reload(); })()`);
  check(await t.until(`S.lib.items.length === 6`, 10000), "six items", await t.js(`S.lib.items.length`));
  // The previews' palettes are made by the page; here they are set directly (the filter reads them from memory).
  await t.js(`(() => { const P = ${J(PALETTES)}; for (const i of S.lib.items) i.palette = P[i.name]; refresh(); })()`);
  await wait(500);
  const total = () => t.js(`LM.total`);
  const names = () => t.js(`S.list.map((i) => i.name).sort().join()`);
  const color = () => t.js(`S.filters.color`);
  const touch = (type, pts) => t.s("Input.dispatchTouchEvent", { type, touchPoints: pts.map(([x, y], id) => ({ x, y, id })) });
  const key = async (k, code) => { await t.s("Input.dispatchKeyEvent", { type: "rawKeyDown", key: k, code: k, windowsVirtualKeyCode: code }); await t.s("Input.dispatchKeyEvent", { type: "keyUp", key: k, code: k, windowsVirtualKeyCode: code }); };

  await t.js(`document.querySelector("#b-filter").click()`);
  check(await t.until(`!!document.querySelector(".fsheet .cp-wheel")`, 4000), "the filter sheet has the colour section");
  await wait(800); // the sheet slides in
  // The date section sits between the file types and the colour picker (GL-447), so the colour picker is lower in the sheet now.
  check(await t.js(`(() => { const s = document.querySelector("#fp-body").children; return s[s.length - 1].id === "fp-color" && document.querySelector("#fp-color").previousElementSibling.id === "fp-date" && document.querySelector("#fp-date").previousElementSibling.id === "fp-main"; })()`), "it is the last section of the panel body (after the date section, which is after the file types)");
  await t.js(`document.querySelector("#fp-color").scrollIntoView({ block: "start" })`);
  await wait(250);
  check(await t.js(`document.querySelector("#fp-color").compareDocumentPosition(document.querySelector(".fp-find")) & Node.DOCUMENT_POSITION_FOLLOWING`) > 0, "…and above the tag and folder search");
  check(await t.js(`!!document.querySelector(".fsheet .cp.off") && document.querySelector(".cp-clear").disabled && [...document.querySelectorAll(".cp-range")].every((r) => r.disabled) && document.querySelector(".cp-hex").value === ""`), "no colour yet: the off look, clear and the three sliders disabled, no hex");
  check(J(await t.js(`[...document.querySelectorAll(".cp-rng")].map((l) => [l.querySelector("span").textContent, l.querySelector("input").max, l.querySelector("output").textContent])`)) === J([["색조 범위", "180", "±30°"], ["채도 범위", "100", "±35%"], ["명도 범위", "100", "±35%"]]), "three range sliders with the default half-widths", await outputs(t));
  check(await t.js(`!document.querySelector("#fp-color small") && !/정확도|비슷한 색/.test(document.querySelector("#fp-color").textContent)`), "no note by the title and no accuracy slider");
  check(await total() === 6, "six entries shown", await total());
  const w = await t.js(`(() => { const r = document.querySelector(".cp-wheel").getBoundingClientRect(); return [Math.round(r.width), Math.round(r.height), r.right <= innerWidth]; })()`);
  check(w[0] >= 160 && w[0] <= 200 && w[0] === w[1] && w[2], "the wheel is 160-200 px and fits the sheet", w);
  // The pixels: each angle of the ring is that hue's cusp, and the triangle goes from black (top) to white (bottom) and the cusp.
  const px = await pixels(t, `{ ring: [g.c + g.Rm, g.c], blue: ${hueAt(264.052)}, ringOut: [1, 1], centre: ${CENTRE}, top: [g.A.x + 3, g.A.y + 6], bottom: [g.B.x + 3, g.B.y - 6], vertex: [g.C.x - 3, g.C.y] }`);
  const cusp0 = await t.js(`okHsvToRgb(0, 1, okCusp(0).L)`);
  check(px.ring[3] === 255 && cusp0.every((v, i) => near(px.ring[i], v, 3)), "the ring at 0° is the cusp of OKLCH hue 0", [px.ring, cusp0]);
  check(px.blue[2] > 235 && px.blue[0] < 20 && px.blue[1] < 40, "…and pure blue sits at 264°", px.blue);
  check(px.ringOut[3] === 0, "outside the ring stays clear", px.ringOut);
  check(px.centre[3] === 255 && lum(px.top) < 50 && lum(px.bottom) > 200 && px.vertex[0] > 200 && px.vertex[1] < 80, "the triangle: black at the top, white at the bottom, the cusp at the right", px);
  const drawMs = await t.js(`(() => { const cv = document.querySelector(".cp-cv"); const a = performance.now(); for (let i = 0; i < 10; i++) cpDraw(cv, 40 + i, null); const ms = (performance.now() - a) / 10; cpDraw(cv, CP.h, null); return [cv.width, ms]; })()`);
  console.log(`  (a new hue's triangle is drawn in ${drawMs[1].toFixed(1)} ms on a ${drawMs[0]} px canvas)`);

  await t.js(LOG);
  // --- a drag only previews
  let [x, y] = await where(t, hueAt(240));
  await touch("touchStart", [[x, y]]);
  check(await t.until(`!document.querySelector(".cp.off")`, 3000), "touching the ring turns the picker on");
  const hex1 = await t.js(`document.querySelector(".cp-hex").value`);
  check(/^#[0-9a-f]{6}$/.test(hex1) && parseInt(hex1.slice(5, 7), 16) > parseInt(hex1.slice(1, 3), 16), "the chip and the hex show a blue", hex1);
  [x, y] = await where(t, hueAt(120));
  await touch("touchMove", [[x, y]]);
  await wait(150);
  const hex2 = await t.js(`document.querySelector(".cp-hex").value`);
  check(hex2 !== hex1 && parseInt(hex2.slice(3, 5), 16) > parseInt(hex2.slice(1, 3), 16), "moving along the ring changes the preview (a green)", [hex1, hex2]);
  check(await color() === null && await total() === 6, "…and the filter is not set while the finger is down", await color());
  // The panel drawn again in the middle of the drag (a library change would do this): the picker stays what it was.
  await t.js(`window.__wheel = document.querySelector(".cp-wheel"); window.__before = document.querySelector(".cp-hex").value; renderFilterPop(filterSheet); refresh();`);
  await wait(300);
  check(await t.js(`document.querySelector(".cp-wheel") === window.__wheel && document.querySelector(".cp-hex").value === window.__before && !document.querySelector(".cp.off")`), "the panel drawn again does not touch the picker");
  [x, y] = await where(t, hueAt(240));
  await touch("touchMove", [[x, y]]);
  await wait(150); // the page gets pointer moves with its frames
  const hex3 = await t.js(`document.querySelector(".cp-hex").value`);
  check(hex3 === hex1, "the drag goes on after it and ends where the finger is", [hex1, hex3, await t.js(`window.__pe.filter((e) => !e.startsWith("pointermove")).concat(window.__pe.length)`)]);
  await touch("touchEnd", []);
  check(await t.until(`!!S.filters.color`, 4000), "lifting the finger sets the filter");
  const c1 = await color();
  const shown = await t.js(`document.querySelector(".cp-hex").value`);
  check(J(Object.keys(c1)) === J(["h", "s", "v", "dh", "ds", "dv"]) && near(c1.h, 240) && c1.dh === 30 && c1.ds === 35 && c1.dv === 35 && await t.js(`hex(okHsvToRgb(S.filters.color.h, S.filters.color.s / 100, S.filters.color.v / 100))`) === shown, "…as {h, s, v, dh, ds, dv} of the shown colour", [c1, shown]);
  check(await t.js(`JSON.stringify(JSON.parse(localStorage.getItem("filters")).color) === JSON.stringify(S.filters.color)`), "remembered with the filters");
  check(await t.js(`document.querySelector("#b-filter .d-badge")?.textContent === "1"`), "the button counts it as one filter");

  // --- the triangle: the corner is the hue's cusp (pure blue at its hue)
  await hexIn(t, "#0000ff");
  check(await t.until(`LM.total === 2`, 4000) && await names() === "Blue,Lilac", "the default ranges keep the two near blues", [await total(), await names()]);
  [x, y] = await where(t, CENTRE);
  await touch("touchStart", [[x, y]]);
  await touch("touchEnd", []);
  check(await t.until(`S.filters.color.s < 60`, 4000), "a tap inside the triangle picks a less saturated colour", await color());
  [x, y] = await where(t, VERTEX);
  await touch("touchStart", [[x, y]]);
  await touch("touchEnd", []);
  check(await t.until(`S.filters.color.s > 99 && Math.abs(S.filters.color.v - 45.2) < 0.5 && document.querySelector(".cp-hex").value === "#0000ff"`, 4000), "the triangle's right corner is the cusp: pure blue", [await color(), await t.js(`document.querySelector(".cp-hex").value`)]);
  check(await t.until(`LM.total === 2`, 4000), "…the two near blues again", await names());

  // --- the three sliders: `input` previews (the shapes too), `change` stores
  // Points of the ring (far from and near the blue) and of the triangle (in and out of s = 1 ± 0.35, v = 0.452 ± 0.35).
  const SPOTS = `{ ringNear: ${hueAt(280)}, ringFar: ${hueAt(90)}, near: ${atSV(0.85, 0.45)}, lowS: ${atSV(0.2, 0.45)}, highV: ${atSV(0.1, 0.9)} }`;
  const bright = async () => Object.fromEntries(Object.entries(await pixels(t, SPOTS)).map(([n, p]) => [n, Math.round(lum(p))]));
  for (const k of ["dh", "ds", "dv"]) await slide(t, k, k === "dh" ? 180 : 100, "input");
  const full = await bright();
  check(J(await outputs(t)) === J(["전체", "전체", "전체"]), "at their maximum the sliders say 전체", await outputs(t));
  check(J(await color()) === J(await t.js(`JSON.parse(localStorage.getItem("filters")).color`)) && (await color()).dh === 30, "…and moving them has not stored anything", await color());
  await slide(t, "dh", 30, "input");
  let got = await bright();
  check(got.ringFar < full.ringFar * 0.7 && got.ringNear === full.ringNear && got.near === full.near && got.lowS === full.lowS, "the hue range darkens the ring outside it, and only the ring", [full, got]);
  await slide(t, "dh", 180, "input");
  await slide(t, "ds", 35, "input");
  got = await bright();
  check(got.lowS < full.lowS * 0.8 && got.highV < full.highV * 0.6 && got.near === full.near && got.ringFar === full.ringFar, "the saturation range darkens the triangle's less saturated side", [full, got]);
  await slide(t, "ds", 100, "input");
  await slide(t, "dv", 35, "input");
  got = await bright();
  check(got.highV < full.highV * 0.6 && got.near === full.near && got.lowS === full.lowS, "the value range darkens what is lighter than it", [full, got]);
  await slide(t, "ds", 35, "input");
  await slide(t, "dv", 35, "input");
  await slide(t, "dh", 12, "input");
  check(J(await outputs(t)) === J(["±12°", "±35%", "±35%"]), "the values read ±12° and ±35%", await outputs(t));
  await slide(t, "dh", 30, "input");

  await slide(t, "dh", 180, "input");
  await wait(200);
  check((await color()).dh === 30, "a slider being moved does not ask the list", await color());
  // The panel drawn again while a slider is held keeps what it shows.
  await t.js(`renderFilterPop(filterSheet)`);
  check(await t.js(`document.querySelector(".cp-dh").value`) === "180", "the panel drawn again does not pull the slider back");
  await slide(t, "dh", 180, "change");
  await slide(t, "ds", 100, "change");
  await slide(t, "dv", 100, "change");
  check(await t.until(`S.filters.color.dh === 180 && S.filters.color.ds === 100 && S.filters.color.dv === 100 && LM.total === 6`, 4000), "letting go stores them: every range at its maximum shows all six", [await color(), await names()]);
  await slide(t, "dh", 30, "change");
  check(await t.until(`LM.total === 4`, 4000) && await names() === "Blue,Lilac,Navy,Sky", "the hue only: the four blues", [await total(), await names()]);
  await slide(t, "ds", 35, "change");
  await slide(t, "dv", 35, "change");
  check(await t.until(`LM.total === 2`, 4000), "the default ranges again", await names());

  // --- the picker does not drag the sheet
  [x, y] = await where(t, CENTRE);
  await touch("touchStart", [[x, y]]);
  for (let i = 1; i <= 8; i++) await touch("touchMove", [[x, y + i * 30]]);
  await touch("touchEnd", []);
  await wait(900);
  check(await t.js(`!!document.querySelector(".fsheet.open") && !document.querySelector(".fsheet").style.transform`), "a drag in the picker does not pull the sheet down or close it");
  check(await t.until(`S.filters.color.s < 90`, 4000), "…it picked a colour instead (dragged below the triangle)", await color());
  [x, y] = await where(t, VERTEX);
  await touch("touchStart", [[x, y]]);
  await touch("touchEnd", []);
  // Dragged down into the white side it was a grey on the way or at the end; back at the corner the earlier hue range is back.
  check(await t.until(`S.filters.color.s > 99 && S.filters.color.dh === 30 && LM.total === 2`, 4000), "blue again, with the hue range it had", await color());

  // --- the keyboard
  await t.js(`document.querySelector(".cp-hue").focus()`);
  const h0 = await t.js(`+document.querySelector(".cp-hue").getAttribute("aria-valuenow")`);
  await key("ArrowRight", 39); await key("ArrowRight", 39); await key("ArrowRight", 39);
  const h1 = await t.js(`+document.querySelector(".cp-hue").getAttribute("aria-valuenow")`);
  check(h1 === (h0 + 3) % 360, "the arrow keys turn the hue one degree each (ring thumb)", [h0, h1]);
  check(near((await color()).h, 264.05, 0.1), "…the list is not asked on every key", await color());
  check(await t.until(`S.filters.color.h === ${h1}`, 4000), "…it is when the keys rest", await color());
  check(await t.js(`document.activeElement === document.querySelector(".cp-hue")`), "the focus stays on the thumb");
  await t.js(`document.querySelector(".cp-sv").focus()`);
  const sv = () => t.js(`[CP.s, CP.v]`);
  const sv0 = await sv();
  await key("ArrowLeft", 37);
  const sv1 = await sv();
  check(near(sv1[0], sv0[0] - 0.02, 1e-3) && near(sv1[1], sv0[1], 1e-3), "left lowers the saturation and keeps the value", [sv0, sv1]);
  await key("ArrowUp", 38);
  const sv2 = await sv();
  check(near(sv2[1], sv1[1] - 0.02, 1e-3) && sv2[0] <= sv1[0] + 1e-9, "up lowers the value (towards black)", [sv1, sv2]);
  await wait(500);

  // --- the hex field: the thumbs go where the colour is
  await hexIn(t, "#0000ff");
  check(await t.until(`S.filters.color.h === 264.052021 && LM.total === 2`, 4000), "a hex value entered is the colour", await color());
  await hexIn(t, "#f00");
  check(await t.until(`S.filters.color.h === 29.233885 && LM.total === 1`, 4000) && await names() === "Red", "a short hex value works", [await color(), await names()]);
  await hexIn(t, "zzz");
  await wait(300);
  check((await color()).h === 29.233885 && await t.js(`document.querySelector(".cp-hex").value`) === "#ff0000", "a wrong one changes nothing and the field shows the colour again");
  check(await t.js(`document.querySelector(".cp-thumb.cp-hue").getAttribute("aria-valuenow")`) === "29", "the ring thumb is at red's OKLCH hue");
  const off = await t.js(`(() => { const el = document.querySelector(".cp-sv"), g = cpGeo; return Math.hypot(parseFloat(el.style.left) - g.C.x, parseFloat(el.style.top) - g.C.y); })()`);
  check(off < 0.5, "…and the triangle's thumb at the cusp corner", off);
  // The picked colour is the same when the sheet is opened again and after a reload's reading of it.
  const round = await t.js(`(() => ["#ff0000", "#0000ff", "#c8643c", "#12ab9f", "#000078", "#ffff00", "#101010", "#fefefe"].filter((h) => {
    const i = document.querySelector(".cp-hex");
    i.focus(); i.value = h; i.dispatchEvent(new Event("change", { bubbles: true })); i.blur();
    Object.assign(CP, { h: 0, s: 0, v: 0 }); // forget it: only the stored value is left
    S.filters = loadFilters();
    document.querySelector("#fp-color")._cp.seen = undefined;
    renderFilterPop(filterSheet);
    return i.value !== h;
  }))()`);
  check(round.length === 0, "eight colours entered come back as the same hex value from what is stored", round);
  await t.js(`closeTop()`);
  await t.until(`!document.querySelector(".fsheet")`, 4000);
  await t.js(`document.querySelector("#b-filter").click()`);
  check(await t.until(`document.querySelector(".fsheet .cp-hex")?.value === "#fefefe"`, 4000), "the sheet opened again shows the same colour", await t.js(`document.querySelector(".cp-hex")?.value`));
  await wait(800);

  // --- a grey: the hue range opens to all, can be narrowed, and the earlier one comes back with a colour
  await t.js(`document.querySelector(".cp-clear").click()`);
  await hexIn(t, "#0000ff");
  await slide(t, "dh", 40, "change");
  await hexIn(t, "#808080");
  // (Sky passes too: saturation 27 and value 87 are within ±35 of this grey's 0 and 60.)
  check(await t.until(`S.filters.color.dh === 180 && S.filters.color.s < 0.01 && LM.total === 2`, 4000) && await names() === "Grey,Sky", "picking a grey sets the hue range to 전체 and shows the grey one", [await color(), await names()]);
  check((await outputs(t))[0] === "전체", "…the slider says so", await outputs(t));
  check(near((await color()).h, 264.05, 0.1), "…and the ring keeps the hue it had", await color());
  await hexIn(t, "#0000ff");
  check(await t.until(`S.filters.color.dh === 40`, 4000), "back to a colour: the hue range it had", await color());
  await hexIn(t, "#808080");
  await slide(t, "dh", 50, "change");
  await hexIn(t, "#707070");
  check(await t.until(`Math.abs(S.filters.color.v - 54.5) < 1 && S.filters.color.dh === 50`, 4000), "narrowed by hand it stays narrowed, also on another grey", await color());
  await hexIn(t, "#0000ff");
  check(await t.until(`S.filters.color.h > 264 && S.filters.color.dh === 50`, 4000), "…and on a colour afterwards", await color());
  await slide(t, "dh", 30, "change");

  // --- clear
  await t.js(`document.querySelector(".cp-clear").click()`);
  check(await t.until(`S.filters.color === null && LM.total === 6`, 4000), "the clear button turns the colour filter off");
  check(await t.js(`!!document.querySelector(".cp.off") && document.querySelector(".cp-hex").value === "" && document.querySelector(".cp-clear").disabled && !document.querySelector("#b-filter .d-badge")`), "…the picker is off again and the count is gone");
  check(await t.js(`JSON.parse(localStorage.getItem("filters")).color === null`), "…and forgotten");
  await hexIn(t, "#0000ff");
  await t.until(`LM.total === 2`, 4000);
  await t.js(`document.querySelector(".fsheet #fp-clear").click()`);
  check(await t.until(`S.filters.color === null && LM.total === 6 && !!document.querySelector(".cp.off")`, 4000), "the panel's 필터 지우기 clears the colour too");
  await hexIn(t, "#0000ff");
  await t.until(`LM.total === 2`, 4000);
  check(await t.js(`JSON.stringify(loadFilters().color) === JSON.stringify({ h: 264.052021, s: 100, v: 45.201, dh: 30, ds: 35, dv: 35 })`), "the remembered filters give the colour back as hue, saturation, value and ranges (what a reload reads)", await t.js(`loadFilters().color`));
  await shots(t, "phone");
  console.log(t.errors.length ? "page errors:\n  " + t.errors.slice(0, 5).join("\n  ") : "no page errors");
  if (t.errors.length) fails++;
  await t.close();

  // ================================================================== 2. the desktop popover (mouse, fake shell)
  console.log("2: the desktop popover");
  const ITEMS = Object.entries(PALETTES).map(([name, palette], i) => ({
    id: "it" + i, name, ext: "png", mime: "image/png", size: 1000, width: 400, height: 300, tags: [], folders: [], annotation: "", url: "", star: 0, palette,
    added: 1763000000000 + i * 1000, modified: 1763000000000 + i * 1000, deleted: false, has_thumb: true, members: [], file: true,
  }));
  const TRANSPORT = `
if (!sessionStorage.__seen) { localStorage.removeItem("filters"); sessionStorage.__seen = "1"; } // the phone part above left a colour behind; a reload keeps its own
window.__queries = [];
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
            // The shell's own rule is listing::ColorFilter (Rust); this stand-in uses the page's twin of it.
            const sel = items.filter((x) => !f.color || colorMatches(f.color, x.palette));
            return { rev: 1, total: sel.length, offset: env.offset || 0, items: sel.slice(env.offset || 0, (env.offset || 0) + env.limit) };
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
  await d.s("Emulation.setDeviceMetricsOverride", { width: 1200, height: 760, deviceScaleFactor: 1, mobile: false });
  await d.s("Page.addScriptToEvaluateOnNewDocument", { source: TRANSPORT });
  await d.go("/");
  check(await d.until(`S.list.length === 6 && !!document.querySelector("#d-filter")`, 30000), "the desktop layout lists six items", await d.js(`[S.list.length, LM.total, JSON.stringify(window.__queries)]`));
  await wait(300);
  const mouse = (type, [x, y], extra = {}) => d.s("Input.dispatchMouseEvent", { type, x, y, button: "left", buttons: type === "mouseReleased" ? 0 : 1, clickCount: 1, ...extra });
  const colored = () => d.js(`window.__queries.filter((q) => q.filters && q.filters.color).length`);
  await d.js(`document.querySelector("#d-filter").click()`);
  check(await d.until(`!!document.querySelector(".d-pop .cp-wheel")`, 4000), "the popover has the colour section");
  await d.js(LOG);
  await d.js(`window.__sf = []; { const o = setFilters; setFilters = (f) => { window.__sf.push(new Error().stack); return o(f); }; }`);
  check(await d.js(`document.querySelector(".d-pop #fp-color").nextElementSibling === null && document.querySelector(".d-pop .fp-body").nextElementSibling.classList.contains("fp-find")`), "last in the panel body, above the tag and folder search");
  // The date section above the colour picker pushes it below the popover's first view: scroll it into view for the mouse.
  await d.js(`document.querySelector(".d-pop #fp-color").scrollIntoView({ block: "start" })`);
  await wait(200);
  [x, y] = await where(d, hueAt(240));
  await mouse("mouseMoved", [x, y], { buttons: 0 });
  await mouse("mousePressed", [x, y]);
  [x, y] = await where(d, hueAt(200));
  await mouse("mouseMoved", [x, y]);
  [x, y] = await where(d, hueAt(240));
  await mouse("mouseMoved", [x, y]);
  await wait(500);
  check(await colored() === 0 && !(await d.js(`!!document.querySelector(".cp.off")`)), "dragging with the mouse previews only (no list asked for the colour)", [await colored(), await d.js(`window.__pe.filter((e) => !e.startsWith("pointermove")).concat(window.__pe.length)`), await d.js(`window.__sf`), await d.js(`JSON.stringify(window.__queries)`)]);
  await mouse("mouseReleased", [x, y]);
  check(await d.until(`window.__queries.some((q) => q.filters && q.filters.color && q.filters.color.dh === 30 && q.filters.color.ds === 35 && q.filters.color.rgb === undefined)`, 4000), "releasing asks the dispatcher with filters.color {h, s, v, dh, ds, dv}", await d.js(`window.__queries.slice(-1)`));
  [x, y] = await where(d, VERTEX);
  await mouse("mousePressed", [x, y]);
  await mouse("mouseReleased", [x, y]);
  check(await d.until(`window.__queries.some((q) => q.filters && q.filters.color && q.filters.color.s > 99)`, 4000), "the triangle's corner sends the hue's cusp", await d.js(`window.__queries.slice(-1)`));
  await hexIn(d, "#0000ff");
  await d.until(`S.filters.color.h === 264.052021`, 4000);
  const n = await colored();
  await slide(d, "dh", 20, "input");
  await wait(200);
  check(await colored() === n, "a slider being moved asks nothing", [n, await colored()]);
  await slide(d, "dh", 20, "change");
  check(await d.until(`window.__queries.at(-1).filters.color?.dh === 20`, 4000), "the slider's change asks again", await d.js(`window.__queries.at(-1)`));
  check(await d.until(`document.querySelectorAll(".card").length === 2`, 4000), "the grid shows the two items in the blue's ranges", await d.js(`document.querySelectorAll(".card").length`));
  // Focus order and keys (a popover): the thumbs take the keys without the grid hearing them.
  await d.js(`document.querySelector(".cp-hue").focus()`);
  const sel0 = await d.js(`document.querySelectorAll(".card.sel").length`), hd0 = await d.js(`+document.querySelector(".cp-hue").getAttribute("aria-valuenow")`);
  await d.s("Input.dispatchKeyEvent", { type: "rawKeyDown", key: "ArrowLeft", code: "ArrowLeft", windowsVirtualKeyCode: 37 });
  await d.s("Input.dispatchKeyEvent", { type: "keyUp", key: "ArrowLeft", code: "ArrowLeft", windowsVirtualKeyCode: 37 });
  const hd1 = await d.js(`+document.querySelector(".cp-hue").getAttribute("aria-valuenow")`);
  check(hd1 === (hd0 + 359) % 360 && await d.js(`document.querySelector(".d-pop") !== null && document.querySelectorAll(".card.sel").length`) === sel0, "an arrow key on the ring thumb turns the hue by one degree and the popover stays", [hd0, hd1]);
  await wait(500);
  // A reload (a new start of the window) keeps the colour: the first list it asks for has it, and the picker shows it.
  const lastColor = await d.js(`JSON.stringify(cleanColor(S.filters.color))`), lastHex = await d.js(`document.querySelector(".cp-hex").value`);
  await d.s("Page.reload");
  check(await d.until(`S.list.length === 2 && !!document.querySelector("#d-filter")`, 30000), "after a reload the list is the filtered one");
  check(await d.js(`JSON.stringify(window.__queries[0].filters.color) === ${J(lastColor)} && JSON.stringify(S.filters.color) === ${J(lastColor)}`), "…the first list asked has the colour", [lastColor, await d.js(`JSON.stringify(window.__queries[0])`)]);
  await d.js(`document.querySelector("#d-filter").click()`);
  check(await d.until(`!!document.querySelector(".d-pop .cp-wheel") && !document.querySelector(".d-pop .cp.off") && document.querySelector(".cp-hex").value === ${J(lastHex)} && document.querySelector(".cp-dh").value === "20"`, 4000), "…and the picker shows the same colour and ranges", [lastHex, await d.js(`document.querySelector(".cp-hex").value`)]);
  const fits = await d.js(`(() => { const p = document.querySelector(".d-pop").getBoundingClientRect(); return [...document.querySelectorAll(".cp-rng > *")].every((e) => { const r = e.getBoundingClientRect(); return r.left >= p.left && r.right <= p.right && r.width > 0; }); })()`);
  check(fits, "the three slider rows fit the popover");
  await shots(d, "desktop");
  await d.js(`document.querySelector(".d-pop #fp-clear").click()`);
  check(await d.until(`document.querySelectorAll(".card").length === 6 && !!document.querySelector(".cp.off")`, 4000), "the panel's 필터 지우기 brings every item back and the picker goes off");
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
