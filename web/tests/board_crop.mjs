// Cropping pictures on the mood board screen (js/8f-board-crop.js), in real headless Edge.
// Input goes through the DevTools protocol (mouse, touch, keys), the board is a real library, and a local relay
// serves a second paired session.
//
// A. a mouse and keys:
//  1. C + drag takes a rectangle off one picture (selected or not); the shown part stays in place; live while held,
//     one commit and one undo step on release
//  2. the same on a turned and flipped picture (the picture's own axes; the crop is stored before flip)
//  3. V + drag moves the picture inside its fixed box (crop x, y only) and stops at the picture's ends
//  4. Shift+V + drag zooms the picture inside the fixed box (crop w, h alike); zooming out stops at the whole picture
//  5. the crop mode (Ctrl+Alt+Shift+C): the dimmed whole picture, eight handles, the frame moved inside, Enter commits
//     one edit, a press outside ends, Esc cancels, Shift keeps the shape, Shift+Alt makes it square, the least size
//     holds; turned and flipped pictures keep handles in screen directions
//  6. locked canvas, typing a text, window blur and Ctrl+C / Ctrl+V leave cropping alone
//  7. the menu's 그림 자르기 (one picture with a preview only)
// B. a phone's width: the ⋯ menu (그림 자르기, 자르기 되돌리기), 64 px handles, a finger on a handle, one finger moves
//    the picture inside the frame, a pinch zooms it, 완료 and the back button (cancel)
// C. two sessions: a crop made apart arrives in the other open board
//  Screenshots: --shots=<dir>.
//
//   node web/tests/board_crop.mjs [browser.exe] [--port 8876] [--shots=dir]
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
const PORT = +(argv.indexOf("--port") >= 0 ? argv[argv.indexOf("--port") + 1] : 8876);
if (SHOTS) fs.mkdirSync(SHOTS, { recursive: true });
const PW = "board crop password";
const J = JSON.stringify;
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 700))); if (!ok) fails++; return ok; };
const near = (x, y, e = 2) => Math.abs(x - y) <= e;

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-boardc-"));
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
  const gesture = (...steps) => Promise.all(steps.map(([type, points]) => touch(type, points)));
  return {
    mouse, touch, gesture, move,
    async drag(x0, y0, x1, y1, mod = 0) {
      await mouse("mousePressed", x0, y0, { modifiers: mod });
      await move(x0, y0, x1, y1, mod);
      await mouse("mouseReleased", x1, y1, { modifiers: mod });
    },
    async hold(x0, y0, x1, y1, mod = 0) { await mouse("mousePressed", x0, y0, { modifiers: mod }); await move(x0, y0, x1, y1, mod); },
    async click(x, y, mod = 0, button = "left", count = 1) { await mouse("mousePressed", x, y, { button, buttons: button === "right" ? 2 : 1, modifiers: mod, clickCount: count }); await mouse("mouseReleased", x, y, { button, modifiers: mod, clickCount: count }); },
    async dblclick(x, y) { await this.click(x, y); await this.click(x, y, 0, "left", 2); },
    async tap(x, y) { await gesture(["touchStart", [[x, y]]], ["touchEnd", []]); },
    async finger(x0, y0, x1, y1) {
      const moves = Array.from({ length: 8 }, (_, i) => ["touchMove", [[x0 + ((x1 - x0) * (i + 1)) / 8, y0 + ((y1 - y0) * (i + 1)) / 8]]]);
      await gesture(["touchStart", [[x0, y0]]], ...moves, ["touchEnd", []]);
    },
    async keyDown(key, code, vk, modifiers = 0, text) {
      await a.s("Input.dispatchKeyEvent", { type: text ? "keyDown" : "rawKeyDown", key, code, windowsVirtualKeyCode: vk, modifiers, ...(text ? { text } : {}) });
    },
    async keyUp(key, code, vk, modifiers = 0) {
      await a.s("Input.dispatchKeyEvent", { type: "keyUp", key, code, windowsVirtualKeyCode: vk, modifiers });
    },
    async key(key, code, vk, modifiers = 0, text) { await this.keyDown(key, code, vk, modifiers, text); await this.keyUp(key, code, vk, modifiers); },
  };
}
const ALT = 1, CTRL = 2, SHIFT = 8;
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
const stored = (a, id) => a.js(`(async () => { await boardWrites; return (await DS.boardGet(${J(id)})).elements; })()`);
const shown = (a, eid) => a.js(`(() => { const el = BOARD.byId.get(${J(eid)}); return el ? boardNorm(el.e) : null; })()`);
const allShown = (a) => a.js(`Object.fromEntries(BOARD.els.map((el) => [el.id, boardNorm(el.e)]))`);
const spy = (a) => a.js(`(() => { if (!window.__real) { window.__real = DS.boardEdit; DS.boardEdit = (id, put, del) => { __edits.push({ put: Object.keys(put || {}).sort(), del: [...(del || [])].sort() }); return __real(id, put, del); }; } window.__edits = []; return true; })()`);
const edits = (a) => a.js(`__edits`);
const saved = async (a) => {
  await wait(1500);
  await a.until(`!BOARD || (!BOARD.pending.size && !BOARD.sent.size)`, 30000);
  await a.js(`boardWrites.then(() => true)`);
  await wait(300);
};
const sel = (a) => a.js(`[...BOARD.sel].sort()`);
const undoN = (a) => a.js(`BOARD.undo.length`);
const sorted = (o) => (o && typeof o === "object" && !Array.isArray(o) ? Object.fromEntries(Object.keys(o).sort().map((k) => [k, sorted(o[k])])) : o);
const same = (x, y) => J(sorted(x)) === J(sorted(y));
/** The screen point of the element's box-local fraction (fx, fy): works on turned pictures too. */
const localAt = (a, id, fx, fy) => a.js(`(() => { const b = BOARD, el = b.byId.get(${J(id)}); if (!el) return null; const g = el.g; const lx = ${fx} * g.w, ly = ${fy} * g.h; const r = g.r * Math.PI / 180, c = Math.cos(r), s = Math.sin(r); const dx = lx - g.w / 2, dy = ly - g.h / 2; return [(g.x + g.w / 2 + dx * c - dy * s) * b.cam.s + b.cam.x, (g.y + g.h / 2 + dx * s + dy * c) * b.cam.s + b.cam.y]; })()`);
/** The screen point of picture coordinate (u, v) (crop units 0..10000) under the element's current crop. */
const picAt = (a, id, u, v) => a.js(`(() => { const b = BOARD, el = b.byId.get(${J(id)}), P = boardCropPoint(el.e, el.g, ${u}, ${v}); return [P.x * b.cam.s + b.cam.x, P.y * b.cam.s + b.cam.y]; })()`);
/** The box's four screen corners, clockwise from its local top left. */
const cornersAt = (a, id) => a.js(`(() => { const b = BOARD, el = b.byId.get(${J(id)}); if (!el) return null; const g = el.g, r = g.r * Math.PI / 180, c = Math.cos(r), s = Math.sin(r); return [[0, 0], [1, 0], [1, 1], [0, 1]].map(([fx, fy]) => { const dx = fx * g.w - g.w / 2, dy = fy * g.h - g.h / 2; return [(g.x + g.w / 2 + dx * c - dy * s) * b.cam.s + b.cam.x, (g.y + g.h / 2 + dx * s + dy * c) * b.cam.s + b.cam.y]; }); })()`);
const handleAt = (a, sel) => a.js(`(() => { const h = document.querySelector(${J(".mboard " + sel)}); if (!h) return null; const r = h.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; })()`);
const focus = async (a, id, s = 1) => {
  await a.js(`(() => { const b = BOARD, el = b.byId.get(${J(id)}); if (!el) return false; const g = el.g; b.cam = { s: ${s}, x: b.vw / 2 - (g.x + g.w / 2) * ${s}, y: b.vh / 2 - (g.y + g.h / 2) * ${s} }; boardSettle(b); return true; })()`);
  await wait(200);
};
const clearSel = async (a, io) => { await io.click(8, 120); await wait(80); };
const keyC = (io, modifiers = 0, down = true) => (down ? io.keyDown("c", "KeyC", 67, modifiers) : io.keyUp("c", "KeyC", 67, modifiers));
const keyV = (io, modifiers = 0, down = true) => (down ? io.keyDown("v", "KeyV", 86, modifiers) : io.keyUp("v", "KeyV", 86, modifiers));
const waitCropMode = async (a, on = true) => a.until(`(${on ? "!!BOARD.crop" : "!BOARD.crop"})`, 4000);
const menuRow = (a, label) => a.js(`(() => { const b = [...document.querySelectorAll("#row-menu button[data-i]")].find((x) => x.querySelector(".lbl") && x.querySelector(".lbl").textContent === ${J(label)}); if (b) b.click(); return !!b; })()`);

