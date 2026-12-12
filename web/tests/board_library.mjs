// Mood boards and the rest of the library, in real headless Edge.
//
// A. a phone's width, the app as deployed (core.wasm in the page, a real library):
//  1. how many boards lose a picture when entries are deleted for good (not the boards that go along)
//  2. the delete confirmations say "보드 n개에서 쓰고 있습니다" (one item, the whole trash), say nothing when no board
//     uses them, and the line follows the "clips too" box; after the deletion the board shows a deleted item's cell
//  3. a board has no "save" and no "share": it is no file
// B. the desktop's screens (a fake `window.__TAURI__`):
//  4. a board dragged out of the window or copied gives nothing and says why; beside pictures only the pictures go
//  5. a board's pictures dragged out of the window go to the system's drag (their originals made ready near the edge),
//     the elements stay where they were and nothing is written; texts, links and deleted cells give nothing
//  6. the delete confirmation asks the shell; the export sheet counts the boards left out
//  Screenshots: `--shots=<dir>`.
//
//   node web/tests/board_library.mjs [browser.exe] [--shots=dir]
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
const PW = "board library password";
const J = JSON.stringify;
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 700))); if (!ok) fails++; return ok; };

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-boardlib-"));
const OUT = path.join(tmp, "dist");
const built = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${OUT}`], { encoding: "utf8" });
if (built.status !== 0) { console.error(built.stderr); process.exit(1); }

const DRAW = `window.__draw = async (label, hue, w, h) => {
  const cv = document.createElement("canvas"); cv.width = w; cv.height = h;
  const g = cv.getContext("2d"); g.fillStyle = "hsl(" + hue + " 55% 40%)"; g.fillRect(0, 0, w, h);
  g.fillStyle = "#fff"; g.font = "bold " + Math.round(h / 7) + "px sans-serif"; g.fillText(label, w * .08, h * .84);
  return new Promise((r) => cv.toBlob(r, "image/jpeg", .85));
}; true`;

const srv = await serveDist(OUT);
const br = await browser({ exe: EXE, profile: fs.mkdtempSync(path.join(tmp, "profile-")), base: srv.base });

const shooter = (a) => async (name) => {
  if (!SHOTS) return;
  await wait(450);
  const r = await a.s("Page.captureScreenshot", { format: "png" });
  fs.writeFileSync(path.join(SHOTS, name + ".png"), Buffer.from(r.result.data, "base64"));
};
/** The open confirmation: its title, the line about boards ("" when hidden), the toggle. */
const dialog = (a) => a.js(`(() => { const d = document.querySelector("#confirm-dialog"); if (!d) return null; const n = d.querySelector("#dlg-note"); return { title: d.querySelector("h3").textContent, note: n && !n.hidden ? n.textContent : "", toggle: !!d.querySelector("#dlg-toggle") }; })()`);
const opened = (a) => a.until(`!!document.querySelector("#confirm-dialog #dlg-ok")`, 8000);
const closed = (a) => a.until(`!document.querySelector("#confirm-dialog")`, 8000);
const cancel = async (a) => { await a.js(`document.querySelector("#dlg-no").click(); true`); await closed(a); await wait(350); };
const toastText = (a) => a.js(`(document.querySelector("#toast.show") || {}).textContent || ""`);
const noToast = (a) => a.js(`(() => { const t = document.querySelector("#toast"); if (t) t.classList.remove("show"); return true; })()`);

try {
  // ================================================================ A. a real library
  const a = await br.tab();
  const shot = shooter(a);
  await a.s("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 1, mobile: false });
  await a.go("/");
  check(await a.until(`!!document.querySelector("#w-create")`), "first screen");
  await a.js(`document.querySelector("#w-create").click()`);
  await a.js(`document.querySelector("#lib-name").value = "보드"; document.querySelector("#pw").value = ${J(PW)}; document.querySelector("#pw2").value = ${J(PW)}; document.querySelector("#lb").click()`);
  check(await a.until(`!!document.querySelector("#fab")`, 60000), "library created");
  await a.js(DRAW);
  const ids = await a.js(`(async () => {
    const add = async (name, hue) => {
      const file = new File([await __draw(name, hue, 800, 600)], name + ".jpg", { type: "image/jpeg" });
      return addLocalFile(file, {}, await makePreview(file));
    };
    const out = { p: await add("p", 20), q: await add("q", 140), r: await add("r", 260) };
    out.one = await DS.boardNew("one", null, [out.p, out.q]);
    out.two = await DS.boardNew("two", null, [out.p]);
    await DS.boardNew("empty", null, []);
    return out;
  })()`);
  check(!!(ids && ids.one && ids.two), "three pictures and three boards", ids);

  console.log("1: the count");
  const using = (list, trash = false) => a.js(`DS.boardsUsing(${J(list)}, ${trash})`);
  const counts = [await using([ids.p]), await using([ids.q]), await using([ids.r]), await using([ids.p, ids.q]), await using([ids.p, ids.one])];
  check(J(counts) === J([2, 1, 0, 2, 1]), "the boards that lose a picture; one that goes along is not counted", counts);

  console.log("2: the confirmations");
  await a.js(`DS.edit([${J(ids.p)}, ${J(ids.r)}], { trash: true }).then(() => true)`);
  check((await using([], true)) === 2, "the whole trash", await using([], true));
  await a.js(`setView("trash"); true`);
  check(await a.until(`S.view === "trash" && S.list.length === 2`, 8000), "the trash view");
  await a.js(`S.sel = new Set([${J(ids.r)}]); trashSelection(); true`);
  await opened(a);
  let d = await dialog(a);
  check(!!d && d.note === "", "an item on no board: no line", d);
  await cancel(a);
  await a.js(`S.sel = new Set([${J(ids.p)}]); trashSelection(); true`);
  await opened(a);
  d = await dialog(a);
  check(!!d && d.note === "보드 2개에서 쓰고 있습니다", "an item on two boards: 보드 2개에서 쓰고 있습니다", d);
  await shot("phone-1-delete");
  await cancel(a);
  await a.js(`emptyTrashAsk(); true`);
  await opened(a);
  d = await dialog(a);
  check(!!d && d.note === "보드 2개에서 쓰고 있습니다", "emptying the trash says it too", d);
  await cancel(a);
  // The "clips too" box takes the clips off boards as well (clips need a video: the source is told one here).
  await a.js(`(() => { window.__clipsOf = DS.clipsOf; DS.clipsOf = async () => [${J(ids.q)}]; confirmDeleteForever({ ids: [${J(ids.r)}], title: "?" }); return true; })()`);
  await opened(a);
  d = await dialog(a);
  check(!!d && d.toggle && d.note === "보드 1개에서 쓰고 있습니다", "with the clips: their boards are counted", d);
  await a.js(`document.querySelector("#dlg-toggle").click(); true`);
  check((await dialog(a)).note === "", "…and not when the box is off", await dialog(a));
  await a.js(`document.querySelector("#dlg-toggle").click(); true`);
  check((await dialog(a)).note === "보드 1개에서 쓰고 있습니다", "…and again when it is on", await dialog(a));
  await cancel(a);
  await a.js(`DS.clipsOf = window.__clipsOf; S.sel = new Set([${J(ids.p)}]); trashSelection(); true`);
  await opened(a);
  await a.js(`document.querySelector("#dlg-ok").click(); true`);
  check(await a.until(`!DS.get(${J(ids.p)}) && S.list.length === 1`, 8000), "deleted for good");
  const cells = await a.js(`(async () => { const c = await DS.boardGet(${J(ids.two)}); return { n: Object.keys(c.elements).length, refs: Object.keys(c.refs).length }; })()`);
  check(cells.n === 1 && cells.refs === 0, "the board keeps its element, which shows nothing now (삭제된 아이템)", cells);

  console.log("3: no file of a board");
  await a.js(`setView("all"); true`);
  await a.until(`S.view === "all" && !!DS.get(${J(ids.one)})`, 8000);
  await a.js(`openInfo(DS.get(${J(ids.one)})); true`);
  check(await a.until(`!!document.querySelector("#info-sheet #i-name")`, 8000), "a board's information");
  check(await a.js(`!document.querySelector("#i-save") && !document.querySelector("#i-share") && !!document.querySelector("#i-trash")`), "…no save and no share");
  check(a.errors.length === 0, "no page errors", a.errors);

  // ================================================================ B. the desktop
  console.log("B: the desktop's screens");
  const base = (o) => ({ ext: "", mime: "", size: 0, width: 0, height: 0, tags: [], folders: [], annotation: "", url: "", star: 0, palette: [], added: 1763000000000, modified: 1763000000000, deleted: false, has_thumb: false, members: [], file: true, ...o });
  const PICS = [0, 1, 2].map((i) => base({ id: "p" + i, name: "pose " + i, ext: "jpg", mime: "image/jpeg", size: 900000, width: 2400, height: 1800, added: 1763000000000 + i }));
  const LINK = base({ id: "lnk", name: "a page", ext: "url", url: "https://example.com/", file: false, added: 1763000000010 });
  const BOARD_ITEM = base({ id: "brd", name: "보드", ext: "board", mime: "application/x-gleanash-board", file: false, added: 1763000100000, board: { n: 6, bbox: [0, 0, 12000, 6000], rev: "r1" } });
  const elements = {
    e0: { t: "img", src: "p0", x: 0, y: 0, w: 3000, ar: 7500, z: "a0" },
    e1: { t: "img", src: "p1", x: 4000, y: 0, w: 3000, ar: 7500, z: "a1" },
    again: { t: "img", src: "p0", x: 8000, y: 0, w: 3000, ar: 7500, z: "a2" },
    note: { t: "txt", text: "메모", x: 0, y: 3500, w: 3000, size: 420, bg: true, z: "a3" },
    link: { t: "img", src: "lnk", x: 4000, y: 3500, w: 3000, ar: 7500, z: "a4" },
    gone: { t: "img", src: "deleted", x: 8000, y: 3500, w: 3000, ar: 7500, z: "a5" },
  };
  const TRANSPORT = `
  window.__cmds = []; window.__shell = []; window.__listeners = {};
  window.__TAURI__ = {
    core: { invoke: async (cmd, payload) => {
      if (cmd !== "gl") {
        window.__shell.push({ op: payload.op, ids: (payload.args || {}).ids, now: !!(payload.args || {}).now });
        if (payload.op === "drag_out") return "copy";
        // The shell: told to start the system drag now, it runs it and says so by events.
        if (payload.op === "drag_watch" && payload.args.now) {
          const say = (p) => (window.__listeners["gl:shell"] || []).forEach((fn) => fn({ payload: p }));
          setTimeout(() => { say({ kind: "drag_out", state: "started" }); say({ kind: "drag_out", state: "end", result: "copy", n: payload.args.ids.length, ...(window.__dragEnd || {}) }); }, 10);
          return null;
        }
        if (payload.op === "prepare_drag") return 1;
        if (payload.op === "pick_folder") return ["C:\\\\out"];
        return { maximized: false, on_top: false, focused: true, demo: false };
      }
      const env = JSON.parse(new TextDecoder().decode(payload)), items = ${J([...PICS, LINK, BOARD_ITEM])};
      window.__cmds.push(env);
      const answer = () => {
        switch (env.cmd) {
          case "status": return { state: "open", name: "내 스크랩북", demo: false };
          case "folders": return [];
          case "counts": return { all: items.length, uncat: items.length, untagged: items.length, trash: 0, tags: [], exts: [], folders: {} };
          case "info": return { device: "DESKTOP", dir: "C:\\\\g", hidden: 0, broken: 0, needs_key: [] };
          case "sync_status": return { relay: true, running: true, role: "archive", local_only: 0, wanted: 0, parked: 0, error: "", diverged: false, transfers: [], peers: [] };
          case "settings": return { lang: "ko", relay: "", keep_running: true, dpapi: true, remember_key: true, direct: true };
          case "space": return { full: null, read_only: false, unsaved: false, text: "" };
          case "devices": case "members": case "recently_deleted": case "missing_originals": return [];
          case "member_state": return { me: "m1" };
          case "backup": return { dest: "", every: "off", last: null, archives_unseen: [] };
          case "plain_copies": return { now: 0, idle_ms: 0, n: 0, pending: 0, foreign: 0, copies: [] };
          case "item": return items.find((x) => x.id === env.id) || null;
          case "board_thumb": return { data: null };
          case "board_thumb_put": return { ok: true };
          case "board_get": return { id: "brd", v: 1, elements: ${J(elements)}, refs: { e0: "p0", e1: "p1", again: "p0", link: "lnk" }, used: 6, board: ${J(BOARD_ITEM.board)} };
          case "board_edit": return { changed: true };
          case "clips_of": return { count: 0, ids: [] };
          case "boards_using": return { count: 3 };
          case "copy": return "1개를 복사했습니다";
          case "export_probe": return { items: 4, bytes: 2700000, folders: 0, trashed: 0, locked_closed: 0, unlocked: [], missing: 0, clips: 0, boards: env.format === "archive" ? 0 : 2, multi_folder: 0, multi_extra_bytes: 0 };
          case "list": { const sel = items.slice().sort((a, b) => b.added - a.added); return { rev: 1, total: sel.length, offset: env.offset || 0, items: sel.slice(env.offset || 0, (env.offset || 0) + env.limit) }; }
          default: return null;
        }
      };
      return new TextEncoder().encode(JSON.stringify({ v: 1, id: env.id, ok: true, result: answer() }));
    } },
    event: { listen: async (name, fn) => { (window.__listeners[name] = window.__listeners[name] || []).push(fn); return () => {}; } },
  };`;
  const k = await br.tab({ context: await br.newContext() });
  const dshot = shooter(k);
  const W = 1280, H = 800;
  await k.s("Emulation.setDeviceMetricsOverride", { width: W, height: H, deviceScaleFactor: 1, mobile: false });
  await k.s("Page.addScriptToEvaluateOnNewDocument", { source: TRANSPORT });
  await k.go("/");
  check(await k.until(`!!document.querySelector('#grid .card[data-id="brd"]')`, 20000), "the desktop grid");
  const mouse = (type, x, y, extra = {}) => k.s("Input.dispatchMouseEvent", { type, x, y, button: "left", buttons: type === "mouseReleased" ? 0 : 1, clickCount: 1, ...extra });
  /** A press at the first point, moves through the others with the button down (the release is `up`). */
  const drag = async (points, up = true) => {
    await mouse("mousePressed", ...points[0]);
    for (const p of points.slice(1)) { await mouse("mouseMoved", ...p); await wait(30); }
    if (up) await mouse("mouseReleased", ...points[points.length - 1]);
  };
  const card = (id) => k.js(`(() => { const r = document.querySelector('#grid .card[data-id="${id}"]').getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; })()`);
  const shellOps = (op) => k.js(`__shell.filter((x) => x.op === ${J(op)}).map((x) => x.ids)`);
  // What went to the system's drag: the page's word to the shell's watch that the pointer left the window.
  const outs = () => k.js(`__shell.filter((x) => x.op === "drag_watch" && x.now).map((x) => x.ids)`);
  const sent = (cmd) => k.js(`__cmds.filter((x) => x.cmd === ${J(cmd)})`);
  const reset = async () => { await noToast(k); await k.js(`__shell.length = 0; __cmds.length = 0; true`); };
  const ctrlC = async () => {
    await k.s("Input.dispatchKeyEvent", { type: "rawKeyDown", key: "c", code: "KeyC", windowsVirtualKeyCode: 67, modifiers: 2 });
    await k.s("Input.dispatchKeyEvent", { type: "keyUp", key: "c", code: "KeyC", windowsVirtualKeyCode: 67, modifiers: 2 });
    await wait(250);
  };
  const NOT_A_FILE = "보드는 파일이 아니라서 밖으로 꺼낼 수 없습니다";

  console.log("4: a board card dragged out, copied");
  await reset();
  const bc = await card("brd");
  await drag([bc, [bc[0] + 40, bc[1] + 20], [W + 60, bc[1]]]);
  await wait(300);
  check((await outs()).length === 0 && (await toastText(k)) === NOT_A_FILE, "a board dragged out of the window: nothing goes, and why", [await outs(), await toastText(k)]);
  await reset();
  await k.js(`S.sel = new Set(["brd"]); updateSel(); true`);
  await ctrlC();
  check((await sent("copy")).length === 0 && (await toastText(k)) === NOT_A_FILE, "Ctrl+C on a board: nothing is copied, and why", await toastText(k));
  await reset();
  await k.js(`S.sel = new Set(["brd", "p1", "p2"]); updateSel(); true`);
  await ctrlC();
  const copied = await sent("copy");
  check(copied.length === 1 && J([...copied[0].ids].sort()) === J(["p1", "p2"]) && /보드 1개는 파일이 아니라서 뺐습니다/.test(await toastText(k)), "beside pictures: the pictures are copied, the board left out", [copied, await toastText(k)]);
  await reset();
  const p1 = await card("p1");
  await drag([p1, [p1[0] + 40, p1[1] + 20], [W + 60, p1[1]]]);
  await wait(300);
  const out = await outs();
  check(out.length === 1 && J([...out[0]].sort()) === J(["p1", "p2"]) && /보드 1개는 파일이 아니라서 뺐습니다/.test(await toastText(k)), "…and dragged out the same", [out, await toastText(k)]);

  // Dropped back on the window itself: over the trash it is the trash, and nothing was "exported".
  await reset();
  const trashAt = await k.js(`(() => { const r = document.querySelector("#d-side [data-trash]").getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; })()`);
  await k.js(`window.__dragEnd = { result: "inside", x: ${J(trashAt[0])}, y: ${J(trashAt[1])} }; S.sel = new Set(["p2"]); updateSel(); true`);
  const p2 = await card("p2");
  await drag([p2, [p2[0] + 30, p2[1] + 20]], false);
  await wait(300);
  await mouse("mouseReleased", p2[0] + 30, p2[1] + 20);
  await wait(300);
  const trashed = (await sent("edit")).filter((x) => x.edit && x.edit.trash);
  check(J(await outs()) === J([["p2"]]) && trashed.length === 1 && J(trashed[0].ids) === J(["p2"]) && !/내보냈습니다/.test(await toastText(k)), "a drag is the system's from its start; dropped back on the trash: to the trash, nothing 'exported'", [await outs(), trashed, await toastText(k)]);
  await k.js(`delete window.__dragEnd; true`);
  // The viewer: a mouse drag on the picture (not zoomed) takes the item out. (The test's pictures do not load: given a size.)
  await reset();
  await k.js(`openViewer(S.list.findIndex((i) => i.id === "p1")); true`);
  await k.until(`!!document.querySelector(".viewer .slide:nth-child(2) img")`, 8000);
  await wait(400);
  const vimg = await k.js(`(() => { const im = document.querySelector(".viewer .slide:nth-child(2) img"); im.style.minWidth = im.style.minHeight = "240px"; const r = im.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; })()`);
  await drag([vimg, [vimg[0] + 30, vimg[1] + 10], [vimg[0] + 60, vimg[1] + 20]]);
  await wait(300);
  const under = await k.js(`(() => { const e = document.elementFromPoint(${J(vimg[0])}, ${J(vimg[1])}); return e ? e.tagName + "." + e.className : null; })()`);
  check(J(await shellOps("prepare_drag")) === J([["p1"]]) && J(await outs()) === J([["p1"]]), "the viewer's picture dragged: made ready on press, then the system's drag", [await shellOps("prepare_drag"), await outs(), vimg, under]);
  await k.js(`closeTop(); true`);
  await wait(300);
  // The info panel's preview: the same.
  await reset();
  await k.js(`S.sel = new Set(["p2"]); S.focus = "p2"; updateSel(); true`);
  const hasPrev = await k.until(`!!document.querySelector("#i-prev")`, 5000);
  const ip = hasPrev ? await k.js(`(() => { const r = document.querySelector("#i-prev").getBoundingClientRect(); return [r.x + r.width / 2, r.y + Math.min(r.height / 2, 40)]; })()`) : null;
  if (ip) await drag([ip, [ip[0] - 30, ip[1] + 10], [ip[0] - 60, ip[1] + 20]]);
  await wait(300);
  check(J(await shellOps("prepare_drag")) === J([["p2"]]) && J(await outs()) === J([["p2"]]), "the info panel's preview dragged: made ready on press, then the system's drag", [hasPrev, await shellOps("prepare_drag"), await outs()]);

  console.log("5: a board's elements dragged out");
  await k.js(`S.sel = new Set(); updateSel(); openBoard("brd"); true`);
  await k.until(`!!BOARD && BOARD.root.dataset.state === "ready"`, 8000);
  await wait(500);
  const at = (eid) => k.js(`(() => { const r = BOARD.nodes.get(${J(eid)}).dom.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; })()`);
  const pos = (eid) => k.js(`(() => { const g = BOARD.byId.get(${J(eid)}).g; return [g.x, g.y]; })()`);
  const select = (list) => k.js(`boardSelect(BOARD, ${J(list)}); true`);
  // One picture: near the edge its original is made ready, past it the system's drag has it.
  await reset();
  await select([]);
  const e0 = await at("e0"), was = await pos("e0");
  await drag([e0, [e0[0] - 30, e0[1]], [40, e0[1]]], false);
  await wait(200);
  check(J(await shellOps("prepare_drag")) === J([["p0"]]) && (await outs()).length === 0, "near the window's edge: the original is made ready", [await shellOps("prepare_drag"), await outs()]);
  await mouse("mouseMoved", 20, e0[1]);
  await mouse("mouseMoved", -30, e0[1]);
  await wait(300);
  check(J(await outs()) === J([["p0"]]) && (await shellOps("prepare_drag")).length === 1, "past the edge: the item goes to the system's drag, made ready once", await outs());
  check(J(await pos("e0")) === J(was) && (await k.js(`!BOARD.grab && !BOARD.live.size && !BOARD.pending.size && !BOARD.undo.length`)), "…the element is back where it was: nothing moved, nothing to undo", await pos("e0"));
  await mouse("mouseReleased", -30, e0[1]);
  // The same files coming back over the board (B4 adds dropped files): they are in the library already.
  const OWN = "C:\\Users\\x\\AppData\\Local\\Temp\\gleanash-plain\\abc\\drag\\p0\\pose 0.jpg";
  const shellSays = (payload) => k.js(`(__listeners["gl:shell"] || []).forEach((fn) => fn({ payload: ${J(payload)} })); true`);
  const hint = () => k.js(`!document.querySelector(".mboard .bd-drophint").hidden`);
  await shellSays({ kind: "drag", on: true, paths: [OWN] });
  await wait(100);
  check(!(await hint()), "its own files over the board: no 'add to the board' hint");
  await shellSays({ kind: "drop", files: [OWN], x: 600, y: 400 });
  await wait(300);
  check((await sent("upload")).length === 0 && (await sent("board_edit")).length === 0, "…and dropped back they add nothing", await sent("upload"));
  await shellSays({ kind: "drag", on: true, paths: ["C:\\other.jpg"] });
  await wait(100);
  check(await hint(), "(another program's file does show the hint)");
  await shellSays({ kind: "drag", on: false, paths: [] });
  // The whole selection: each item once; the text and the deleted cell give nothing, the link goes as a .url.
  await reset();
  await select(["e0", "e1", "again", "note", "link", "gone"]);
  const e1 = await at("e1");
  await drag([e1, [e1[0], e1[1] - 20], [e1[0], -40]]);
  await wait(1400);
  const many = await outs();
  check(many.length === 1 && J([...many[0]].sort()) === J(["lnk", "p0", "p1"]), "the selected pictures and the link (a .url), each item once", many);
  check((await sent("board_edit")).length === 0, "…and the board is not written", await sent("board_edit"));
  // A text has no file: the drag past the edge stays a move.
  await reset();
  await select(["note"]);
  const note = await at("note");
  await drag([note, [note[0] - 30, note[1]], [-30, note[1]]]);
  await wait(1400);
  const moved = await sent("board_edit");
  check((await outs()).length === 0 && (await shellOps("prepare_drag")).length === 0, "a text alone goes nowhere out of the window", [await outs(), await shellOps("prepare_drag")]);
  check(moved.length === 1 && moved[0].put.note.x < 0, "…it is only moved, and written", moved);
  // A drag inside the window writes no plain copy.
  await reset();
  await select(["e1"]);
  const f = await at("e1");
  await drag([f, [f[0] + 30, f[1] + 10], [f[0] + 60, f[1] + 30]]);
  await wait(1400);
  check((await shellOps("prepare_drag")).length === 0 && (await outs()).length === 0 && (await sent("board_edit")).length === 1, "a move inside the window makes no copy", await shellOps("prepare_drag"));
  // Ctrl+C: the selected pictures' items, each once, as from the grid; a text alone copies nothing; the menu has it too.
  await reset();
  await select(["e0", "again", "e1", "note", "gone"]);
  await ctrlC();
  const bcopy = await sent("copy");
  check(bcopy.length === 1 && J([...bcopy[0].ids].sort()) === J(["p0", "p1"]), "Ctrl+C on the board: the selected pictures' items, each once", bcopy);
  await reset();
  await select(["note"]);
  await ctrlC();
  check((await sent("copy")).length === 0, "Ctrl+C with a text alone: nothing copied", await sent("copy"));
  await reset();
  await select([]);
  const m0 = await at("e0");
  await k.s("Input.dispatchMouseEvent", { type: "mousePressed", x: m0[0], y: m0[1], button: "right", buttons: 2, clickCount: 1 });
  await k.s("Input.dispatchMouseEvent", { type: "mouseReleased", x: m0[0], y: m0[1], button: "right", buttons: 0, clickCount: 1 });
  await wait(300);
  const copyMi = await k.js(`(() => { const m = [...document.querySelectorAll("button.mi")].find((x) => /복사/.test(x.textContent) && /Ctrl\\+C/.test(x.textContent)); if (m) m.click(); return !!m; })()`);
  await wait(250);
  const mcopy = await sent("copy");
  check(copyMi && mcopy.length === 1 && J(mcopy[0].ids) === J(["p0"]), "the element's menu: 복사 (Ctrl+C) copies its item", [copyMi, mcopy]);
  await dshot("desktop-1-board");
  await k.js(`closeLayer(BOARD.root); true`);
  await k.until(`!BOARD`, 8000);

  console.log("6: the confirmation and the export sheet on the desktop");
  await reset();
  await k.js(`confirmDeleteForever({ ids: ["p0"], title: "?" }); true`);
  await opened(k);
  const dd = await dialog(k), asked = await sent("boards_using");
  check(!!dd && dd.note === "보드 3개에서 쓰고 있습니다" && asked.length === 1 && J(asked[0].ids) === J(["p0"]) && asked[0].trash === false, "the shell is asked and the line shows", [dd, asked]);
  await dshot("desktop-2-delete");
  await cancel(k);
  await k.js(`openExport("folder"); true`);
  check(await k.until(`!!document.querySelector("#xf-boards")`, 8000), "the export sheet counts boards left out", await k.js(`(document.querySelector("#xf-sum") || {}).textContent || ""`));
  await dshot("desktop-3-export");
  check(k.errors.length === 0, "no page errors (desktop)", k.errors);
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
