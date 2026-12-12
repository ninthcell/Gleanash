// Putting pictures on mood boards, in real headless Edge.
// A-D: the web app as deployed (core.wasm in the page, a real library); E: the desktop's screens.
//
// A. the grid: "＋" → 새 보드 (empty), a selection → 새 보드로 and → 보드에 추가… (below what is there)
// B. the board's library drawer with a mouse: search, a click, a drag to a spot, undo, Esc
// C. from outside: a dropped file, a pasted picture, a picked file, a pasted address (into the board's folder)
// D. a locked folder and the 500 limit: what is refused and what is said
// P. a phone's width: the bar's ＋, a tap, a finger drag out of the drawer, back closes the drawer first
// E. the desktop (a fake `window.__TAURI__`): the menus, the shell's drop, Ctrl+V, the "＋" button
//  Screenshots: `--shots=<dir>`.
//
//   node web/tests/board_add.mjs [browser.exe] [--shots=dir]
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
const PW = "board add password";
const J = JSON.stringify;
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 900))); if (!ok) fails++; return ok; };
const near = (x, y, e = 2) => Math.abs(x - y) <= e;

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-boarda-"));
const OUT = path.join(tmp, "dist");
const built = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${OUT}`], { encoding: "utf8" });
if (built.status !== 0) { console.error(built.stderr); process.exit(1); }

const DRAW = `window.__draw = async (label, hue, w, h) => {
  const cv = document.createElement("canvas"); cv.width = w; cv.height = h;
  const g = cv.getContext("2d"), gr = g.createLinearGradient(0, 0, w, h);
  gr.addColorStop(0, "hsl(" + hue + " 55% 32%)"); gr.addColorStop(1, "hsl(" + (hue + 50) + " 60% 62%)");
  g.fillStyle = gr; g.fillRect(0, 0, w, h);
  g.fillStyle = "hsl(" + (hue + 180) + " 70% 72%)"; g.beginPath(); g.arc(w * .72, h * .34, Math.min(w, h) * .18, 0, 7); g.fill();
  g.fillStyle = "#fff"; g.font = "bold " + Math.round(h / 5) + "px sans-serif"; g.fillText(label, w * .08, h * .84);
  return new Promise((r) => cv.toBlob(r, "image/jpeg", .85));
}; window.__file = async (name, hue, w = 800, h = 600) => new File([await __draw(name, hue, w, h)], name + ".jpg", { type: "image/jpeg" }); true`;

function input(a) {
  const mouse = (type, x, y, extra = {}) => a.s("Input.dispatchMouseEvent", { type, x, y, button: "left", buttons: type === "mouseReleased" ? 0 : 1, clickCount: 1, ...extra });
  const touch = (type, points) => a.s("Input.dispatchTouchEvent", { type, touchPoints: points.map(([x, y], id) => ({ x, y, id })) });
  return {
    async click(x, y, button = "left") { await mouse("mousePressed", x, y, { button, buttons: button === "right" ? 2 : 1 }); await mouse("mouseReleased", x, y, { button }); },
    async drag(x0, y0, x1, y1) {
      await mouse("mousePressed", x0, y0);
      for (let i = 1; i <= 8; i++) await mouse("mouseMoved", x0 + ((x1 - x0) * i) / 8, y0 + ((y1 - y0) * i) / 8);
      await mouse("mouseReleased", x1, y1);
    },
    async tap(x, y) { await touch("touchStart", [[x, y]]); await touch("touchEnd", []); },
    async finger(x0, y0, x1, y1) {
      await touch("touchStart", [[x0, y0]]);
      for (let i = 1; i <= 10; i++) { await touch("touchMove", [[x0 + ((x1 - x0) * i) / 10, y0 + ((y1 - y0) * i) / 10]]); await wait(16); }
      await touch("touchEnd", []);
    },
    async key(key, code, vk, modifiers = 0, text) {
      await a.s("Input.dispatchKeyEvent", { type: text ? "keyDown" : "rawKeyDown", key, code, windowsVirtualKeyCode: vk, modifiers, text });
      await a.s("Input.dispatchKeyEvent", { type: "keyUp", key, code, windowsVirtualKeyCode: vk, modifiers });
    },
  };
}
const CTRL = 2;
const shooter = (a) => async (name) => {
  if (!SHOTS) return;
  await a.js(`(() => { const t = document.querySelector("#toast"); if (t) t.classList.remove("show"); return true; })()`);
  await wait(500);
  const r = await a.s("Page.captureScreenshot", { format: "png" });
  fs.writeFileSync(path.join(SHOTS, name + ".png"), Buffer.from(r.result.data, "base64"));
};
const settled = async (a, ms = 20000) => {
  await wait(300);
  return a.until(`!!BOARD && BOARD.root.dataset.state === "ready" && !BOARD.anim && !BOARD.stage.classList.contains("moving")
    && [...document.querySelectorAll(".mboard .bd-prev")].every((i) => i.getAttribute("src") && i.complete)`, ms);
};
/** What the library holds of the board, once what is pending is written. */
const content = (a, id) => a.js(`(async () => { await new Promise((r) => setTimeout(r, 1400)); await boardWrites; return await DS.boardGet(${J(id)}); })()`);
const rect = (a, sel) => a.js(`(() => { const n = document.querySelector(${J(sel)}); if (!n) return null; const r = n.getBoundingClientRect(); return { x: r.x, y: r.y, w: r.width, h: r.height, cx: r.x + r.width / 2, cy: r.y + r.height / 2, r: r.right, b: r.bottom }; })()`);
const cellSel = (id) => `.mboard .bd-item[data-id="${id}"]`;
const cells = (a) => a.js(`[...document.querySelectorAll(".mboard .bd-item")].map((x) => x.dataset.id)`);
/** The element's centre on screen. */
const elAt = (a, eid) => rect(a, `.mboard .bd-el[data-el="${eid}"]`);
const toastText = (a) => a.js(`(document.querySelector("#toast.show") || {}).textContent || ""`);
const clearToast = (a) => a.js(`(() => { const t = document.querySelector("#toast"); if (t) { t.classList.remove("show"); t.textContent = ""; } return true; })()`);
const said = async (a, part, ms = 8000) => a.until(`((document.querySelector("#toast") || {}).textContent || "").includes(${J(part)})`, ms);
const closeBoard = async (a) => { await a.js(`BOARD && closeLayer(BOARD.root); true`); return a.until(`!BOARD`, 8000); };
const libCount = (a) => a.js(`S.lib.items.filter((i) => !i.deleted && !i.board).length`);
const answer = async (a, name) => {
  if (!(await a.until(`!!document.querySelector("#text-dialog.open #dlg-in")`, 8000))) return false;
  await wait(150);
  await a.js(`(() => { const i = document.querySelector("#dlg-in"); i.value = ${J(name)}; document.querySelector("#dlg-form").requestSubmit(); return true; })()`);
  return true;
};
const sheetRows = (a, sel) => a.js(`[...document.querySelectorAll(${J(sel + " .nav .lbl")})].map((x) => x.firstChild.textContent)`);
const pressRow = (a, sel, label) => a.js(`(() => { const b = [...document.querySelectorAll(${J(sel + " .nav")})].find((x) => x.querySelector(".lbl").firstChild.textContent === ${J(label)}); if (!b) return false; b.click(); return true; })()`);
/** The grid's selection mode with these entries, then the bar's 보드 button. */
const pickInGrid = async (a, ids) => {
  await a.js(`(() => { beginSelecting(); ${J(ids)}.forEach((id) => S.sel.add(id)); refresh(); return true; })()`);
  if (!(await a.until(`!!document.querySelector("#b-board")`, 4000))) return false;
  await a.js(`document.querySelector("#b-board").click(); true`);
  return a.until(`!!document.querySelector("#row-menu.open")`, 4000);
};

const srv = await serveDist(OUT);
const browsers = [];
const newBrowser = async () => { const b = await browser({ exe: EXE, profile: fs.mkdtempSync(path.join(tmp, "profile-")), base: srv.base }); browsers.push(b); return b; };

try {
  const br = await newBrowser();
  const a = await br.tab();
  const io = input(a), shot = shooter(a);
  const view = (w, h) => a.s("Emulation.setDeviceMetricsOverride", { width: w, height: h, deviceScaleFactor: 1, mobile: false });
  await view(1100, 800);
  await a.go("/");
  check(await a.until(`!!document.querySelector("#w-create")`), "first screen");
  await a.js(`document.querySelector("#w-create").click()`);
  await a.js(`document.querySelector("#lib-name").value = "넣기"; document.querySelector("#pw").value = ${J(PW)}; document.querySelector("#pw2").value = ${J(PW)}; document.querySelector("#lb").click()`);
  check(await a.until(`!!document.querySelector("#fab")`, 60000), "library created");
  await a.js(DRAW);
  const pics = await a.js(`(async () => {
    const out = [];
    for (let i = 0; i < 8; i++) { const f = await __file("pose " + i, i * 41, i % 3 === 2 ? 600 : 800, i % 3 === 2 ? 800 : 600); out.push(await addLocalFile(f, {}, await makePreview(f))); }
    await refreshLib();
    return out;
  })()`);
  check(pics && pics.length === 8, "eight pictures", pics);

  // ================================================================ A. from the grid
  console.log("A: new board, 새 보드로, 보드에 추가…");
  await a.js(`document.querySelector("#fab").click(); true`);
  check(await a.until(`!!document.querySelector("#a-board")`, 4000), "＋ has 새 보드");
  await shot("phone-add-sheet-wide");
  await a.js(`document.querySelector("#a-board").click(); true`);
  check(await answer(a, "빈 보드"), "it asks the name");
  check(await settled(a), "…and opens the new board");
  const emptyId = await a.js(`BOARD.id`);
  check(await a.js(`BOARD.els.length === 0 && !document.querySelector(".mboard .bd-empty").hidden && document.querySelector(".mboard .bd-empty small").textContent.includes("＋") && document.querySelector(".mboard .bd-name").textContent === "빈 보드"`), "an empty board that says how to fill it");
  await shot("new-board-empty");
  await closeBoard(a);

  check(await pickInGrid(a, pics.slice(0, 3)), "a selection of three: the bar's 보드");
  check(J(await sheetRows(a, "#row-menu")) === J(["새 보드로", "보드에 추가…"]), "…새 보드로, 보드에 추가…", await sheetRows(a, "#row-menu"));
  await shot("grid-selection-menu");
  await pressRow(a, "#row-menu", "새 보드로");
  check(await answer(a, "포즈"), "새 보드로 asks the name");
  check(await settled(a), "…and opens it");
  const poseId = await a.js(`BOARD.id`);
  let c = await content(a, poseId);
  check(c.used === 3 && J(Object.values(c.refs).sort()) === J(pics.slice(0, 3).sort()), "the three are on it", c);
  check(await a.js(`!S.selecting && BOARD.els.length === 3`), "the selection mode is over");
  const arranged = await a.js(`(() => {
    const boxes = BOARD.els.map((el) => el.g);
    const again = boardArrange(boxes, "optimal", { aspect: innerWidth / innerHeight });
    return { still: again.every(([x, y]) => Math.abs(x) < 1 && Math.abs(y) < 1), apart: boxes.every((p, i) => boxes.every((q, j) => i === j || p.x1 <= q.x0 || q.x1 <= p.x0 || p.y1 <= q.y0 || q.y1 <= p.y0)), again };
  })()`);
  check(arranged.still && arranged.apart, "…laid out as 최적 배치 for this window, none over another", arranged);
  await shot("new-board-from-selection");
  await closeBoard(a);
  check(await a.until(`!S.selecting && !!document.querySelector('#grid .card[data-id="${poseId}"]')`, 8000), "back at the grid, the board is a card");

  const before = c;
  check(await pickInGrid(a, pics.slice(3, 5)), "two more selected");
  await pressRow(a, "#row-menu", "보드에 추가…");
  check(await a.until(`!!document.querySelector("#board-picker.open")`, 8000), "보드에 추가… lists the boards");
  const rows = await sheetRows(a, "#board-picker");
  check(rows[0] === "새 보드" && rows.includes("포즈") && rows.includes("빈 보드") && rows.length === 3, "a new board and the two there are", rows);
  await a.until(`!!document.querySelector('#board-picker [data-bthumb="${poseId}"] img')`, 15000);
  await shot("board-picker");
  await pressRow(a, "#board-picker", "포즈");
  check(await said(a, "'포즈' 보드에 2개를 넣었습니다"), "…and says so", await toastText(a));
  c = await content(a, poseId);
  const old = Object.keys(before.elements);
  const fresh = Object.keys(c.elements).filter((k) => !old.includes(k)).map((k) => c.elements[k]);
  const bottom = before.board.bbox[1] + before.board.bbox[3];
  check(fresh.length === 2 && fresh.every((e) => (e.y || 0) >= bottom) && fresh.every((e) => Object.values(before.elements).every((o) => e.z > o.z)), "two more elements below and above in the layers", [fresh, bottom]);
  check(J(fresh.map((e) => e.src).sort()) === J(pics.slice(3, 5).sort()), "…of the selected pictures");
  check(await a.js(`!S.selecting && !BOARD`), "the grid again, nothing selected");
  await a.js(`document.querySelector("#toast .tact").click(); true`);
  check(await settled(a) && (await a.js(`BOARD.id`)) === poseId, "열기 in the toast opens that board");
  await closeBoard(a);
  await clearToast(a);
  check(!(await pickInGrid(a, [emptyId])) && await said(a, "보드는 보드에 넣을 수 없습니다"), "only a board selected: says a board goes on no board", await toastText(a));
  await a.js(`setSelecting(false); true`);
  await wait(500);

  // ================================================================ B. the drawer
  console.log("B: the library drawer");
  await a.js(`openBoard(${J(emptyId)}); true`);
  await settled(a);
  const bar = () => a.js(`[...document.querySelectorAll(".mboard .bd-bar [data-act]")].map((x) => x.dataset.act)`);
  check(J(await bar()) === J(["add", "text", "undo", "redo", "more"]), "the bar has ＋", await bar());
  await a.js(`document.querySelector('.mboard .bd-bar [data-act="add"]').click(); true`);
  check(await a.until(`document.querySelectorAll(".mboard .bd-item img[src]").length === 8`, 15000), "the drawer shows the eight pictures", await cells(a));
  check(!(await cells(a)).includes(poseId), "…and no boards");
  check(await a.js(`!BOARD.root.inert && layers.length === 2 && !!BOARD.drawer`), "the board stays usable beside it");
  await a.js(`(() => { const q = document.querySelector(".mboard .bd-dq input"); q.focus(); q.value = "pose 6"; q.dispatchEvent(new Event("input")); return true; })()`);
  check(await a.until(`document.querySelectorAll(".mboard .bd-item").length === 1`, 4000), "search narrows it", await cells(a));
  await io.key(" ", "Space", 32, 0, " ");
  await io.key("Backspace", "Backspace", 8);
  await io.key("t", "KeyT", 84, 0, "t"); // (the board's key for a new text)
  check(await a.js(`!!BOARD && !!BOARD.drawer && BOARD.undo.length === 0 && !BOARD.edit && BOARD.els.length === 0`), "keys typed there are not the board's");
  await io.key("Escape", "Escape", 27);
  check(await a.until(`document.querySelectorAll(".mboard .bd-item").length === 8`, 4000), "Esc in the field clears the search first");
  await a.js(`document.activeElement.blur(); true`);
  await a.js(`window.__edits = 0; window.__real = DS.boardEdit; DS.boardEdit = (...x) => { __edits++; return __real(...x); }; true`);
  let cell = await rect(a, cellSel(pics[0]));
  await io.click(cell.cx, cell.cy);
  check(await a.until(`BOARD.els.length === 1 && BOARD.sel.size === 1`, 8000), "a click puts it on the board, selected");
  const drawer = await rect(a, ".mboard .bd-drawer");
  let first = await a.js(`BOARD.els[0].id`);
  await settled(a);
  let at = await elAt(a, first);
  check(near(at.cx, drawer.x / 2, 6) && near(at.cy, 400, 6), "…in the middle of what is seen beside the drawer", [at.cx, at.cy, drawer.x]);
  await io.click(cell.cx, cell.cy);
  check(await a.until(`BOARD.els.length === 2`, 8000), "again: a second one");
  check(await a.js(`BOARD.els[0].e.x !== BOARD.els[1].e.x`), "…a step aside, not exactly over it");
  cell = await rect(a, cellSel(pics[2]));
  await io.drag(cell.cx, cell.cy, 180, 620);
  check(await a.until(`BOARD.els.length === 3`, 8000), "a drag from the drawer puts it on the board");
  await settled(a);
  const dragged = await a.js(`BOARD.els[BOARD.els.length - 1].id`);
  at = await elAt(a, dragged);
  check(near(at.cx, 180, 3) && near(at.cy, 620, 3), "…where it was let go", [at.cx, at.cy]);
  check(await a.js(`!document.querySelector(".mboard .bd-ghost")`), "the dragged picture is gone");
  await io.drag(cell.cx, cell.cy, cell.cx + 40, cell.cy + 60);
  await wait(400);
  check((await a.js(`BOARD.els.length`)) === 3, "a drag let go over the drawer puts nothing", await a.js(`BOARD.els.length`));
  await shot("desktop-web-drawer");
  c = await content(a, emptyId);
  check(c.used === 3 && c.elements[dragged].src === pics[2] && c.elements[dragged].ar === 13333, "three stored, with the item's own shape", c.elements);
  await io.key("z", "KeyZ", 90, CTRL);
  c = await content(a, emptyId);
  check(Object.keys(c.elements).length === 2 && !c.elements[dragged], "Ctrl+Z takes the last one off", Object.keys(c.elements));
  await io.key("Z", "KeyZ", 90, CTRL | 8);
  c = await content(a, emptyId);
  check(!!c.elements[dragged], "Ctrl+Shift+Z puts it back");
  await a.js(`DS.boardEdit = __real; true`);
  await io.key("Escape", "Escape", 27);
  check(await a.until(`!document.querySelector(".mboard .bd-drawer") && !!BOARD && layers.length === 1`, 8000), "Esc closes the drawer and keeps the board");
  // A locked canvas takes nothing new.
  await a.js(`boardDrawer(BOARD); true`);
  await a.until(`!!BOARD.drawer`, 4000);
  await a.js(`boardLock(BOARD, true); true`);
  check(await a.until(`!document.querySelector(".mboard .bd-drawer")`, 4000), "locking the canvas closes the drawer");
  const lockedAt = [await a.js(`BOARD.els.length`), await libCount(a)];
  await clearToast(a);
  await a.js(`(async () => { boardDrawer(BOARD); await boardAdd(BOARD, [DS.get(${J(pics[0])})], null); await boardAddSnapshot(BOARD, { files: [await __file("locked", 9)] }, null); return true; })()`);
  check(await said(a, "캔버스를 잠근 동안에는 넣을 수 없습니다") && J([await a.js(`BOARD.els.length`), await libCount(a)]) === J(lockedAt) && await a.js(`!BOARD.drawer`), "…and nothing goes on it, nor into the library", [await toastText(a), lockedAt, await libCount(a)]);
  await a.js(`boardLock(BOARD, false); true`);

  // ================================================================ C. from outside
  console.log("C: dropped, pasted, picked");
  let n = await libCount(a);
  await a.js(`(async () => {
    const dt = new DataTransfer(); dt.items.add(await __file("dropped", 200));
    const stage = document.querySelector(".mboard .bd-stage");
    const o = { bubbles: true, cancelable: true, dataTransfer: dt, clientX: 900, clientY: 640 };
    stage.dispatchEvent(new DragEvent("dragenter", o));
    window.__hint = !document.querySelector(".mboard .bd-drophint").hidden;
    stage.dispatchEvent(new DragEvent("dragover", o));
    stage.dispatchEvent(new DragEvent("drop", o));
    return true;
  })()`);
  check(await a.js(`__hint && document.querySelector(".mboard .bd-drophint").hidden`), "a file over the board: a hint, gone with the drop");
  check(await a.until(`BOARD.els.length === 4`, 20000) && (await libCount(a)) === n + 1, "a dropped file is added to the library and put on the board", await libCount(a));
  await settled(a);
  let last = await a.js(`BOARD.els[BOARD.els.length - 1]`);
  at = await elAt(a, last.id);
  check(near(at.cx, 900, 3) && near(at.cy, 640, 3) && last.item.name === "dropped", "…where it was dropped", [at.cx, at.cy, last.item.name]);
  check(await a.js(`!document.querySelector(".sheet") && layers.length === 1`), "no library sheet comes up");
  await a.js(`(async () => {
    const dt = new DataTransfer(); dt.items.add(await __file("pasted", 120));
    document.querySelector(".mboard .bd-stage").dispatchEvent(new ClipboardEvent("paste", { bubbles: true, cancelable: true, clipboardData: dt }));
    return true;
  })()`);
  check(await a.until(`BOARD.els.length === 5`, 20000) && (await libCount(a)) === n + 2, "a pasted picture too");
  await a.js(`document.querySelector('.mboard .bd-bar') && boardSelect(BOARD, []); document.querySelector('.mboard .bd-bar [data-act="add"]').click(); true`);
  await a.until(`!!document.querySelector('.mboard .bd-drawer input[type="file"]')`, 8000);
  check(await a.js(`document.querySelector('.mboard .bd-drawer [data-d="files"]').getAttribute("aria-label") === "사진·동영상 선택…"`), "the drawer has the photo picker");
  await a.js(`(async () => {
    const dt = new DataTransfer(); dt.items.add(await __file("picked one", 20)); dt.items.add(await __file("picked two", 40));
    const i = document.querySelector('.mboard .bd-drawer input[type="file"]'); i.files = dt.files; i.dispatchEvent(new Event("change"));
    return true;
  })()`);
  check(await a.until(`BOARD.els.length === 7`, 20000) && (await libCount(a)) === n + 4, "two picked files: added and put on", await a.js(`BOARD.els.length`));
  check(await a.until(`document.querySelectorAll(".mboard .bd-item").length === 12`, 8000), "…and the drawer lists them");
  await a.js(`closeLayer(BOARD.drawer.el); true`);
  await a.until(`!BOARD.drawer`, 4000);
  await a.js(`(() => {
    const dt = new DataTransfer(); dt.setData("text/plain", "https://example.org/ref/hands");
    document.querySelector(".mboard .bd-stage").dispatchEvent(new ClipboardEvent("paste", { bubbles: true, cancelable: true, clipboardData: dt }));
    return true;
  })()`);
  check(await a.until(`BOARD.els.length === 8`, 20000) && await said(a, "주소만 저장했습니다"), "a pasted address: an address-only item on the board", await toastText(a));
  c = await content(a, emptyId);
  check(c.used === 8 && Object.keys(c.refs).length === 8, "all stored", [c.used, Object.keys(c.refs).length]);
  await closeBoard(a);

  // ================================================================ D. a locked folder, the limit
  console.log("D: a locked folder");
  const lock = await a.js(`(async () => {
    const f = await createFolder("비공개", null);
    const fid = (f && f.id) || S.lib.folders.find((x) => x.name === "비공개").id;
    await DS.lockFolder(fid, "lock pw");
    await DS.edit([${J(pics[7])}], { add_folders: [fid] });
    await refreshLib();
    return { fid, secret: DS.follow(${J(pics[7])}) };
  })()`);
  check(lock && lock.fid, "a locked folder (open) with one picture", lock);
  await clearToast(a);
  await a.js(`boardCreate(${J([lock.secret, pics[0]])}); true`);
  check(await said(a, "잠긴 폴더의 그림은 그 폴더 안의 보드에만 넣을 수 있습니다"), "새 보드로 outside the folder is refused, with where to do it", await toastText(a));
  check(await a.js(`!document.querySelector("#text-dialog") && !BOARD`), "…before asking a name");
  await a.js(`setView("folder:${lock.fid}"); true`);
  await wait(500);
  await a.js(`boardCreate(${J([lock.secret])}); true`);
  check(await answer(a, "비밀 보드") && await settled(a), "in the folder's view it is made");
  const secretId = await a.js(`BOARD.id`);
  check(await a.js(`DS.get(BOARD.id).folders.includes(${J(lock.fid)}) && BOARD.els.length === 1 && !!BOARD.els[0].item`), "…inside the folder, with the picture");
  // A file from outside goes into the board's folder.
  await a.js(`(async () => { await boardAddSnapshot(BOARD, { files: [await __file("inside", 300)] }, null); return true; })()`);
  check(await a.until(`BOARD.els.length === 2`, 20000), "a file added on it");
  check(await a.js(`(() => { const it = S.lib.items.find((x) => x.name === "inside"); return !!it && it.folders.length === 1 && it.folders[0] === ${J(lock.fid)} && !!it.vault; })()`), "…is an item inside the locked folder, sealed with its key");
  await closeBoard(a);
  await a.js(`setView("all"); true`);
  await wait(400);
  await a.js(`openBoardPicker(${J([lock.secret])}); true`);
  check(await a.until(`!!document.querySelector("#board-picker.open")`, 8000), "the picker for the locked picture");
  const may = await a.js(`Object.fromEntries([...document.querySelectorAll("#board-picker [data-b]")].map((x) => [x.querySelector(".lbl").firstChild.textContent, !x.classList.contains("no")]))`);
  check(may["비밀 보드"] === true && may["포즈"] === false && may["빈 보드"] === false, "only the board in the folder takes it", may);
  await shot("board-picker-locked");
  await clearToast(a);
  await pressRow(a, "#board-picker", "포즈");
  check(await said(a, "잠긴 폴더의 그림은") && await a.js(`!!document.querySelector("#board-picker.open")`), "another says why and stays", await toastText(a));
  await a.js(`closeAll(); true`);
  await wait(400);
  await a.js(`openBoard(${J(poseId)}); true`);
  await settled(a);
  await a.js(`boardDrawer(BOARD); true`);
  check(await a.until(`!!document.querySelector('${cellSel(lock.secret)}.no')`, 8000), "in the drawer of a board outside, the locked picture is marked");
  const had = await a.js(`BOARD.els.length`);
  await clearToast(a);
  await a.js(`document.querySelector('${cellSel(lock.secret)}').click(); true`);
  check(await said(a, "잠긴 폴더의 그림은") && (await a.js(`BOARD.els.length`)) === had, "…and a click says why and puts nothing", await toastText(a));
  await closeBoard(a);
  check(await a.js(`!document.querySelector(".bd-drawer") && layers.length === 0`), "closing the board closes its drawer");

  console.log("D: the limit");
  const fill = (id, n) => a.js(`(async () => {
    const put = {};
    for (let i = 0; i < ${n}; i++) put["f" + i] = { t: "img", src: ${J(pics[0])}, x: (i % 25) * 3100, y: Math.floor(i / 25) * 2350, w: 3000, z: "a0" };
    await DS.boardEdit(${J(id)}, put, []);
    return (await DS.boardGet(${J(id)})).used;
  })()`);
  const bigId = await a.js(`DS.boardNew("큰 보드", null, [])`);
  check((await fill(bigId, 499)) === 499, "a board of 499");
  n = await libCount(a);
  await a.js(`openBoard(${J(bigId)}); true`);
  await settled(a, 40000);
  await clearToast(a);
  await a.js(`(async () => { await boardAddSnapshot(BOARD, { files: [await __file("over a", 1), await __file("over b", 2)] }, null); return true; })()`);
  check(await said(a, "보드에 넣을 수 있는 수를 넘었습니다(500)") && (await libCount(a)) === n && (await a.js(`BOARD.els.length`)) === 499, "two files on 499: refused, and nothing added to the library", [await toastText(a), await libCount(a), n]);
  await a.js(`boardAdd(BOARD, [DS.get(${J(pics[1])})], null)`);
  check((await a.js(`BOARD.els.length`)) === 500, "the 500th goes on");
  await clearToast(a);
  await a.js(`boardAdd(BOARD, [DS.get(${J(pics[1])})], null)`);
  check(await said(a, "보드에 넣을 수 있는 수를 넘었습니다(500)") && (await a.js(`BOARD.els.length`)) === 500, "the 501st is refused", await toastText(a));
  await a.js(`boardSelect(BOARD, ["f0", "f1"]); boardRemove(BOARD); boardCommit(BOARD); true`);
  await content(a, bigId);
  await clearToast(a);
  await a.js(`boardAdd(BOARD, [DS.get(${J(pics[1])})], null)`);
  check(await said(a, "뺀 것도 수에 들어가"), "after removing two: says that removed ones still count", await toastText(a));
  await closeBoard(a);
  await clearToast(a);
  await a.js(`openBoardPicker(${J([pics[1]])}); true`);
  await a.until(`!!document.querySelector("#board-picker.open")`, 8000);
  await pressRow(a, "#board-picker", "큰 보드");
  check(await said(a, "(500)"), "보드에 추가… says it too", await toastText(a));
  await clearToast(a);
  await a.js(`boardCreate(Array(501).fill(${J(pics[0])})); true`);
  check(await said(a, "(500)") && await a.js(`!document.querySelector("#text-dialog")`), "and 새 보드로 with 501", await toastText(a));
  check(a.errors.length === 0, "no page errors", a.errors);

  // ================================================================ P. a phone
  console.log("P: a phone's width");
  await view(390, 844);
  await a.s("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  await a.js(`(async () => { for (let i = 0; i < 12; i++) { const f = await __file("extra " + i, i * 29); await addLocalFile(f, {}, await makePreview(f)); } await refreshLib(); return true; })()`);
  await a.js(`document.querySelector("#fab").click(); true`);
  await a.until(`!!document.querySelector("#a-board")`, 4000);
  await shot("phone-1-add-sheet");
  await a.js(`closeAll(); true`);
  await wait(500);
  check(await pickInGrid(a, pics.slice(0, 2)), "the selection bar's 보드");
  const fits = await a.js(`(() => { const bs = [...document.querySelectorAll(".selbar .tab")]; const r = document.querySelector(".selbar").getBoundingClientRect(); return { n: bs.length, in: r.left >= 0 && r.right <= innerWidth, w: Math.min(...bs.map((b) => b.getBoundingClientRect().width)) }; })()`);
  check(fits.n === 6 && fits.in && fits.w >= 44, "six actions fit a 390 px screen", fits);
  await shot("phone-2-selection-menu");
  await a.js(`closeAll(); true`);
  await wait(400);
  await a.js(`setSelecting(false); true`);
  await wait(500);
  const phoneId = await a.js(`DS.boardNew("폰 보드", null, [])`);
  await a.js(`openBoard(${J(phoneId)}); true`);
  await settled(a);
  await a.js(`document.querySelector('.mboard .bd-bar [data-act="add"]').click(); true`);
  check(await a.until(`document.querySelectorAll(".mboard .bd-item img[src]").length >= 12`, 20000), "the drawer under the board");
  const d = await rect(a, ".mboard .bd-drawer");
  check(near(d.w, 390, 1) && near(d.b, 844, 1) && d.y > 450, "…across the bottom, leaving the board above", d);
  check(await a.js(`getComputedStyle(document.querySelector(".mboard .bd-bar")).display === "none"`), "the bar is under it");
  const ids0 = await cells(a);
  cell = await rect(a, cellSel(ids0[0]));
  await io.tap(cell.cx, cell.cy);
  check(await a.until(`BOARD.els.length === 1`, 8000), "a tap puts it on the board");
  await settled(a);
  at = await elAt(a, await a.js(`BOARD.els[0].id`));
  check(near(at.cx, 195, 4) && near(at.cy, d.y / 2, 6), "…in the middle above the drawer", [at.cx, at.cy, d.y]);
  const sx = await a.js(`document.querySelector(".mboard .bd-items").scrollLeft`);
  cell = await rect(a, cellSel(ids0[2]));
  await io.finger(cell.cx, cell.cy, cell.cx - 120, cell.cy);
  await wait(600);
  check((await a.js(`document.querySelector(".mboard .bd-items").scrollLeft`)) > sx + 40 && (await a.js(`BOARD.els.length`)) === 1, "a finger sideways scrolls the list and puts nothing", [await a.js(`document.querySelector(".mboard .bd-items").scrollLeft`), await a.js(`BOARD.els.length`)]);
  const seen = await a.js(`[...document.querySelectorAll(".mboard .bd-item")].filter((x) => { const r = x.getBoundingClientRect(); return r.left >= 0 && r.right <= innerWidth; }).map((x) => x.dataset.id)`);
  cell = await rect(a, cellSel(seen[0]));
  await io.finger(cell.cx, cell.cy, 110, 220);
  check(await a.until(`BOARD.els.length === 2`, 8000), "a finger up out of the drawer puts it on the board", await a.js(`BOARD.els.length`));
  await settled(a);
  at = await elAt(a, await a.js(`BOARD.els[BOARD.els.length - 1].id`));
  check(near(at.cx, 110, 8) && near(at.cy, 220, 8), "…where the finger left it", [at.cx, at.cy]);
  await shot("phone-3-drawer");
  await a.js(`history.back(); true`);
  check(await a.until(`!document.querySelector(".mboard .bd-drawer") && !!BOARD`, 8000), "back closes the drawer first");
  await shot("phone-4-board");
  c = await content(a, phoneId);
  check(c.used === 2, "both stored", c.used);
  await a.js(`history.back(); true`);
  check(await a.until(`!BOARD && !document.querySelector(".mboard")`, 8000), "back again: the library");
  await a.js(`openBoard(${J(phoneId)}); true`);
  await settled(a);
  await a.js(`boardDrawer(BOARD); true`);
  await a.until(`!!document.querySelector(".mboard .bd-drawer")`, 4000);
  await wait(300);
  await a.js(`closeLayer(BOARD.root); true`);
  check(await a.until(`!BOARD && !document.querySelector(".bd-drawer") && layers.length === 0 && entries.every((x) => x.kind !== "layer")`, 8000), "보드 닫기 with the drawer open leaves no step behind", await a.js(`[layers.length, entries.map((x) => x.kind)]`));
  await a.s("Emulation.setTouchEmulationEnabled", { enabled: false });
  check(a.errors.length === 0, "no page errors (phone)", a.errors);
  check((await a.js(`__csp`)).length === 0, "no CSP violations");

  // ================================================================ E. the desktop
  console.log("E: the desktop's screens");
  const base = (o) => ({ ext: "", mime: "", size: 0, width: 0, height: 0, tags: [], folders: [], annotation: "", url: "", star: 0, palette: [], added: 1763000000000, modified: 1763000000000, deleted: false, has_thumb: false, members: [], file: true, ...o });
  const PICS = Array.from({ length: 14 }, (_, i) => base({ id: "p" + i, name: "pose " + (i + 1), ext: "jpg", mime: "image/jpeg", size: 900000, width: i % 3 === 2 ? 1500 : 2400, height: i % 3 === 2 ? 2000 : 1800, has_thumb: true, added: 1763000000000 + i }));
  const elements = {};
  PICS.slice(0, 4).forEach((p, i) => { elements["e" + i] = { t: "img", src: p.id, x: (i % 2) * 3200, y: Math.floor(i / 2) * 3400, w: 3000, ar: Math.round((p.height / p.width) * 10000), z: "a" + i }; });
  const BOARDS = base({ id: "brd", name: "포즈 참고 보드", ext: "board", mime: "application/x-gleanash-board", added: 1763000100000, file: false, board: { n: 4, bbox: [0, 0, 6200, 6400], rev: "r1" } });
  const TRANSPORT = `
  window.__cmds = []; window.__sent = []; window.__listeners = {}; window.__els = ${J(elements)};
  window.__items = ${J([...PICS, BOARDS])}; window.__next = 0;
  window.__TAURI__ = {
    core: { invoke: async (cmd, payload) => {
      if (cmd !== "gl") {
        if (payload && payload.op === "pick_files") return ["C:\\\\in\\\\picked.jpg"];
        if (payload && payload.op === "web_drop") {
          (window.__webdrops = window.__webdrops || []).push(payload.args);
          if (payload.args.token === "gone") return { v: 1, id: null, ok: false, code: "not_found", error: "this dropped picture is not held any more" };
          const it = { ...window.__items[0], id: "w" + (++window.__next), name: "web.png", width: 800, height: 600 };
          window.__items.push(it);
          return { v: 1, id: null, ok: true, result: { message: "'web.png'을(를) 추가했습니다", ids: [it.id] } };
        }
        return { maximized: false, on_top: false, focused: true, demo: false };
      }
      const env = JSON.parse(new TextDecoder().decode(payload)), items = window.__items;
      const make = (name) => { const it = { ...items[0], id: "n" + (++__next), name, width: 1000, height: 500 }; items.push(it); return it.id; };
      const answer = () => {
        window.__cmds.push(env.cmd);
        if (["upload", "paste", "board_new", "board_edit"].includes(env.cmd)) window.__sent.push(env);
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
          case "upload": return { message: env.paths.length + "개를 추가했습니다", ids: env.paths.map((p) => make(p.split("\\\\").pop())) };
          case "paste": return { message: "붙여넣었습니다", ids: [make("clip")] };
          case "board_new": return { id: "brd" };
          case "board_get": return { id: env.id, v: 1, elements: __els, refs: Object.fromEntries(Object.entries(__els).filter(([, e]) => e.t === "img").map(([i, e]) => [i, e.src])), used: Object.keys(__els).length, board: ${J(BOARDS.board)} };
          case "board_edit": { for (const [i, e] of Object.entries(env.put || {})) __els[i] = e; for (const i of env.del || []) delete __els[i]; return { changed: true }; }
          case "list": {
            let l = items.slice().sort((a, b) => b.added - a.added);
            const f = (env.query || {}).filters || {};
            if (f.kind === "board") l = l.filter((x) => x.board);
            if (env.query && env.query.search) l = l.filter((x) => x.name.includes(env.query.search));
            return { rev: 1, total: l.length, offset: env.offset || 0, items: l.slice(env.offset || 0, (env.offset || 0) + env.limit) };
          }
          default: return null;
        }
      };
      return new TextEncoder().encode(JSON.stringify({ v: 1, id: env.id, ok: true, result: answer() }));
    } },
    event: { listen: async (name, fn) => { (window.__listeners[name] = window.__listeners[name] || []).push(fn); return () => {}; } },
  };`;
  const t = await br.tab({ context: await br.newContext() });
  const tio = input(t), tshot = shooter(t);
  await t.s("Emulation.setDeviceMetricsOverride", { width: 1280, height: 800, deviceScaleFactor: 1.25, mobile: false });
  await t.s("Page.addScriptToEvaluateOnNewDocument", { source: TRANSPORT });
  await t.go("/");
  check(await t.until(`!!document.querySelector('#grid .card[data-id="brd"]')`, 20000), "the desktop grid");
  await t.js(DRAW);
  await t.js(`(async () => {
    const urls = {};
    for (let i = 0; i < 14; i++) { const it = __items[i]; urls[it.id] = URL.createObjectURL(await __draw(it.name, i * 31, Math.round(it.width / 3.75), Math.round(it.height / 3.75))); }
    DS.thumb = (it) => urls[it.id] || urls.p0;
    DS.original = async (it) => ({ url: urls[it.id] || urls.p0, done() {} });
    return true;
  })()`);
  const menu = () => t.js(`[...document.querySelectorAll(".d-menu .mi .lbl")].map((x) => x.textContent)`);
  const pressMenu = (label) => t.js(`(() => { const b = [...document.querySelectorAll(".d-menu .mi")].find((x) => x.querySelector(".lbl").textContent === ${J(label)}); if (!b) return false; b.click(); return true; })()`);
  await t.js(`document.querySelector("#d-add").click(); true`);
  check((await menu()).includes("새 보드"), "the add menu has 새 보드", await menu());
  await pressMenu("새 보드");
  check(await answer(t, "새로"), "it asks the name");
  check(await settled(t), "…and opens the board");
  check(await t.js(`__sent.some((e) => e.cmd === "board_new" && e.name === "새로" && e.items.length === 0)`), "board_new, empty", await t.js(`__sent`));
  await closeBoard(t);
  const card = await rect(t, '#grid .card[data-id="p13"]');
  await tio.click(card.cx, card.cy, "right");
  check((await menu()).includes("새 보드로") && (await menu()).includes("보드에 추가…"), "an item's menu has 새 보드로 and 보드에 추가…", await menu());
  await tshot("desktop-1-item-menu");
  await t.js(`closeMenu(); true`);
  await t.js(`openBoard("brd"); true`);
  check(await settled(t), "the board");
  check(await t.js(`!!document.querySelector(".mboard #bd-add") && !document.querySelector(".mboard .bd-bar")`), "a ＋ at the top, no phone bar");
  await tio.click(30, 760, "right");
  check(J((await menu()).slice(0, 3)) === J(["스크랩북에서 넣기", "파일 추가…", "붙여넣기"]), "the background menu starts with the ways in", await menu());
  await t.js(`closeMenu(); true`);
  // The shell's drop: physical pixels (the screen's scale here: 1.25).
  const shell = (payload) => t.js(`(window.__listeners["gl:shell"] || []).forEach((fn) => fn({ payload: ${J(payload)} })); true`);
  await shell({ kind: "drag", on: true, paths: ["C:\\in\\a.jpg"] });
  check(await t.js(`!document.querySelector(".mboard .bd-drophint").hidden && !document.querySelector("#drop-hint").classList.contains("on")`), "files over the window: the board's own hint");
  await shell({ kind: "drop", paths: ["C:\\in\\a.jpg", "C:\\in\\b.jpg"], files: ["C:\\in\\a.jpg", "C:\\in\\b.jpg"], x: 1000 * 1.25, y: 300 * 1.25 });
  check(await t.until(`BOARD.els.length === 6`, 8000), "a drop puts both on the board", await t.js(`BOARD.els.length`));
  let up = await t.js(`__sent.filter((e) => e.cmd === "upload")`);
  check(up.length === 1 && up[0].paths.length === 2 && !up[0].folder, "…through one upload", up);
  await settled(t);
  const both = await t.js(`(() => { const r = BOARD.els.slice(-2).map((el) => document.querySelector('.mboard .bd-el[data-el="' + el.id + '"]').getBoundingClientRect()); return { cx: (Math.min(r[0].left, r[1].left) + Math.max(r[0].right, r[1].right)) / 2, cy: (r[0].top + r[0].bottom) / 2 }; })()`);
  check(near(both.cx, 1000, 3) && near(both.cy, 300, 3), "where they were dropped", both);
  check(await t.js(`document.querySelector(".mboard .bd-drophint").hidden`), "the hint is gone");
  await shell({ kind: "drop", paths: [], files: ["C:\\Users\\x\\AppData\\Local\\Temp\\gleanash-plain\\1\\drag\\p1\\pose.jpg"], x: 10, y: 10 });
  await wait(500);
  check((await t.js(`__sent.filter((e) => e.cmd === "upload").length`)) === 1, "our own drag out coming back is not added");
  await tio.key("v", "KeyV", 86, CTRL);
  check(await t.until(`BOARD.els.length === 7`, 8000) && (await t.js(`__sent.filter((e) => e.cmd === "paste").length`)) === 1, "Ctrl+V pastes onto the board", await t.js(`BOARD.els.length`));
  await t.js(`document.querySelector(".mboard #bd-add").click(); true`);
  check(await t.until(`document.querySelectorAll(".mboard .bd-item img[src]").length >= 14`, 15000), "＋ opens the drawer");
  await t.js(`document.querySelector('.mboard .bd-drawer [data-d="files"]').click(); true`);
  check(await t.until(`BOARD.els.length === 8`, 8000), "파일 추가… in it: picked, uploaded, put on", await t.js(`BOARD.els.length`));
  const pc = await rect(t, cellSel("p9"));
  await tio.drag(pc.cx, pc.cy, 200, 600);
  check(await t.until(`BOARD.els.length === 9`, 8000), "a drag from the drawer", await t.js(`BOARD.els.length`));
  await settled(t);
  await t.js(`boardSelect(BOARD, []); boardFit(BOARD, null); true`);
  await settled(t);
  await t.s("Input.dispatchMouseEvent", { type: "mouseMoved", x: 500, y: 60 }); // (the bar hides away from the top)
  await tshot("desktop-2-drawer");
  await tio.key("Escape", "Escape", 27);
  check(await t.until(`!BOARD.drawer && !!BOARD`, 4000), "Esc closes the drawer");
  // A long library comes a page at a time.
  await t.js(`for (let i = 0; i < 140; i++) __items.push({ ...__items[0], id: "m" + i, name: "more " + i, added: 1762000000000 - i }); document.querySelector(".mboard #bd-add").click(); true`);
  check(await t.until(`document.querySelectorAll(".mboard .bd-item").length === 59`, 8000), "the first page (60, less the board)", await t.js(`document.querySelectorAll(".mboard .bd-item").length`));
  const total = await t.js(`__items.filter((x) => !x.board).length`);
  for (let i = 0; i < 6; i++) { await t.js(`(() => { const l = document.querySelector(".mboard .bd-items"); l.scrollTop = l.scrollHeight; return true; })()`); await wait(250); }
  check(await t.until(`document.querySelectorAll(".mboard .bd-item").length === ${total}`, 8000), "…and the rest as it is scrolled", [await t.js(`document.querySelectorAll(".mboard .bd-item").length`), total]);
  await tio.key("Escape", "Escape", 27);
  await t.until(`!BOARD.drawer`, 4000);
  // A browser's picture: the shell sends a token, the page asks for it to be added.
  await shell({ kind: "drag", on: true, paths: [], web: true });
  check(await t.js(`!document.querySelector(".mboard .bd-drophint").hidden && !document.querySelector("#drop-hint").classList.contains("on")`), "a browser's picture over the window: the board's hint (no paths)");
  await shell({ kind: "drag", on: false });
  check(await t.js(`document.querySelector(".mboard .bd-drophint").hidden`), "...gone when it leaves");
  const web = (o) => ({ token: "t1", count: 1, names: ["x.png"], url: null, src: "https://example.com/x.png", ...o });
  await shell({ kind: "drop", web: web(), x: 600 * 1.25, y: 500 * 1.25 });
  check(await t.until(`BOARD.els.length === 10`, 8000), "a web drop puts the picture on the board", await t.js(`BOARD.els.length`));
  check((await t.js(`__webdrops.length`)) === 1 && (await t.js(`__webdrops[0].token === "t1" && !__webdrops[0].folder`)), "...through web_drop {token}", await t.js(`__webdrops`));
  await settled(t);
  const dropAt = await t.js(`(() => { const r = document.querySelector('.mboard .bd-el[data-el="' + BOARD.els[BOARD.els.length - 1].id + '"]').getBoundingClientRect(); return { cx: (r.left + r.right) / 2, cy: (r.top + r.bottom) / 2 }; })()`);
  check(near(dropAt.cx, 600, 3) && near(dropAt.cy, 500, 3), "...where it was dropped", dropAt);
  await shell({ kind: "drop", web: web({ token: "t2", count: 0, names: [], src: null, url: "https://example.com/page" }), x: 300 * 1.25, y: 300 * 1.25 });
  check(await t.until(`BOARD.els.length === 11`, 8000), "an address alone (count 0) is one entry too", await t.js(`BOARD.els.length`));
  await shell({ kind: "drop", web: web({ token: "gone" }), x: 100, y: 100 });
  await wait(600);
  check((await t.js(`BOARD.els.length`)) === 11 && (await t.js(`__webdrops.length`)) === 3 && (await t.js(`(document.querySelector("#toast.show") || {}).textContent || ""`)).includes("not held"), "a token the shell no longer holds: nothing added, said", await t.js(`document.querySelector("#toast").textContent`));
  // Our own player: a drag out of its frame comes back as a browser's picture of that video: ignored.
  await t.js(`document.body.insertAdjacentHTML("beforeend", '<div class="lk-media playing" id="fake-player"><iframe data-canon="youtube:dQw4w9WgXcQ" data-vid="dQw4w9WgXcQ"></iframe></div>'); true`);
  await shell({ kind: "drop", web: web({ token: "t3", src: "https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg", url: "https://www.youtube.com/watch?v=dQw4w9WgXcQ" }), x: 300, y: 300 });
  await wait(500);
  check((await t.js(`__webdrops.length`)) === 3 && (await t.js(`BOARD.els.length`)) === 11, "a drag out of the playing video's frame is not added");
  await shell({ kind: "drop", web: web({ token: "t4", src: "https://i.ytimg.com/vi/OTHERVIDEO1/hqdefault.jpg", url: null }), x: 300, y: 300 });
  check(await t.until(`BOARD.els.length === 12`, 8000), "...another video's picture is");
  await t.js(`document.querySelector("#fake-player").remove(); true`);
  await wait(1500);
  check(await t.js(`Object.keys(__els).length === 12 && __sent.some((e) => e.cmd === "board_edit")`), "all written with board_edit", await t.js(`Object.keys(__els).length`));
  check(t.errors.length === 0, "no page errors (desktop)", t.errors);
} catch (e) {
  console.error(e);
  fails++;
} finally {
  for (const b of browsers) await b.close().catch(() => {});
  srv.close();
  await rmrf(tmp);
}
console.log(fails ? `${fails} FAILED` : "all passed");
process.exit(fails ? 1 : 0);
