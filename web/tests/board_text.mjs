// The mood board screen: text, grey and the canvas lock, in
// real headless Edge. The app as deployed (core.wasm in the page, a real library) and a local relay for the second session.
//
// A. typing, a mouse and keys: T adds a text, Korean typed through an input method's composition (keys during it do
//    nothing), nothing written while typing, one commit at the end; size, colour, background; double click and Enter
//    edit it again; undo / redo; an empty one goes; a press outside, a hidden page and closing keep what was typed
// B. grey: Alt+G on the selected pictures (the element's `gray`), Ctrl+Alt+G on everything (this device only, written
//    nowhere), and the card's picture shows the text and the grey
// C. the canvas lock: nothing selected, moved, changed or typed; the camera, the menu and 아이템 열기 still work; kept
//    on this device over a reload
// D. a phone's width: the bar's text button, the strip, double tap, grey, lock from ⋯ and unlock from the bar
// E. two sessions: the text and the grey sync; a change that arrives while one is typed in leaves the caret
// F. the desktop's screens (a fake `window.__TAURI__`): Ctrl+N, the two top buttons, the menu
//  Screenshots: `--shots=<dir>`.
//
//   node web/tests/board_text.mjs [browser.exe] [--port 8875] [--shots=dir]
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
const PORT = +(argv.indexOf("--port") >= 0 ? argv[argv.indexOf("--port") + 1] : 8875);
if (SHOTS) fs.mkdirSync(SHOTS, { recursive: true });
const PW = "board text password";
const J = JSON.stringify;
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 700))); if (!ok) fails++; return ok; };
const near = (x, y, e = 2) => Math.abs(x - y) <= e;

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-boardt-"));
const OUT = path.join(tmp, "dist");
const relayUrl = `ws://127.0.0.1:${PORT}`;
const built = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${OUT}`, `--relay=${relayUrl}`], { encoding: "utf8" });
if (built.status !== 0) { console.error(built.stderr); process.exit(1); }

const DRAW = `window.__draw = async (label, hue, w, h) => {
  const cv = document.createElement("canvas"); cv.width = w; cv.height = h;
  const g = cv.getContext("2d"), gr = g.createLinearGradient(0, 0, w, h);
  gr.addColorStop(0, "hsl(" + hue + " 65% 40%)"); gr.addColorStop(1, "hsl(" + (hue + 40) + " 70% 62%)");
  g.fillStyle = gr; g.fillRect(0, 0, w, h);
  g.fillStyle = "hsl(" + (hue + 180) + " 70% 70%)"; g.beginPath(); g.arc(w * .72, h * .34, Math.min(w, h) * .18, 0, 7); g.fill();
  g.fillStyle = "#fff"; g.font = "bold " + Math.round(h / 5) + "px sans-serif"; g.fillText(label, w * .08, h * .84);
  return new Promise((r) => cv.toBlob(r, "image/jpeg", .85));
}; true`;

/** Mouse, touch, keys and an input method through the DevTools protocol. `mod`: Alt 1, Ctrl 2, Shift 8. */
function input(a) {
  const mouse = (type, x, y, extra = {}) => a.s("Input.dispatchMouseEvent", { type, x, y, button: "left", buttons: type === "mouseReleased" ? 0 : 1, clickCount: 1, ...extra });
  const touch = (type, points, timestamp) => a.s("Input.dispatchTouchEvent", { type, touchPoints: points.map(([x, y], id) => ({ x, y, id })), timestamp });
  // `commands`: macOS gets its editing commands from the key bindings of the real window, which a synthetic key does not reach (Ctrl+A is
  // "go to the line's start" there, ⌘A selects all): say the command. Windows does not need it.
  const key = async (k, code, vk, modifiers = 0, text, commands) => {
    await a.s("Input.dispatchKeyEvent", { type: text ? "keyDown" : "rawKeyDown", key: k, code, windowsVirtualKeyCode: vk, modifiers, text, ...(commands && process.platform === "darwin" ? { commands } : {}) });
    await a.s("Input.dispatchKeyEvent", { type: "keyUp", key: k, code, windowsVirtualKeyCode: vk, modifiers });
  };
  const insert = (text) => a.s("Input.insertText", { text });
  const composing = (text) => a.s("Input.imeSetComposition", { text, selectionStart: text.length, selectionEnd: text.length });
  return {
    mouse, touch, key, insert, composing,
    /** A Hangul word typed syllable by syllable, each through its composition steps. */
    async hangul(syllables) {
      for (const steps of syllables) { for (const s of steps) await composing(s); await insert(steps[steps.length - 1]); }
    },
    async click(x, y, mod = 0, button = "left", count = 1) {
      await mouse("mousePressed", x, y, { button, buttons: button === "right" ? 2 : 1, modifiers: mod, clickCount: count });
      await mouse("mouseReleased", x, y, { button, modifiers: mod, clickCount: count });
    },
    async dblclick(x, y) { await this.click(x, y); await this.click(x, y, 0, "left", 2); },
    async drag(x0, y0, x1, y1) {
      await mouse("mousePressed", x0, y0);
      for (let i = 1; i <= 8; i++) await mouse("mouseMoved", x0 + ((x1 - x0) * i) / 8, y0 + ((y1 - y0) * i) / 8);
      await mouse("mouseReleased", x1, y1);
    },
    // A touch gesture's events go out together, not one round trip each, and a tap's carry their own times: on a loaded
    // machine (a full sweep) the wait between round trips passed the board's long press (450 ms) and double tap (300 ms),
    // so a tap held became a menu whose entry the next tap pressed. The browser still dispatches them in order.
    tap(x, y) { const t = Date.now() / 1000; return Promise.all([touch("touchStart", [[x, y]], t), touch("touchEnd", [], t + 0.05)]); },
    dtap(x, y) {
      const t = Date.now() / 1000;
      return Promise.all([touch("touchStart", [[x, y]], t), touch("touchEnd", [], t + 0.05), touch("touchStart", [[x, y]], t + 0.15), touch("touchEnd", [], t + 0.2)]);
    },
    finger(x0, y0, x1, y1) {
      const sent = [touch("touchStart", [[x0, y0]])]; // (sent in this order)
      for (let i = 1; i <= 8; i++) sent.push(touch("touchMove", [[x0 + ((x1 - x0) * i) / 8, y0 + ((y1 - y0) * i) / 8]]));
      sent.push(touch("touchEnd", []));
      return Promise.all(sent);
    },
    /** The keydown an input method's own key gives while it composes. */
    process: (code) => a.s("Input.dispatchKeyEvent", { type: "rawKeyDown", key: "Process", code, windowsVirtualKeyCode: 229 }),
  };
}
const ALT = 1, CTRL = 2, SHIFT = 8;
const keys = (io) => ({
  esc: () => io.key("Escape", "Escape", 27), del: () => io.key("Delete", "Delete", 46), back: () => io.key("Backspace", "Backspace", 8),
  space: () => io.key(" ", "Space", 32, 0, " "), enter: () => io.key("Enter", "Enter", 13, 0, "\r"), done: () => io.key("Enter", "Enter", 13, CTRL),
  t: () => io.key("t", "KeyT", 84, 0, "t"), addText: () => io.key("n", "KeyN", 78, CTRL),
  undo: () => io.key("z", "KeyZ", 90, CTRL), redo: () => io.key("Z", "KeyZ", 90, CTRL | SHIFT), all: () => io.key("a", "KeyA", 65, CTRL, undefined, ["selectAll"]),
  gray: () => io.key("g", "KeyG", 71, ALT), grayAll: () => io.key("g", "KeyG", 71, ALT | CTRL), lock: () => io.key("r", "KeyR", 82, CTRL),
  flipH: () => io.key("H", "KeyH", 72, ALT | SHIFT),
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
const boxOf = (a, eid) => a.js(`(() => { const n = document.querySelector('.mboard .bd-el[data-el="' + ${J(eid)} + '"]'); if (!n) return null; const r = n.getBoundingClientRect(); return { x: r.x, y: r.y, w: r.width, h: r.height, cx: r.x + r.width / 2, cy: r.y + r.height / 2 }; })()`);
const sel = (a) => a.js(`[...BOARD.sel].sort()`);
const stored = (a, id) => a.js(`(async () => { await boardWrites; return (await DS.boardGet(${J(id)})).elements; })()`);
const shown = (a) => a.js(`Object.fromEntries(BOARD.els.map((el) => [el.id, boardNorm(el.e)]))`);
const spy = (a) => a.js(`(() => { if (!window.__real) { window.__real = DS.boardEdit; DS.boardEdit = (id, put, del) => { __edits.push({ put: Object.keys(put || {}).sort(), del: [...(del || [])].sort() }); return __real(id, put, del); }; } window.__edits = []; return true; })()`);
const edits = (a) => a.js(`__edits`);
// (the batch is written 1 s after the last change: a loaded page may take longer to get there)
const saved = async (a) => { await wait(1500); await a.until(`!BOARD || !BOARD.pending.size`, 20000); await a.js(`boardWrites.then(() => true)`); await wait(300); };
const sorted = (o) => (o && typeof o === "object" && !Array.isArray(o) ? Object.fromEntries(Object.keys(o).sort().map((k) => [k, sorted(o[k])])) : o);
const same = (x, y) => J(sorted(x)) === J(sorted(y));
/** The editing as the page has it: the words in the box, whether it has the keys, the element id. */
const editing = (a) => a.js(`BOARD && BOARD.edit ? { id: BOARD.edit.id, words: BOARD.edit.node.text.innerText, focus: document.activeElement === BOARD.edit.node.text, mode: BOARD.edit.node.text.contentEditable } : null`);
const texts = (els) => Object.entries(els).filter(([, e]) => e.t === "txt");
const filterOf = (a, eid, part = ".bd-pic") => a.js(`getComputedStyle(document.querySelector('.mboard .bd-el[data-el="' + ${J(eid)} + '"] ${part}')).filter`);
const strip = (a, act) => a.js(`document.querySelector('.mboard .bd-style ${act}').click(); true`);

const srv = await serveDist(OUT);
const relay = await startRelay({ port: PORT });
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
  await a.js(`document.querySelector("#lib-name").value = "글"; document.querySelector("#pw").value = ${J(PW)}; document.querySelector("#pw2").value = ${J(PW)}; document.querySelector("#lb").click()`);
  check(await a.until(`!!document.querySelector("#fab")`, 60000), "library created");
  await a.js(DRAW);
  const ids = await a.js(`(async () => {
    const out = { pics: [] };
    for (let i = 0; i < 3; i++) {
      const blob = await __draw("pic" + i, [0, 120, 220][i], 1200, 900), file = new File([blob], "pic" + i + ".jpg", { type: "image/jpeg" });
      out.pics.push(await addLocalFile(file, {}, await makePreview(file)));
    }
    await refreshLib();
    out.board = await DS.boardNew("글 연습", null, []);
    const put = {};
    for (let i = 0; i < 3; i++) put["e" + i] = { t: "img", src: out.pics[i], x: i * 4000, y: 0, w: 3000, z: "a" + i };
    await DS.boardEdit(out.board, put, []);
    await refreshLib();
    return out;
  })()`);
  check(ids && ids.board && ids.pics.length === 3, "three pictures and a board of them", ids);
  const first = await stored(a, ids.board);
  const open = async (tab) => { await tab.js(`openBoard(${J(ids.board)}); true`); return settled(tab); };
  const close = async (tab) => { await tab.js(`closeLayer(BOARD.root); true`); return tab.until(`!BOARD`, 8000); };

  // ================================================================ A. typing
  console.log("A1: a new text, Korean through an input method");
  check(await open(a), "the board opens");
  await spy(a);
  await a.js(`window.__keys = []; window.addEventListener("keydown", (e) => __keys.push([e.key, e.isComposing, e.keyCode]), true); true`);
  await io.mouse("mouseMoved", 200, 560, { button: "none", buttons: 0 });
  await k.t();
  let ed = await editing(a);
  check(ed && ed.focus && ed.words.trim() === "" && ed.mode === "plaintext-only", "T: a text with the caret in it", ed);
  check(await a.js(`!document.querySelector(".mboard .bd-style").hidden && getComputedStyle(document.querySelector(".mboard .bd-bar")).display === "none" && document.querySelector(".mboard .bd-frame").hidden`), "the strip shows; no bar, no handles while typing");
  const tid = ed.id;
  let box = await boxOf(a, tid);
  check(near(box.x, 200, 8) && near(box.cy, 560, 12), "…where the mouse was", box);
  await io.composing("ㅅ");
  await io.composing("소");
  await io.composing("손");
  // While the syllable is composed: the keys an input method sends change nothing of the board.
  await io.process("Escape");
  await io.process("Enter");
  await io.process("Delete");
  await io.process("KeyR");
  ed = await editing(a);
  check(ed && ed.words === "손" && !(await a.js(`BOARD.locked`)), "keys during the composition: still typing, nothing locked or removed", ed);
  await io.insert("손");
  await k.space();
  await io.hangul([["ㅁ", "모"], ["ㅇ", "야", "양"]]);
  await k.enter();
  await io.hangul([["ㅇ", "여", "연"], ["ㅅ", "스", "습"]]);
  await k.space(); await k.t(); await k.back(); await k.back(); await k.del();
  // The board's own shortcuts (arrange, group, align, lock) are not the board's while typing.
  const still = J(await a.js(`BOARD.els.filter((el) => el.e.t === "img").map((el) => [el.id, el.e.x || 0, el.e.y || 0, el.e.g || ""])`));
  for (const [key, code, vk, mod] of [["p", "KeyP", 80, CTRL], ["g", "KeyG", 71, CTRL], ["a", "KeyA", 65, CTRL | ALT], ["r", "KeyR", 82, CTRL | ALT], ["ArrowDown", "ArrowDown", 40, CTRL], ["r", "KeyR", 82, CTRL]]) await io.key(key, code, vk, mod);
  check(J(await a.js(`BOARD.els.filter((el) => el.e.t === "img").map((el) => [el.id, el.e.x || 0, el.e.y || 0, el.e.g || ""])`)) === still && !(await a.js(`BOARD.locked`)), "Ctrl+P, Ctrl+G, Ctrl+Alt+A/R, Ctrl+arrow and Ctrl+R while typing: nothing arranged, grouped or locked");
  await wait(1400);
  ed = await editing(a);
  check(ed && ed.words.replace(/\n$/, "") === "손 모양\n연습" && ed.focus, "typed: syllables, Space, Enter for a new line; Delete and T stay in the text", ed);
  check((await edits(a)).length === 0 && !(await stored(a, ids.board))[tid], "nothing is written while typing", await edits(a));
  await k.esc();
  check(!(await editing(a)) && (await a.js(`!!BOARD`)) && J(await sel(a)) === J([tid]), "Esc ends it: the text stays selected, the board open", await sel(a));
  await saved(a);
  let now = await stored(a, ids.board);
  const s0 = await a.js(`BOARD.cam.s`);
  check(J(await edits(a)) === J([{ put: [tid], del: [] }]), "one commit", await edits(a));
  check(now[tid] && now[tid].t === "txt" && now[tid].text === "손 모양\n연습" && near(now[tid].size, 200 / s0, 2), "…the words, letters 20 px on screen", now[tid]);
  const lines = (e) => (e.w * e.ar) / 10000 / (e.size * 1.4);
  check(near(lines(now[tid]), 2, 0.1) && now[tid].w > now[tid].size * 3 && now[tid].w < now[tid].size * 8, "…a box that fits two lines of words", [now[tid], lines(now[tid])]);

  console.log("A2: size, colour, background");
  await spy(a);
  const t0 = now[tid];
  await strip(a, '[data-c="5"]');
  await strip(a, '[data-s="bg"]');
  await strip(a, '[data-s="up"]');
  await saved(a);
  now = await stored(a, ids.board);
  check(now[tid].color === 5 && now[tid].bg === true && now[tid].size === Math.round(t0.size * 1.25) && near(now[tid].w, t0.w * 1.25, 2) && now[tid].ar === t0.ar && now[tid].x === t0.x && now[tid].y === t0.y, "colour, background, larger letters (the box grows with them)", [t0, now[tid]]);
  check((await edits(a)).length === 1, "within a second: one commit", await edits(a));
  check(await a.js(`(() => { const x = document.querySelector('.mboard .bd-el[data-el="${tid}"] .bd-text'); return x.classList.contains("bg") && x.style.color === "rgb(100, 181, 246)" && document.querySelector('.mboard .bd-style [data-c="5"]').getAttribute("aria-pressed") === "true" && document.querySelector('.mboard .bd-style [data-s="done"]').hidden; })()`), "…drawn so, and the strip says so");
  await k.undo(); await k.undo(); await k.undo();
  await saved(a);
  check(same((await stored(a, ids.board))[tid], t0), "three undos: as typed", (await stored(a, ids.board))[tid]);
  await k.redo(); await k.redo(); await k.redo();
  await saved(a);
  const styled = (await stored(a, ids.board))[tid];
  check(styled.color === 5 && styled.size === now[tid].size, "redo", styled);

  console.log("A3: editing it again");
  await k.esc();
  check(await a.js(`document.querySelector(".mboard .bd-style").hidden`), "no strip without a selected text");
  await spy(a);
  box = await boxOf(a, tid);
  await io.dblclick(box.cx, box.cy);
  ed = await editing(a);
  check(ed && ed.id === tid && ed.focus, "a double click types in it again", ed);
  await k.done();
  await saved(a);
  check(!(await editing(a)) && (await edits(a)).length === 0, "ended without a change: nothing written", await edits(a));
  await k.enter();
  check(!!(await editing(a)), "Enter on the selected text does too");
  await io.insert(" 다시 해 보기");
  await strip(a, '[data-c="1"]');
  check((await editing(a)).focus, "a colour while typing keeps the caret");
  await io.insert("!");
  await k.done();
  await saved(a);
  now = await stored(a, ids.board);
  check(now[tid].text === "손 모양\n연습 다시 해 보기!" && now[tid].color === 1 && (await edits(a)).length === 1, "Ctrl+Enter: the added words and colour in one commit", [now[tid], await edits(a)]);
  check(now[tid].w > styled.w && near(lines(now[tid]), 2, 0.1), "…the box followed the words", [styled.w, now[tid].w]);
  await k.undo();
  await saved(a);
  check(same((await stored(a, ids.board))[tid], styled), "one undo: all of that editing back", (await stored(a, ids.board))[tid]);
  await k.redo();
  await saved(a);

  console.log("A4: an empty text; leaving the editing");
  await k.esc();
  await spy(a);
  await io.mouse("mouseMoved", 700, 600, { button: "none", buttons: 0 });
  await k.t();
  await k.esc();
  await saved(a);
  check(texts(await shown(a)).length === 1 && (await edits(a)).length === 0, "a new text left empty is not added", await edits(a));
  await k.t();
  await io.composing("ㅎ");
  await io.composing("하");
  await io.composing("한");
  await io.click(40, 150); // a press outside while the syllable is still composed
  check(!(await editing(a)) && (await sel(a)).length === 0, "a press outside ends the editing", [await editing(a), await sel(a)]);
  await saved(a);
  now = await stored(a, ids.board);
  const han = texts(now).find(([id]) => id !== tid);
  check(han && han[1].text === "한" && (await edits(a)).length === 1, "…keeping the composed syllable", [texts(now), await edits(a)]);
  box = await boxOf(a, han[0]);
  await io.dblclick(box.cx, box.cy);
  await k.all();
  await k.del();
  await k.done();
  await saved(a);
  check(!(await stored(a, ids.board))[han[0]], "all its words deleted: the text leaves the board", await stored(a, ids.board));
  await k.undo();
  await saved(a);
  check((await stored(a, ids.board))[han[0]].text === "한", "…and undo brings it back");
  await k.undo(); // (the adding)
  await saved(a);
  await spy(a);
  await k.t();
  await io.insert("숨기기 전");
  await a.js(`Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "hidden" }); document.dispatchEvent(new Event("visibilitychange")); true`);
  await a.js(`boardWrites.then(() => true)`);
  ed = await editing(a);
  check((await edits(a)).length === 1 && ed && ed.focus && (await stored(a, ids.board))[ed.id].text === "숨기기 전", "a hidden page writes what is typed, and the typing goes on", [ed, await edits(a)]);
  await a.js(`delete document.visibilityState; true`);
  await wait(500);
  await io.insert(" 그리고 닫기");
  check((await editing(a)).words === "숨기기 전 그리고 닫기", "…after the board was read again too", await editing(a));
  const closing = ed.id;
  check(await close(a), "closed while typing");
  check((await stored(a, ids.board))[closing].text === "숨기기 전 그리고 닫기", "closing writes it", (await stored(a, ids.board))[closing]);
  await a.js(`DS.boardEdit(${J(ids.board)}, {}, [${J(closing)}]).then(() => refreshLib()).then(() => true)`);
  await open(a);
  const long = await a.js(`(() => { boardTextAdd(BOARD, { x: 100, y: 300 }); BOARD.edit.node.text.textContent = "가".repeat(2100); boardTextDone(BOARD); const e = BOARD.els.find((el) => el.e.t === "txt" && el.e.text.startsWith("가")); return { n: e.e.text.length, lines: (e.e.w * e.e.ar) / 10000 / (e.e.size * 1.4), w: e.e.w / e.e.size, toast: document.querySelector("#toast").textContent }; })()`);
  check(long.n === 2000 && long.toast === "텍스트는 2000자까지입니다" && long.w > 24 && long.w < 25 && long.lines > 50, "2000 characters at most; a long text wraps", long);
  await k.undo();
  await saved(a);

  // ================================================================ B. grey
  console.log("B: grey");
  check(await a.js(`!!BOARD`), "the board is still open");
  await a.js(`boardSelect(BOARD, []); true`);
  await a.js(`boardFit(BOARD, null); true`);
  await settled(a);
  await spy(a);
  const p0 = await boxOf(a, "e0"), p1 = await boxOf(a, "e1");
  await io.click(p0.cx, p0.cy);
  await io.click(p1.cx, p1.cy, SHIFT);
  await k.gray();
  await saved(a);
  now = await stored(a, ids.board);
  check(now.e0.gray === true && now.e1.gray === true && !now.e2.gray && J(await edits(a)) === J([{ put: ["e0", "e1"], del: [] }]), "Alt+G: the selected pictures' gray, one commit", [now.e0, await edits(a)]);
  check((await filterOf(a, "e0")) === "grayscale(1)" && (await filterOf(a, "e2")) === "none", "…drawn grey");
  await k.gray();
  await saved(a);
  now = await stored(a, ids.board);
  check(!now.e0.gray && !now.e1.gray, "again: colour", now.e0);
  await k.undo();
  await saved(a);
  await k.esc();
  const p2 = await boxOf(a, "e2");
  await io.click(p0.cx, p0.cy);
  await io.click(p2.cx, p2.cy, SHIFT);
  await k.gray();
  await saved(a);
  now = await stored(a, ids.board);
  check(now.e0.gray && now.e2.gray, "a mixed selection: all grey", [now.e0, now.e2]);
  await k.undo();
  await saved(a);
  await k.esc();
  await spy(a);
  await k.grayAll();
  check(await a.js(`BOARD.root.classList.contains("bd-gray")`) && (await filterOf(a, "e2")) === "grayscale(1)" && (await filterOf(a, tid, ".bd-text")) === "grayscale(1)", "Ctrl+Alt+G: everything grey");
  await saved(a);
  check((await edits(a)).length === 0 && !(await stored(a, ids.board)).e2.gray, "…written nowhere");
  await shot("text-2-grey-all");
  await close(a);
  await open(a);
  check(await a.js(`BOARD.gray && !BOARD.locked`), "opened again: still grey");
  await k.grayAll();
  check((await filterOf(a, "e2")) === "none", "and off");
  await io.click(1000, 700);
  box = await boxOf(a, "e2");
  await shot("text-1-colour-and-grey");
  await close(a);
  // The card: the text's colour and the grey pictures are in its picture.
  const card = await a.js(`(async () => {
    const c = await DS.boardGet(${J(ids.board)}), items = new Map();
    for (const x of Object.values(c.refs)) items.set(x, await DS.item(x));
    const { picture } = await boardThumbDraw(c, items), img = new Image();
    img.src = URL.createObjectURL(new Blob([picture], { type: "image/jpeg" })); await img.decode();
    const cv = document.createElement("canvas"); cv.width = img.width; cv.height = img.height;
    const g = cv.getContext("2d"); g.drawImage(img, 0, 0);
    const el = Object.values(c.elements).map((e) => ({ e, g: boardGeometry(e) }));
    const x0 = Math.min(...el.map((x) => x.g.x0)), y0 = Math.min(...el.map((x) => x.g.y0)), x1 = Math.max(...el.map((x) => x.g.x1)), y1 = Math.max(...el.map((x) => x.g.y1));
    const s = (640 - 16) / Math.max(x1 - x0, y1 - y0), ox = cv.width / 2 - ((x0 + x1) / 2) * s, oy = cv.height / 2 - ((y0 + y1) / 2) * s;
    // the most colourful pixel of a region (the spread of its channels)
    const spread = (b) => { const d = g.getImageData(Math.round(ox + b.x * s) + 2, Math.round(oy + b.y * s) + 2, Math.max(1, Math.round(b.w * s) - 4), Math.max(1, Math.round(b.h * s) - 4)).data; let m = 0; for (let i = 0; i < d.length; i += 4) m = Math.max(m, Math.max(d[i], d[i + 1], d[i + 2]) - Math.min(d[i], d[i + 1], d[i + 2])); return m; };
    const of = (id) => spread(boardGeometry(c.elements[id]));
    return { grey: of("e0"), colour: of("e2"), text: of(${J(tid)}) };
  })()`);
  check(card.grey < 24 && card.colour > 80 && card.text > 40, "the card's picture: the grey one grey, the others and the text's colour there", card);

  // ================================================================ C. the lock
  console.log("C: the canvas lock");
  await open(a);
  await spy(a);
  box = await boxOf(a, "e0");
  await io.click(box.cx, box.cy);
  await k.lock();
  check(await a.js(`BOARD.locked && BOARD.sel.size === 0 && document.querySelector(".mboard .bd-frame").hidden && BOARD.root.classList.contains("bd-locked")`), "Ctrl+R locks: the selection goes");
  check(await a.js(`J = [...document.querySelectorAll(".mboard .bd-bar [data-act]")].map((x) => x.dataset.act).join(), J`) === "unlock,more", "the bar: unlock and more");
  const before = await shown(a);
  const cam = () => a.js(`({ ...BOARD.cam })`);
  let c0 = await cam();
  await io.drag(box.cx, box.cy, box.cx + 60, box.cy + 30);
  await wait(300);
  let c1 = await cam();
  check(near(c1.x - c0.x, 60) && near(c1.y - c0.y, 30) && same(await shown(a), before), "a drag on a picture pans the camera, the picture stays", [c0, c1]);
  box = await boxOf(a, "e0");
  await io.click(box.cx, box.cy);
  await k.all();
  check((await sel(a)).length === 0, "a click and Ctrl+A select nothing", await sel(a));
  await io.click(box.cx, box.cy);
  await k.del(); await k.undo(); await k.redo(); await k.gray(); await k.flipH(); await k.t(); await k.addText();
  await io.key("p", "KeyP", 80, CTRL); // 최적 배치 takes the whole board when nothing is selected
  await io.key("g", "KeyG", 71, CTRL);
  box = await boxOf(a, tid);
  await io.dblclick(box.cx, box.cy);
  await settled(a);
  check(!(await editing(a)) && same(await shown(a), before), "Delete, undo, grey, flip, T, Ctrl+N, Ctrl+P, Ctrl+G and a double click change and type nothing", await shown(a));
  check((await boxOf(a, tid)).w > box.w * 1.2, "…the double click zooms to it", [box.w, (await boxOf(a, tid)).w]);
  await k.space();
  await settled(a);
  c0 = await cam();
  await a.s("Input.dispatchMouseEvent", { type: "mouseWheel", x: 500, y: 400, deltaX: 0, deltaY: -200 });
  await settled(a);
  check((await cam()).s > c0.s * 1.2, "the wheel zooms");
  await k.space();
  await settled(a);
  box = await boxOf(a, "e1");
  await io.click(box.cx, box.cy, 0, "right");
  check(await a.until(`!!document.querySelector("#row-menu")`, 4000), "a right click: the menu");
  await wait(300);
  const rows = await a.js(`[...document.querySelectorAll("#row-menu .nav")].map((x) => x.textContent + (x.disabled ? " (off)" : ""))`);
  check(J(rows) === J(["아이템 열기", "여기에 맞추기", "실행 취소 (off)", "다시 실행 (off)", "모두 선택 (off)", "선택 (off)", "전체 보기", "전체 흑백", "캔버스 잠금", "보드 닫기"]), "…only looking", rows);
  await a.js(`history.back(); true`);
  await a.until(`!document.querySelector("#row-menu")`, 4000);
  await wait(300);
  await io.mouse("mouseMoved", box.cx, box.cy, { button: "none", buttons: 0 });
  await k.enter();
  check(await a.until(`!!document.querySelector(".viewer")`, 5000), "Enter opens the item under the mouse");
  await k.esc();
  await a.until(`!document.querySelector(".viewer")`, 5000);
  await saved(a);
  const locked = await edits(a);
  check(Array.isArray(locked) && locked.length === 0, "nothing written while locked", locked);
  await close(a);
  await a.go("/");
  check(await a.until(`!!document.querySelector("#fab") && !!S.lib && !!itemById(${J(ids.board)})`, 60000), "the page reloaded");
  await a.js(DRAW);
  await open(a);
  check(await a.js(`BOARD.locked && !BOARD.gray`), "still locked on this device");
  await a.js(`document.querySelector('.mboard .bd-bar [data-act="unlock"]').click(); true`);
  box = await boxOf(a, "e0");
  await io.click(box.cx, box.cy);
  check(!(await a.js(`BOARD.locked`)) && J(await sel(a)) === J(["e0"]), "unlocked: selects again", await sel(a));
  await close(a);
  check(await a.js(`localStorage.getItem("boardView") === "{}"`), "nothing kept for a board that is as usual", await a.js(`localStorage.getItem("boardView")`));
  check(a.errors.length === 0, "no page errors", a.errors);

  // ================================================================ D. a phone
  console.log("D: a phone's width");
  const W = 390, H = 844;
  await a.s("Emulation.setDeviceMetricsOverride", { width: W, height: H, deviceScaleFactor: 1, mobile: false });
  await a.s("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  await open(a);
  await spy(a);
  const bar = () => a.js(`[...document.querySelectorAll(".mboard .bd-bar [data-act]")].map((x) => x.dataset.act)`);
  const press = (act) => a.js(`document.querySelector('.mboard .bd-bar [data-act="${act}"]').click(); true`);
  const fits = (what) => a.js(`(() => { const r = document.querySelector(".mboard ${what}").getBoundingClientRect(); return r.left >= 0 && r.right <= innerWidth && [...document.querySelectorAll(".mboard ${what} button:not([hidden])")].every((b) => b.getBoundingClientRect().width >= 25); })()`);
  check(J(await bar()) === J(["add", "text", "undo", "redo", "more"]), "the bar: ＋, text, undo, redo, more", await bar());
  await press("text");
  ed = await editing(a);
  check(ed && ed.focus, "the text button types a new text", ed);
  const pid = ed.id;
  box = await boxOf(a, pid);
  check(box.y > 80 && box.y < H * 0.45, "…in the upper part, clear of a keyboard", box);
  await io.hangul([["ㅍ", "포"], ["ㅈ", "즈"]]);
  check(await fits(".bd-style"), "the strip fits a 390 px screen");
  await shot("text-3-phone-typing");
  // A phone's keyboard. The page shrinks under it (interactive-widget=resizes-content), as the emulated height does
  // here; the text stays between the strip at the top and the keyboard, and a text grown longer keeps its caret above it.
  const KB = 360;
  const keyboard = async (up) => {
    await a.s("Emulation.setDeviceMetricsOverride", { width: W, height: up ? H - KB : H, deviceScaleFactor: 1, mobile: false });
    await a.until(`BOARD.vh === ${up ? H - KB : H}`, 4000);
    await wait(100);
  };
  const room = () => a.js(`(() => {
    const r = BOARD.edit.node.text.getBoundingClientRect(), s = document.querySelector(".mboard .bd-style").getBoundingClientRect();
    const g = getSelection().getRangeAt(0).cloneRange(); g.collapse(false); const c = g.getBoundingClientRect();
    return { top: Math.round(r.top), bottom: Math.round(r.bottom), caret: Math.round(c.bottom), strip: Math.round(s.bottom), h: innerHeight,
      ok: r.top >= s.bottom && r.bottom <= innerHeight, caretOk: c.top >= s.bottom && c.bottom <= innerHeight };
  })()`);
  await keyboard(true);
  let rm = await room();
  check(rm.ok, "the keyboard up: the text between the strip and the keyboard", rm);
  for (let i = 0; i < 24; i++) { await io.key("Enter", "Enter", 13, 0, "\r"); await io.insert("줄" + i); }
  await wait(100);
  rm = await room();
  check(rm.caretOk, "…lines typed past it: the caret stays above the keyboard", rm);
  await keyboard(false);
  rm = await room();
  check(rm.caretOk, "the keyboard down: still in sight", rm);
  // (back to the two syllables: the commit below expects them)
  await a.js(`(() => { const x = BOARD.edit.node.text; x.textContent = "포즈"; const r = document.createRange(); r.selectNodeContents(x); r.collapse(false); getSelection().removeAllRanges(); getSelection().addRange(r); })()`);
  await strip(a, '[data-s="done"]');
  await saved(a);
  check((await stored(a, ids.board))[pid].text === "포즈" && J(await edits(a)) === J([{ put: [pid], del: [] }]), "완료: one commit", await edits(a));
  check(J(await bar()) === J(["undo", "redo", "front", "back", "remove", "edit", "more", "clear"]), "a selected text: the bar can edit it", await bar());
  await press("edit");
  check((await editing(a))?.id === pid, "고치기");
  await strip(a, '[data-s="done"]');
  await press("clear");
  box = await boxOf(a, pid);
  await io.dtap(box.cx, box.cy);
  check((await editing(a))?.id === pid, "a double tap types in it", await editing(a));
  await a.js(`BOARD.stage.focus(); true`);
  await io.tap(20, H - 160);
  check(!(await editing(a)), "a tap elsewhere ends it");
  await a.js(`boardFit(BOARD, null); true`);
  await settled(a);
  box = await boxOf(a, "e1");
  await io.tap(box.cx, box.cy);
  check(J(await bar()) === J(["undo", "redo", "gray", "front", "back", "remove", "open", "more", "clear"]) && await fits(".bd-bar"), "a selected picture: the bar has 흑백, all of it on screen", await bar());
  const wasGray = !!(await shown(a)).e1.gray;
  await press("gray");
  check(!!(await shown(a)).e1.gray === !wasGray, "흑백 turns it", (await shown(a)).e1);
  await press("gray");
  check(!!(await shown(a)).e1.gray === wasGray, "…and back", (await shown(a)).e1);
  await saved(a);
  const menu = async (label) => {
    await press("more");
    await a.until(`!!document.querySelector("#row-menu")`, 4000);
    await wait(300);
    await a.js(`[...document.querySelectorAll("#row-menu .nav")].find((x) => x.textContent === ${J(label)}).click(); true`);
    await a.until(`!document.querySelector("#row-menu")`, 4000);
    await wait(200);
  };
  await press("clear");
  await menu("캔버스 잠금");
  check(await a.js(`BOARD.locked`), "⋯ → 캔버스 잠금");
  const held = await shown(a);
  const cp = await a.js(`({ ...BOARD.cam })`);
  box = await boxOf(a, "e1");
  await io.finger(box.cx, box.cy, box.cx, box.cy + 60);
  await wait(300);
  check(near((await a.js(`BOARD.cam.y`)) - cp.y, 60, 10) && same(await shown(a), held) && (await sel(a)).length === 0, "a finger on a picture pans");
  await press("unlock");
  check(!(await a.js(`BOARD.locked`)), "unlocked from the bar");
  await menu("전체 흑백");
  check(await a.js(`BOARD.gray`), "⋯ → 전체 흑백");
  await menu("전체 흑백");
  // Several selected: align / arrange and group (B5) beside 흑백, all of them still a finger's size.
  await a.js(`boardSelect(BOARD, ["e0", "e1"]); true`);
  const many = await bar();
  const least = await a.js(`Math.min(...[...document.querySelectorAll(".mboard .bd-bar button")].map((b) => b.getBoundingClientRect().width))`);
  check(J(many) === J(["undo", "redo", "layout", "group", "gray", "front", "back", "remove", "more", "clear"]) && least >= 36 && await fits(".bd-bar"), "two pictures: ten buttons, each 36 px or more", [many, least]);
  // A text in a group: the group is selected whole, and the text is still typed in by itself.
  await a.js(`boardSelect(BOARD, ["e0", ${J(pid)}]); boardGroup(BOARD); boardFit(BOARD, null); true`);
  await settled(a);
  await a.js(`boardSelect(BOARD, []); true`);
  box = await boxOf(a, pid);
  await io.dtap(box.cx, box.cy);
  check((await editing(a))?.id === pid && J(await sel(a)) === J(["e0", pid].sort()), "a double tap on a grouped text types in it", [await editing(a), await sel(a)]);
  await strip(a, '[data-s="done"]');
  await a.js(`boardUndo(BOARD); true`);
  await saved(a);
  await close(a);
  await a.s("Emulation.setTouchEmulationEnabled", { enabled: false });
  await a.s("Emulation.setDeviceMetricsOverride", { width: 1100, height: 800, deviceScaleFactor: 1, mobile: false });
  check(a.errors.length === 0, "no page errors (phone)", a.errors);

  // ================================================================ E. two sessions
  console.log("E: two sessions");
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
  check(await b.until(`!!S.lib && !!itemById(${J(ids.board)})`, 40000), "…with the board");
  await open(a);
  await b.js(`openBoard(${J(ids.board)}); true`);
  check(await b.until(`!!BOARD && BOARD.root.dataset.state === "ready" && BOARD.byId.has(${J(tid)}) && BOARD.byId.has(${J(pid)})`, 40000), "B shows the texts");
  const mine = await shown(a);
  check(same((await shown(b))[tid], mine[tid]), "…the same words, size, colour and box", [(await shown(b))[tid], mine[tid]]);
  box = await boxOf(a, "e2");
  await io.click(box.cx, box.cy);
  // (A's picture stayed in colour once under load: these two say whether the click or Alt+G was lost)
  const why = () => a.js(`({ sel: [...BOARD.sel], box: ${J(box)}, cam: BOARD.cam, front: boardFront(BOARD), active: document.activeElement?.className, sheets: document.querySelectorAll(".sheet").length })`);
  check(await a.until(`BOARD.sel.size === 1 && BOARD.sel.has("e2")`, 5000), "A selects a picture", await why());
  await k.gray();
  check(await a.until(`BOARD.byId.get("e2").e.gray === true`, 5000), "…and greys it", await why());
  await a.js(`boardLock(BOARD, true); boardGrayAll(BOARD); true`);
  check(await b.until(`BOARD.byId.get("e2").e.gray === true`, 40000), "the gray of a picture syncs");
  check((await filterOf(b, "e2")) === "grayscale(1)" && !(await b.js(`BOARD.locked || BOARD.gray`)), "…A's lock and whole grey do not");
  await a.js(`boardLock(BOARD, false); boardGrayAll(BOARD); true`);
  // B types while A changes the same board.
  box = await boxOf(b, tid);
  await iob.dblclick(box.cx, box.cy);
  check((await editing(b))?.id === tid, "B types in the first text");
  await iob.insert(" B");
  await iob.composing("ㄱ");
  await iob.composing("그");
  await a.js(`(async () => { const els = (await DS.boardGet(${J(ids.board)})).elements; await DS.boardEdit(${J(ids.board)}, { e0: { ...els.e0, y: 9000 }, ${J(tid)}: { ...els[${J(tid)}], x: els[${J(tid)}].x + 500, text: "A의 글" } }, []); return true; })()`);
  check(await b.until(`BOARD.byId.get("e0").e.y === 9000`, 40000), "A's change shows on B during the typing");
  await iob.composing("글");
  await iob.insert("글");
  ed = await editing(b);
  check(ed && ed.focus && ed.words.endsWith("B글"), "…the box, the caret and the composition stay", ed);
  await kb.done();
  await saved(b);
  const theirs = (await stored(b, ids.board))[tid];
  check(theirs.text.endsWith("B글") && theirs.x >= mine[tid].x + 480, "B's words are the later ones; A's move is kept", [mine[tid], theirs]);
  check(await a.until(`BOARD.byId.get(${J(tid)}).e.text.endsWith("B글")`, 40000), "A shows them");
  // B only opens the text and leaves it: newer words (or the removal) of A stand.
  await settled(b);
  box = await boxOf(b, tid);
  await iob.dblclick(box.cx, box.cy);
  check((await editing(b))?.id === tid, "B opens the text again");
  await a.js(`(async () => { const els = (await DS.boardGet(${J(ids.board)})).elements; await DS.boardEdit(${J(ids.board)}, { ${J(tid)}: { ...els[${J(tid)}], text: "A의 새 글" }, e0: { ...els.e0, y: 100 } }, []); return true; })()`);
  check(await b.until(`BOARD.byId.get("e0").e.y === 100`, 40000), "A's newer words reach B");
  await spy(b);
  await kb.done();
  await saved(b);
  check((await edits(b)).length === 0 && (await stored(b, ids.board))[tid].text === "A의 새 글" && (await shown(b))[tid].text === "A의 새 글", "left without typing: nothing written, A's words stand", [await edits(b), (await shown(b))[tid]]);
  check(a.errors.length === 0 && b.errors.length === 0, "no page errors (two sessions)", [a.errors, b.errors]);
  check((await a.js(`__csp`)).length === 0, "no CSP violations");

  // ================================================================ F. the desktop
  console.log("F: the desktop's screens");
  const base = (o) => ({ ext: "", mime: "", size: 0, width: 0, height: 0, tags: [], folders: [], annotation: "", url: "", star: 0, palette: [], added: 1763000000000, modified: 1763000000000, deleted: false, has_thumb: false, members: [], file: true, ...o });
  const PICS = Array.from({ length: 4 }, (_, i) => base({ id: "p" + i, name: "pose " + (i + 1), ext: "jpg", mime: "image/jpeg", size: 900000, width: 2400, height: 1800, has_thumb: true, added: 1763000000000 + i }));
  const elements = {};
  PICS.forEach((p, i) => { elements["e" + i] = { t: "img", src: p.id, x: i * 3300, y: i % 2 ? 500 : 0, w: 3000, ar: 7500, z: "a" + i, ...(i === 1 ? { gray: true } : {}) }; });
  elements.note = { t: "txt", text: "손 모양 · 무게 중심", x: 3300, y: -1100, w: 5000, size: 460, bg: true, color: 3, z: "b0" };
  elements.note2 = { t: "txt", text: "빛은 왼쪽 위에서\n그림자는 짧게", x: 6600, y: 3200, w: 4200, size: 380, color: 5, z: "b1" };
  const BOARDS = base({ id: "brd", name: "포즈 참고 보드", ext: "board", mime: "application/x-gleanash-board", added: 1763000100000, file: false, board: { n: 6, bbox: [0, -1100, 12900, 6000], rev: "r1" } });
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
          case "board_get": return { id: env.id, v: 1, elements: __els, refs: Object.fromEntries(Object.entries(__els).filter(([, e]) => e.t === "img").map(([i, e]) => [i, e.src])), used: 6, board: ${J(BOARDS.board)} };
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
    for (let i = 0; i < 4; i++) { const it = __items[i]; urls[it.id] = URL.createObjectURL(await __draw(it.name, i * 80, 640, 480)); }
    DS.thumb = (it) => urls[it.id] || null;
    DS.original = async (it) => ({ url: urls[it.id], done() {} });
    return true;
  })()`);
  await d.js(`openBoard("brd"); true`);
  check(await settled(d), "the board");
  const edited = () => d.js(`__cmds.filter((c) => c === "board_edit").length`);
  const top = await d.js(`[...document.querySelectorAll(".mboard .bd-top button")].map((x) => x.id)`);
  check(top.join().includes("bd-pin,bd-through,bd-grayall,bd-lock,"), "the bar: on top, click-through, grey, lock", top);
  await dio.mouse("mouseMoved", 300, 640, { button: "none", buttons: 0 });
  await dk.t();
  check(!(await editing(d)), "the desktop app has no T");
  await dk.addText();
  check(!!(await editing(d)), "Ctrl+N types a new text");
  await dio.insert("메모");
  await dshot("text-4-desktop-typing");
  await dk.esc();
  await saved(d);
  check((await edited()) === 1 && await d.js(`Object.values(__els).some((e) => e.text === "메모") && !!BOARD`), "…written once, the board stays");
  await dk.undo();
  await dk.esc();
  await dio.click(900, 700, 0, "right");
  check(await d.until(`!!document.querySelector(".d-menu")`, 4000), "the background menu");
  const labels = () => d.js(`[...document.querySelectorAll(".d-menu .mi .lbl")].map((x) => x.textContent)`);
  const ground = await labels();
  check(["텍스트 추가", "전체 흑백", "캔버스 잠금"].every((x) => ground.includes(x)), "…adds a text, greys, locks", ground);
  await d.js(`[...document.querySelectorAll(".d-menu .mi")].find((x) => x.querySelector(".lbl").textContent === "텍스트 추가").click(); true`);
  box = await boxOf(d, (await editing(d)).id);
  check(near(box.x, 900, 12) && near(box.cy, 700, 14), "…the text where the menu was", box);
  await dk.esc();
  box = await boxOf(d, "e1");
  await dio.click(box.cx, box.cy, 0, "right");
  await d.until(`!!document.querySelector(".d-menu")`, 4000);
  const onPic = await d.js(`[...document.querySelectorAll(".d-menu .mi")].map((x) => [x.querySelector(".lbl").textContent, (x.querySelector(".key") || {}).textContent || ""])`);
  check(onPic.some(([l, key]) => l === "흑백" && key === "Alt+G"), "a picture's menu has 흑백", onPic);
  await dk.esc();
  box = await boxOf(d, "note");
  await dio.click(box.cx, box.cy);
  await dshot("text-5-desktop-strip");
  await dk.esc();
  await d.js(`document.querySelector("#bd-grayall").click(); true`);
  check(await d.js(`BOARD.gray && document.querySelector("#bd-grayall").getAttribute("aria-pressed") === "true"`), "the grey button");
  await dshot("text-6-desktop-grey");
  await d.js(`document.querySelector("#bd-grayall").click(); document.querySelector("#bd-lock").click(); true`);
  check(await d.js(`BOARD.locked && document.querySelector("#bd-lock").getAttribute("aria-pressed") === "true"`), "the lock button");
  await saved(d); // (the undo above is written by now)
  const n = await edited();
  box = await boxOf(d, "e0");
  await dio.drag(box.cx, box.cy, box.cx + 50, box.cy);
  await saved(d);
  check((await edited()) === n && (await sel(d)).length === 0, "locked: a drag writes nothing", [n, await edited(), await sel(d)]);
  await dk.lock();
  check(!(await d.js(`BOARD.locked`)), "Ctrl+R unlocks");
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
