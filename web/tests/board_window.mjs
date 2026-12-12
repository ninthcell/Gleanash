// The mood board's desktop window features (web/js/7-desktop.js `deskBoard`), in real
// headless Edge with a fake `window.__TAURI__` whose shell keeps the window's state as the real one does. The real window
// (styles, hit test, tray) is `desktop-tauri/tools/e2e-board.mjs`.
//
//  1. opening a board enters board mode, closing it leaves (and the shell ends click-through)
//  2. the bar and the window buttons hide 2 s after the opening, show while the pointer is at the top, hide again
//  3. Ctrl+Shift+A and the pin: "always on top"; Ctrl+T and the bar's button: click-through, the line around the window,
//     the bar gone, the first-time toast once; Ctrl+T again turns it off, also with a viewer over the board; the tray's
//     "off" (a shell event) takes the line away; the right-click menu has both
//  3b. the bar's opacity slider: the shell gets the value (only the latest while it moves), this device remembers it,
//     closing the board makes the window opaque, the next board opens with the remembered value
//  4. the WebView's keys (Ctrl+R, Ctrl+P, F5 ...) are cancelled while a board is open, and not outside it
//  5. Alt + left drag moves the window and touches nothing on the board; a plain drag is the board's own (editing), a middle drag pans
//
//   node web/tests/board_window.mjs [browser.exe]
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const EXE = process.argv.slice(2).find((a) => a.endsWith(".exe")) || EDGE;
const J = JSON.stringify;
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + J(got).slice(0, 700))); if (!ok) fails++; return ok; };

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-board-win-"));
const OUT = path.join(tmp, "dist");
const built = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${OUT}`], { encoding: "utf8" });
if (built.status !== 0) { console.error(built.stderr); process.exit(1); }

const base = (o) => ({ ext: "", mime: "", size: 0, width: 0, height: 0, tags: [], folders: [], annotation: "", url: "", star: 0, palette: [], added: 1763000000000, modified: 1763000000000, deleted: false, has_thumb: false, members: [], file: true, ...o });
const BOARD_ITEM = base({ id: "brd", name: "보드", ext: "board", mime: "application/x-gleanash-board", file: false, board: { n: 1, bbox: [0, 0, 6000, 4000], rev: "r1" } });
const TRANSPORT = `
window.__shell = []; window.__listeners = {};
window.__win = { maximized: false, minimized: false, focused: true, on_top: false, board: false, click_through: false, opacity: 1 };
window.__library_top = false; window.__board_top = false;
window.__TAURI__ = {
  core: { invoke: async (cmd, payload) => {
    if (cmd !== "gl") {
      const op = payload.op, a = payload.args || {}, w = window.__win;
      window.__shell.push(op + (a.on !== undefined ? ":" + a.on : a.value !== undefined ? ":" + a.value : ""));
      if (op === "board_mode") { w.board = a.on; if (!a.on) { w.click_through = false; w.opacity = 1; } w.on_top = a.on ? window.__board_top : window.__library_top; }
      if (op === "opacity") { if (a.value < 1 && !w.board) throw new Error("no board"); await new Promise((r) => setTimeout(r, 30)); w.opacity = Math.min(1, Math.max(0.2, a.value)); }
      if (op === "on_top") { w.on_top = a.on; if (w.board) window.__board_top = a.on; else window.__library_top = a.on; }
      if (op === "click_through") { if (a.on && !w.board) throw new Error("no board"); w.click_through = a.on; }
      return { ...w };
    }
    const env = JSON.parse(new TextDecoder().decode(payload)), items = [${J(BOARD_ITEM)}];
    const answer = () => {
      switch (env.cmd) {
        case "status": return { state: "open", name: "내 스크랩북", demo: false };
        case "folders": return [];
        case "counts": return { all: 1, uncat: 1, untagged: 1, trash: 0, tags: [], exts: [], folders: {} };
        case "info": return { device: "DESKTOP", dir: "C:\\\\g", hidden: 0, broken: 0, needs_key: [] };
        case "sync_status": return { relay: true, running: true, role: "archive", local_only: 0, wanted: 0, parked: 0, error: "", diverged: false, transfers: [], peers: [] };
        case "settings": return { lang: "ko", relay: "", keep_running: true, dpapi: true, remember_key: true, direct: true };
        case "space": return { full: null, read_only: false, unsaved: false, text: "" };
        case "devices": case "members": case "recently_deleted": case "missing_originals": return [];
        case "member_state": return { me: "m1" };
        case "backup": return { dest: "", every: "off", last: null, archives_unseen: [] };
        case "plain_copies": return { now: 0, idle_ms: 0, n: 0, pending: 0, foreign: 0, copies: [] };
        case "item": return items[0];
        case "board_get": return { id: "brd", v: 1, elements: { a: { t: "txt", text: "가", x: 0, y: 0, w: 6000, size: 400, z: "a" } }, refs: {}, used: 1, board: items[0].board };
        case "list": return { rev: 1, total: 1, offset: env.offset || 0, items: items.slice(env.offset || 0) };
        default: return null;
      }
    };
    return new TextEncoder().encode(JSON.stringify({ v: 1, id: env.id, ok: true, result: answer() }));
  } },
  event: { listen: async (name, fn) => { (window.__listeners[name] = window.__listeners[name] || []).push(fn); return () => {}; } },
};
// The last key as the page left it: was the WebView's own action cancelled?
window.__keys = [];
window.addEventListener("keydown", (e) => setTimeout(() => window.__keys.push([e.key, e.defaultPrevented]), 0), true);
`;

const srv = await serveDist(OUT);
const br = await browser({ exe: EXE, profile: fs.mkdtempSync(path.join(tmp, "profile-")), base: srv.base });
try {
  const d = await br.tab({ context: await br.newContext() });
  await d.s("Emulation.setDeviceMetricsOverride", { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
  await d.s("Page.addScriptToEvaluateOnNewDocument", { source: TRANSPORT });
  const mouse = (type, x, y, extra = {}) => d.s("Input.dispatchMouseEvent", { type, x, y, button: "left", buttons: type === "mouseReleased" ? 0 : 1, clickCount: 1, ...extra });
  const move = (x, y) => mouse("mouseMoved", x, y, { button: "none", buttons: 0 });
  const click = async (x, y, button = "left") => { await mouse("mousePressed", x, y, { button, buttons: button === "right" ? 2 : 1 }); await mouse("mouseReleased", x, y, { button }); };
  /** A key with modifiers (1 Alt, 2 Ctrl, 8 Shift), then what the page did with it. */
  const key = async (k, code, vk, modifiers = 0) => {
    await d.js(`__keys.length = 0; true`);
    await d.s("Input.dispatchKeyEvent", { type: "rawKeyDown", key: k, code, windowsVirtualKeyCode: vk, modifiers });
    await d.s("Input.dispatchKeyEvent", { type: "keyUp", key: k, code, windowsVirtualKeyCode: vk, modifiers });
    await wait(80);
    return d.js(`__keys.length ? __keys[__keys.length - 1][1] : null`);
  };
  const ctrlKey = (letter, shift = 0) => key(shift ? letter.toUpperCase() : letter, "Key" + letter.toUpperCase(), letter.toUpperCase().charCodeAt(0), 2 + (shift ? 8 : 0));
  const win = () => d.js(`({ ...__win, line: document.documentElement.classList.contains("click-through"), lineStyle: getComputedStyle(document.documentElement, "::after").borderTopWidth })`);
  const bar = () => d.js(`({ bar: getComputedStyle(document.querySelector(".mboard .bd-top")).opacity, cap: getComputedStyle(document.querySelector(".d-caption")).opacity })`);
  const open = async () => { await d.js(`openBoard("brd"); true`); await d.until(`!!BOARD && BOARD.root.dataset.state === "ready"`, 8000); await wait(200); };

  await d.go("/");
  check(await d.until(`!!document.querySelector('#grid .card[data-id="brd"]')`, 20000), "the desktop grid");

  // ---------------------------------------------------------------- outside a board
  check((await key("F5", "F5", 116)) === false && (await ctrlKey("p")) === false, "outside a board the WebView's keys are left alone");
  await ctrlKey("t");
  check(!(await d.js(`__shell.some((x) => x.startsWith("click_through"))`)), "…and Ctrl+T does nothing");

  // ---------------------------------------------------------------- the board, its bar
  await move(600, 400);
  await open();
  check((await d.js(`__shell.includes("board_mode:true")`)) && (await win()).board, "opening a board enters board mode");
  check(J(await bar()) === J({ bar: "1", cap: "1" }), "the bar and the window buttons show at the opening", await bar());
  await wait(2400);
  check(J(await bar()) === J({ bar: "0", cap: "0" }), "…and hide 2 s later", await bar());
  await move(600, 20);
  await wait(300);
  check(J(await bar()) === J({ bar: "1", cap: "1" }), "the pointer at the top shows them", await bar());
  await wait(2300);
  check((await bar()).bar === "1", "…they stay while it is there", await bar());
  await move(600, 400);
  await wait(2500);
  check(J(await bar()) === J({ bar: "0", cap: "0" }), "…and hide after it left", await bar());

  // ---------------------------------------------------------------- always on top, click-through
  check((await ctrlKey("a", 1)) === true, "Ctrl+Shift+A is the board's");
  check(await d.until(`__win.on_top === true && __board_top === true && __library_top === false && document.querySelector("#bd-pin").getAttribute("aria-pressed") === "true"`, 3000), "…always on top, the board's own setting, the pin pressed", await win());
  await move(600, 20);
  await wait(300);
  const pin = await d.js(`(() => { const r = document.querySelector("#bd-pin").getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; })()`);
  await click(pin[0], pin[1]);
  check(await d.until(`__win.on_top === false`, 3000), "the pin turns it off");

  check((await ctrlKey("t")) === true, "Ctrl+T is the board's");
  check(await d.until(`__win.click_through === true && document.documentElement.classList.contains("click-through")`, 3000), "…click-through on");
  await wait(300);
  const on = await win();
  check(on.lineStyle === "2px" && J(await bar()) === J({ bar: "0", cap: "0" }), "…a line around the window; no bar, no window buttons, the pointer at the top or not", [on, await bar()]);
  check(await d.until(`/Ctrl\\+T/.test((document.querySelector("#toast.show") || {}).textContent || "")`, 3000), "…the first-time toast says the ways out");
  await ctrlKey("t");
  check(await d.until(`__win.click_through === false && !document.documentElement.classList.contains("click-through")`, 3000), "Ctrl+T again turns it off");
  await d.js(`document.querySelector("#toast").classList.remove("show"); true`);
  await move(600, 20);
  await wait(300);
  const btn = await d.js(`(() => { const r = document.querySelector("#bd-through").getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; })()`);
  await click(btn[0], btn[1]);
  check(await d.until(`__win.click_through === true`, 3000), "the bar's button turns it on");
  await wait(300);
  check(!(await d.js(`!!document.querySelector("#toast.show")`)), "…the toast only the first time");
  // The tray's item turns it off: the shell says so with its window event.
  await d.js(`__win.click_through = false; (__listeners["gl:shell"] || []).forEach((fn) => fn({ payload: { kind: "window", ...__win } })); true`);
  check(await d.until(`!document.documentElement.classList.contains("click-through")`, 3000), "the tray's 'off' takes the line away");
  await ctrlKey("t");
  await d.until(`__win.click_through === true`, 3000);
  await d.js(`openViewer(0, { list: [${J(BOARD_ITEM)}] }); true`);
  await d.until(`!!document.querySelector(".viewer")`, 4000);
  await ctrlKey("t");
  check(await d.until(`__win.click_through === false && !!document.querySelector(".viewer")`, 3000), "Ctrl+T turns it off with a viewer over the board too", await win());
  await key("Escape", "Escape", 27);
  await d.until(`!document.querySelector(".viewer")`, 4000);

  await move(600, 400);
  await click(600, 400, "right");
  await d.until(`!!document.querySelector(".d-menu")`, 3000);
  const items = await d.js(`[...document.querySelectorAll(".d-menu .mi .lbl")].map((x) => x.textContent)`);
  check(items.includes("항상 위에") && items.includes("클릭 통과"), "the right-click menu has both", items);
  await key("Escape", "Escape", 27);

  // ---------------------------------------------------------------- the WebView's keys
  const kept = [];
  for (const l of ["r", "p", "f", "g", "n", "s", "o", "u", "j", "h"]) if ((await ctrlKey(l)) !== true) kept.push("Ctrl+" + l);
  for (const [k, vk] of [["F3", 114], ["F5", 116], ["F7", 118]]) if ((await key(k, k, vk)) !== true) kept.push(k);
  if ((await ctrlKey("r", 1)) !== true) kept.push("Ctrl+Shift+R");
  check(!kept.length && (await d.js(`!!BOARD`)), "the WebView's keys are cancelled on a board", kept);

  // ---------------------------------------------------------------- Alt + drag
  const seen = () => d.js(`({ x: BOARD.cam.x, y: BOARD.cam.y, at: BOARD.els.map((el) => [el.g.x, el.g.y]), sel: BOARD.sel.size })`);
  const drags = () => d.js(`__shell.filter((x) => x === "drag").length`);
  const before = await seen();
  await d.js(`__shell.length = 0; true`);
  await mouse("mousePressed", 600, 400, { modifiers: 1 });
  await mouse("mouseMoved", 700, 450, { modifiers: 1 });
  await mouse("mouseReleased", 700, 450, { modifiers: 1 });
  await wait(200);
  check((await drags()) === 1 && J(await seen()) === J(before), "Alt + drag moves the window; nothing is selected or moved", [await d.js(`__shell`), await seen()]);
  await mouse("mousePressed", 600, 400);
  await mouse("mouseMoved", 700, 450);
  await mouse("mouseReleased", 700, 450);
  await wait(300);
  check((await drags()) === 1 && J(await seen()) !== J(before), "a plain drag is the board's own", await seen());
  await d.js(`boardSelect(BOARD, []); true`);
  const was = await seen();
  await mouse("mousePressed", 600, 400, { button: "middle", buttons: 4 });
  await mouse("mouseMoved", 700, 450, { button: "middle", buttons: 4 });
  await mouse("mouseReleased", 700, 450, { button: "middle" });
  await wait(300);
  check((await drags()) === 1 && (await seen()).x !== was.x, "a middle drag still pans", await seen());

  // ---------------------------------------------------------------- the window's opacity
  const slider = (v) => d.js(`(() => { const i = document.querySelector("#bd-opacity"); i.value = ${J(String(v))}; i.dispatchEvent(new Event("input", { bubbles: true })); return true; })()`);
  check(await d.js(`(() => { const i = document.querySelector(".mboard .bd-top #bd-opacity"); return !!i && i.value === "100" && i.min === "20" && i.nextElementSibling.textContent === "100%" && i.closest("label").nextElementSibling.id === "bd-pin"; })()`)
    && !(await d.js(`__shell.some((x) => x.startsWith("opacity"))`)), "the bar has an opacity slider before the pin, at 100 %; nothing sent at the opening");
  await slider(40);
  check(await d.until(`__win.opacity === 0.4 && localStorage.getItem("boardOpacity") === "40" && document.querySelector(".bd-opacity output").textContent === "40%"`, 3000), "moving it: the window at 40 %, remembered", await win());
  await d.js(`__shell.length = 0; true`);
  for (const v of [35, 30, 50, 45]) await slider(v);
  await d.until(`__win.opacity === 0.45`, 3000);
  await wait(200);
  const sent = await d.js(`__shell.filter((x) => x.startsWith("opacity"))`);
  check(sent[sent.length - 1] === "opacity:0.45" && sent.length < 4, "moved quickly: only the latest value waits, the last one wins", sent);

  // ---------------------------------------------------------------- closing
  await ctrlKey("t");
  await d.until(`__win.click_through === true`, 3000);
  await key("Escape", "Escape", 27);
  await key("Escape", "Escape", 27);
  check(await d.until(`!BOARD && __win.board === false && __win.click_through === false && __win.opacity === 1`, 4000), "closing the board (Esc twice) ends click-through and board mode; the window is opaque", await win());
  check(!(await win()).line && (await d.js(`!document.documentElement.classList.contains("bd-bar-off")`)), "…no line, nothing left hidden");
  await wait(400);
  check((await d.js(`getComputedStyle(document.querySelector(".d-caption")).opacity`)) === "1", "…the window buttons are back");
  check((await ctrlKey("r")) === false, "…and the keys are left alone again");
  await open();
  check((await d.js(`__win.on_top`)) === false && (await d.js(`__win.click_through`)) === false, "opened again: not click-through");
  check(await d.until(`__win.opacity === 0.45 && document.querySelector("#bd-opacity").value === "45"`, 3000), "…the remembered opacity (45 %) again", await win());
  check(d.errors.length === 0, "no page errors", d.errors);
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
