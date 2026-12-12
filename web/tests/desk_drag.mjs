// Which pixels of the desktop window move the window when pressed (headless Edge).
// The Tauri window has no frame: the page asks the shell for the system's move loop
// (`shell("drag")`) from `dragRegion()` (web/js/7-desktop.js). This test presses the mouse
// button on a grid of points over the library window, records the points where the page
// asked for that move loop, checks the sidebar's top strip is among them (and its rows and
// buttons are not), and paints the drag area green over a screenshot. Then the same over an
// open viewer: its top strip and the blank part of its button row move the window,
// the photo and the buttons do not. The viewer's controls and the window buttons hide with the
// pointer away from the edges.
//   node web/tests/desk_drag.mjs [--port 8978] [--out target/shots-desktop] [--tag after]
// Like desk_shots.mjs the page runs with `window.__TAURI__` answering from a small made-up
// library; the screen code and the stylesheet are the ones the shell embeds.
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const arg = (k, d) => {
  const i = argv.indexOf("--" + k);
  return i >= 0 ? argv[i + 1] : d;
};
const PORT = +arg("port", 0); // 0: a free port (sweep runs several of these together)
const OUT = path.resolve(ROOT, arg("out", "target/shots-desktop"));
const TAG = arg("tag", "after");
const W = 1200, H = 760, STEP = 4;

