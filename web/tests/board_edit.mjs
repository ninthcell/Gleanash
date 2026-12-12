// The mood board screen, editing, in real headless Edge.
// The app as deployed (core.wasm in the page, a real library) and a local relay for the second session.
//
// A. a mouse and keys:
//  1. a click selects, a drag moves by as much: nothing written while held, one commit a second after the release
//  2. Shift+click, a drag of two (one commit), two drags within a second (one commit), the sweep box, Ctrl+A, Esc, Space
//  3. the handles: a corner sizes about the opposite one (aspect kept), the round one turns (Shift: 15° steps); several
//  4. flip (Alt+Shift+H / V), front / back, remove (Delete); undo and redo of each, and all the way back
//  5. the board closed or the page hidden before the second is up: written at once; opened again it is the same
// B. a phone's width: a tap, a finger drag, pinch, "선택" mode with taps and a drag, 완료, the bar's buttons, a long press
// C. two sessions (a second browser pairs with the first): edits while apart merge per element; a change that arrives
//    during a drag does not move what is held
// D. the desktop's screens (a fake `window.__TAURI__` that applies board_edit): the menu, the keys; a made-up kind of
//    element (only a table entry) goes through the same adding, selecting, moving, sizing, flipping, removal and undo
//  Screenshots: `--shots=<dir>`.
//
//   node web/tests/board_edit.mjs [browser.exe] [--port 8873] [--shots=dir]
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { startRelay } from "../../relay/test/dev.mjs";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const SHOTS = (argv.find((a) => a.startsWith("--shots=")) || "").slice(8);
const PORT = +(argv.indexOf("--port") >= 0 ? argv[argv.indexOf("--port") + 1] : 8873);
if (SHOTS) fs.mkdirSync(SHOTS, { recursive: true });
const PW = "board edit password";
const J = JSON.stringify;
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 700))); if (!ok) fails++; return ok; };
const near = (x, y, e = 2) => Math.abs(x - y) <= e;

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-boarde-"));
const OUT = path.join(tmp, "dist");
const relayUrl = `ws://127.0.0.1:${PORT}`;
const built = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${OUT}`, `--relay=${relayUrl}`], { encoding: "utf8" });
if (built.status !== 0) { console.error(built.stderr); process.exit(1); }

const DRAW = `window.__draw = async (label, hue, w, h) => {
  const cv = document.createElement("canvas"); cv.width = w; cv.height = h;
  const g = cv.getContext("2d"), gr = g.createLinearGradient(0, 0, w, h);
  gr.addColorStop(0, "hsl(" + hue + " 55% 32%)"); gr.addColorStop(1, "hsl(" + (hue + 50) + " 60% 62%)");
  g.fillStyle = gr; g.fillRect(0, 0, w, h);
  g.fillStyle = "hsl(" + (hue + 180) + " 70% 72%)"; g.beginPath(); g.arc(w * .72, h * .34, Math.min(w, h) * .18, 0, 7); g.fill();
  g.fillStyle = "#fff"; g.font = "bold " + Math.round(h / 5) + "px sans-serif"; g.fillText(label, w * .08, h * .84);
  return new Promise((r) => cv.toBlob(r, "image/jpeg", .85));
}; true`;

/** Mouse, touch and keys through the DevTools protocol. `mod`: Alt 1, Ctrl 2, Shift 8. */
function input(a) {
  const mouse = (type, x, y, extra = {}) => a.s("Input.dispatchMouseEvent", { type, x, y, button: "left", buttons: type === "mouseReleased" ? 0 : 1, clickCount: 1, ...extra });
  const touch = (type, points) => a.s("Input.dispatchTouchEvent", { type, touchPoints: points.map(([x, y], id) => ({ x, y, id })) });
  const move = async (x0, y0, x1, y1, mod = 0) => { for (let i = 1; i <= 8; i++) await mouse("mouseMoved", x0 + ((x1 - x0) * i) / 8, y0 + ((y1 - y0) * i) / 8, { modifiers: mod }); };
  // A finger's gesture is sent at once: waiting for each answer, a slow machine stretches a tap or the start of a drag
  // past the board's long press (450 ms) and the menu opens instead.
  const gesture = (...steps) => Promise.all(steps.map(([type, points]) => touch(type, points)));
  return {
    mouse, touch, gesture,
    async drag(x0, y0, x1, y1, mod = 0) {
      await mouse("mousePressed", x0, y0, { modifiers: mod });
      await move(x0, y0, x1, y1, mod);
      await mouse("mouseReleased", x1, y1, { modifiers: mod });
    },
    /** Press and move, without the release. */
    async hold(x0, y0, x1, y1) { await mouse("mousePressed", x0, y0); await move(x0, y0, x1, y1); },
    async click(x, y, mod = 0, button = "left") { await mouse("mousePressed", x, y, { button, buttons: button === "right" ? 2 : 1, modifiers: mod }); await mouse("mouseReleased", x, y, { button, modifiers: mod }); },
    async tap(x, y) { await gesture(["touchStart", [[x, y]]], ["touchEnd", []]); },
    async finger(x0, y0, x1, y1) {
      const moves = Array.from({ length: 8 }, (_, i) => ["touchMove", [[x0 + ((x1 - x0) * (i + 1)) / 8, y0 + ((y1 - y0) * (i + 1)) / 8]]]);
      await gesture(["touchStart", [[x0, y0]]], ...moves, ["touchEnd", []]);
    },
    async key(key, code, vk, modifiers = 0, text) {
      await a.s("Input.dispatchKeyEvent", { type: text ? "keyDown" : "rawKeyDown", key, code, windowsVirtualKeyCode: vk, modifiers, text });
      await a.s("Input.dispatchKeyEvent", { type: "keyUp", key, code, windowsVirtualKeyCode: vk, modifiers });
    },
  };
}
const ALT = 1, CTRL = 2, META = 4, SHIFT = 8;
// Taking one out of the selection: Ctrl+click, on a Mac ⌘+click (there a Ctrl+click is a right click: the browser raises the context menu
// with it).
const TOGGLE = process.platform === "darwin" ? META : CTRL;
const keys = (io) => ({
  esc: () => io.key("Escape", "Escape", 27), del: () => io.key("Delete", "Delete", 46), space: () => io.key(" ", "Space", 32, 0, " "),
  undo: () => io.key("z", "KeyZ", 90, CTRL), redo: () => io.key("Z", "KeyZ", 90, CTRL | SHIFT), all: () => io.key("a", "KeyA", 65, CTRL),
  flipH: () => io.key("H", "KeyH", 72, ALT | SHIFT), flipV: () => io.key("V", "KeyV", 86, ALT | SHIFT),
});
const shooter = (a) => async (name) => {
  if (!SHOTS) return;
  await a.js(`(() => { const t = document.querySelector("#toast"); if (t) t.classList.remove("show"); return true; })()`);
  await wait(450);
  const r = await a.s("Page.captureScreenshot", { format: "png" });
  fs.writeFileSync(path.join(SHOTS, name + ".png"), Buffer.from(r.result.data, "base64"));
};
const settled = async (a, ms = 20000) => {
  await wait(350);
  return a.until(`!!BOARD && BOARD.root.dataset.state === "ready" && !BOARD.anim && !BOARD.stage.classList.contains("moving")
    && [...document.querySelectorAll(".mboard .bd-prev")].every((i) => i.getAttribute("src") && i.complete)`, ms);
};
/** The screen box of the element's node (its upright box when turned). */
const boxOf = (a, eid) => a.js(`(() => { const n = document.querySelector('.mboard .bd-el[data-el="' + ${J(eid)} + '"]'); if (!n) return null; const r = n.getBoundingClientRect(); return { x: r.x, y: r.y, w: r.width, h: r.height, cx: r.x + r.width / 2, cy: r.y + r.height / 2 }; })()`);
const handleAt = (a, h) => a.js(`(() => { const r = document.querySelector('.mboard .bd-h[data-h="${h}"]').getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; })()`);
const sel = (a) => a.js(`[...BOARD.sel].sort()`);
const camS = (a) => a.js(`BOARD.cam.s`);
/** What the library holds of the board. */
const stored = (a, id) => a.js(`(async () => { await boardWrites; return (await DS.boardGet(${J(id)})).elements; })()`);
/** What the screen shows of the board. */
const shown = (a) => a.js(`Object.fromEntries(BOARD.els.map((el) => [el.id, boardNorm(el.e)]))`);
/** Counts the board_edit calls from here on (and, on the page's clock, when each was made). */
const spy = (a) => a.js(`(() => { if (!window.__real) { window.__real = DS.boardEdit; DS.boardEdit = (id, put, del) => { __edits.push({ put: Object.keys(put || {}).sort(), del: [...(del || [])].sort() }); __editAt.push(performance.now()); return __real(id, put, del); }; } window.__edits = []; window.__editAt = []; return true; })()`);
const edits = (a) => a.js(`__edits`);
/** Longer than the batching second, and then until nothing waits to be written (a loaded machine runs the timer late). */
const saved = async (a) => {
  await wait(1500);
  await a.until(`!BOARD || (!BOARD.pending.size && !BOARD.sent.size)`, 30000);
  await a.js(`boardWrites.then(() => true)`);
  await wait(300);
};
/**
 * The batching timer stands still until `__saveNow()`: what happens "within a second" is then so however long the
 * machine takes. `__held` holds the timers armed and not yet cleared.
 */
const holdSave = (a) => a.js(`(() => {
  const set = window.setTimeout, clear = window.clearTimeout, held = window.__held = new Map();
  let next = 0;
  window.setTimeout = (fn, ms, ...rest) => (ms === BOARD_SAVE_MS ? (held.set(--next, fn), next) : set.call(window, fn, ms, ...rest));
  window.clearTimeout = (id) => { if (!held.delete(id)) clear.call(window, id); };
  window.__saveNow = () => { window.setTimeout = set; window.clearTimeout = clear; const fns = [...held.values()]; held.clear(); fns.forEach((fn) => fn()); };
  return true;
})()`);
/** Equal elements, key order aside. */
const sorted = (o) => (o && typeof o === "object" && !Array.isArray(o) ? Object.fromEntries(Object.keys(o).sort().map((k) => [k, sorted(o[k])])) : o);
const same = (x, y) => J(sorted(x)) === J(sorted(y));
const layers = (els) => Object.keys(els).sort((p, q) => (els[p].z < els[q].z ? -1 : els[p].z > els[q].z ? 1 : p < q ? -1 : 1));

const srv = await serveDist(OUT);
let relay = await startRelay({ port: PORT });
const browsers = [];
const newBrowser = async () => { const b = await browser({ exe: EXE, profile: fs.mkdtempSync(path.join(tmp, "profile-")), base: srv.base }); browsers.push(b); return b; };

try {
  const br = await newBrowser();
  const a = await br.tab();
  const io = input(a), k = keys(io), shot = shooter(a);
  await a.s("Emulation.setDeviceMetricsOverride", { width: 1100, height: 800, deviceScaleFactor: 1, mobile: false });
  await a.go("/");
  check(await a.until(`!!document.querySelector("#w-create")`), "first screen");
  await a.js(`document.querySelector("#w-create").click()`);
  await a.js(`document.querySelector("#lib-name").value = "편집"; document.querySelector("#pw").value = ${J(PW)}; document.querySelector("#pw2").value = ${J(PW)}; document.querySelector("#lb").click()`);
  check(await a.until(`!!document.querySelector("#fab")`, 60000), "library created");
  await a.js(DRAW);
  // Six pictures in two rows of three with room between them, and a note below.
  const ids = await a.js(`(async () => {
    const out = { pics: [] };
    for (let i = 0; i < 6; i++) {
      const blob = await __draw("pic" + i, i * 55, 1200, 900), file = new File([blob], "pic" + i + ".jpg", { type: "image/jpeg" });
      out.pics.push(await addLocalFile(file, {}, await makePreview(file)));
    }
    await refreshLib();
    out.board = await DS.boardNew("편집 연습", null, []);
    const put = {};
    for (let i = 0; i < 6; i++) put["e" + i] = { t: "img", src: out.pics[i], x: (i % 3) * 4000, y: Math.floor(i / 3) * 3200, w: 3000, z: "a" + i };
    put.note = { t: "txt", text: "손 모양", x: 0, y: 6400, w: 3000, size: 320, bg: true, z: "a6" };
    await DS.boardEdit(out.board, put, []);
    await refreshLib();
    return out;
  })()`);
  check(ids && ids.board && ids.pics.length === 6, "six pictures and a board of them with a note", ids);
  const first = await stored(a, ids.board);
  const open = async (tab) => { await tab.js(`openBoard(${J(ids.board)}); true`); return settled(tab); };
  const close = async (tab) => { await tab.js(`closeLayer(BOARD.root); true`); return tab.until(`!BOARD`, 8000); };

  // ================================================================ A. mouse and keys
  console.log("A1: select and move");
  check(await open(a), "the board opens");
  await spy(a);
  let box = await boxOf(a, "e0");
  await io.click(box.cx, box.cy);
  check(J(await sel(a)) === J(["e0"]) && await a.js(`document.querySelector('.mboard .bd-el[data-el="e0"]').classList.contains("bd-on") && !document.querySelector(".mboard .bd-frame").hidden`), "a click selects: an outline and handles");
  await wait(1300);
  check((await edits(a)).length === 0, "selecting writes nothing", await edits(a));
  let s = await camS(a);
  const cam0 = await a.js(`({ ...BOARD.cam })`);
  await io.hold(box.cx, box.cy, box.cx + 60, box.cy + 30);
  let held = await boxOf(a, "e0");
  check(near(held.x - box.x, 60) && near(held.y - box.y, 30), "the picture follows the pointer", [held.x - box.x, held.y - box.y]);
  await wait(1400);
  check((await edits(a)).length === 0, "nothing is written while it is held", await edits(a));
  await a.js(`window.addEventListener("pointerup", () => (window.__upAt = performance.now()), { capture: true, once: true }); true`);
  await io.mouse("mouseReleased", box.cx + 60, box.cy + 30);
  await saved(a);
  const after1 = await a.js(`__editAt[0] - __upAt`);
  check(after1 >= 990, "nor right after the release", after1);
  check(J(await edits(a)) === J([{ put: ["e0"], del: [] }]), "one drag, one commit, a second after the release", await edits(a));
  let now = await stored(a, ids.board);
  check(near((now.e0.x || 0), (60 / s) * 10, 12) && near(now.e0.y, (30 / s) * 10, 12) && now.e0.w === 3000, "…which moved it by what the pointer moved", [now.e0, (60 / s) * 10, (30 / s) * 10]);
  check(J(await a.js(`({ ...BOARD.cam })`)) === J(cam0), "the camera stayed", await a.js(`({ ...BOARD.cam })`));

  console.log("A2: several");
  await spy(a);
  box = await boxOf(a, "e1");
  await io.click(box.cx, box.cy, SHIFT);
  check(J(await sel(a)) === J(["e0", "e1"]), "Shift+click adds to the selection", await sel(a));
  let before = await stored(a, ids.board);
  await io.drag(box.cx, box.cy, box.cx, box.cy - 40);
  await saved(a);
  now = await stored(a, ids.board);
  check(J(await edits(a)) === J([{ put: ["e0", "e1"], del: [] }]) && near(now.e1.y - (before.e1.y || 0), (-40 / s) * 10, 12) && now.e1.y - (before.e1.y || 0) === now.e0.y - before.e0.y, "a drag moves both alike, in one commit", [await edits(a), now.e0, now.e1]);
  box = await boxOf(a, "e1");
  if (process.platform === "darwin") {
    await io.click(box.cx, box.cy, CTRL);
    const menu = await a.until(`!!document.querySelector(".d-menu, .sheet")`, 3000);
    check(menu && J(await sel(a)) === J(["e0", "e1"]), "a Mac's Ctrl+click is a right click: its menu, the selection kept", [menu, await sel(a)]);
    await a.js(`(typeof closeMenu === "function" && closeMenu(), typeof closeTop === "function" && document.querySelector(".sheet") && closeTop(), true)`);
    await wait(500);
  }
  await io.click(box.cx, box.cy, TOGGLE);
  check(J(await sel(a)) === J(["e0"]), (TOGGLE === META ? "⌘" : "Ctrl") + "+click takes one out", await sel(a));
  await spy(a);
  box = await boxOf(a, "e2");
  await holdSave(a);
  await io.drag(box.cx, box.cy, box.cx + 20, box.cy);
  check(J(await sel(a)) === J(["e2"]), "a drag of an unselected one selects it alone", await sel(a));
  const armed = await a.js(`[...__held.keys()]`);
  box = await boxOf(a, "e2");
  await io.drag(box.cx, box.cy, box.cx, box.cy + 20);
  const again = await a.js(`[...__held.keys()]`);
  check(armed.length === 1 && again.length === 1 && again[0] !== armed[0] && (await edits(a)).length === 0, "a change within the second starts the second over", [armed, again, await edits(a)]);
  await a.js(`__saveNow(); true`);
  await saved(a);
  check(J(await edits(a)) === J([{ put: ["e2"], del: [] }]), "two drags within a second are one commit", await edits(a));
  const e3 = await boxOf(a, "e3"), e4 = await boxOf(a, "e4");
  await io.drag(e3.x - 12, e3.y + e3.h + 12, e4.cx, e4.cy);
  check(J(await sel(a)) === J(["e3", "e4"]), "a drag from empty space takes what the box touches", await sel(a));
  check(await a.js(`document.querySelector(".mboard .bd-marquee").hidden`), "…and the box is gone after the release");
  await shot("desk-web-sweep");
  await io.click(12, 400);
  check((await sel(a)).length === 0, "a click on empty space clears it");
  await k.all();
  check((await sel(a)).length === 7, "Ctrl+A selects everything", await sel(a));
  await k.esc();
  check((await sel(a)).length === 0 && await a.js(`!!BOARD`), "Esc clears the selection and keeps the board");
  box = await boxOf(a, "e4");
  await io.click(box.cx, box.cy);
  await k.space();
  await settled(a);
  box = await boxOf(a, "e4");
  check(near(box.cx, 550, 2) && box.w > 800, "Space fits the selection", box);
  await k.esc();
  await k.space();
  await settled(a);
  check((await camS(a)) < s * 1.1 && (await boxOf(a, "e4")).w < 300, "…and everything without one", await camS(a));
  s = await camS(a);

  console.log("A3: the handles");
  await spy(a);
  box = await boxOf(a, "e4");
  await io.click(box.cx, box.cy);
  before = await stored(a, ids.board);
  let h = await handleAt(a, "se");
  await io.drag(h[0], h[1], h[0] + box.w / 2, h[1] + box.h / 2);
  await saved(a);
  now = await stored(a, ids.board);
  check(near(now.e4.w, 4500, 25) && now.e4.ar === before.e4.ar && now.e4.x === before.e4.x && now.e4.y === before.e4.y, "the lower right corner half again as far: 1.5 times as wide, aspect and the upper left corner kept", [before.e4, now.e4]);
  check((await edits(a)).length === 1, "one commit", await edits(a));
  box = await boxOf(a, "e4");
  h = await handleAt(a, "nw");
  const right = box.x + box.w, bottom = box.y + box.h;
  await io.drag(h[0], h[1], h[0] + box.w / 3, h[1] + box.h / 3);
  box = await boxOf(a, "e4");
  check(near(box.x + box.w, right) && near(box.y + box.h, bottom) && near(box.w, (4500 / 10) * s * (2 / 3), 3), "the upper left corner keeps the lower right one", [box, right, bottom]);
  await k.undo();
  await saved(a);
  box = await boxOf(a, "e4");
  h = await handleAt(a, "rot");
  // From straight above the middle to the right of it and a bit lower: 90° and some, Shift keeps it on a step.
  await io.drag(h[0], h[1], box.cx + (box.cy - h[1]), box.cy + 8, SHIFT);
  await saved(a);
  now = await stored(a, ids.board);
  check(now.e4.r === 9000 && now.e4.w === (await stored(a, ids.board)).e4.w, "the round handle turns about the middle; with Shift in steps of 15°", now.e4);
  const centre = (e) => [(e.x || 0) + e.w / 2, (e.y || 0) + (e.w * e.ar) / 20000];
  check(near(centre(now.e4)[0], centre(before.e4)[0] + 750, 15), "…the middle stays", [centre(now.e4), centre(before.e4)]);
  box = await boxOf(a, "e4");
  h = await handleAt(a, "rot");
  await io.drag(h[0], h[1], h[0] - 6, h[1] + 20);
  now = await shown(a);
  check(now.e4.r % 1500 !== 0 && now.e4.r > 9000, "without Shift any angle", now.e4.r);
  await k.undo();
  await saved(a);
  // Several: sized about a corner of the box around them.
  await k.esc();
  const p0 = await boxOf(a, "e0"), p3 = await boxOf(a, "e3");
  await io.click(p0.cx, p0.cy);
  await io.click(p3.cx, p3.cy, SHIFT);
  before = await stored(a, ids.board);
  await spy(a);
  h = await handleAt(a, "se");
  const nw = await handleAt(a, "nw");
  await io.drag(h[0], h[1], nw[0] + (h[0] - nw[0]) / 2, nw[1] + (h[1] - nw[1]) / 2);
  await saved(a);
  now = await stored(a, ids.board);
  check(near(now.e0.w, 1500, 20) && near(now.e3.w, 1500, 20) && near(now.e3.y - now.e0.y, (before.e3.y - before.e0.y) / 2, 25) && (await edits(a)).length === 1, "two selected: both half as large and half as far apart, one commit", [now.e0, now.e3]);
  await k.undo();
  await saved(a);

  console.log("A4: flip, order, remove, undo");
  await k.esc();
  box = await boxOf(a, "e1");
  await io.click(box.cx, box.cy);
  await k.flipH();
  check((await shown(a)).e1.f === 1 && await a.js(`document.querySelector('.mboard .bd-el[data-el="e1"] .bd-pic').style.transform === "scale(-1, 1)"`), "Alt+Shift+H flips left-right");
  await k.flipV();
  check((await shown(a)).e1.f === 3, "Alt+Shift+V flips up-down", (await shown(a)).e1);
  await saved(a); // (the flips' commit is not to be counted with 맨 앞으로 below)
  const keysTest = await a.js(`(() => {
    const bad = [];
    for (const z of ["a0", "a1", "az", "b00", "z", "zz", "10", "01", "00", "1", "Z", "m000", "a5V"]) {
      const up = boardZAbove(z), down = boardZBelow(z);
      if (!(up > z) || !/^[0-9A-Za-z]+$/.test(up)) bad.push(["above", z, up]);
      if (down !== null && (!(down < z) || !/^[0-9A-Za-z]+$/.test(down))) bad.push(["below", z, down]);
    }
    let lo = "a0", hi = "a0";
    for (let i = 0; i < 500; i++) { const l = boardZBelow(lo), u = boardZAbove(hi); if (!(l < lo && u > hi) || l.length > 64 || u.length > 64) { bad.push(["run", i, l, u]); break; } lo = l; hi = u; }
    return { bad, none: boardZBelow("0") };
  })()`);
  check(keysTest.bad.length === 0 && keysTest.none === null, "layer keys: above and below any key, 500 times over", keysTest);
  await spy(a);
  await a.js(`document.querySelector('.mboard .bd-bar [data-act="front"]').click(); true`);
  await saved(a);
  now = await stored(a, ids.board);
  check(layers(now).at(-1) === "e1" && J((await edits(a)).map((x) => x.put)) === J([["e1"]]), "맨 앞으로: on top, only it written", [layers(now), await edits(a)]);
  await spy(a);
  await a.js(`document.querySelector('.mboard .bd-bar [data-act="back"]').click(); true`);
  await saved(a);
  now = await stored(a, ids.board);
  check(layers(now)[0] === "e1" && (await edits(a)).length === 1, "맨 뒤로: at the bottom", layers(now));
  check(await a.js(`+document.querySelector('.mboard .bd-el[data-el="e1"]').style.zIndex === 1`), "…and drawn there");
  await k.esc();
  const g0 = await boxOf(a, "e0"), g2 = await boxOf(a, "e2");
  await io.click(g0.cx, g0.cy);
  await io.click(g2.cx, g2.cy, SHIFT);
  before = await stored(a, ids.board);
  await spy(a);
  await k.del();
  check(await a.js(`BOARD.els.length === 5 && !document.querySelector('.mboard .bd-el[data-el="e0"]') && BOARD.sel.size === 0 && document.querySelector(".mboard .bd-frame").hidden`), "Delete takes them off the board");
  await saved(a);
  check(J(await edits(a)) === J([{ put: [], del: ["e0", "e2"] }]) && await a.js(`!!DS.get(${J(ids.pics[0])})`), "one commit; the items stay in the library", await edits(a));
  await k.undo();
  await saved(a);
  check(same(await stored(a, ids.board), before) && await a.js(`!!document.querySelector('.mboard .bd-el[data-el="e0"] .bd-prev')`), "Ctrl+Z brings them back as they were", await stored(a, ids.board));
  await k.redo();
  await saved(a);
  check(!(await stored(a, ids.board)).e0 && !(await stored(a, ids.board)).e2, "Ctrl+Shift+Z removes them again");
  await k.undo();
  await saved(a);
  // Every step back: the board as it was made.
  for (let i = 0; i < 30 && await a.js(`BOARD.undo.length > 0`); i++) await k.undo();
  await saved(a);
  check(same(await stored(a, ids.board), first) && same(await shown(a), first), "undo all the way: the board as it was made", [await stored(a, ids.board), first]);
  await spy(a);
  await holdSave(a);
  await k.redo(); await k.undo();
  await a.js(`__saveNow(); true`);
  await saved(a);
  check((await edits(a)).length === 1 && same(await stored(a, ids.board), first), "redo and undo within a second: nothing differs, nothing is stored anew", await edits(a));

  console.log("A5: closing, hiding, opening again");
  box = await boxOf(a, "e5");
  await io.click(box.cx, box.cy);
  await spy(a);
  await io.drag(box.cx, box.cy, box.cx + 50, box.cy + 20);
  check(await close(a), "closed right after a drag");
  check((await edits(a)).length === 1, "closing writes at once", await edits(a));
  const afterClose = await stored(a, ids.board);
  check(!same(afterClose.e5, first.e5), "…the move is stored", afterClose.e5);
  await open(a);
  check(same(await shown(a), afterClose), "opened again: the same layout", await shown(a));
  await spy(a);
  box = await boxOf(a, "e5");
  await io.drag(box.cx, box.cy, box.cx - 50, box.cy - 20);
  await a.js(`Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "hidden" }); document.dispatchEvent(new Event("visibilitychange")); true`);
  check((await edits(a)).length === 1, "a hidden page writes at once", await edits(a));
  await a.js(`delete document.visibilityState; document.dispatchEvent(new Event("visibilitychange")); true`);
  await saved(a);
  check((await edits(a)).length === 1, "…and not once more", await edits(a));
  // Closed in the middle of a drag: it ends where it is.
  box = await boxOf(a, "e5");
  await io.hold(box.cx, box.cy, box.cx + 40, box.cy);
  before = await stored(a, ids.board);
  await close(a);
  await io.mouse("mouseReleased", box.cx + 40, box.cy);
  check((await stored(a, ids.board)).e5.x > before.e5.x, "closed during a drag: written where it was", [(await stored(a, ids.board)).e5, before.e5]);
  await open(a);
  await a.js(`__real && (DS.boardEdit = __real, window.__real = null); true`);
  // A batch the core refuses in part: the rest is stored, and the person is told.
  const partly = await a.js(`(async () => {
    const e = boardElement(BOARD, "e0");
    boardChange(BOARD, new Map([["e0", { ...e, x: 111 }], ["bad", { t: "img", src: "no-such-item", w: 100, z: "a9" }]]));
    boardCommit(BOARD); await boardWrites; await new Promise((r) => setTimeout(r, 500));
    const now = (await DS.boardGet(BOARD.id)).elements;
    return { x: now.e0.x, bad: !!now.bad, shown: BOARD.els.some((el) => el.id === "bad"), toast: document.querySelector("#toast").textContent };
  })()`);
  check(partly.x === 111 && !partly.bad && !partly.shown && partly.toast === "보드의 변경 일부를 저장하지 못했습니다", "a refused element does not hold up the others", partly);
  await a.js(`BOARD.undo = []; BOARD.redo = []; true`);
  await close(a);

  // ================================================================ B. a phone
  console.log("B: a phone's width");
  await a.js(`DS.boardEdit(${J(ids.board)}, ${J(first)}, []).then(() => refreshLib()).then(() => true)`);
  const W = 390, H = 844;
  await a.s("Emulation.setDeviceMetricsOverride", { width: W, height: H, deviceScaleFactor: 1, mobile: false });
  await a.s("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  await open(a);
  await spy(a);
  const bar = () => a.js(`[...document.querySelectorAll(".mboard .bd-bar [data-act]")].map((x) => x.dataset.act)`);
  const press = (act) => a.js(`document.querySelector('.mboard .bd-bar [data-act="${act}"]').click(); true`);
  check(J(await bar()) === J(["add", "text", "undo", "redo", "more"]), "the bar: ＋, text, undo, redo, more", await bar());
  const inside = await a.js(`[...document.querySelectorAll(".mboard .bd-el")].every((e) => e.getBoundingClientRect().bottom <= document.querySelector(".mboard .bd-bar").getBoundingClientRect().top)`);
  check(inside, "the board fits above the bar");
  box = await boxOf(a, "e0");
  await io.tap(box.cx, box.cy);
  check(J(await sel(a)) === J(["e0"]) && J(await bar()) === J(["undo", "redo", "gray", "front", "back", "remove", "open", "more", "clear"]), "a tap selects: the bar has what the selection can do", [await sel(a), await bar()]);
  const fits = await a.js(`(() => { const r = document.querySelector(".mboard .bd-bar").getBoundingClientRect(); return r.left >= 0 && r.right <= innerWidth && [...document.querySelectorAll(".mboard .bd-bar button")].every((b) => b.getBoundingClientRect().width >= 36); })()`);
  check(fits, "…all of it on a 390 px screen");
  await shot("phone-1-selected");
  await wait(400);
  s = await camS(a);
  box = await boxOf(a, "e1");
  before = await stored(a, ids.board);
  await io.finger(box.cx, box.cy, box.cx, box.cy + 60);
  await saved(a);
  now = await stored(a, ids.board);
  check(J(await sel(a)) === J(["e1"]) && near(now.e1.y, (60 / s) * 10, 130) && J(await edits(a)) === J([{ put: ["e1"], del: [] }]), "a finger drags an element (selecting it): one commit", [now.e1, await edits(a)]);
  await spy(a);
  box = await boxOf(a, "e3");
  await io.gesture(["touchStart", [[box.cx, box.cy]]], ["touchMove", [[box.cx - 30, box.cy]]], ["touchStart", [[box.cx - 30, box.cy], [box.cx + 70, box.cy]]],
    ...[1, 2, 3, 4, 5, 6].map((i) => ["touchMove", [[box.cx - 30 - i * 8, box.cy], [box.cx + 70 + i * 8, box.cy]]]), ["touchEnd", []]);
  await saved(a);
  check((await camS(a)) > s * 1.4 && same(await stored(a, ids.board), now) && (await edits(a)).length === 0, "a second finger turns the drag into a pinch: the element goes back, nothing written", await edits(a));
  await press("clear");
  await a.js(`boardFit(BOARD, null); true`);
  await settled(a);
  // "선택" mode
  await press("more");
  check(await a.until(`!!document.querySelector("#row-menu")`, 4000), "⋯ opens the menu");
  await wait(300);
  const rows = await a.js(`[...document.querySelectorAll("#row-menu .nav .lbl")].map((x) => x.textContent)`);
  check(J(rows) === J(["실행 취소", "다시 실행", "모두 선택", "선택", "전체 보기", "전체 흑백", "캔버스 잠금", "보드 닫기"]), "…the board's entries", rows);
  await a.js(`[...document.querySelectorAll("#row-menu .nav")].find((x) => x.textContent === "선택").click(); true`);
  check(await a.until(`!document.querySelector("#row-menu") && BOARD.picking`, 4000), "선택 starts picking");
  for (const e of ["e0", "e3", "e4"]) { await wait(350); box = await boxOf(a, e); await io.tap(box.cx, box.cy); }
  check(J(await sel(a)) === J(["e0", "e3", "e4"]) && await a.js(`document.querySelector(".mboard .bd-frame").hidden && document.querySelectorAll(".mboard .bd-on").length === 3`), "taps pick several (outlines, no handles)", await sel(a));
  check((await bar()).includes("done") && !(await bar()).includes("open"), "the bar has 완료", await bar());
  await shot("phone-2-picking");
  await wait(350);
  box = await boxOf(a, "e4");
  await io.tap(box.cx, box.cy);
  check(J(await sel(a)) === J(["e0", "e3"]), "a second tap takes one out", await sel(a));
  await wait(350);
  await io.tap(box.cx, box.cy);
  await wait(350);
  before = await stored(a, ids.board);
  await spy(a);
  const pan0 = await a.js(`({ ...BOARD.cam })`);
  box = await boxOf(a, "e2");
  await io.finger(box.cx, box.cy, box.cx - 30, box.cy);
  check(near((await a.js(`BOARD.cam.x`)) - pan0.x, -30, 10) && (await sel(a)).length === 3, "a drag on one not picked pans", await sel(a));
  box = await boxOf(a, "e3");
  await io.finger(box.cx, box.cy, box.cx, box.cy + 40);
  await saved(a);
  now = await stored(a, ids.board);
  check(J(await edits(a)) === J([{ put: ["e0", "e3", "e4"], del: [] }]) && now.e0.y - (before.e0.y || 0) === now.e4.y - before.e4.y, "a drag on a picked one moves them all, one commit", await edits(a));
  await press("done");
  check(await a.js(`!BOARD.picking && BOARD.sel.size === 3 && !document.querySelector(".mboard .bd-frame").hidden`), "완료 keeps the selection and shows the handles");
  await a.js(`boardFit(BOARD, null); true`);
  await settled(a);
  await shot("phone-3-several");
  h = await handleAt(a, "se");
  const hn = await handleAt(a, "nw");
  before = await stored(a, ids.board);
  await io.finger(h[0], h[1], h[0] - (h[0] - hn[0]) / 4, h[1] - (h[1] - hn[1]) / 4);
  now = await shown(a);
  check(now.e0.w < before.e0.w * 0.85 && now.e0.w > before.e0.w * 0.65, "a finger on a handle sizes", [before.e0.w, now.e0.w]);
  await press("remove");
  check(await a.js(`BOARD.els.length === 4 && BOARD.sel.size === 0`), "빼기 takes them off");
  await press("undo");
  check(await a.js(`BOARD.els.length === 7`), "실행 취소 brings them back");
  await press("undo");
  check((await shown(a)).e0.w === before.e0.w, "…and the size", (await shown(a)).e0);
  await press("redo");
  check((await shown(a)).e0.w === now.e0.w, "다시 실행", (await shown(a)).e0);
  await saved(a);
  box = await boxOf(a, "e2");
  await io.touch("touchStart", [[box.cx, box.cy]]);
  const pressed = await a.until(`!!document.querySelector("#row-menu")`, 10000); // while the finger is down
  await io.touch("touchEnd", []);
  check(pressed && await a.js(`!!document.querySelector("#row-menu")`) && J(await sel(a)) === J(["e2"]), "a long press selects the element and opens its menu", await sel(a));
  await a.js(`history.back(); true`);
  await a.until(`!document.querySelector("#row-menu")`, 4000);
  // The round handle with a finger: it catches near a step of 15°.
  await a.js(`boardFit(BOARD, [BOARD.byId.get("e4")]); true`);
  await settled(a);
  await a.js(`boardSelect(BOARD, ["e4"]); BOARD.cam = { s: BOARD.cam.s / 2, x: BOARD.cam.x / 2 + BOARD.vw / 4, y: BOARD.cam.y / 2 + BOARD.vh / 4 }; boardSettle(BOARD); true`);
  box = await boxOf(a, "e4");
  h = await handleAt(a, "rot");
  const R = box.cy - h[1], deg = (d) => [box.cx + R * Math.sin((d * Math.PI) / 180), box.cy - R * Math.cos((d * Math.PI) / 180)];
  await io.finger(h[0], h[1], ...deg(32));
  check((await shown(a)).e4.r === 3000, "a finger near 30° turns to 30°", (await shown(a)).e4.r);
  await saved(a);
  await close(a);
  await a.s("Emulation.setTouchEmulationEnabled", { enabled: false });
  await a.s("Emulation.setDeviceMetricsOverride", { width: 1100, height: 800, deviceScaleFactor: 1, mobile: false });
  check(a.errors.length === 0, "no page errors", a.errors);

  // ================================================================ C. two sessions
  console.log("C: two sessions");
  await a.js(`DS.boardEdit(${J(ids.board)}, ${J(first)}, []).then(() => refreshLib()).then(() => true)`);
  await a.js(`openAddDevice()`);
  check(await a.until(`!!document.querySelector("#pair-code")`, 30000), "A shows a pairing code");
  const code = await a.js(`document.querySelector("#pair-code").textContent.replace(/-/g, "")`);
  const brB = await newBrowser();
  const b = await brB.tab();
  const iob = input(b), kb = keys(iob);
  await b.s("Emulation.setDeviceMetricsOverride", { width: 1100, height: 800, deviceScaleFactor: 1, mobile: false });
  await b.go("/#j=" + code);
  await b.until(`!!document.querySelector("#lf")`, 20000);
  await b.js(`document.querySelector("#lb").click(); true`);
  check(await b.until(`!document.querySelector("#pw").hidden`, 60000), "B found A");
  await b.js(`document.querySelector("#pw").value = ${J(PW)}; document.querySelector("#lb").click(); true`);
  check(await b.until(`!!document.querySelector("#fab")`, 60000), "B joined");
  // Neither browser is an archive: 15 s after joining B would say so in a dialog over the board, whose scrim takes the
  // presses meant for it (5g-safety.js; safety_flow tests the notice).
  await b.js(`SAFE.archiveShown = true; localStorage.setItem("onlyHereSheetAt", String(Date.now()))`); // (and the once-a-day sheet of originals only here, 5c-install.js)
  await a.js(`localStorage.setItem("onlyHereSheetAt", String(Date.now())); true`); // A knows of B now: no archive among two
  await a.js(`closeAll(); true`);
  const digest = (tab) => tab.js(`JSON.stringify([L.store.info().v, L.store.info().digest])`);
  const converged = async (ms = 60000) => { const end = Date.now() + ms; while (Date.now() < end) { if ((await digest(a)) === (await digest(b))) return true; await wait(200); } return false; };
  check(await converged(), "B has A's library");
  check(await b.until(`!!S.lib && !!itemById(${J(ids.board)})`, 20000), "…with the board");
  await open(a);
  check(await b.js(`openBoard(${J(ids.board)}); true`) && await b.until(`!!BOARD && BOARD.root.dataset.state === "ready" && BOARD.els.length === 7`, 30000), "both have the board open", await b.js(`BOARD && BOARD.els.length`));
  check(same(await shown(b), first), "the same layout on both");

  // Apart: the relay down. A edits e0, e1, e4; later B edits e1, e2 and removes e3.
  await relay.stop();
  await wait(1500);
  const moveEl = async (tab, tio, eid, dx, dy) => { const r = await boxOf(tab, eid); await tio.drag(r.cx, r.cy, r.cx + dx, r.cy + dy); };
  await moveEl(a, io, "e0", 0, -30);
  await wait(200);
  await moveEl(a, io, "e1", 0, -30);
  const a4 = await boxOf(a, "e4");
  await io.click(a4.cx, a4.cy);
  await k.flipH();
  await saved(a);
  const fromA = await stored(a, ids.board);
  await moveEl(b, iob, "e1", 40, 0);
  await wait(200);
  await moveEl(b, iob, "e2", 40, 0);
  const b3 = await boxOf(b, "e3");
  await iob.click(b3.cx, b3.cy);
  await kb.del();
  await saved(b);
  const fromB = await stored(b, ids.board);
  check(fromA.e0.y < 0 && fromA.e4.f === 1 && !fromB.e3 && fromB.e2.x > first.e2.x && !same(fromA, fromB), "while apart each stores its own edits");
  relay = await startRelay({ port: PORT });
  check(await converged(90000), "together again: equal vectors and checksums");
  const want = { ...first, e0: fromA.e0, e1: fromB.e1, e2: fromB.e2, e4: fromA.e4 };
  delete want.e3;
  check(same(await stored(a, ids.board), want), "merged per element: both sides' elements, the later one where both moved e1, e3 stays removed", [await stored(a, ids.board), want]);
  check(same(await stored(b, ids.board), want), "…the same on B");
  const onScreen = async (tab, els) => { const end = Date.now() + 15000; while (Date.now() < end) { if (same(await shown(tab), els)) return true; await wait(200); } return false; };
  check(await onScreen(a, want) && await onScreen(b, want), "both open boards show it", [await shown(a), await shown(b)]);

  // A change arrives while B holds a drag.
  const h0 = await boxOf(b, "e0");
  await iob.hold(h0.cx, h0.cy, h0.cx + 70, h0.cy + 10);
  const heldAt = (await shown(b)).e0;
  await a.js(`(async () => { const els = (await DS.boardGet(${J(ids.board)})).elements; await DS.boardEdit(${J(ids.board)}, { e0: { ...els.e0, x: 9000 }, e5: { ...els.e5, y: 9000 } }, []); return true; })()`);
  check(await b.until(`BOARD.byId.get("e5").e.y === 9000`, 30000), "a change of another element shows during the drag");
  check(same((await shown(b)).e0, heldAt) && near((await boxOf(b, "e0")).x, h0.x + 70), "…the held element stays under the pointer", [(await shown(b)).e0, heldAt]);
  await iob.mouse("mouseReleased", h0.cx + 70, h0.cy + 10);
  await saved(b);
  check(await converged(), "synced");
  const after = await stored(a, ids.board);
  check(same(after.e0, heldAt) && after.e5.y === 9000, "the release is the later change of e0; e5 keeps A's", [after.e0, after.e5]);
  check(await onScreen(a, after), "A's open board follows");
  check(a.errors.length === 0 && b.errors.length === 0, "no page errors (two sessions)", [a.errors, b.errors]);
  check((await a.js(`__csp`)).length === 0, "no CSP violations");

  // ================================================================ D. the desktop
  console.log("D: the desktop's screens");
  const base = (o) => ({ ext: "", mime: "", size: 0, width: 0, height: 0, tags: [], folders: [], annotation: "", url: "", star: 0, palette: [], added: 1763000000000, modified: 1763000000000, deleted: false, has_thumb: false, members: [], file: true, ...o });
  const PICS = Array.from({ length: 12 }, (_, i) => base({ id: "p" + i, name: "pose " + (i + 1), ext: "jpg", mime: "image/jpeg", size: 900000, width: i % 3 === 2 ? 1500 : 2400, height: i % 3 === 2 ? 2000 : 1800, has_thumb: true, added: 1763000000000 + i }));
  const elements = {};
  PICS.forEach((p, i) => { elements["e" + i] = { t: "img", src: p.id, x: (i % 4) * 3200 + (i % 2) * 150, y: Math.floor(i / 4) * 3400 + (i % 3) * 180, w: p.width > p.height ? 3000 : 2200, ar: Math.round((p.height / p.width) * 10000), z: "a" + String(i).padStart(2, "0"), ...(i === 5 ? { r: 800 } : {}) }; });
  elements.note = { t: "txt", text: "손 모양 · 무게 중심", x: 3200, y: -900, w: 6000, size: 420, bg: true, z: "b0" };
  const BOARDS = base({ id: "brd", name: "포즈 참고 보드", ext: "board", mime: "application/x-gleanash-board", added: 1763000100000, file: false, board: { n: 13, bbox: [0, -900, 15300, 11000], rev: "r1" } });
  const TRANSPORT = `
  window.__cmds = []; window.__listeners = {}; window.__els = ${J(elements)};
  window.__items = ${J([...PICS, BOARDS])};
  window.__TAURI__ = {
    core: { invoke: async (cmd, payload) => {
      if (cmd !== "gl") return { maximized: false, on_top: false, focused: true, demo: false };
      const env = JSON.parse(new TextDecoder().decode(payload)), items = window.__items;
      const answer = () => {
        window.__cmds.push(env.cmd);
        switch (env.cmd) {
          case "status": return { state: "open", name: "내 스크랩북", demo: false };
          case "folders": return [];
          case "counts": return { all: items.length, uncat: items.length, untagged: items.length, trash: 0, tags: [], exts: [], folders: {} };
          case "info": return { device: "DESKTOP", dir: "C:\\\\Pictures\\\\Gleanash", hidden: 0, broken: 0, needs_key: [] };
          case "sync_status": return { relay: true, running: true, role: "archive", local_only: 0, wanted: 0, parked: 0, error: "", diverged: false, transfers: [], peers: [] };
          case "settings": return { lang: "ko", relay: "", keep_running: true, dpapi: true, remember_key: true, direct: true };
          case "space": return { full: null, read_only: false, unsaved: false, text: "" };
          case "devices": case "members": case "recently_deleted": case "missing_originals": return [];
          case "member_state": return { me: "m1" };
          case "backup": return { dest: "", every: "off", last: null, archives_unseen: [] };
          case "plain_copies": return { now: 0, idle_ms: 0, n: 0, pending: 0, foreign: 0, copies: [] };
          case "item": { const it = items.find((x) => x.id === env.id); return it ? { ...it, original_here: true, local_only: false } : null; }
          case "board_get": return { id: env.id, v: 1, elements: __els, refs: Object.fromEntries(Object.entries(__els).filter(([, e]) => e.t === "img").map(([i, e]) => [i, e.src])), used: 13, board: ${J(BOARDS.board)} };
          case "board_edit": { for (const [i, e] of Object.entries(env.put || {})) __els[i] = e; for (const i of env.del || []) delete __els[i]; return { changed: true }; }
          case "list": { const l = items.slice().sort((a, b) => b.added - a.added); return { rev: 1, total: l.length, offset: env.offset || 0, items: l.slice(env.offset || 0, (env.offset || 0) + env.limit) }; }
          default: return null;
        }
      };
      return new TextEncoder().encode(JSON.stringify({ v: 1, id: env.id, ok: true, result: answer() }));
    } },
    event: { listen: async (name, fn) => { (window.__listeners[name] = window.__listeners[name] || []).push(fn); return () => {}; } },
  };`;
  const d = await br.tab({ context: await br.newContext() });
  const dio = input(d), dk = keys(dio), dshot = shooter(d);
  await d.s("Emulation.setDeviceMetricsOverride", { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
  await d.s("Page.addScriptToEvaluateOnNewDocument", { source: TRANSPORT });
  await d.go("/");
  check(await d.until(`!!document.querySelector('#grid .card[data-id="brd"]')`, 20000), "the desktop grid");
  await d.js(DRAW);
  await d.js(`(async () => {
    const urls = {};
    for (let i = 0; i < 12; i++) { const it = __items[i]; urls[it.id] = URL.createObjectURL(await __draw(it.name, i * 31, Math.round(it.width / 3.75), Math.round(it.height / 3.75))); }
    DS.thumb = (it) => urls[it.id] || null;
    DS.original = async (it) => ({ url: urls[it.id], done() {} });
    return true;
  })()`);
  await d.js(`openBoard("brd"); true`);
  check(await settled(d), "the board");
  const edited = () => d.js(`__cmds.filter((c) => c === "board_edit").length`);
  check(await d.js(`!document.querySelector(".mboard .bd-bar")`), "no phone bar on the desktop");
  const n1 = await boxOf(d, "e1"), n6 = await boxOf(d, "e6");
  await dio.drag(n1.x - 6, n1.y - 6, n6.cx, n6.cy);
  check(J(await sel(d)) === J(["e1", "e2", "e5", "e6"]), "a sweep over four", await sel(d));
  await dshot("desktop-1-several");
  await dk.del();
  await saved(d);
  check(await d.js(`BOARD.els.length === 9 && !__els.e1 && !__els.e6`) && (await edited()) === 1, "Delete: one board_edit", await edited());
  await dk.undo();
  await saved(d);
  check(await d.js(`BOARD.els.length === 13 && !!__els.e1`) && (await edited()) === 2, "Ctrl+Z: written back");
  await dk.esc();
  const t5 = await boxOf(d, "e5");
  await dio.click(t5.cx, t5.cy);
  await dshot("desktop-2-one-turned");
  const frame = await d.js(`(() => { const f = document.querySelector(".mboard .bd-frame"); return { transform: f.style.transform, w: parseFloat(f.style.width) }; })()`);
  check(frame.transform === "rotate(8deg)" && near(frame.w, 220 * (await camS(d)), 1), "the frame of a turned picture turns with it", frame);
  const corner = await handleAt(d, "se"), op = await handleAt(d, "nw");
  await dio.drag(corner[0], corner[1], corner[0] + (corner[0] - op[0]) * 0.25, corner[1] + (corner[1] - op[1]) * 0.25);
  const op2 = await handleAt(d, "nw");
  check(near((await shown(d)).e5.w, 2750, 20) && near(op2[0], op[0], 1) && near(op2[1], op[1], 1), "sizing a turned picture keeps its opposite corner", [(await shown(d)).e5.w, op, op2]);
  const t0 = await boxOf(d, "e0");
  await dio.click(t0.cx, t0.cy, 0, "right");
  check(await d.until(`!!document.querySelector(".d-menu")`, 4000) && J(await sel(d)) === J(["e0"]), "a right click selects what is under it", await sel(d));
  await dshot("desktop-3-menu");
  await d.js(`[...document.querySelectorAll(".d-menu .mi")].find((x) => x.querySelector(".lbl").textContent === "맨 앞으로").click(); true`);
  check(await d.js(`BOARD.els.at(-1).id === "e0"`), "맨 앞으로 from the menu");
  const n = await boxOf(d, "note");
  await dio.click(n.cx, n.cy);
  const nh = await handleAt(d, "se"), nn = await handleAt(d, "nw");
  const noteBefore = (await shown(d)).note;
  await dio.drag(nh[0], nh[1], nn[0] + (nh[0] - nn[0]) / 2, nn[1] + (nh[1] - nn[1]) / 2);
  const noteNow = (await shown(d)).note;
  check(near(noteNow.size, noteBefore.size / 2, 3) && near(noteNow.w, noteBefore.w / 2, 40), "a text sizes with its letters", [noteBefore, noteNow]);
  await dk.flipH();
  check((await shown(d)).note.f === undefined, "a text does not flip");
  await dk.space();
  await settled(d);
  check(near((await boxOf(d, "note")).cx, 640, 2), "Space fits the selection");
  await dk.esc();
  await dk.esc();
  check(await d.js(`!!BOARD && /Esc/.test(document.querySelector("#toast").textContent)`), "Esc: the selection, then the warning");
  await saved(d);
  // A kind this test makes up (a line from corner to corner, as a pen stroke would be: docs): only
  // an entry of the table; adding, hit testing, moving, sizing, flipping, removing and undo are the common code.
  await dk.space();
  await settled(d);
  await d.js(`(() => {
    BOARD_KINDS.line = {
      flips: true,
      height: (e, w) => (w * e.ar) / 10000,
      look: () => null,
      mount(node) { node.dom.innerHTML = '<svg viewBox="0 0 100 100" preserveAspectRatio="none" style="width:100%;height:100%"><path d="M0 0L100 100" stroke="#ffb74d" stroke-width="3" vector-effect="non-scaling-stroke"/></svg>'; },
      apply(node) { node.dom.firstChild.style.transform = (node.el.e.f || 0) & 1 ? "scaleX(-1)" : ""; },
      hit: (el, x, y) => Math.abs(y / el.g.h - ((el.e.f || 0) & 1 ? -x : x) / el.g.w) < 0.12,
      thumb() {},
    };
    boardSelect(BOARD, []);
    window.__n = __cmds.filter((c) => c === "board_edit").length;
    boardChange(BOARD, new Map([["l1", { t: "line", x: 3200, y: 7000, w: 3000, ar: 5000, z: "c0" }]]));
    return true;
  })()`);
  await saved(d);
  check(await d.js(`!!__els.l1 && !!document.querySelector('.mboard .bd-el[data-el="l1"] path') && __cmds.filter((c) => c === "board_edit").length === __n + 1`), "a made-up kind added: drawn by its entry, one commit");
  let l = await boxOf(d, "l1");
  await dio.click(l.x + l.w * 0.85, l.y + l.h * 0.15); // inside the box, off the line (and clear of a handle)
  check((await sel(d)).length === 1 && (await sel(d))[0] !== "l1", "its own hit test: a click off the line goes through to the picture under it", await sel(d));
  await dk.esc();
  await dio.drag(l.cx, l.cy, l.cx + 30, l.cy);
  const moved = (await shown(d)).l1;
  check(J(await sel(d)) === J(["l1"]) && moved.x > 3200 && moved.y === 7000, "a drag on the line moves it", moved);
  const lh = await handleAt(d, "se"), ln = await handleAt(d, "nw");
  await dio.drag(lh[0], lh[1], ln[0] + (lh[0] - ln[0]) * 1.5, ln[1] + (lh[1] - ln[1]) * 1.5);
  await dk.flipH();
  const shaped = (await shown(d)).l1;
  check(near(shaped.w, 4500, 40) && shaped.ar === 5000 && shaped.f === 1, "sized and flipped", shaped);
  await dk.del();
  check(await d.js(`!BOARD.byId.has("l1")`), "removed");
  await dk.undo(); await dk.undo(); await dk.undo(); await dk.undo();
  await saved(d);
  check(same((await shown(d)).l1, { t: "line", x: 3200, y: 7000, w: 3000, ar: 5000, z: "c0" }), "undone back to how it was added", (await shown(d)).l1);
  await dk.undo();
  await saved(d);
  check(await d.js(`!BOARD.byId.has("l1") && !__els.l1`), "…and the adding undone");
  check(d.errors.length === 0, "no page errors (desktop)", d.errors);
} catch (e) {
  console.error(e);
  fails++;
} finally {
  for (const b of browsers) await b.close().catch(() => {});
  srv.close();
  await relay.stop().catch(() => {});
  await rmrf(tmp);
}
console.log(fails ? `FAILED: ${fails}` : "all ok");
process.exit(fails ? 1 : 0);