const srv = await serveDist(OUT);
let relay = await startRelay({ port: PORT });
const browsers = [];
const newBrowser = async () => { const b = await browser({ exe: EXE, profile: fs.mkdtempSync(path.join(tmp, "profile-")), base: srv.base }); browsers.push(b); return b; };

try {
  const br = await newBrowser();
  const a = await br.tab();
  const io = input(a), shot = shooter(a);
  await a.s("Emulation.setDeviceMetricsOverride", { width: 1100, height: 800, deviceScaleFactor: 1, mobile: false });
  await a.go("/");
  check(await a.until(`!!document.querySelector("#w-create")`), "first screen");
  await a.js(`document.querySelector("#w-create").click()`);
  await a.js(`document.querySelector("#lib-name").value = "자르기"; document.querySelector("#pw").value = ${J(PW)}; document.querySelector("#pw2").value = ${J(PW)}; document.querySelector("#lb").click()`);
  check(await a.until(`!!document.querySelector("#fab")`, 60000), "library created");
  await a.js(DRAW);
  const ids = await a.js(`(async () => {
    const blob = await __draw("crop", 30, 1600, 1200), file = new File([blob], "crop.jpg", { type: "image/jpeg" });
    const item = await addLocalFile(file, {}, await makePreview(file));
    const plainBlob = await __draw("no preview", 150, 800, 600), plainFile = new File([plainBlob], "plain.jpg", { type: "image/jpeg" });
    const noPrev = await addLocalFile(plainFile, {}, await makePreview(plainFile));
    await refreshLib();
    // (has_thumb off for the second item: a picture without a preview cannot be cropped)
    const it2 = entryOf(noPrev); if (it2) { it2.has_thumb = false; }
    const board = await DS.boardNew("자르기 연습", null, []);
    const put = {};
    let n = 0;
    const img = (id, x, y, extra = {}) => { put[id] = { t: "img", src: item, x, y, w: 4000, ar: 7500, z: "a" + String(n++).padStart(2, "0"), ...extra }; };
    img("e0", 0, 0);
    img("e1", 6000, 0, { r: 9000, f: 1 });
    img("e2", 12000, 0, { w: 2000, crop: [2000, 2000, 5000, 5000] });
    img("e3", 18000, 0, { w: 2000, crop: [2500, 2500, 5000, 5000] });
    img("e4", 0, 5000, { w: 2400, crop: [2000, 2000, 6000, 6000] });
    img("e5", 6000, 5000, { w: 2400, crop: [2000, 2000, 6000, 6000] });
    img("e6", 12000, 5000);
    img("e7", 18000, 5000);
    img("e8", 0, 10000);
    img("e9", 6000, 10000);
    img("e10", 12000, 10000, { w: 2000, crop: [2000, 2000, 5000, 5000] });
    img("e11", 18000, 10000, { r: 9000, f: 1 });
    img("e12", 0, 15000);
    img("e13", 6000, 15000);
    img("e18", 12000, 15000, { w: 3200, crop: [1000, 1000, 8000, 8000] });
    put.e16 = { t: "img", src: noPrev, x: 18000, y: 15000, w: 3000, ar: 7500, z: "a20" };
    img("e17", 0, 20000);
    img("e19", 6000, 20000);
    img("e20", 12000, 20000);
    put.n0 = { t: "txt", text: "메모", x: 18000, y: 20000, w: 3000, size: 320, bg: true, z: "a40" };
    await DS.boardEdit(board, put, []);
    await refreshLib();
    return { item, noPrev, board };
  })()`);
  check(ids && ids.board && ids.item && ids.noPrev, "a picture and a board of test elements", ids);
  const open = async (tab) => { await tab.js(`openBoard(${J(ids.board)}); true`); return settled(tab); };
  const close = async (tab) => { await tab.js(`closeLayer(BOARD.root); true`); return tab.until(`!BOARD`, 8000); };
  const undo = () => io.key("z", "KeyZ", 90, CTRL);
  const redo = () => io.key("Z", "KeyZ", 90, CTRL | SHIFT);

  // ================================================================ A. mouse and keys
  console.log("A1: C + drag");
  check(await open(a), "the board opens");
  await focus(a, "e0", 1);
  await clearSel(a, io);
  await spy(a);
  {
    const p0 = await localAt(a, "e0", 0.25, 0.25), p1 = await localAt(a, "e0", 0.75, 0.75);
    const before = await shown(a, "e0");
    await keyC(io, 0, true);
    check(await a.js(`BOARD.keyC === true`), "C held sets the key state");
    await io.hold(p0[0], p0[1], p1[0], p1[1]);
    check(await a.js(`!BOARD.cropBoxEl.hidden`), "a rectangle is drawn over the picture while it is held");
    await wait(1200);
    check((await edits(a)).length === 0 && (await stored(a, ids.board)).e0.crop === undefined && (await a.js(`BOARD.undo.length`)) === 0, "nothing is written or undone while it is held");
    await shot("crop-1-c-drag");
    await io.mouse("mouseReleased", p1[0], p1[1]);
    await keyC(io, 0, false);
    check(await a.js(`BOARD.cropBoxEl.hidden`), "the rectangle goes on release");
    await saved(a);
    const after = (await stored(a, ids.board)).e0;
    check(after.crop && after.crop[0] >= 2495 && after.crop[0] <= 2505 && after.crop[1] >= 2495 && after.crop[1] <= 2505 && after.crop[2] >= 4995 && after.crop[2] <= 5005 && after.crop[3] >= 4995 && after.crop[3] <= 5005,
      "C + drag crops to the drawn part [2500, 2500, 5000, 5000]", after.crop);
    check(after.ar === 7500 && after.w >= 1995 && after.w <= 2005 && after.x >= 995 && after.x <= 1005 && after.y >= 745 && after.y <= 755,
      "…with the box sized and placed for the shown part (ar = picture ratio × h ÷ w)", after);
    const nc = await cornersAt(a, "e0");
    const oldP = [p0, p1];
    check(near(nc[0][0], oldP[0][0], 2.5) && near(nc[0][1], oldP[0][1], 2.5) && near(nc[2][0], oldP[1][0], 2.5) && near(nc[2][1], oldP[1][1], 2.5),
      "the shown part stays where it was on screen (the box is that rectangle)", { nc, oldP });
    check(J(await edits(a)) === J([{ put: ["e0"], del: [] }]) && (await a.js(`BOARD.undo.length`)) === 1, "one drag is one edit and one undo step", await edits(a));
    check(!same(before, after), "the element changed");
    await undo();
    await wait(250);
    const undone = await shown(a, "e0");
    check(!undone.crop && same(undone, before) && (await a.js(`BOARD.undo.length === 0 && BOARD.redo.length === 1`)), "Ctrl+Z undoes it in one step", undone);
    await redo();
    await wait(250);
    check(same(await shown(a, "e0"), after), "Ctrl+Shift+Z brings it back");
    await undo();
    await wait(200);
  }

  console.log("A2: C + drag on a turned and flipped picture");
  await focus(a, "e1", 0.8);
  await clearSel(a, io);
  {
    const p0 = await localAt(a, "e1", 0.2, 0.2), p1 = await localAt(a, "e1", 0.8, 0.6);
    const old = await shown(a, "e1");
    const oldBox = { r: old.r, f: old.f };
    const before = await stored(a, ids.board);
    await keyC(io, 0, true);
    await io.drag(p0[0], p0[1], p1[0], p1[1]);
    await keyC(io, 0, false);
    await saved(a);
    const after = (await stored(a, ids.board)).e1;
    check(after.crop && after.crop[0] >= 1995 && after.crop[0] <= 2005 && after.crop[1] >= 1995 && after.crop[1] <= 2005 && after.crop[2] >= 5995 && after.crop[2] <= 6005 && after.crop[3] >= 3995 && after.crop[3] <= 4005,
      "flipped in the box: the crop is stored before the flip ([2000, 2000, 6000, 4000])", after.crop);
    check(after.ar === 5000 && after.r === oldBox.r && after.f === oldBox.f && after.w >= 2395 && after.w <= 2405, "…ar follows the crop, turn and flip stay", after);
    const nc = await cornersAt(a, "e1");
    check(near(nc[0][0], p0[0], 2.5) && near(nc[0][1], p0[1], 2.5) && near(nc[2][0], p1[0], 2.5) && near(nc[2][1], p1[1], 2.5),
      "the turned box is that rectangle on screen", { nc, p0, p1 });
    check(before.e1.crop === undefined, "the element had no crop before");
  }

  console.log("A3: V + drag moves the picture inside its fixed box");
  await focus(a, "e2", 1);
  await clearSel(a, io);
  {
    const u0 = await undoN(a);
    const c0 = await shown(a, "e2"), p0 = await localAt(a, "e2", 0.5, 0.5);
    await keyV(io, 0, true);
    check(await a.js(`BOARD.keyV === true`), "V held sets the key state");
    await io.drag(p0[0], p0[1], p0[0] + 40, p0[1]);
    await keyV(io, 0, false);
    await wait(150);
    const c1 = await shown(a, "e2");
    check(c1.crop && c1.crop[0] < c0.crop[0] && c1.crop[1] === c0.crop[1] && c1.crop[2] === c0.crop[2] && c1.crop[3] === c0.crop[3] && c1.x === c0.x && c1.y === c0.y && c1.w === c0.w && c1.ar === c0.ar,
      "dragging the picture right shows the part left of it (crop x only, the box fixed)", [c0, c1]);
    // Further right: stops at the picture's left end (crop x = 0).
    const p1 = await localAt(a, "e2", 0.5, 0.5);
    await keyV(io, 0, true);
    await io.drag(p1[0], p1[1], p1[0] + 400, p1[1]);
    await keyV(io, 0, false);
    await wait(150);
    const c2 = await shown(a, "e2");
    check(c2.crop[0] === 0 && c2.crop[1] === 2000 && c2.crop[2] === 5000 && c2.crop[3] === 5000 && c2.x === c0.x && c2.w === c0.w, "…and stops at the picture's end", c2.crop);
    // Left: stops at x = 10000 - w = 5000.
    const p2 = await localAt(a, "e2", 0.5, 0.5);
    await keyV(io, 0, true);
    await io.drag(p2[0], p2[1], p2[0] - 500, p2[1]);
    await keyV(io, 0, false);
    await wait(150);
    const c3 = await shown(a, "e2");
    check(c3.crop[0] === 5000 && c3.crop[2] === 5000 && c3.x === c0.x, "the other way it stops at the far end (x = 5000)", c3.crop);
    check((await undoN(a)) === u0 + 3, "each V drag is one undo step", (await undoN(a)) - u0);
  }

  console.log("A4: Shift+V + drag zooms inside the fixed box");
  await focus(a, "e3", 1);
  await clearSel(a, io);
  {
    const c0 = await shown(a, "e3"), p0 = await localAt(a, "e3", 0.5, 0.5);
    await keyV(io, SHIFT, true);
    await io.drag(p0[0], p0[1], p0[0] + 40, p0[1], SHIFT);
    await keyV(io, SHIFT, false);
    await wait(150);
    const c1 = await shown(a, "e3");
    check(c1.crop && c1.crop[2] < c0.crop[2] && c1.crop[3] < c0.crop[3] && near(c1.crop[2] / c1.crop[3], c0.crop[2] / c0.crop[3], 0.02) && c1.x === c0.x && c1.y === c0.y && c1.w === c0.w && c1.ar === c0.ar,
      "dragging right zooms in: crop w and h shrink alike, the box fixed", [c0.crop, c1.crop]);
    // Far left: out to the whole picture.
    const p1 = await localAt(a, "e3", 0.5, 0.5);
    await keyV(io, SHIFT, true);
    await io.drag(p1[0], p1[1], p1[0] - 600, p1[1], SHIFT);
    await keyV(io, SHIFT, false);
    await wait(150);
    const c2 = await shown(a, "e3");
    check(c2.crop === undefined && c2.x === c0.x && c2.y === c0.y && c2.w === c0.w && c2.ar === c0.ar, "zooming out stops when the whole picture fits the frame", c2);
    const undoN = await a.js(`BOARD.undo.length`);
    const p2 = await localAt(a, "e3", 0.5, 0.5);
    await keyV(io, SHIFT, true);
    await io.drag(p2[0], p2[1], p2[0] - 300, p2[1], SHIFT);
    await keyV(io, SHIFT, false);
    await wait(150);
    check(same(await shown(a, "e3"), c2) && (await a.js(`BOARD.undo.length`)) === undoN, "another zoom out changes nothing");
    // Zoom in as far as the least crop (1 %).
    const p3 = await localAt(a, "e3", 0.5, 0.5);
    await keyV(io, SHIFT, true);
    await io.drag(p3[0], p3[1], p3[0] + 1200, p3[1], SHIFT);
    await keyV(io, SHIFT, false);
    await wait(150);
    const c4 = await shown(a, "e3");
    check(c4.crop && c4.crop[2] === 100 && c4.crop[3] === 100, "zooming in stops at the 1 % crop", c4.crop);
  }

  console.log("A5: the crop mode");
  await focus(a, "e5", 1);
  await a.js(`boardSelect(BOARD, ["e5"]); true`);
  {
    const c0 = await shown(a, "e5"), u0 = await undoN(a);
    await io.key("C", "KeyC", 67, CTRL | ALT | SHIFT);
    check(await waitCropMode(a, true), "Ctrl+Alt+Shift+C starts the crop mode");
    check(await a.js(`BOARD.root.classList.contains("bd-cropping") && document.querySelectorAll(".mboard .bd-cropframe .bd-ch").length === 8 && !document.querySelector(".mboard .bd-cropbar").hidden`),
      "the crop mode: eight handles, the top bar");
    check(await a.js(`document.querySelector(".mboard .bd-crophint").textContent === "모서리를 끌어 자르고 Enter로 끝냅니다" && document.querySelector('.mboard .bd-cropbar [data-crop="cancel"]').textContent === "취소" && document.querySelector('.mboard .bd-cropbar [data-crop="done"]').textContent === "완료"`),
      "…its hint, 취소 and 완료");
    const fullBox = await a.js(`(() => { const f = document.querySelector(".mboard .bd-cropfull").getBoundingClientRect(), e = document.querySelector('.mboard .bd-el[data-el="e5"]').getBoundingClientRect(); return { full: [f.x, f.y, f.width, f.height], box: [e.x, e.y, e.width, e.height], op: +getComputedStyle(document.querySelector(".mboard .bd-cropfull")).opacity }; })()`);
    check(fullBox.full[2] > fullBox.box[2] + 10 && fullBox.full[3] > fullBox.box[3] + 10 && fullBox.op < 0.6, "the dimmed whole picture shows around the crop frame", fullBox);
    await shot("crop-2-mode");
    const se = await handleAt(a, ".bd-cropframe .bd-ch[data-ch='se']");
    const target = await picAt(a, "e5", 7000, 7000);
    await io.drag(se[0], se[1], target[0], target[1]);
    await wait(100);
    const live = await shown(a, "e5");
    check(live.crop && near(live.crop[0], 2000, 15) && near(live.crop[1], 2000, 15) && near(live.crop[2], 5000, 15) && near(live.crop[3], 5000, 15), "a handle resizes the frame (live)", live.crop);
    check((await undoN(a)) === u0, "the crop mode writes nothing until it ends");
    await shot("crop-3-mode-resized");
    await io.key("Enter", "Enter", 13);
    check(await waitCropMode(a, false), "Enter ends the crop mode");
    await saved(a);
    const after = (await stored(a, ids.board)).e5;
    check(after.crop && near(after.crop[0], 2000, 15) && near(after.crop[1], 2000, 15) && near(after.crop[2], 5000, 15) && near(after.crop[3], 5000, 15), "Enter commits the crop once", after.crop);
    check(after.ar === Math.round((7500 * after.crop[3]) / after.crop[2]) && after.w >= 1990 && after.w <= 2010 && (await undoN(a)) === u0 + 1,
      "…its box and ar follow, one undo step", [after, (await undoN(a)) - u0]);
    await undo();
    await wait(200);
    check(same(await shown(a, "e5"), c0), "one Ctrl+Z brings the whole crop mode back");
  }

  console.log("A5b: Shift keeps the shape, Shift+Alt is square, Esc cancels, a press outside ends");
  // Shift: the present shape (crop width ÷ height) is kept.
  await focus(a, "e6", 0.8);
  await a.js(`boardSelect(BOARD, ["e6"]); true`);
  await io.key("c", "KeyC", 67, CTRL | ALT | SHIFT);
  check(await waitCropMode(a, true), "crop mode on e6");
  {
    const u0 = await undoN(a);
    const se = await handleAt(a, ".bd-cropframe .bd-ch[data-ch='se']");
    const target = await picAt(a, "e6", 6000, 9000);
    await io.drag(se[0], se[1], target[0], target[1], SHIFT);
    await wait(100);
    const live = await shown(a, "e6");
    check(live.crop && near(live.crop[2], live.crop[3], 30) && live.crop[2] > 5000 && live.crop[2] < 7000, "Shift keeps the frame's ratio while dragging a corner", live.crop);
    await io.key("Escape", "Escape", 27);
    check(await waitCropMode(a, false), "Esc cancels the crop mode");
    await wait(200);
    const back = await shown(a, "e6");
    check(!back.crop && (await undoN(a)) === u0 && (await a.js(`!BOARD.pending.has("e6") && !BOARD.sent.has("e6")`)), "Esc puts the picture back as it was, with no edit", back);
  }
  // Shift+Alt: square on screen (ar = 10000).
  await focus(a, "e7", 0.8);
  await a.js(`boardSelect(BOARD, ["e7"]); true`);
  await io.key("c", "KeyC", 67, CTRL | ALT | SHIFT);
  check(await waitCropMode(a, true), "crop mode on e7");
  {
    const u0 = await undoN(a);
    const se = await handleAt(a, ".bd-cropframe .bd-ch[data-ch='se']");
    const target = await picAt(a, "e7", 6000, 9000);
    await io.drag(se[0], se[1], target[0], target[1], SHIFT | ALT);
    await wait(100);
    const live = await shown(a, "e7");
    check(live.crop && live.ar === 10000 && near(live.w, (live.w * live.ar) / 10000, 50), "Shift+Alt makes the frame square (ar 10000)", live);
    // A press outside the frame ends the mode (commits).
    await io.click(8, 140);
    check(await waitCropMode(a, false), "a press outside the frame ends the crop mode");
    await saved(a);
    const after = (await stored(a, ids.board)).e7;
    check(after.crop && after.ar === 10000 && (await undoN(a)) === u0 + 1, "…and commits the square crop", after);
  }
  // Least size: dragging a corner past the opposite one stops at 1 % / BOARD_MIN_W.
  await focus(a, "e12", 1);
  await a.js(`boardSelect(BOARD, ["e12"]); true`);
  await io.key("c", "KeyC", 67, CTRL | ALT | SHIFT);
  check(await waitCropMode(a, true), "crop mode on e12");
  {
    const se = await handleAt(a, ".bd-cropframe .bd-ch[data-ch='se']");
    const nw = await handleAt(a, ".bd-cropframe .bd-ch[data-ch='nw']");
    await io.drag(se[0], se[1], nw[0] - 80, nw[1] - 80);
    await wait(100);
    const live = await shown(a, "e12");
    check(live.crop && live.crop[2] >= 100 && live.crop[3] >= 100 && live.w >= 40, "the least crop: 1 % (crop 100) and a box of BOARD_MIN_W (40 units)", { crop: live.crop, w: live.w });
    await io.key("Escape", "Escape", 27);
    check(await waitCropMode(a, false), "Esc closes it");
    await wait(150);
  }
  // Dragging inside the frame moves it over the fixed whole picture.
  await focus(a, "e10", 1);
  await a.js(`boardSelect(BOARD, ["e10"]); true`);
  await io.key("c", "KeyC", 67, CTRL | ALT | SHIFT);
  check(await waitCropMode(a, true), "crop mode on e10");
  {
    const before = await shown(a, "e10");
    const c = await localAt(a, "e10", 0.5, 0.5);
    const oldFull = await a.js(`(() => { const r = document.querySelector(".mboard .bd-cropfull").getBoundingClientRect(); return [r.x, r.y, r.width, r.height]; })()`);
    await io.drag(c[0], c[1], c[0] + 30, c[1], 0);
    await wait(100);
    const live = await shown(a, "e10");
    const newFull = await a.js(`(() => { const r = document.querySelector(".mboard .bd-cropfull").getBoundingClientRect(); return [r.x, r.y, r.width, r.height]; })()`);
    check(live.crop && live.crop[0] > before.crop[0] && live.x > before.x && live.w === before.w && live.ar === before.ar && live.crop[1] === before.crop[1],
      "dragging inside moves the frame (crop x, y and box x, y; size and ar stay)", [before, live]);
    check(newFull.every((v, i) => near(v, oldFull[i], 2.5)), "the dimmed whole picture stays on screen", { oldFull, newFull });
    await io.key("Enter", "Enter", 13);
    check(await waitCropMode(a, false), "Enter commits the moved frame");
    await wait(150);
  }

  console.log("A5c: crop mode handles on a turned and flipped picture");
  await focus(a, "e11", 0.8);
  await a.js(`boardSelect(BOARD, ["e11"]); true`);
  await io.key("c", "KeyC", 67, CTRL | ALT | SHIFT);
  check(await waitCropMode(a, true), "crop mode on the turned, flipped e11");
  {
    const before = await shown(a, "e11");
    const eh = await handleAt(a, ".bd-cropframe .bd-ch[data-ch='e']");
    // The local right edge is the picture's u0 side when flipped: moving it inward local (right) sets u0 bigger.
    const lx = 0.7, ly = 0.5;
    const target = await localAt(a, "e11", lx, ly);
    await io.drag(eh[0], eh[1], target[0], target[1], 0);
    await wait(100);
    const live = await shown(a, "e11");
    check(live.crop && live.crop[0] >= 2990 && live.crop[0] <= 3010 && live.crop[1] === 0 && near(live.crop[2], 7000, 10) && live.crop[3] === 10000,
      "a handle on a flipped, turned picture moves the picture's own edge ([3000, 0, 7000, 10000])", live.crop);
    check(live.r === before.r && live.f === before.f, "turn and flip stay");
    const edgeNow = await localAt(a, "e11", 1, 0.5);
    check(near(target[0], edgeNow[0], 3) && near(target[1], edgeNow[1], 3), "the handle's edge is where it was dragged on screen", { target, edgeNow });
    // Rotation of the frame: the north handle is turned with the picture.
    const frameRot = await a.js(`getComputedStyle(document.querySelector(".mboard .bd-cropframe")).transform`);
    check(frameRot && frameRot !== "none", "the handle frame turns with the picture", frameRot);
    await io.key("Escape", "Escape", 27);
    check(await waitCropMode(a, false), "Esc closes it");
    await wait(150);
  }

  console.log("A6: keys that leave cropping alone");
  // Window blur releases C and V.
  await focus(a, "e13", 1);
  await keyC(io, 0, true); await keyV(io, 0, true);
  check(await a.js(`BOARD.keyC && BOARD.keyV`), "C and V are held");
  await a.js(`window.dispatchEvent(new Event("blur")); true`);
  check(await a.js(`!BOARD.keyC && !BOARD.keyV`), "a window blur lets both go");
  await keyC(io, 0, false); await keyV(io, 0, false);
  {
    // With the keys let go, a drag is the ordinary move.
    await clearSel(a, io);
    const before = await shown(a, "e13");
    const c = await localAt(a, "e13", 0.5, 0.5);
    await io.drag(c[0], c[1], c[0] + 20, c[1] + 10);
    await wait(150);
    const after = await shown(a, "e13");
    check(!after.crop && after.x !== before.x, "the drag after the blur is an ordinary move", [before, after]);
    await undo();
    await wait(150);
  }
  // Ctrl+C and Ctrl+V are not crop keys.
  await a.js(`boardSelect(BOARD, ["e13"]); true`);
  {
    const u0 = await undoN(a);
    await io.key("c", "KeyC", 67, CTRL);
    await io.key("v", "KeyV", 86, CTRL);
    check(await a.js(`!BOARD.keyC && !BOARD.keyV && !BOARD.crop`) && (await undoN(a)) === u0, "Ctrl+C and Ctrl+V stay copy and paste (no crop key, no crop mode)");
  }
  await clearSel(a, io);
  // A locked canvas does nothing.
  await io.key("r", "KeyR", 82, CTRL);
  check(await a.js(`BOARD.locked`), "the canvas is locked (Ctrl+R)");
  {
    const before = await allShown(a);
    const c = await localAt(a, "e13", 0.5, 0.5);
    await keyC(io, 0, true);
    await io.drag(c[0], c[1], c[0] + 30, c[1] + 30);
    await keyC(io, 0, false);
    await keyV(io, 0, true);
    await io.drag(c[0], c[1], c[0] - 30, c[1]);
    await keyV(io, 0, false);
    await io.key("c", "KeyC", 67, CTRL | ALT | SHIFT);
    const afterLock = await allShown(a);
    check(same(afterLock, before) && !(await a.js(`!!BOARD.crop`)), "on a locked canvas C, V and the crop shortcut change nothing", { before, afterLock, crop: await a.js(`!!BOARD.crop`) });
  }
  await io.key("r", "KeyR", 82, CTRL);
  check(await a.js(`!BOARD.locked`), "unlocked");
  // Typing a text: C and V are letters there.
  await focus(a, "n0", 1);
  {
    const c = await localAt(a, "n0", 0.5, 0.5);
    await io.click(c[0], c[1], 0, "left");
    await io.key("Enter", "Enter", 13);
    check(await a.until(`!!BOARD.edit`, 3000), "Enter edits the selected text");
    await keyC(io, 0, true); await keyC(io, 0, false);
    await keyV(io, 0, true); await keyV(io, 0, false);
    check(await a.js(`!BOARD.keyC && !BOARD.keyV && !BOARD.crop && BOARD.edit.id === "n0"`), "while typing, C and V do not set crop keys");
    await io.key("Escape", "Escape", 27);
    check(await a.until(`!BOARD.edit`, 3000), "Esc ends the editing");
    await wait(300);
  }

  console.log("A7: the menu entry");
  await focus(a, "e0", 1);
  await a.js(`boardSelect(BOARD, ["e0"]); true`);
  {
    const c = await localAt(a, "e0", 0.5, 0.5);
    await io.click(c[0], c[1], 0, "right");
    check(await a.until(`!!document.querySelector("#row-menu")`, 4000), "the picture's menu opens");
    const rows = await a.js(`[...document.querySelectorAll("#row-menu .nav .lbl")].map((x) => x.textContent)`);
    check(rows.includes("그림 자르기"), "…with 그림 자르기 for one picture selected", rows);
    check(await menuRow(a, "그림 자르기"), "the entry is pressed");
    check(await waitCropMode(a, true), "…and starts the crop mode");
    await io.key("Escape", "Escape", 27);
    check(await waitCropMode(a, false), "Esc closes it");
    await wait(150);
  }
  // Not for several elements, a text, or a picture without a preview.
  for (const [label, idsSel, point] of [["several", ["e0", "e6"], null], ["a text", ["n0"], "n0"], ["a picture without a preview", ["e16"], "e16"]]) {
    if (idsSel.length > 1) await a.js(`boardSelect(BOARD, ${J(idsSel)}); true`);
    else { await focus(a, idsSel[0], 1); await a.js(`boardSelect(BOARD, ${J(idsSel)}); true`); }
    const pos = point ? await localAt(a, idsSel[0], 0.5, 0.5) : null;
    if (pos) await io.click(pos[0], pos[1], 0, "right"); else { await focus(a, "e0", 1); const p = await localAt(a, "e0", 0.5, 0.5); await io.click(p[0], p[1], 0, "right"); }
    if (await a.until(`!!document.querySelector("#row-menu")`, 3000)) {
      const rows = await a.js(`[...document.querySelectorAll("#row-menu .nav .lbl")].map((x) => x.textContent)`);
      check(!rows.includes("그림 자르기"), `no 그림 자르기 for ${label}`, rows);
      await a.js(`history.back(); true`);
      await a.until(`!document.querySelector("#row-menu")`, 4000);
      await wait(150);
    } else check(false, `the menu opened for ${label}`);
  }
  await clearSel(a, io);
  await close(a);
  check(a.errors.length === 0, "no page errors", a.errors);

  // ================================================================ B. a phone's width
  console.log("B: a phone's width");
  const W = 390, H = 844;
  await a.s("Emulation.setDeviceMetricsOverride", { width: W, height: H, deviceScaleFactor: 1, mobile: false });
  await a.s("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  check(await open(a), "the board opens on the phone");
  {
    await focus(a, "e18", 0.8);
    const p = await localAt(a, "e18", 0.5, 0.5);
    await io.tap(p[0], p[1]);
    check(J(await sel(a)) === J(["e18"]) && await a.js(`BOARD.root.classList.contains("touch")`), "a tap selects the cropped picture");
    check(await a.js(`document.querySelector('.mboard .bd-bar [data-act="more"]').click(); true`), "the bar's ⋯ is pressed");
    check(await a.until(`!!document.querySelector("#row-menu")`, 4000), "⋯ opens the menu");
    const rows = await a.js(`[...document.querySelectorAll("#row-menu .nav .lbl")].map((x) => x.textContent)`);
    check(rows.includes("그림 자르기") && rows.includes("자르기 되돌리기"), "…with 그림 자르기 and 자르기 되돌리기 for a cropped picture", rows);
    check(await menuRow(a, "그림 자르기"), "그림 자르기 is pressed");
    check(await waitCropMode(a, true), "the phone's crop mode opens");
    await a.until(`!document.querySelector(".scrim")`, 3000); // (the menu sheet's closing 260 ms)
    const ui = await a.js(`(() => {
      const bar = document.querySelector(".mboard .bd-cropbar");
      const cancel = bar.querySelector('[data-crop="cancel"]'), done = bar.querySelector('[data-crop="done"]');
      const chs = [...document.querySelectorAll(".mboard .bd-cropframe .bd-ch")];
      return { cancel: cancel.textContent, done: done.textContent, btnTop: cancel.getBoundingClientRect().top < 120, minH: Math.min(...chs.map((h) => h.getBoundingClientRect().width)), n: chs.length };
    })()`);
    check(ui.cancel === "취소" && ui.done === "완료" && ui.btnTop && ui.n === 8 && ui.minH >= 62, "취소 / 완료 at the top and 64 px handle targets", ui);
    await shot("crop-4-phone-mode");
    // A finger on a handle.
    const beforeHandle = await shown(a, "e18");
    const se = await handleAt(a, ".bd-cropframe .bd-ch[data-ch='se']");
    const target = await picAt(a, "e18", 7000, 7000);
    await io.finger(se[0], se[1], target[0], target[1]);
    await wait(200);
    const afterHandle = await shown(a, "e18");
    check(afterHandle.crop && beforeHandle.crop && afterHandle.crop[2] < beforeHandle.crop[2] && afterHandle.crop[3] < beforeHandle.crop[3], "a finger on a corner handle resizes the frame", [beforeHandle.crop, afterHandle.crop]);
    // A pinch zooms the picture inside the frame.
    const c = await localAt(a, "e18", 0.5, 0.5);
    await io.gesture(["touchStart", [[c[0] - 30, c[1]]]], ["touchStart", [[c[0] - 30, c[1]], [c[0] + 30, c[1]]]],
      ...[1, 2, 3, 4, 5, 6, 7, 8].map((i) => ["touchMove", [[c[0] - 30 - i * 6, c[1]], [c[0] + 30 + i * 6, c[1]]]]),
      ["touchEnd", []]);
    await wait(250);
    const pinched = await shown(a, "e18");
    check(pinched.crop && pinched.crop[2] < afterHandle.crop[2] && pinched.crop[3] < afterHandle.crop[3] && near(pinched.crop[2] / pinched.crop[3], afterHandle.crop[2] / afterHandle.crop[3], 0.03)
      && pinched.x === afterHandle.x && pinched.y === afterHandle.y && pinched.w === afterHandle.w && pinched.ar === afterHandle.ar,
      "a pinch spreads: the crop shrinks proportionally inside the same box", [afterHandle.crop, pinched.crop]);
    // One finger inside moves the picture (V), the box stays.
    const boxC = await localAt(a, "e18", 0.5, 0.5);
    await io.finger(boxC[0], boxC[1], boxC[0] + 25, boxC[1] + 10);
    await wait(250);
    const panned = await shown(a, "e18");
    check(panned.crop && (panned.crop[0] !== pinched.crop[0] || panned.crop[1] !== pinched.crop[1]) && panned.crop[2] === pinched.crop[2] && panned.x === pinched.x && panned.y === pinched.y && panned.w === pinched.w,
      "one finger inside moves the picture under the fixed frame", [pinched, panned]);
    // 완료 commits.
    await a.js(`document.querySelector('.mboard .bd-cropbar [data-crop="done"]').click(); true`);
    check(await waitCropMode(a, false), "완료 ends the crop mode");
    await saved(a);
    const afterDone = (await stored(a, ids.board)).e18;
    check(afterDone.crop && near(afterDone.crop[2], panned.crop[2], 3) && near(afterDone.ar, panned.ar, 2) && (await a.js(`BOARD.undo.length`)) >= 1, "완료 commits the phone's crop", afterDone);
  }
  // Back cancels the crop mode (and keeps the board open).
  {
    await focus(a, "e20", 0.7);
    const u0 = await undoN(a);
    const p = await localAt(a, "e20", 0.5, 0.5);
    await io.tap(p[0], p[1]);
    check(J(await sel(a)) === J(["e20"]), "e20 is selected");
    await a.js(`document.querySelector('.mboard .bd-bar [data-act="more"]').click(); true`);
    check(await a.until(`!!document.querySelector("#row-menu")`, 4000), "its ⋯ menu opens");
    check(await menuRow(a, "그림 자르기") && await waitCropMode(a, true), "crop mode opens on e20");
    await a.until(`!document.querySelector(".scrim")`, 3000);
    const before = await shown(a, "e20");
    const h = await handleAt(a, ".bd-cropframe .bd-ch[data-ch='se']");
    const t = await picAt(a, "e20", 6000, 6000);
    await io.finger(h[0], h[1], t[0], t[1]);
    await wait(250);
    const live = await shown(a, "e20");
    check(!!live.crop && live.crop[2] < 10000 && live.crop[3] < 10000, "the handle changed the live crop", live.crop);
    await a.js(`history.back(); true`);
    check(await waitCropMode(a, false), "the back button ends the crop mode");
    await wait(250);
    check(await a.js(`!!BOARD`) && same(await shown(a, "e20"), before) && (await undoN(a)) === u0 && (await a.js(`BOARD.pending.size === 0 && BOARD.sent.size === 0`)),
      "back cancels (nothing committed, the board stays)", await shown(a, "e20"));
  }
  {
    // The bar has no new crop button (the menu has it).
    await a.js(`BOARD.sel.clear(); boardSelection(BOARD); true`);
    const barActs = await a.js(`[...document.querySelectorAll(".mboard .bd-bar [data-act]")].map((x) => x.dataset.act)`);
    check(!barActs.some((x) => /crop/i.test(x)), "the phone's bottom bar has no crop button", barActs);
  }
  await close(a);
  await a.s("Emulation.setTouchEmulationEnabled", { enabled: false });
  await a.s("Emulation.setDeviceMetricsOverride", { width: 1100, height: 800, deviceScaleFactor: 1, mobile: false });
  check(a.errors.length === 0, "no page errors (phone)", a.errors);

  // ================================================================ C. two sessions
  console.log("C: two sessions");
  await a.js(`openAddDevice()`);
  check(await a.until(`!!document.querySelector("#pair-code")`, 30000), "A shows a pairing code");
  const code = await a.js(`document.querySelector("#pair-code").textContent.replace(/-/g, "")`);
  const brB = await newBrowser();
  const b = await brB.tab();
  const iob = input(b);
  await b.s("Emulation.setDeviceMetricsOverride", { width: 1100, height: 800, deviceScaleFactor: 1, mobile: false });
  await b.go("/#j=" + code);
  await b.until(`!!document.querySelector("#lf")`, 20000);
  await b.js(`document.querySelector("#lb").click(); true`);
  check(await b.until(`!document.querySelector("#pw").hidden`, 60000), "B found A");
  await b.js(`document.querySelector("#pw").value = ${J(PW)}; document.querySelector("#lb").click(); true`);
  check(await b.until(`!!document.querySelector("#fab")`, 60000), "B joined");
  await b.js(`SAFE.archiveShown = true; localStorage.setItem("onlyHereSheetAt", String(Date.now()))`);
  await a.js(`localStorage.setItem("onlyHereSheetAt", String(Date.now())); true`);
  await a.js(`closeAll(); true`);
  const digest = (tab) => tab.js(`JSON.stringify([L.store.info().v, L.store.info().digest])`);
  const converged = async (ms = 60000) => { const end = Date.now() + ms; while (Date.now() < end) { if ((await digest(a)) === (await digest(b))) return true; await wait(200); } return false; };
  check(await converged(), "B has A's library");
  check(await open(a) && await b.js(`openBoard(${J(ids.board)}); true`) && await settled(b), "both have the board open");
  {
    await focus(a, "e17", 1);
    const p0 = await localAt(a, "e17", 0.1, 0.1), p1 = await localAt(a, "e17", 0.6, 0.9);
    await keyC(io, 0, true);
    await io.drag(p0[0], p0[1], p1[0], p1[1]);
    await keyC(io, 0, false);
    await saved(a);
    const fromA = (await stored(a, ids.board)).e17;
    check(fromA.crop && (await converged(90000)), "A's crop syncs to B", fromA.crop);
    check(await b.until(`(() => { const el = BOARD.byId.get("e17"); return !!el && !!(el.e.crop) && Math.abs(el.e.crop[2] - ${fromA.crop[2]}) <= 2; })()`, 30000),
      "B's open board shows the cropped picture", await b.js(`BOARD.byId.get("e17") && BOARD.byId.get("e17").e`));
    const bBox = await b.js(`(() => { const el = BOARD.byId.get("e17"); return { e: boardNorm(el.e), g: el.g }; })()`);
    check(same(bBox.e, fromA), "…with the same crop, ar and box", bBox.e);
  }
  check(a.errors.length === 0 && b.errors.length === 0, "no page errors (two sessions)", [a.errors, b.errors]);
  check((await a.js(`__csp`)).length === 0, "no CSP violations", await a.js(`__csp`));
} catch (e) {
  console.error(e);
  fails++;
} finally {
  for (const b of browsers) await b.close();
  await relay.stop().catch(() => {});
  srv.close();
  await rmrf(tmp);
}
console.log(fails ? `${fails} FAILED` : "all ok");
process.exit(fails ? 1 : 0);
