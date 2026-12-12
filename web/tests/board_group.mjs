// The mood board's align, arrange and group on screen, in
// real headless Edge with a real library (core.wasm takes the group elements). The pure functions: board_layout.mjs.
//
// A. mouse and keys: each key of §5.2 is one board_edit, one Ctrl+Z puts everything back; nothing selected; Ctrl+G, a
//    click then takes the whole group, a drag moves it, a group in a group, Ctrl+Shift+G, opened again
// B. a phone's width: a tap on a member, the bar's group / ungroup / "정렬·배치" sheet
// C. the desktop's screens (a fake `window.__TAURI__`): the right-click menu and its "정렬·배치…" menu
//  Screenshots: `--shots=<dir>`.
//
//   node web/tests/board_group.mjs [browser.exe] [--shots=dir]
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const SHOTS = (argv.find((a) => a.startsWith("--shots=")) || "").slice(8);
if (SHOTS) fs.mkdirSync(SHOTS, { recursive: true });
const J = JSON.stringify;
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 700))); if (!ok) fails++; return ok; };
const near = (x, y, e = 2) => Math.abs(x - y) <= e;

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-boardg-"));
const OUT = path.join(tmp, "dist");
const built = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${OUT}`], { encoding: "utf8" });
if (built.status !== 0) { console.error(built.stderr); process.exit(1); }

const DRAW = `window.__draw = async (label, hue, w, h) => {
  const cv = document.createElement("canvas"); cv.width = w; cv.height = h;
  const g = cv.getContext("2d"), gr = g.createLinearGradient(0, 0, w, h);
  gr.addColorStop(0, "hsl(" + hue + " 55% 32%)"); gr.addColorStop(1, "hsl(" + (hue + 50) + " 60% 62%)");
  g.fillStyle = gr; g.fillRect(0, 0, w, h);
  g.fillStyle = "hsl(" + (hue + 180) + " 70% 72%)"; g.beginPath(); g.arc(w * .72, h * .34, Math.min(w, h) * .18, 0, 7); g.fill();
  g.fillStyle = "#fff"; g.font = "bold " + Math.round(Math.min(w, h) / 5) + "px sans-serif"; g.fillText(label, w * .08, h * .84);
  return new Promise((r) => cv.toBlob(r, "image/jpeg", .85));
}; true`;

// Modifiers of the DevTools protocol.
const ALT = 1, CTRL = 2, SHIFT = 8;
function input(a) {
  const mouse = (type, x, y, extra = {}) => a.s("Input.dispatchMouseEvent", { type, x, y, button: "left", buttons: type === "mouseReleased" ? 0 : 1, clickCount: 1, ...extra });
  const touch = (type, points) => a.s("Input.dispatchTouchEvent", { type, touchPoints: points.map(([x, y], id) => ({ x, y, id })) });
  const key = async (k, code, vk, modifiers = 0) => {
    await a.s("Input.dispatchKeyEvent", { type: "rawKeyDown", key: k, code, windowsVirtualKeyCode: vk, modifiers });
    await a.s("Input.dispatchKeyEvent", { type: "keyUp", key: k, code, windowsVirtualKeyCode: vk, modifiers });
  };
  const arrow = (name, vk, mod) => key("Arrow" + name, "Arrow" + name, vk, mod);
  const letter = (c, mod) => key(c, "Key" + c.toUpperCase(), c.toUpperCase().charCodeAt(0), mod);
  return {
    async drag(x0, y0, x1, y1) {
      await mouse("mousePressed", x0, y0);
      for (let i = 1; i <= 8; i++) await mouse("mouseMoved", x0 + ((x1 - x0) * i) / 8, y0 + ((y1 - y0) * i) / 8);
      await mouse("mouseReleased", x1, y1);
    },
    async click(x, y, mod = 0, button = "left") { await mouse("mousePressed", x, y, { button, buttons: button === "right" ? 2 : 1, modifiers: mod }); await mouse("mouseReleased", x, y, { button, modifiers: mod }); },
    async tap(x, y) { await touch("touchStart", [[x, y]]); await touch("touchEnd", []); },
    all: () => letter("a", CTRL), esc: () => key("Escape", "Escape", 27), undo: () => letter("z", CTRL), redo: () => letter("z", CTRL | SHIFT),
    group: () => letter("g", CTRL), ungroup: () => letter("g", CTRL | SHIFT),
    left: () => arrow("Left", 37, CTRL), right: () => arrow("Right", 39, CTRL), top: () => arrow("Up", 38, CTRL), bottom: () => arrow("Down", 40, CTRL),
    stack: () => letter("s", CTRL | ALT), row: () => arrow("Up", 38, CTRL | ALT | SHIFT), column: () => arrow("Down", 40, CTRL | ALT | SHIFT),
    optimal: () => letter("p", CTRL), name: () => letter("n", CTRL | ALT), added: () => letter("a", CTRL | ALT), random: () => letter("r", CTRL | ALT),
  };
}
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
const boxOf = (a, eid) => a.js(`(() => { const n = document.querySelector('.mboard .bd-el[data-el="' + ${J(eid)} + '"]'); if (!n) return null; const r = n.getBoundingClientRect(); return { x: r.x, y: r.y, w: r.width, h: r.height, cx: r.x + r.width / 2, cy: r.y + r.height / 2 }; })()`);
const sel = (a) => a.js(`[...BOARD.sel].sort()`);
const stored = (a, id) => a.js(`(async () => { await boardWrites; return (await DS.boardGet(${J(id)})).elements; })()`);
/** The upright boxes (world px) of what the screen shows, by element id. */
const boxes = (a) => a.js(`Object.fromEntries(BOARD.els.map((el) => [el.id, el.g]))`);
const spy = (a) => a.js(`(() => { if (!window.__real) { window.__real = DS.boardEdit; DS.boardEdit = (id, put, del) => { __edits.push({ put: Object.keys(put || {}).sort(), del: [...(del || [])].sort() }); return __real(id, put, del); }; } window.__edits = []; return true; })()`);
const edits = (a) => a.js(`__edits`);
const saved = async (a) => { await wait(1500); await a.js(`boardWrites.then(() => true)`); await wait(300); };
const sorted = (o) => (o && typeof o === "object" && !Array.isArray(o) ? Object.fromEntries(Object.keys(o).sort().map((k) => [k, sorted(o[k])])) : o);
const same = (x, y) => J(sorted(x)) === J(sorted(y));
const union = (list) => ({ x0: Math.min(...list.map((g) => g.x0)), y0: Math.min(...list.map((g) => g.y0)), x1: Math.max(...list.map((g) => g.x1)), y1: Math.max(...list.map((g) => g.y1)) });
const apart = (list) => list.every((a, i) => list.every((b, j) => i >= j || a.x1 + 10 <= b.x0 + 0.2 || b.x1 + 10 <= a.x0 + 0.2 || a.y1 + 10 <= b.y0 + 0.2 || b.y1 + 10 <= a.y0 + 0.2));
const reading = (g) => Object.keys(g).sort((p, q) => Math.round(g[p].y0) - Math.round(g[q].y0) || g[p].x0 - g[q].x0);
/** Each box is at the edge `dir` of `u`, or a gap (10) from one that is in its way there. */
const pushed = (g, u, dir) => {
  const [k, far, c0, c1, sign] = { left: ["x0", "x1", "y0", "y1", 1], right: ["x1", "x0", "y0", "y1", -1], top: ["y0", "y1", "x0", "x1", 1], bottom: ["y1", "y0", "x0", "x1", -1] }[dir];
  return Object.values(g).every((q) => near(q[k], u[k], 0.2) || Object.values(g).some((o) => o !== q && o[c0] < q[c1] && q[c0] < o[c1] && near(q[k], o[far] + sign * 10, 0.2)));
};

const srv = await serveDist(OUT);
const browsers = [];
try {
  const br = await browser({ exe: EXE, profile: fs.mkdtempSync(path.join(tmp, "profile-")), base: srv.base });
  browsers.push(br);
  const a = await br.tab();
  const io = input(a), shot = shooter(a);
  await a.s("Emulation.setDeviceMetricsOverride", { width: 1100, height: 800, deviceScaleFactor: 1, mobile: false });
  await a.go("/");
  check(await a.until(`!!document.querySelector("#w-create")`), "first screen");
  await a.js(`document.querySelector("#w-create").click()`);
  await a.js(`document.querySelector("#lib-name").value = "배치"; document.querySelector("#pw").value = "board group password"; document.querySelector("#pw2").value = "board group password"; document.querySelector("#lb").click()`);
  check(await a.until(`!!document.querySelector("#fab")`, 60000), "library created");
  await a.js(DRAW);
  // Six pictures of several shapes, scattered, two lying on each other and one turned, and a note.
  const ids = await a.js(`(async () => {
    const out = { pics: [] }, shapes = [[1200, 900], [900, 1200], [1600, 900], [1000, 1000], [1200, 800], [800, 1100]];
    const names = ["pose 10", "pose 2", "pose 1", "pose 5", "pose 3", "pose 4"];
    for (let i = 0; i < 6; i++) {
      const blob = await __draw(names[i], i * 55, ...shapes[i]), file = new File([blob], names[i] + ".jpg", { type: "image/jpeg" });
      out.pics.push(await addLocalFile(file, {}, await makePreview(file)));
      await new Promise((r) => setTimeout(r, 5));
    }
    await refreshLib();
    out.board = await DS.boardNew("배치 연습", null, []);
    const at = [[0, 0, 3000], [3900, 700, 2400], [7400, -300, 3400], [600, 4200, 2600], [2000, 5200, 3000, 1500], [8200, 3900, 2200]];
    const put = {};
    at.forEach(([x, y, w, r], i) => { put["e" + i] = { t: "img", src: out.pics[i], x, y, w, z: "a" + i, ...(r ? { r } : {}) }; });
    put.note = { t: "txt", text: "손 모양", x: 5200, y: 4600, w: 2000, size: 320, bg: true, z: "a6" };
    await DS.boardEdit(out.board, put, []);
    await refreshLib();
    return out;
  })()`);
  check(ids && ids.board && ids.pics.length === 6, "six pictures and a board of them with a note", ids);
  const first = await stored(a, ids.board);
  const open = async () => { await a.js(`openBoard(${J(ids.board)}); true`); return settled(a); };
  const close = async () => { await a.js(`closeLayer(BOARD.root); true`); return a.until(`!BOARD`, 8000); };
  const all = ["e0", "e1", "e2", "e3", "e4", "e5", "note"];

  // ================================================================ A. mouse and keys
  console.log("A1: align and arrange by keys");
  check(await open(), "the board opens");
  const start = await boxes(a);
  const fit = async () => { await a.js(`boardFit(BOARD, null); true`); await settled(a); };
  await io.all();
  await shot("1-before");
  /** Ctrl+A, the key, one commit, `ok(boxes)`, then one Ctrl+Z puts everything back. */
  const command = async (how, ok, what, picture) => {
    await a.js(`BOARD.undo = []; BOARD.redo = []; true`);
    await io.all();
    await spy(a);
    await io[how]();
    const g = await boxes(a);
    check(ok(g), what, g);
    check(await a.js(`BOARD.undo.length`) === 1, `${how}: one undo step`);
    await saved(a);
    check((await edits(a)).length === 1, `${how}: one commit`, await edits(a));
    if (picture) { await fit(); await shot(picture); }
    await io.undo();
    await saved(a);
    check(same(await stored(a, ids.board), first), `${how}: one Ctrl+Z puts everything back`, await stored(a, ids.board));
    await fit();
  };
  const u = union(Object.values(start)), v = (g) => Object.values(g);
  const kept = (g, axis) => all.every((e) => near(g[e][axis], start[e][axis], 0.2));
  await command("left", (g) => apart(v(g)) && pushed(g, u, "left") && kept(g, "y0"), "Ctrl+←: pushed to the left, none on another, heights kept", "2-align-left");
  await command("right", (g) => apart(v(g)) && pushed(g, u, "right") && kept(g, "y0"), "Ctrl+→: pushed to the right");
  await command("top", (g) => apart(v(g)) && pushed(g, u, "top") && kept(g, "x0"), "Ctrl+↑: pushed to the top", "3-align-top");
  await command("bottom", (g) => apart(v(g)) && pushed(g, u, "bottom") && kept(g, "x0"), "Ctrl+↓: pushed to the bottom");
  await command("stack", (g) => v(g).every((q) => near(q.x0 + q.x1, g.e0.x0 + g.e0.x1, 0.3) && near(q.y0 + q.y1, g.e0.y0 + g.e0.y1, 0.3)) && near(g.e0.x0, start.e0.x0, 0.2), "Ctrl+Alt+S: a pile on the first one selected");
  await command("row", (g) => apart(v(g)) && v(g).every((q) => near(q.y0, u.y0, 0.2)), "Ctrl+Alt+Shift+↑: one row");
  await command("column", (g) => apart(v(g)) && v(g).every((q) => near(q.x0, u.x0, 0.2)), "Ctrl+Alt+Shift+↓: one column");
  await command("optimal", (g) => { const n = union(v(g)); return apart(v(g)) && near(n.x0 + n.x1, u.x0 + u.x1, 0.5) && (n.x1 - n.x0) * (n.y1 - n.y0) < (u.x1 - u.x0) * (u.y1 - u.y0); }, "Ctrl+P: packed about the same middle", "4-arrange-optimal");
  await command("name", (g) => apart(v(g)) && J(reading(g)) === J(["e2", "e1", "e4", "e5", "e3", "e0", "note"]), "Ctrl+Alt+N: pose 1, 2, 3, 4, 5, 10, then the note", "5-arrange-name");
  await command("added", (g) => apart(v(g)) && J(reading(g)) === J(["e0", "e1", "e2", "e3", "e4", "e5", "note"]), "Ctrl+Alt+A: as added to the library, then the note");
  await command("random", (g) => apart(v(g)), "Ctrl+Alt+R: packed in some order");
  check(await a.js(`BOARD.byId.get("e4").e.r === 1500`), "a turned picture stays turned");

  console.log("A2: nothing selected");
  await io.esc();
  await spy(a);
  await io.left(); await io.stack(); await io.row();
  await saved(a);
  check((await edits(a)).length === 0 && same(await stored(a, ids.board), first), "align without a selection does nothing", await edits(a));
  await io.optimal();
  await saved(a);
  check((await edits(a)).length === 1 && apart(v(await boxes(a))), "Ctrl+P without a selection arranges the whole board", await edits(a));
  await io.undo();
  await saved(a);
  await fit();
  const printed = await a.js(`(() => { const e = new KeyboardEvent("keydown", { key: "p", code: "KeyP", ctrlKey: true, bubbles: true, cancelable: true }); document.querySelector(".mboard .bd-stage").dispatchEvent(e); return e.defaultPrevented; })()`);
  check(printed === true, "the browser's own Ctrl+P (print) is held back", printed);
  await saved(a);
  await a.js(`boardUndo(BOARD); true`);
  await saved(a);

  console.log("A3: group");
  const clear = () => a.js(`boardSelect(BOARD, []); true`); // (Esc without a selection closes a browser's board)
  const click = async (eid, mod) => { const r = await boxOf(a, eid); await io.click(r.cx, r.cy, mod); };
  await clear();
  await click("e0");
  await io.group();
  check(await a.js(`![...BOARD.pending.values()].some((e) => e && e.t === "grp")`), "Ctrl+G of one is nothing");
  await click("e1", SHIFT);
  await spy(a);
  await io.group();
  await saved(a);
  let now = await stored(a, ids.board);
  const G = now.e0.g;
  check(!!G && now.e1.g === G && now[G] && now[G].t === "grp" && (await edits(a)).length === 1 && J((await edits(a))[0].put) === J(["e0", "e1", G].sort()), "Ctrl+G: a group element and `g` on both, one commit the core takes", [now.e0, now.e1, now[G], await edits(a)]);
  await clear();
  await click("e1");
  check(J(await sel(a)) === J(["e0", "e1"]), "a click on one takes the group", await sel(a));
  let before = await stored(a, ids.board);
  let r = await boxOf(a, "e0");
  await spy(a);
  await io.drag(r.cx, r.cy, r.cx + 50, r.cy + 30);
  await saved(a);
  now = await stored(a, ids.board);
  check(now.e0.x > (before.e0.x || 0) && now.e0.x - (before.e0.x || 0) === now.e1.x - before.e1.x && now.e0.y - (before.e0.y || 0) === now.e1.y - before.e1.y && (await edits(a)).length === 1, "a drag moves the group, one commit", [now.e0, now.e1]);
  await io.undo();
  await saved(a);
  await click("e0", SHIFT);
  check((await sel(a)).length === 0, "Shift+click takes the whole group out", await sel(a));
  r = await boxOf(a, "e1");
  await io.drag(r.cx, r.cy, r.cx + 40, r.cy);
  check(J(await sel(a)) === J(["e0", "e1"]), "a drag of an unselected member selects and moves the group", await sel(a));
  await io.undo();
  // Sweeping over one member takes the group.
  await clear();
  const e1 = await boxOf(a, "e1");
  await io.drag(e1.x + e1.w / 2, e1.y - 20, e1.cx + 4, e1.y + 10);
  check(J(await sel(a)) === J(["e0", "e1"]), "the sweep box over one member takes the group", await sel(a));
  await shot("6-group-selected");

  console.log("A4: a group in a group, ungroup, undo");
  await click("e2", SHIFT);
  await io.group();
  await saved(a);
  now = await stored(a, ids.board);
  const H = now.e2.g;
  check(!!H && H !== G && now[G].g === H && now.e0.g === G && now.e1.g === G, "grouped again: the first group is inside the new one", [now.e0, now[G], now.e2]);
  await clear();
  await click("e0");
  check(J(await sel(a)) === J(["e0", "e1", "e2"]), "a click takes the outer group", await sel(a));
  before = await stored(a, ids.board);
  const inner = await boxes(a);
  await spy(a);
  await io.left();
  const g = await boxes(a);
  check(near(g.e1.x0 - g.e0.x0, inner.e1.x0 - inner.e0.x0, 0.2) && near(g.e1.y0 - g.e0.y0, inner.e1.y0 - inner.e0.y0, 0.2) && !near(g.e2.x0 - g.e0.x0, inner.e2.x0 - inner.e0.x0, 1), "aligning the one selected group moves its parts; the group inside stays as it is", [inner, g]);
  await io.undo();
  await saved(a);
  await click("note", SHIFT);
  const whole = await boxes(a);
  await io.row();
  const w = await boxes(a);
  check(["e1", "e2"].every((e) => near(w[e].x0 - w.e0.x0, whole[e].x0 - whole.e0.x0, 0.2) && near(w[e].y0 - w.e0.y0, whole[e].y0 - whole.e0.y0, 0.2)), "…with something else selected the group moves as one", [whole, w]);
  await io.undo();
  await clear();
  await click("e0");
  await spy(a);
  await io.ungroup();
  await saved(a);
  now = await stored(a, ids.board);
  check(!now[H] && !now[G].g && !now.e2.g && now.e0.g === G && (await edits(a)).length === 1, "Ctrl+Shift+G takes the outer group apart; the inner one stays", [now.e0, now[G], now.e2, await edits(a)]);
  await io.undo();
  await saved(a);
  check(same(await stored(a, ids.board), before), "one Ctrl+Z puts the group back", await stored(a, ids.board));
  await io.redo();
  await clear();
  await click("e0");
  check(J(await sel(a)) === J(["e0", "e1"]), "after it a click takes the inner group", await sel(a));
  await saved(a);
  await close();
  await open();
  await click("e1");
  check(J(await sel(a)) === J(["e0", "e1"]), "opened again: still a group", await sel(a));
  await io.ungroup();
  await saved(a);
  now = await stored(a, ids.board);
  check(!now[G] && !now.e0.g && !now.e1.g && J(await sel(a)) === J(["e0", "e1"]), "Ctrl+Shift+G: no group left, both still selected", [now.e0, now.e1]);
  check(await a.js(`BOARD.els.length === 7`), "group elements are not drawn");
  // Undone while one member is selected: the group is selected whole.
  await clear();
  await click("e0");
  await io.undo();
  check(J(await sel(a)) === J(["e0", "e1"]), "the group back by undo is selected whole", await sel(a));
  await saved(a);
  // Removing a group's elements and bringing them back.
  await io.all();
  await a.js(`boardRemove(BOARD); boardUndo(BOARD); true`);
  await saved(a);
  check((await stored(a, ids.board)).e0.g === G, "removed and brought back: the same group");
  await close();
  check(a.errors.length === 0, "no page errors", a.errors);

  // ================================================================ B. a phone
  console.log("B: a phone's width");
  await a.s("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 1, mobile: false });
  await a.s("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  await open();
  const bar = () => a.js(`[...document.querySelectorAll(".mboard .bd-bar [data-act]")].map((x) => x.dataset.act)`);
  const press = (act) => a.js(`document.querySelector('.mboard .bd-bar [data-act="${act}"]').click(); true`);
  const wide = () => a.js(`(() => { const r = document.querySelector(".mboard .bd-bar").getBoundingClientRect(); return r.left >= 0 && r.right <= innerWidth && [...document.querySelectorAll(".mboard .bd-bar button")].every((b) => b.getBoundingClientRect().width >= 36); })()`);
  r = await boxOf(a, "e0");
  await io.tap(r.cx, r.cy);
  check(J(await sel(a)) === J(["e0", "e1"]) && J(await bar()) === J(["undo", "redo", "layout", "ungroup", "gray", "front", "back", "remove", "more", "clear"]), "a tap takes the group; the bar has 정렬·배치 and 그룹 풀기", [await sel(a), await bar()]);
  check(await wide(), "…all of it on a 390 px screen");
  await shot("7-phone-group");
  await press("ungroup");
  check(await a.js(`!BOARD.byId.get("e0").e.g`) && J(await bar()).includes('"group"'), "그룹 풀기, and the bar offers 그룹 again", await bar());
  await press("group");
  check(await a.js(`!!BOARD.byId.get("e0").e.g && BOARD.byId.get("e0").e.g === BOARD.byId.get("e1").e.g`), "그룹으로 묶기 from the bar");
  await a.js(`boardSelectAll(BOARD); true`);
  const rowsOf = () => a.js(`[...document.querySelectorAll("#row-menu .nav .lbl")].map((x) => x.textContent)`);
  await saved(a);
  await spy(a);
  await press("layout");
  check(await a.until(`!!document.querySelector("#row-menu")`, 4000), "정렬·배치 opens a sheet");
  await wait(300);
  const LAYOUT = ["왼쪽 정렬", "오른쪽 정렬", "위쪽 정렬", "아래쪽 정렬", "겹쳐 쌓기", "가로 한 줄", "세로 한 줄", "최적 배치", "이름순 배치", "추가순 배치", "무작위 배치"];
  check(J(await rowsOf()) === J(LAYOUT), "…the eleven commands", await rowsOf());
  await shot("8-phone-sheet");
  await a.js(`[...document.querySelectorAll("#row-menu .nav")].find((x) => x.textContent === "최적 배치").click(); true`);
  check(await a.until(`!document.querySelector("#row-menu")`, 4000), "the sheet closes");
  await saved(a);
  const phone = await boxes(a);
  const rest = union([phone.e2, phone.e3, phone.e4, phone.e5, phone.note]), grp = union([phone.e0, phone.e1]);
  check((await edits(a)).length === 1 && apart([grp, phone.e2, phone.e3, phone.e4, phone.e5, phone.note]) && (rest.y1 - rest.y0) > (rest.x1 - rest.x0), "arranged for the phone's tall screen, the group as one, one commit", [phone, await edits(a)]);
  await press("more");
  await a.until(`!!document.querySelector("#row-menu")`, 4000);
  await wait(300);
  const more = await rowsOf();
  check(["정렬·배치…", "그룹으로 묶기", "그룹 풀기"].every((x) => more.includes(x)), "⋯ has them too", more);
  await a.js(`[...document.querySelectorAll("#row-menu .nav")].find((x) => x.textContent === "정렬·배치…").click(); true`);
  check(await a.until(`[...document.querySelectorAll("#row-menu .nav .lbl")].some((x) => x.textContent === "왼쪽 정렬")`, 4000), "…and its own sheet from there");
  await a.js(`history.back(); true`);
  await a.until(`!document.querySelector("#row-menu")`, 4000);
  await close();
  await a.s("Emulation.setTouchEmulationEnabled", { enabled: false });
  check(a.errors.length === 0, "no page errors (phone)", a.errors);
  check((await a.js(`__csp`)).length === 0, "no CSP violations");

  // ================================================================ C. the desktop
  console.log("C: the desktop's screens");
  const base = (o) => ({ ext: "", mime: "", size: 0, width: 0, height: 0, tags: [], folders: [], annotation: "", url: "", star: 0, palette: [], added: 1763000000000, modified: 1763000000000, deleted: false, has_thumb: false, members: [], file: true, ...o });
  const PICS = Array.from({ length: 5 }, (_, i) => base({ id: "p" + i, name: "pose " + (i + 1), ext: "jpg", mime: "image/jpeg", size: 900000, width: i % 2 ? 1500 : 2400, height: i % 2 ? 2000 : 1800, has_thumb: true, added: 1763000000000 + i }));
  const elements = {};
  PICS.forEach((p, i) => { elements["e" + i] = { t: "img", src: p.id, x: [0, 3600, 6500, 900, 5200][i], y: [0, 600, -200, 3300, 3900][i], w: p.width > p.height ? 3000 : 2100, ar: Math.round((p.height / p.width) * 10000), z: "a" + i }; });
  const BOARDS = base({ id: "brd", name: "포즈 참고 보드", ext: "board", mime: "application/x-gleanash-board", added: 1763000100000, file: false, board: { n: 5, bbox: [0, -200, 8600, 6500], rev: "r1" } });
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
          case "board_get": return { id: env.id, v: 1, elements: __els, refs: Object.fromEntries(Object.entries(__els).filter(([, e]) => e.t === "img").map(([i, e]) => [i, e.src])), used: 5, board: ${J(BOARDS.board)} };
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
  const dio = input(d), dshot = shooter(d);
  await d.s("Emulation.setDeviceMetricsOverride", { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
  await d.s("Page.addScriptToEvaluateOnNewDocument", { source: TRANSPORT });
  await d.go("/");
  check(await d.until(`!!document.querySelector('#grid .card[data-id="brd"]')`, 20000), "the desktop grid");
  await d.js(DRAW);
  await d.js(`(async () => {
    const urls = {};
    for (let i = 0; i < 5; i++) { const it = __items[i]; urls[it.id] = URL.createObjectURL(await __draw(it.name, i * 61, Math.round(it.width / 3.75), Math.round(it.height / 3.75))); }
    DS.thumb = (it) => urls[it.id] || null;
    DS.original = async (it) => ({ url: urls[it.id], done() {} });
    return true;
  })()`);
  await d.js(`openBoard("brd"); true`);
  check(await settled(d), "the board");
  const edited = () => d.js(`__cmds.filter((c) => c === "board_edit").length`);
  const menu = () => d.js(`[...document.querySelectorAll(".d-menu .mi .lbl")].map((x) => x.textContent)`);
  const pick = (label) => d.js(`[...document.querySelectorAll(".d-menu .mi")].find((x) => x.querySelector(".lbl").textContent === ${J(label)}).click(); true`);
  const rightClick = async (eid) => { const r = await boxOf(d, eid); await dio.click(r.cx, r.cy, 0, "right"); return d.until(`!!document.querySelector(".d-menu")`, 4000); };
  await dio.all();
  check(await rightClick("e0"), "a right click on the selection");
  check(J(await menu()) === J(["아이템 열기", "복사 (5)", "여기에 맞추기", "흑백", "맨 앞으로", "맨 뒤로", "정렬·배치…", "그룹으로 묶기", "좌우로 뒤집기", "상하로 뒤집기", "보드에서 빼기 (5)", "실행 취소", "다시 실행", "모두 선택", "선택 해제", "전체 보기", "전체 흑백", "캔버스 잠금", "항상 위에", "클릭 통과", "보드 닫기"]), "…has 정렬·배치… and 그룹으로 묶기", await menu());
  await dshot("9-desktop-menu");
  await pick("정렬·배치…");
  check(J(await menu()) === J(LAYOUT), "정렬·배치… opens the eleven commands", await menu());
  check(J(await d.js(`[...document.querySelectorAll(".d-menu .mi .key")].map((x) => x.textContent)`)) === J(["Ctrl+←", "Ctrl+→", "Ctrl+↑", "Ctrl+↓", "Ctrl+Alt+S", "Ctrl+Alt+Shift+↑", "Ctrl+Alt+Shift+↓", "Ctrl+P", "Ctrl+Alt+N", "Ctrl+Alt+A", "Ctrl+Alt+R"]), "…with their keys");
  check(await d.js(`(() => { const r = document.querySelector(".d-menu").getBoundingClientRect(); return r.top >= 0 && r.bottom <= innerHeight; })()`), "…inside the window");
  await dshot("10-desktop-layout-menu");
  await pick("위쪽 정렬");
  const top = await boxes(d);
  check(apart(Object.values(top)) && Object.values(top).filter((q) => near(q.y0, -20, 0.2)).length >= 3, "위쪽 정렬 from the menu", top);
  await saved(d);
  check((await edited()) === 1, "one board_edit", await edited());
  await rightClick("e0");
  await pick("그룹으로 묶기");
  await saved(d);
  check((await edited()) === 2 && await d.js(`Object.values(__els).filter((e) => e.t === "grp").length === 1 && Object.values(__els).filter((e) => e.g).length === 5`), "그룹으로 묶기 from the menu");
  await dio.esc();
  check(await rightClick("e3") && (await sel(d)).length === 5 && (await menu()).includes("그룹 풀기") && !(await menu()).includes("그룹으로 묶기"), "a right click on a member takes the group; its menu has 그룹 풀기", await menu());
  await pick("그룹 풀기");
  await saved(d);
  check(await d.js(`Object.values(__els).every((e) => e.t !== "grp" && !e.g)`), "그룹 풀기 from the menu");
  check(d.errors.length === 0, "no page errors (desktop)", d.errors);
} catch (e) {
  console.error(e);
  fails++;
} finally {
  for (const b of browsers) await b.close().catch(() => {});
  srv.close();
  await rmrf(tmp);
}
console.log(fails ? `FAILED: ${fails}` : "all ok");
process.exit(fails ? 1 : 0);
