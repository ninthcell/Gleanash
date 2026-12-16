// The mood board screen, viewing, in real headless Edge.
// Editing (selection, moving, handles, undo, the commits) is board_edit.mjs.
//
// A. a phone's width, the app as deployed (core.wasm in the page, a real library): a board of 300 pictures and a small
//    mixed one.
//  1. the card: the board icon and "보드 · 300", its picture (more of it in board_thumb.mjs), the shape of what is on it
//  2. a tap opens the board (not the viewer): 300 nodes drawn with previews, no originals, all on screen
//  3. the wheel zooms about the pointer; what leaves the screen has no node; large pictures get their originals (8 at most)
//  4. a middle drag pans; Space fits everything again and lets the originals go; a double click fits an element / everything
//  5. touch: pinch zooms, one finger on empty space pans, a double tap fits; a long press opens the menu, 아이템 열기 shows the item in the
//     viewer over the board (arrows walk the board's items), back returns to the board and then to the grid; Enter too
//  6. the mixed board: deleted ("삭제된 아이템"), in the trash (a mark), behind a closed lock (an empty cell, no words),
//     video / GIF / audio badges, rotation, flip, grey, text; a change of the library shows while it is open
//  7. originals this device does not hold: asked one at a time, a mark while they come, the preview until then
//  8. a board slide in the viewer has "보드 열기"; looking writes nothing
// B. the desktop's screens (a fake `window.__TAURI__`) at 1280 px: double-click on the card, the right-click menu, a
//    right drag pans without a menu, Enter, Esc (the selection first, then twice).
//  Screenshots: `--shots=<dir>`.
//
//   node web/tests/board_view.mjs [browser.exe] [--shots=dir]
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
const PW = "board view password";
const J = JSON.stringify;
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 700))); if (!ok) fails++; return ok; };

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-board-"));
const OUT = path.join(tmp, "dist");
const built = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${OUT}`], { encoding: "utf8" });
if (built.status !== 0) { console.error(built.stderr); process.exit(1); }

/** A picture drawn in the page: a gradient, a disc and a label, `w` × `h`, as a JPEG blob. */
const DRAW = `window.__draw = async (label, hue, w, h) => {
  const cv = document.createElement("canvas"); cv.width = w; cv.height = h;
  const g = cv.getContext("2d"), gr = g.createLinearGradient(0, 0, w, h);
  gr.addColorStop(0, "hsl(" + hue + " 55% 32%)"); gr.addColorStop(1, "hsl(" + (hue + 50) + " 60% 62%)");
  g.fillStyle = gr; g.fillRect(0, 0, w, h);
  g.fillStyle = "hsl(" + (hue + 180) + " 70% 72%)"; g.beginPath(); g.arc(w * .72, h * .34, Math.min(w, h) * .18, 0, 7); g.fill();
  g.fillStyle = "#fff"; g.font = "bold " + Math.round(h / 7) + "px sans-serif"; g.fillText(label, w * .08, h * .84);
  g.strokeStyle = "rgba(255,255,255,.8)"; g.lineWidth = Math.max(2, w / 200); g.strokeRect(w * .03, h * .03, w * .94, h * .94);
  return new Promise((r) => cv.toBlob(r, "image/jpeg", .85));
}; true`;

const srv = await serveDist(OUT);
const profile = fs.mkdtempSync(path.join(tmp, "profile-"));
const br = await browser({ exe: EXE, profile, base: srv.base });

/** Mouse, touch and keys through the DevTools protocol. */
function input(a) {
  const mouse = (type, x, y, extra = {}) => a.s("Input.dispatchMouseEvent", { type, x, y, button: "left", buttons: type === "mouseReleased" ? 0 : 1, clickCount: 1, ...extra });
  const touch = (type, points) => a.s("Input.dispatchTouchEvent", { type, touchPoints: points.map(([x, y], id) => ({ x, y, id })) });
  return {
    mouse,
    move: (x, y) => mouse("mouseMoved", x, y, { button: "none", buttons: 0 }),
    wheel: (x, y, dy) => a.s("Input.dispatchMouseEvent", { type: "mouseWheel", x, y, deltaX: 0, deltaY: dy }),
    async drag(x0, y0, x1, y1, button = "left") {
      const buttons = button === "right" ? 2 : button === "middle" ? 4 : 1;
      await mouse("mousePressed", x0, y0, { button, buttons });
      for (let i = 1; i <= 8; i++) await mouse("mouseMoved", x0 + ((x1 - x0) * i) / 8, y0 + ((y1 - y0) * i) / 8, { button, buttons });
      await mouse("mouseReleased", x1, y1, { button });
    },
    async click(x, y, button = "left") { await mouse("mousePressed", x, y, { button, buttons: button === "right" ? 2 : 1 }); await mouse("mouseReleased", x, y, { button }); },
    async double(x, y) {
      for (const n of [1, 2]) { await mouse("mousePressed", x, y, { clickCount: n }); await mouse("mouseReleased", x, y, { clickCount: n }); }
    },
    touch,
    async tap(x, y) { await touch("touchStart", [[x, y]]); await touch("touchEnd", []); },
    async key(key, code, vk, text) {
      await a.s("Input.dispatchKeyEvent", { type: text ? "keyDown" : "rawKeyDown", key, code, windowsVirtualKeyCode: vk, text });
      await a.s("Input.dispatchKeyEvent", { type: "keyUp", key, code, windowsVirtualKeyCode: vk });
    },
  };
}
const shooter = (a) => async (name) => {
  if (!SHOTS) return;
  await a.js(`(() => { const t = document.querySelector("#toast"); if (t) t.classList.remove("show"); return true; })()`);
  await wait(450);
  const r = await a.s("Page.captureScreenshot", { format: "png" });
  fs.writeFileSync(path.join(SHOTS, name + ".png"), Buffer.from(r.result.data, "base64"));
};
/** The board is drawn and at rest, its previews (and the originals it wants) in. */
const settled = async (a, ms = 20000) => {
  await wait(450);
  return a.until(`!!BOARD && BOARD.root.dataset.state === "ready" && !BOARD.anim && !BOARD.stage.classList.contains("moving") && !BOARD.loading && !BOARD.queue.length
    && [...document.querySelectorAll(".mboard .bd-prev")].every((i) => i.getAttribute("src") && i.complete)`, ms);
};
const cam = (a) => a.js(`({ ...BOARD.cam })`);
const counts = (a) => a.js(`({ nodes: document.querySelectorAll(".mboard .bd-el").length, full: document.querySelectorAll(".mboard .bd-full").length, orig: document.querySelectorAll(".mboard .bd-orig").length })`);
/** The screen box of the element `eid`'s node. */
const boxOf = (a, eid) => a.js(`(() => { const n = document.querySelector('.mboard .bd-el[data-el="' + ${J(eid)} + '"]'); if (!n) return null; const r = n.getBoundingClientRect(); return { x: r.x, y: r.y, w: r.width, h: r.height, cx: r.x + r.width / 2, cy: r.y + r.height / 2 }; })()`);
const near = (x, y, e = 2) => Math.abs(x - y) <= e;

try {
  const a = await br.tab();
  const io = input(a), shot = shooter(a);
  const W = 390, H = 844;
  await a.s("Emulation.setDeviceMetricsOverride", { width: W, height: H, deviceScaleFactor: 1, mobile: false });
  await a.go("/");
  check(await a.until(`!!document.querySelector("#w-create")`), "first screen");
  await a.js(`document.querySelector("#w-create").click()`);
  await a.js(`document.querySelector("#lib-name").value = "보드"; document.querySelector("#pw").value = ${J(PW)}; document.querySelector("#pw2").value = ${J(PW)}; document.querySelector("#lb").click()`);
  check(await a.until(`!!document.querySelector("#fab")`, 60000), "library created");
  await a.js(DRAW);

  // ---------------------------------------------------------------- 0. the items and the two boards
  const ids = await a.js(`(async () => {
    const out = { pics: [] };
    const add = async (name, hue, w, h, as = {}) => {
      const blob = await __draw(name, hue, w, h);
      const file = new File([blob], name + "." + (as.ext || "jpg"), { type: as.mime || "image/jpeg" });
      const prev = await makePreview(new File([blob], name + ".jpg", { type: "image/jpeg" }));
      return addLocalFile(file, {}, as.noPrev ? null : prev);
    };
    for (let i = 0; i < 10; i++) out.pics.push(await add("pic" + i, i * 36, 2400, 1800));
    out.gone = await add("gone", 20, 1200, 900);
    out.trash = await add("trashme", 140, 1200, 900);
    out.secret = await add("secret", 260, 1200, 900);
    out.vid = await add("dance", 300, 1280, 720, { ext: "mp4", mime: "video/mp4" });
    out.gif = await add("loop", 60, 1000, 1000, { ext: "gif", mime: "image/gif" });
    out.aud = await addLocalFile(new File([new Uint8Array(4000).fill(5)], "theme.mp3", { type: "audio/mpeg" }), {}, null);
    await refreshLib();

    out.big = await DS.boardNew("자세 참고 300", null, []);
    const put = {};
    for (let i = 0; i < 300; i++) put["e" + i] = { t: "img", src: out.pics[i % 10], x: (i % 20) * 3100, y: Math.floor(i / 20) * 2350, w: 3000, z: "a" + String(i).padStart(3, "0") };
    await DS.boardEdit(out.big, put, []);

    out.mix = await DS.boardNew("모음", null, []);
    const img = (src, x, y, w, more = {}) => ({ t: "img", src, x, y, w, z: "a1", ...more });
    await DS.boardEdit(out.mix, {
      p0: img(out.pics[0], 0, 0, 4000), p1: img(out.pics[1], 4200, 0, 3000, { r: 1500, f: 1 }), p2: img(out.pics[2], 7600, 200, 2600, { gray: true }),
      vid: img(out.vid, 0, 3300, 3200), gif: img(out.gif, 3400, 3300, 1800), aud: img(out.aud, 5400, 3300, 1800),
      gone: img(out.gone, 0, 5400, 2400), trash: img(out.trash, 2600, 5400, 2400), secret: img(out.secret, 5200, 5400, 2400),
      txt: { t: "txt", text: "손 모양\\n두 번째 줄", x: 7500, y: 3300, w: 2800, size: 360, bg: true, color: 3, z: "a2" },
    }, []);
    await refreshLib();
    return out;
  })()`);
  check(ids && ids.big && ids.mix && ids.pics.length === 10, "pictures, a video, a GIF, an audio file, a board of 300 and a mixed one", ids);

  // ---------------------------------------------------------------- 1. the card
  console.log("1: the card");
  await a.js(`S.view = "all"; S.sort = "added"; refresh(); true`);
  await a.until(`!!document.querySelector('#content .card[data-id=${J(ids.big)}] .badge')`, 15000);
  await a.until(`!!document.querySelector('#content .card[data-id=${J(ids.big)}] .bthumb img') && !!document.querySelector('#content .card[data-id=${J(ids.mix)}] .bthumb img')`, 30000);
  await wait(800);
  const card = await a.js(`(() => { const c = document.querySelector('#content .card[data-id=${J(ids.big)}]'); const r = c.getBoundingClientRect(); return { badge: ((b) => b ? (b.querySelector("svg") ? b.querySelector("svg").dataset.i + " " : "") + b.textContent : "")(c.querySelector(".badge")), img: !!c.querySelector(".bthumb img"), ar: r.height / r.width }; })()`);
  check(card.badge === "board 보드 · 300" && card.img, "the badge (board icon) 보드 · 300 over the board's picture", card);
  check(near(card.ar, 35150 / 61900, 0.03), "the card has the shape of the board's content", card.ar);
  await shot("phone-1-grid");
  await a.js(`window.__commits = 0; DS.on((e) => { if (e.t === "library") __commits++; }); true`);

  // ---------------------------------------------------------------- 2. open
  console.log("2: open the board of 300");
  const cardAt = await a.js(`(() => { const r = document.querySelector('#content .card[data-id=${J(ids.big)}]').getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; })()`);
  await io.click(cardAt[0], cardAt[1]);
  check(await a.until(`!!BOARD && BOARD.root.dataset.state === "ready"`, 15000), "a tap on the card opens the board");
  check(await settled(a), "…and its previews come");
  check(await a.js(`!document.querySelector(".viewer") && document.querySelector(".mboard .bd-name").textContent === "자세 참고 300"`), "the board screen (no viewer), with its name");
  let n = await counts(a);
  check(n.nodes === 300 && n.orig === 0, "300 elements, previews only", n);
  const inside = await a.js(`[...document.querySelectorAll(".mboard .bd-el")].every((e) => { const r = e.getBoundingClientRect(); return r.left >= -1 && r.right <= innerWidth + 1 && r.top >= 55 && r.bottom <= innerHeight + 1; })`);
  check(inside, "all of it fits under the bar");
  await shot("phone-2-board-300");

  // ---------------------------------------------------------------- 3. wheel zoom, originals
  console.log("3: zoom");
  const at = [150, 400];
  const worldAt = (c) => [(at[0] - c.x) / c.s, (at[1] - c.y) / c.s];
  const c0 = await cam(a);
  for (let i = 0; i < 5; i++) await io.wheel(at[0], at[1], -600);
  check(await settled(a), "zoomed");
  const c1 = await cam(a);
  check(c1.s > c0.s * 40, "the wheel zooms in", [c0.s, c1.s]);
  check(near(worldAt(c0)[0], worldAt(c1)[0], 1) && near(worldAt(c0)[1], worldAt(c1)[1], 1), "…about the point under the pointer", [worldAt(c0), worldAt(c1)]);
  n = await counts(a);
  check(n.nodes > 0 && n.nodes < 30, "what is off the screen has no node", n);
  check(await a.until(`document.querySelectorAll(".mboard .bd-full").length > 0`, 10000), "large pictures get their originals");
  const orig = await a.js(`[...document.querySelectorAll(".mboard .bd-orig")].map((i) => [i.naturalWidth, i.getBoundingClientRect().right > 0 && i.getBoundingClientRect().left < innerWidth])`);
  check(orig.length <= 8 && orig.every((o) => o[0] === 2400 && o[1]), "…the 2400 px files, only on screen, 8 at most", orig);
  const laid = await a.js(`(() => { const w = BOARD.world.style.transform; const n = BOARD.nodes.values().next().value; return { w, width: parseFloat(n.dom.style.width), want: n.el.g.w * BOARD.cam.s }; })()`);
  check(!/scale/.test(laid.w) && near(laid.width, laid.want, 0.5), "at rest the nodes are laid out at the zoom (no scale on the world)", laid);
  await shot("phone-3-zoomed");

  // ---------------------------------------------------------------- 4. pan, Space, double click
  console.log("4: pan, fit");
  const before = await cam(a);
  const wasFull = await a.js(`[...BOARD.nodes.values()].filter((x) => x.orig && x.orig.open).map((x) => x.el.id)`);
  await io.drag(300, 500, 100, 380, "middle");
  await settled(a);
  const after = await cam(a);
  check(near(after.x - before.x, -200, 1) && near(after.y - before.y, -120, 1) && after.s === before.s, "a middle drag pans by as much", [after.x - before.x, after.y - before.y]);
  for (let i = 0; i < 9; i++) await io.drag(370, 500, 20, 500, "middle"); // further than the picture is wide
  await settled(a);
  const still = await a.js(`${J(wasFull)}.filter((id) => BOARD.nodes.has(id) && BOARD.nodes.get(id).orig)`);
  check(wasFull.length > 0 && still.length === 0, "originals that left the screen are let go", { wasFull, still });
  await io.key(" ", "Space", 32, " ");
  await settled(a);
  n = await counts(a);
  const fitAll = await cam(a);
  check(n.nodes === 300 && n.orig === 0 && near(fitAll.s, c0.s, c0.s / 100), "Space fits everything again: 300 nodes, no originals", { n, s: [fitAll.s, c0.s] });
  const e45 = await boxOf(a, "e45");
  await io.double(e45.cx, e45.cy);
  await settled(a);
  const fit1 = await boxOf(a, "e45");
  check(near(fit1.w, W - 32, 2) && near(fit1.cx, W / 2, 2), "a double click on an element fits it", fit1);
  await io.key("Escape", "Escape", 27); // (the double click selected it: Space would fit the selection)
  await io.key(" ", "Space", 32, " ");
  await settled(a);
  await io.wheel(W / 2, H / 2, -300);
  await settled(a);
  const empty = await a.js(`!boardHit(BOARD, 8, ${H - 12})`);
  const zoomedIn = (await cam(a)).s;
  await io.double(8, H - 12);
  await settled(a);
  check(empty && zoomedIn > c0.s * 1.4 && near((await cam(a)).s, c0.s, c0.s / 100), "a double click on empty space fits everything", [empty, zoomedIn, (await cam(a)).s]);

  // ---------------------------------------------------------------- 5. touch, the menu, the item
  console.log("5: touch, open an item");
  await a.s("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  const s0 = (await cam(a)).s;
  await io.touch("touchStart", [[150, 400], [250, 400]]);
  for (let i = 1; i <= 8; i++) await io.touch("touchMove", [[150 - i * 10, 400], [250 + i * 10, 400]]);
  await io.touch("touchEnd", []);
  await settled(a);
  check(near((await cam(a)).s / s0, 2.6, 0.15), "two fingers apart zoom in", (await cam(a)).s / s0);
  const p0 = await cam(a);
  await io.touch("touchStart", [[200, 740]]); // below the pictures: a finger on one of them moves it
  for (let i = 1; i <= 6; i++) await io.touch("touchMove", [[200, 740 - i * 20]]);
  await io.touch("touchEnd", []);
  await settled(a);
  check(near((await cam(a)).y - p0.y, -120, 10) && (await cam(a)).s === p0.s, "one finger on empty space pans", (await cam(a)).y - p0.y);
  await io.key(" ", "Space", 32, " ");
  await settled(a);
  const e50 = await boxOf(a, "e50");
  await io.tap(e50.cx, e50.cy); await wait(60); await io.tap(e50.cx, e50.cy);
  await settled(a);
  const fit2 = await boxOf(a, "e50");
  check(near(fit2.w, W - 32, 2), "a double tap on an element fits it", fit2);
  await io.touch("touchStart", [[fit2.cx, fit2.cy]]);
  await wait(800);
  await io.touch("touchEnd", []);
  check(await a.until(`!!document.querySelector("#row-menu")`, 3000), "a long press opens the element's menu");
  await wait(700);
  const menu = await a.js(`[...document.querySelectorAll("#row-menu .nav .lbl")].map((x) => x.textContent)`);
  check(J(menu) === J(["아이템 열기", "복사", "여기에 맞추기", "흑백", "맨 앞으로", "맨 뒤로", "좌우로 뒤집기", "상하로 뒤집기", "보드에서 빼기", "실행 취소", "다시 실행", "모두 선택", "선택", "선택 해제", "전체 보기", "전체 흑백", "캔버스 잠금", "보드 닫기"]), "…the element's and the board's entries (and the release did not close it)", menu);
  await shot("phone-4-menu");
  await a.js(`document.querySelector("#row-menu [data-i='0']").click(); true`);
  check(await a.until(`!!document.querySelector(".viewer")`, 8000), "아이템 열기 shows the viewer");
  const v = await a.js(`({ id: document.querySelector(".viewer").dataset.id, sub: document.querySelector("#v-sub").textContent, board: !!document.querySelector(".mboard"), grid: S.list.length })`);
  check(v.id === ids.pics[0] && v.sub === "1 / 10" && v.board && v.grid > 10, "…on the element's item, walking the board's 10 items; the grid's list untouched", v);
  await a.js(`history.back(); true`);
  check(await a.until(`!document.querySelector(".viewer") && !!BOARD`, 8000), "back: the board again");
  await settled(a);
  await a.s("Emulation.setTouchEmulationEnabled", { enabled: false });
  const e50b = await boxOf(a, "e50");
  await io.move(e50b.cx, e50b.cy);
  await io.key("Enter", "Enter", 13, "\r");
  check(await a.until(`!!document.querySelector(".viewer") && document.querySelector(".viewer").dataset.id === ${J(ids.pics[0])}`, 8000), "Enter opens the selected item");
  await a.js(`history.back(); true`);
  await a.until(`!document.querySelector(".viewer")`, 8000);
  await a.js(`history.back(); true`);
  check(await a.until(`!BOARD && !document.querySelector(".mboard") && !!document.querySelector("#grid .card")`, 8000), "back again: the grid");
  check(await a.js(`__commits === 0`), "looking at a board writes nothing");

  // ---------------------------------------------------------------- 6. the mixed board
  console.log("6: what the cells show");
  await a.js(`(async () => {
    await DS.deleteForever([${J(ids.gone)}]);
    await DS.edit([${J(ids.trash)}], { trash: true });
    const f = await createFolder("비공개", null);
    const fid = (f && f.id) || S.lib.folders.find((x) => x.name === "비공개").id;
    window.__locked = fid;
    await DS.lockFolder(fid, "lock pw");
    await DS.edit([${J(ids.secret)}], { add_folders: [fid] });
    await DS.relockFolder(fid);
    await refreshLib();
    return true;
  })()`);
  await a.js(`openBoard(${J(ids.mix)}); true`);
  check(await settled(a), "the mixed board");
  const cells = await a.js(`Object.fromEntries([...document.querySelectorAll(".mboard .bd-el")].map((e) => [e.dataset.el, {
    cls: e.className, text: e.textContent.trim(), trash: !!e.querySelector(".bd-trash"), kind: ((b) => b ? (b.querySelector("svg") ? b.querySelector("svg").dataset.i + " " : "") + b.textContent : "")(e.querySelector(".bd-kind")).trim(), img: !!e.querySelector(".bd-prev"),
    rot: e.style.transform, flip: (e.querySelector(".bd-pic") || { style: {} }).style.transform, gray: (e.querySelector(".bd-pic") || { style: {} }).style.filter }]))`);
  check(/bd-gone/.test(cells.gone.cls) && cells.gone.text === "삭제된 아이템", "deleted for good: a cell that says 삭제된 아이템", cells.gone);
  check(cells.trash.trash && cells.trash.img, "in the trash: still shown, with a trash mark", cells.trash);
  check(/bd-hidden/.test(cells.secret.cls) && cells.secret.text === "" && !cells.secret.img, "behind a closed lock: an empty cell, no words", cells.secret);
  check(cells.vid.kind === "play" && cells.gif.kind === "GIF" && cells.aud.kind === "" && /MP3/.test(cells.aud.text), "video and GIF badges; an audio element has no preview but a note, its type and name", [cells.vid.kind, cells.gif.kind, cells.aud]);
  check(cells.p1.rot === "rotate(15deg)" && cells.p1.flip === "scale(-1, 1)" && cells.p2.gray === "grayscale(1)", "rotation, flip and grey", [cells.p1.rot, cells.p1.flip, cells.p2.gray]);
  check(/bd-txt/.test(cells.txt.cls) && cells.txt.text.startsWith("손 모양"), "a text element", cells.txt);
  await shot("phone-5-mixed");
  const gif = await boxOf(a, "gif");
  await io.double(gif.cx, gif.cy);
  await settled(a);
  check(await a.js(`!BOARD.nodes.get("gif").orig`), "a GIF stays the still preview however large");
  await a.js(`DS.edit([${J(ids.pics[0])}], { trash: true }).then(() => true)`);
  await io.key("Escape", "Escape", 27);
  await io.key(" ", "Space", 32, " ");
  check(await a.until(`!!document.querySelector('.mboard .bd-el[data-el="p0"] .bd-trash')`, 8000), "a change of the library shows while the board is open");
  await a.js(`DS.edit([${J(ids.pics[0])}], { trash: false }).then(() => true)`);
  await a.until(`!document.querySelector('.mboard .bd-el[data-el="p0"] .bd-trash')`, 8000);

  // ---------------------------------------------------------------- 7. originals not on this device
  console.log("7: originals from a peer");
  await a.js(`(() => {
    const away = new Set(${J(ids.pics.slice(0, 2))}), real = DS.original, peer = DS.anyPeer, fetch = DS.fetchOriginal;
    window.__f = { calls: [], active: 0, max: 0, done: [] };
    DS.anyPeer = () => true;
    DS.original = (it) => (away.has(it.id) ? Promise.reject(Object.assign(new Error("away"), { code: "NotHere" })) : real(it));
    DS.fetchOriginal = (it, on) => {
      __f.calls.push(it.id); __f.max = Math.max(__f.max, ++__f.active); on("fetching", {});
      const p = new Promise((r) => __f.done.push(() => { away.delete(it.id); __f.active--; r(); }));
      p.cancel = () => {};
      return p;
    };
    window.__restore = () => { DS.original = real; DS.anyPeer = peer; DS.fetchOriginal = fetch; };
    return true;
  })()`);
  // Zoom so that p0 and p1 (both away) are on screen and large.
  await a.js(`(() => { const b = BOARD, s = 2.8; b.cam = { s, x: b.vw / 2 - 400 * s, y: b.vh / 2 - 300 * s }; boardSettle(b); return true; })()`); // p0's lower right corner in the middle
  check(await a.until(`__f.calls.length === 1`, 8000), "an original not here is asked from a peer");
  await wait(600);
  const mid = await a.js(`({ calls: __f.calls.length, mark: document.querySelectorAll(".mboard .bd-net").length, prev: !!document.querySelector('.mboard .bd-el[data-el="p0"] .bd-prev[src]'), full: document.querySelectorAll('.mboard .bd-el[data-el="p0"].bd-full, .mboard .bd-el[data-el="p1"].bd-full').length })`);
  check(mid.calls === 1 && mid.mark === 1 && mid.prev && mid.full === 0, "one at a time, a mark on it, the preview meanwhile", mid);
  await shot("phone-6-fetching");
  await a.js(`__f.done.shift()(); true`);
  check(await a.until(`__f.calls.length === 2 && document.querySelectorAll(".mboard .bd-full").length >= 1`, 8000), "it arrives and shows; then the next is asked");
  await a.js(`__f.done.shift()(); true`);
  check(await a.until(`!!document.querySelector('.mboard .bd-el[data-el="p0"].bd-full') && !!document.querySelector('.mboard .bd-el[data-el="p1"].bd-full') && !document.querySelector(".mboard .bd-net")`, 8000), "both in, no mark left");
  check(await a.js(`__f.max === 1`), "never two at once");
  await a.js(`__restore(); true`);
  await a.js(`document.querySelector("#bd-back").click(); true`);
  check(await a.until(`!BOARD`, 8000), "← closes the board");

  // ---------------------------------------------------------------- 8. from the viewer
  console.log("8: a board in the viewer");
  await a.until(`!!document.querySelector("#grid .card")`, 8000);
  await a.js(`(() => { const i = S.list.findIndex((x) => x.id === ${J(ids.big)}); const j = S.list.findIndex((x) => !x.board && Math.abs(S.list.indexOf(x) - i) === 1); openViewer(j >= 0 ? j : S.list.findIndex((x) => !x.board)); return true; })()`);
  await a.until(`!!document.querySelector(".viewer")`, 8000);
  const slide = await a.js(`(() => { const x = document.querySelector('.viewer [data-board]'); return x ? { id: x.dataset.board, label: x.textContent } : null; })()`);
  check(!!slide && slide.label === "보드 열기", "a board next to the picture is a slide with 보드 열기", slide);
  if (slide) {
    await a.js(`document.querySelector('.viewer [data-board="' + ${J(slide.id)} + '"]').click(); true`);
    check(await a.until(`!!BOARD && BOARD.root.dataset.state === "ready"`, 10000), "…which opens the board over the viewer");
    await a.js(`history.back(); true`);
    check(await a.until(`!BOARD && !!document.querySelector(".viewer") && document.body.style.overflow === "hidden"`, 8000), "back: the viewer again");
  }
  await a.js(`history.back(); true`);
  await a.until(`!document.querySelector(".viewer")`, 8000);

  check((await a.js(`__csp`)).length === 0, "no CSP violations", await a.js(`__csp`));
  check(a.errors.length === 0, "no page errors", a.errors);

  // ================================================================ B. the desktop
  console.log("B: the desktop's screens");
  const base = (o) => ({ ext: "", mime: "", size: 0, width: 0, height: 0, tags: [], folders: [], annotation: "", url: "", star: 0, palette: [], added: 1763000000000, modified: 1763000000000, deleted: false, has_thumb: false, members: [], file: true, ...o });
  const PICS = Array.from({ length: 12 }, (_, i) => base({ id: "p" + i, name: "pose " + (i + 1), ext: "jpg", mime: "image/jpeg", size: 900000, width: i % 3 === 2 ? 1500 : 2400, height: i % 3 === 2 ? 2000 : 1800, has_thumb: true, added: 1763000000000 + i }));
  const elements = {};
  PICS.forEach((p, i) => { elements["e" + i] = { t: "img", src: p.id, x: (i % 4) * 3200 + (i % 2) * 150, y: Math.floor(i / 4) * 3400 + (i % 3) * 180, w: p.width > p.height ? 3000 : 2200, ar: Math.round((p.height / p.width) * 10000), z: "a" + String(i).padStart(2, "0"), ...(i === 5 ? { r: 800 } : {}) }; });
  elements.note = { t: "txt", text: "손 모양 · 무게 중심", x: 3200, y: -900, w: 6000, size: 420, bg: true, z: "b0" };
  elements.gone = { t: "img", src: "deleted", x: 12900, y: 200, w: 2400, ar: 12000, z: "b1" };
  const BOARDS = base({ id: "brd", name: "포즈 참고 보드", ext: "board", mime: "application/x-gleanash-board", added: 1763000100000, file: false, board: { n: 14, bbox: [0, -900, 15300, 11000], rev: "r1" } });
  const TRANSPORT = `
  window.__cmds = []; window.__listeners = {}; window.__shell = [];
  window.__items = ${J([...PICS, BOARDS])};
  window.__TAURI__ = {
    core: { invoke: async (cmd, payload) => {
      if (cmd !== "gl") { if (payload && payload.op) window.__shell.push(payload.op); return { maximized: false, on_top: false, focused: true, demo: false }; }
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
          case "board_thumb": return { data: window.__kept || null };
          case "board_thumb_put": window.__kept = env.data; window.__put = { id: env.id, refs: env.refs }; return { ok: true };
          case "board_get": return { id: env.id, v: 1, elements: ${J(elements)}, refs: ${J(Object.fromEntries(PICS.map((p, i) => ["e" + i, p.id])))}, used: 14, board: ${J(BOARDS.board)} };
          case "list": { const sel = items.slice().sort((a, b) => b.added - a.added); return { rev: 1, total: sel.length, offset: env.offset || 0, items: sel.slice(env.offset || 0, (env.offset || 0) + env.limit) }; }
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
  check(await d.until(`!!document.querySelector('#grid .card[data-id="brd"] .badge')`, 20000), "the desktop grid");
  // The shell's media addresses do not exist here: drawn pictures stand in for previews and originals.
  await d.js(DRAW);
  await d.js(`(async () => {
    const urls = {};
    for (let i = 0; i < 12; i++) { const it = __items[i]; urls[it.id] = { thumb: URL.createObjectURL(await __draw(it.name, i * 31, Math.round(it.width / 3.75), Math.round(it.height / 3.75))), orig: URL.createObjectURL(await __draw(it.name, i * 31, it.width, it.height)) }; }
    DS.thumb = (it) => (urls[it.id] ? urls[it.id].thumb : null);
    DS.original = async (it) => ({ url: urls[it.id].orig, done() {} });
    refresh();
    return true;
  })()`);
  await wait(600);
  check(await d.js(`((b) => b ? (b.querySelector("svg") ? b.querySelector("svg").dataset.i + " " : "") + b.textContent : "")(document.querySelector('#grid .card[data-id="brd"] .badge')) === "board 보드 · 14"`), "the badge on the desktop's card");
  // (the first drawing ran before the stand-in previews: the shell has no media address here, so its elements wait)
  await d.js(`(window.__listeners["gl:event"] || []).forEach((fn) => fn({ payload: { ev: "blob", id: "p0" } })); true`);
  check(await d.until(`!!document.querySelector('#grid .card[data-id="brd"] .bthumb img') && !!window.__put && BT.cache.get("brd").wait.size === 0`, 15000), "the desktop's card shows the board's picture");
  const put = await d.js(`(() => { const b = Uint8Array.from(atob(__kept), (c) => c.charCodeAt(0)); const k = boardThumbUnpack(b); return { id: __put.id, refs: __put.refs.length, rev: k.head.rev, wait: k.head.wait, jpeg: k.picture[0] === 0xff && k.picture[1] === 0xd8 }; })()`);
  check(put.id === "brd" && put.refs === 12 && put.rev === "r1" && put.wait.length === 0 && put.jpeg, "…and hands it to the shell to keep, with its rev and the 12 entries it was drawn from", put);
  await dshot("desktop-1-grid");
  const bc = await d.js(`(() => { const r = document.querySelector('#grid .card[data-id="brd"]').getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; })()`);
  await dio.double(bc[0], bc[1]);
  check(await d.until(`!!BOARD && BOARD.root.dataset.state === "ready"`, 8000), "a double click on the card opens the board");
  await settled(d);
  const bar = await d.js(`({ top: document.querySelector(".mboard .bd-top").getBoundingClientRect().top, drag: !!document.querySelector(".mboard .bd-drag"), cap: !!document.querySelector(".d-caption"), viewer: !!document.querySelector(".viewer"), n: document.querySelectorAll(".mboard .bd-el").length })`);
  check(bar.top === 40 && bar.drag && !bar.viewer && bar.n === 14, "the bar under the window's top strip, 14 elements", bar);
  await dio.mouse("mousePressed", 640, 20); await dio.mouse("mouseReleased", 640, 20);
  check(await d.until(`__shell.includes("drag")`, 4000), "the top strip moves the window");
  await dshot("desktop-2-board");
  const start = await cam(d);
  const e1 = await boxOf(d, "e1");
  await dio.drag(e1.cx, e1.cy, e1.cx + 90, e1.cy + 40, "right");
  await settled(d);
  const moved = await cam(d);
  check(near(moved.x - start.x, 90, 1) && near(moved.y - start.y, 40, 1) && (await d.js(`!document.querySelector(".d-menu")`)), "a right drag pans and opens no menu", [moved.x - start.x, moved.y - start.y]);
  const e1b = await boxOf(d, "e1");
  await dio.click(e1b.cx, e1b.cy, "right");
  check(await d.until(`!!document.querySelector(".d-menu")`, 4000), "a right click opens the element's menu");
  const items = await d.js(`[...document.querySelectorAll(".d-menu .mi .lbl")].map((x) => x.textContent)`);
  check(J(items) === J(["아이템 열기", "복사", "여기에 맞추기", "흑백", "맨 앞으로", "맨 뒤로", "좌우로 뒤집기", "상하로 뒤집기", "보드에서 빼기", "실행 취소", "다시 실행", "모두 선택", "선택 해제", "전체 보기", "전체 흑백", "캔버스 잠금", "항상 위에", "클릭 통과", "보드 닫기"]), "…the element's, the board's and the window's entries", items);
  await dshot("desktop-3-menu");
  await d.js(`[...document.querySelectorAll(".d-menu .mi")].find((x) => /여기에 맞추기/.test(x.textContent)).click(); true`);
  await settled(d);
  const fitted = await boxOf(d, "e1");
  check(near(fitted.cx, 640, 2) && (near(fitted.w, 1248, 2) || fitted.h > 600), "여기에 맞추기 fits the element", fitted);
  check(await d.until(`!!document.querySelector('.mboard .bd-el[data-el="e1"].bd-full')`, 8000), "…and shows its original");
  await dshot("desktop-4-zoomed");
  await dio.move(640, 450);
  await dio.key("Enter", "Enter", 13, "\r");
  check(await d.until(`!!document.querySelector(".viewer") && document.querySelector(".viewer").dataset.id === "p1"`, 8000), "Enter opens the selected item");
  await dio.key("ArrowRight", "ArrowRight", 39);
  check(await d.until(`document.querySelector(".viewer").dataset.id !== "p1"`, 4000), "…whose arrows walk the board's items", await d.js(`document.querySelector(".viewer").dataset.id`));
  await dio.key("Escape", "Escape", 27);
  check(await d.until(`!document.querySelector(".viewer") && !!BOARD`, 4000), "Esc: back to the board");
  await dio.key("Escape", "Escape", 27);
  check(await d.js(`!!BOARD && BOARD.sel.size === 0`), "the next Esc only gives up the selection");
  await dio.key(" ", "Space", 32, " ");
  await settled(d);
  check(near((await cam(d)).s, start.s, start.s / 100), "Space fits everything", (await cam(d)).s);
  await d.js(`(window.__listeners["gl:event"] || []).forEach((fn) => fn({ payload: { ev: "library", full: true, rev: 9, items: [] } })); true`);
  await wait(500);
  check(await d.js(`!!BOARD && document.querySelectorAll(".mboard .bd-el").length === 14`), "a library event keeps the board and its camera");
  await dio.key("Escape", "Escape", 27);
  await wait(300);
  check(await d.js(`!!BOARD`) && await d.js(`/Esc/.test(document.querySelector("#toast").textContent)`), "one Esc only says that another one closes");
  await dio.key("Escape", "Escape", 27);
  check(await d.until(`!BOARD && !document.querySelector(".mboard")`, 4000), "the second Esc closes the board");
  check(await d.js(`!__cmds.includes("board_edit") && !__cmds.includes("edit")`), "nothing was written");
  check(d.errors.length === 0, "no page errors (desktop)", d.errors);
} catch (e) {
  console.error(e);
  fails++;
} finally {
  await br.close();
  srv.close();
  await rmrf(tmp);
}
console.log(fails ? `FAILED: ${fails}` : "all ok");
process.exit(fails ? 1 : 0);