const ITEMS = Array.from({ length: 16 }, (_, i) => ({
  id: "demo" + String(i).padStart(2, "0"), name: "picture_" + i, ext: "jpg", mime: "image/jpeg", size: 400000, width: 1600, height: 1000,
  tags: i % 2 ? ["풍경"] : [], folders: i % 3 === 0 ? ["f-a"] : [], annotation: "", url: "", star: 0, palette: [],
  added: 1763000000000 + i * 604800000, modified: 1763000000000 + i * 604800000, deleted: false, has_thumb: true, members: [], file: true,
}));
const COUNTS = {
  all: ITEMS.length, uncat: ITEMS.filter((x) => !x.folders.length).length, untagged: ITEMS.filter((x) => !x.tags.length).length, trash: 0,
  tags: [["풍경", ITEMS.filter((x) => x.tags.length).length]], exts: [["jpg", ITEMS.length]], folders: { "f-a": ITEMS.filter((x) => x.folders.length).length },
};
const TRANSPORT = `
window.__shellOps = [];
window.__TAURI__ = {
  core: {
    invoke: async (cmd, payload) => {
      if (cmd !== "gl") { window.__shellOps.push(payload && payload.op); return { maximized: false, on_top: false, focused: true, demo: false }; }
      const env = JSON.parse(new TextDecoder().decode(payload));
      const items = ${JSON.stringify(ITEMS)};
      const answer = () => {
        switch (env.cmd) {
          case "status": return { state: "open", name: "내 스크랩북", demo: false };
          case "folders": return [{ id: "f-a", name: "배경", parent: null, color: "", locked: false, open: false }];
          case "counts": return ${JSON.stringify(COUNTS)};
          case "info": return { device: "DESKTOP", dir: "C:\\\\Pictures\\\\Gleanash", hidden: 0, broken: 0, needs_key: [] };
          case "sync_status": return { relay: true, running: true, role: "archive", local_only: 0, wanted: 0, parked: 0, error: "", diverged: false, transfers: [], peers: [] };
          case "settings": return { lang: "ko", relay: "", keep_running: true, dpapi: true, remember_key: true, direct: true };
          case "space": return { full: null, read_only: false, unsaved: false, text: "" };
          case "devices": return [];
          case "members": return [];
          case "member_state": return { me: "m1" };
          case "backup": return { dest: "", every: "off", last: null, archives_unseen: [] };
          case "item": return { id: env.id, original_here: true, local_only: false };
          case "list": return { rev: 1, total: items.length, offset: 0, items };
          case "recently_deleted": return [];
          case "missing_originals": return [];
          default: return null;
        }
      };
      return new TextEncoder().encode(JSON.stringify({ v: 1, id: env.id, ok: true, result: answer() }));
    },
  },
  event: { listen: async () => () => {} },
};
`;

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-desk-drag-"));
const DIST = path.join(tmp, "dist");
const built = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${DIST}`], { encoding: "utf8" });
if (built.status !== 0) {
  console.error(built.stderr || built.stdout);
  process.exit(1);
}
const srv = await serveDist(DIST, PORT);
let br = null, failed = 0;
const check = (ok, what, detail) => {
  failed += ok ? 0 : 1;
  console.log(`${ok ? "ok  " : "FAIL"} ${what}`, detail === undefined ? "" : JSON.stringify(detail));
};
try {
  br = await browser({ exe: EDGE, profile: path.join(tmp, "profile"), base: srv.base });
  const t = await br.tab();
  await t.s("Emulation.setDeviceMetricsOverride", { width: W, height: H, deviceScaleFactor: 1, mobile: false });
  await t.s("Page.addScriptToEvaluateOnNewDocument", { source: TRANSPORT });
  await t.go("/");
  if (!(await t.until(`!!document.querySelector("#d-side") && document.querySelector("#d-side .d-row") && document.querySelectorAll(".card").length >= 8`, 30000))) {
    throw new Error("the desktop layout did not draw: " + JSON.stringify(t.errors.concat(t.logs).slice(-4)));
  }
  await wait(500);

  // Press at every STEP-th point; a point is "drag" when that press made the page ask for the move loop.
  const pressGrid = () => t.js(`(() => {
    const cols = Math.ceil(${W} / ${STEP}), rows = Math.ceil(${H} / ${STEP}), cells = new Uint8Array(cols * rows);
    for (let r = 0; r < rows; r++) for (let c = 0; c < cols; c++) {
      const x = c * ${STEP} + ${STEP} / 2, y = r * ${STEP} + ${STEP} / 2, el = document.elementFromPoint(x, y);
      if (!el) continue;
      const before = window.__shellOps.length;
      el.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true, button: 0, buttons: 1, detail: 1, clientX: x, clientY: y }));
      if (window.__shellOps.slice(before).includes("drag")) cells[r * cols + c] = 1;
    }
    return { cols, rows, cells: Array.from(cells) };
  })()`);
  let grid = await pressGrid();
  const isDrag = (x, y) => grid.cells[Math.floor(y / STEP) * grid.cols + Math.floor(x / STEP)] === 1;
  const rect = (sel) => t.js(`(() => { const r = document.querySelector(${JSON.stringify(sel)}).getBoundingClientRect(); return [r.left, r.top, r.right, r.bottom]; })()`);
  const side = await rect("#d-side"), lib = await rect(".d-lib"), gear = await rect("#d-settings"), scroll = await rect("#d-side .d-scroll"), tb = await rect("#d-toolbar"), title = await rect("#d-title");
  const mid = (a, b) => (a + b) / 2;

  check(isDrag(side[0] + 6, 6), "sidebar: the top strip above the library name drags the window", { at: [side[0] + 6, 6] });
  check(isDrag(gear[0] - 6, mid(lib[1], lib[3])), "sidebar: the library name row (beside the settings button) drags the window", { at: [gear[0] - 6, mid(lib[1], lib[3])] });
  check(!isDrag(mid(gear[0], gear[2]), mid(gear[1], gear[3])), "sidebar: the settings button does not drag (it is a button)");
  check(!isDrag(mid(scroll[0], scroll[2]), scroll[1] + 15), "sidebar: a row below the strip does not drag");
  check(!isDrag(mid(scroll[0], scroll[2]), mid(scroll[1], scroll[3]) + 120), "sidebar: the list area does not drag");
  check(isDrag(mid(title[2], tb[2]) - 40, 32) || isDrag(mid(tb[0], tb[2]), 4), "toolbar: its blank space still drags the window");
  check(!isDrag(mid(title[0], title[2]), mid(title[1], title[3])), "toolbar: the title pill does not drag");
  check(!isDrag(600, 400), "gallery: the picture area does not drag");

  // Paint the drag area over the page and keep one picture of it.
  const paint = async (name, label) => {
    await t.js(`(() => {
      const cv = document.body.appendChild(document.createElement("canvas"));
      cv.width = ${W}; cv.height = ${H};
      cv.style.cssText = "position:fixed;left:0;top:0;width:${W}px;height:${H}px;z-index:99999;pointer-events:none";
      const g = cv.getContext("2d"), cells = ${JSON.stringify(grid.cells)};
      g.fillStyle = "rgba(0, 200, 90, .45)";
      for (let r = 0; r < ${grid.rows}; r++) for (let c = 0; c < ${grid.cols}; c++) if (cells[r * ${grid.cols} + c]) g.fillRect(c * ${STEP}, r * ${STEP}, ${STEP}, ${STEP});
      g.font = "bold 15px sans-serif";
      const text = "${TAG === "before" ? "BEFORE" : "AFTER"}${label}: green = pressing here moves the window";
      const w = g.measureText(text).width + 20;
      g.fillStyle = "rgba(0,0,0,.78)"; g.fillRect(${W} / 2 - w / 2, ${H} - 44, w, 30);
      g.fillStyle = "#6dffa8"; g.fillText(text, ${W} / 2 - w / 2 + 10, ${H} - 24);
      cv.id = "drag-paint";
      return true;
    })()`);
    await wait(300);
    const r = await t.s("Page.captureScreenshot", { format: "png", clip: { x: 0, y: 0, width: W, height: H, scale: 1 } });
    if (!r.result) throw new Error("captureScreenshot: " + JSON.stringify(r.error));
    fs.mkdirSync(OUT, { recursive: true });
    fs.writeFileSync(path.join(OUT, `${name}-${TAG}.png`), Buffer.from(r.result.data, "base64"));
    console.log(`  ${name}-${TAG}.png`);
    await t.js(`document.getElementById("drag-paint").remove(); true`);
  };
  await paint("drag-area", "");

  // The viewer covers the toolbar and the sidebar: its own top moves the window instead.
  const regions = () => t.js(`DRAG_REGIONS.length`);
  const before = await regions();
  for (let k = 0; k < 2; k++) { // twice: a closed viewer's areas leave the list
    await t.js(`openViewer(1); true`);
    if (!(await t.until(`!!document.querySelector(".viewer #v-drag")`, 5000))) throw new Error("the viewer did not open");
    if (k === 0) { await t.js(`closeTop(); true`); await t.until(`!document.querySelector(".viewer")`, 5000); }
  }
  await wait(400);
  check(await regions() === before + 2, "viewer: a closed viewer's drag areas are dropped when the next one opens", { before, now: await regions() });
  // The controls hide with the pointer away from the edges, the window's buttons with them.
  const mouse = (x, y) => t.s("Input.dispatchMouseEvent", { type: "mouseMoved", x, y, button: "none" });
  const shown = () => t.js(`["#v-back", "#v-next", "#w-max"].map((s) => { let e = document.querySelector(s), o = 1; for (; e; e = e.parentElement) o *= +getComputedStyle(e).opacity; return o > 0.99 ? 1 : o < 0.01 ? 0 : 0.5; }).join()`);
  await mouse(W / 2, H / 2);
  check(await t.until(`document.querySelector(".viewer").classList.contains("chrome-off")`, 8000) && (await wait(400), await shown()) === "0,0,0", "viewer: with the pointer in the middle back, next and the window buttons hide", await shown());
  await mouse(W / 2, 20); // …and the pointer stays at the top for the presses below
  await wait(400);
  check(await shown() === "1,1,1", "viewer: the pointer at the top brings them back", await shown());
  grid = await pressGrid();
  const vback = await rect("#v-back"), vmore = await rect("#v-more"), vsub = await rect("#v-sub"), vnext = await rect("#v-next"), wmax = await rect("#w-max");
  check(isDrag(600, 6) && isDrag(200, 20) && isDrag(vmore[0] - 60, 36), "viewer: the top strip drags the window", { at: [[600, 6], [200, 20], [vmore[0] - 60, 36]] });
  check(isDrag(mid(vback[2], vsub[0]), mid(vback[1], vback[3])) && isDrag(mid(vsub[2], vmore[0]), mid(vmore[1], vmore[3])), "viewer: the blank part of the button row drags the window");
  check(!isDrag(mid(vback[0], vback[2]), mid(vback[1], vback[3])) && !isDrag(mid(vmore[0], vmore[2]), mid(vmore[1], vmore[3])), "viewer: back and more do not drag (buttons)");
  check(!isDrag(mid(wmax[0], wmax[2]), mid(wmax[1], wmax[3])), "viewer: the caption buttons stay above the strip (no drag)");
  check(!isDrag(600, 400) && !isDrag(600, vback[3] + 20) && !isDrag(mid(vnext[0], vnext[2]), mid(vnext[1], vnext[3])), "viewer: the photo and the side buttons do not drag");
  await t.js(`document.querySelector(".viewer").classList.add("chrome-off"); true`);
  await wait(300);
  grid = await pressGrid();
  check(isDrag(600, 20) && isDrag(600, 6), "viewer, controls hidden: the top strip still drags the window");
  await t.js(`document.querySelector(".viewer").classList.remove("chrome-off"); true`);
  await wait(300);
  grid = await pressGrid();
  await paint("drag-area-viewer", " (viewer)");
  if (t.errors.length) console.log("  page errors: " + t.errors.slice(0, 3).join(" · "));
} finally {
  if (br) await br.close();
  srv.close();
  await wait(300);
  rmrf(tmp);
}
process.exit(failed ? 1 : 0);
