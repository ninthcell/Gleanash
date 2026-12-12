// The inspector's top strip while the info is scrolled: the strip under the caption buttons keeps moving the window
// (`shell("drag")` from `dragRegion()`) and blurs what scrolls under it (the blur gradient); a field that has scrolled under the
// strip takes no press. Writes `insp-<tag>.png` (the right-hand part of the window) of the unscrolled and the scrolled panel.
//   node web/tests/desk_insp_drag.mjs [--port 8991] [--out target/shots-desktop]
// Like desk_shots.mjs the page runs with `window.__TAURI__` answering from a small made-up library.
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
const PORT = +arg("port", 8991);
const OUT = path.resolve(ROOT, arg("out", "target/shots-desktop"));
const W = 1200, H = 520; // low, so the info (picture, stars, tags, folders, memo, address, palette) has to scroll

const PALETTE = ["245,214,170", "232,178,140", "160,199,228", "200,217,178", "228,183,168", "217,199,160", "181,199,217", "243,226,196"];
const ITEMS = Array.from({ length: 16 }, (_, i) => ({
  id: "demo" + String(i).padStart(2, "0"), name: "picture_" + i, ext: "jpg", mime: "image/jpeg", size: 400000, width: 3000, height: 4000,
  tags: ["풍경", "sky"], folders: [], annotation: "", url: "", star: 0, palette: [],
  added: 1763000000000 + i * 604800000, modified: 1763000000000 + i * 604800000, deleted: false, has_thumb: true, members: [], file: true,
}));
const COUNTS = { all: ITEMS.length, uncat: ITEMS.length, untagged: 0, trash: 0, tags: [["풍경", ITEMS.length], ["sky", ITEMS.length]], exts: [["jpg", ITEMS.length]], folders: {} };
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
          case "folders": return [];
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
// A busy drawing (stripes and rings), so a blur is easy to see.
const THUMB = `(it) => {
  const palette = ${JSON.stringify(PALETTE)};
  const i = +it.id.slice(4), c = palette[i % palette.length], w = 300, h = 400;
  let s = "";
  for (let k = 0; k < 13; k++) s += '<rect x="' + (k * 24) + '" y="0" width="12" height="' + h + '" fill="rgba(40,30,30,.45)"/>';
  for (let k = 1; k < 5; k++) s += '<circle cx="' + (w * 0.4 + k * 20) + '" cy="' + (h * 0.5) + '" r="' + (k * 22) + '" fill="none" stroke="rgba(255,255,255,.85)" stroke-width="3"/>';
  const svg = '<svg xmlns="http://www.w3.org/2000/svg" width="' + w + '" height="' + h + '"><rect width="' + w + '" height="' + h + '" fill="rgb(' + c + ')"/>' + s + '</svg>';
  return "data:image/svg+xml;charset=utf-8," + encodeURIComponent(svg);
}`;

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-desk-inspdrag-"));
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
  if (!(await t.until(`!!document.querySelector("#d-side") && document.querySelectorAll(".card").length >= 8`, 30000))) {
    throw new Error("the desktop layout did not draw: " + JSON.stringify(t.errors.concat(t.logs).slice(-4)));
  }
  await t.js(`DS.thumb = ${THUMB}; HMUI.refresh(); true`);
  await wait(600);
  const probe = `(() => { const top = document.querySelector("#d-insp-top"); return !!top && getComputedStyle(top).visibility === "visible"; })()`;
  // The panel is open on the first start: close it first, to see the closed strip.
  await t.js(`(() => { if (document.documentElement.classList.contains("insp-on")) HMUI.toggleInspector(); return true; })()`);
  await wait(450);
  check(!(await t.js(probe)), "the strip is hidden with the panel while the inspector is closed");

  const first = await t.js(`document.querySelector(".card").dataset.id`);
  await t.js(`(() => { const el = document.querySelector('.card[data-id="${first}"]'), r = el.getBoundingClientRect();
    el.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, pointerId: 1, button: 0, buttons: 1, clientX: r.left + 30, clientY: r.top + 30 }));
    el.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, cancelable: true, pointerId: 1, button: 0, buttons: 0, clientX: r.left + 30, clientY: r.top + 30 }));
    HMUI.toggleInspector(); return true; })()`);
  if (!(await t.until(`(() => { const p = document.querySelector("#d-insp-panel"); return !!p && getComputedStyle(p).visibility === "visible" && !!document.querySelector("#i-name"); })()`, 10000))) throw new Error("the inspector did not open");
  await wait(450); // the panel slides in (240 ms)
  check(await t.js(probe), "the strip is there once the inspector is open");

  const state = (x, ys) => t.js(`(() => {
    const p = document.querySelector("#d-insp-panel"), top = document.querySelector("#d-insp-top");
    const rect = (e) => { const r = e.getBoundingClientRect(); return [r.left, r.top, r.right, r.bottom]; };
    const ops = (x, y) => {
      const el = document.elementFromPoint(x, y);
      if (!el) return { hit: null, drag: false };
      const before = window.__shellOps.length;
      el.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true, button: 0, buttons: 1, detail: 1, clientX: x, clientY: y }));
      return { hit: (el.id || el.tagName) + "", drag: window.__shellOps.slice(before).includes("drag") };
    };
    const cs = (pe) => { const c = getComputedStyle(top, pe); return { backdrop: c.backdropFilter || c.webkitBackdropFilter, opacity: c.opacity, mask: c.maskImage || c.webkitMaskImage }; };
    return { scrollTop: p.scrollTop, scrollMax: p.scrollHeight - p.clientHeight, panel: rect(p), strip: rect(top), scrolled: top.classList.contains("scrolled"),
      before: cs("::before"), after: cs("::after"), presses: ${JSON.stringify(ys)}.map((y) => ({ y, ...ops(${x}, y) })) };
  })()`);
  const shot = async (name) => {
    const r = await t.s("Page.captureScreenshot", { format: "png", clip: { x: W - 340, y: 0, width: 340, height: H, scale: 2 } });
    if (!r.result) throw new Error("captureScreenshot: " + JSON.stringify(r.error));
    fs.mkdirSync(OUT, { recursive: true });
    fs.writeFileSync(path.join(OUT, name + ".png"), Buffer.from(r.result.data, "base64"));
    console.log("  " + name + ".png");
  };

  // Press in the strip left of the caption buttons (they sit at the far right) and below it.
  const x = W - 200, probes = [4, 20, 38, 60, 100];
  let s = await state(x, probes);
  check(s.scrollMax > 120, "the info is taller than the panel (it can scroll)", { scrollMax: s.scrollMax });
  check(s.panel[0] > 0 && s.strip[0] >= s.panel[0] && s.strip[2] === W && s.strip[3] === 40, "the strip is the panel's top 40 px, inside its border", { panel: s.panel, strip: s.strip });
  check(!s.scrolled && s.before.opacity === "0" && s.after.opacity === "0", "not scrolled: the blur layers are off", { scrolled: s.scrolled });
  check(s.presses.filter((p) => p.y < 40).every((p) => p.drag), "not scrolled: the top strip drags the window", s.presses);
  check(s.presses.filter((p) => p.y >= 40).every((p) => !p.drag), "not scrolled: the info below the strip does not", s.presses);
  await shot("insp-unscrolled");

  await t.js(`document.querySelector("#d-insp-panel").scrollTop = 170; true`);
  await wait(500);
  s = await state(x, probes);
  check(s.scrollTop > 100, "the info is scrolled", { scrollTop: s.scrollTop });
  check(s.scrolled && s.before.opacity === "1" && s.after.opacity === "1", "scrolled: the blur layers are on", { before: s.before.opacity, after: s.after.opacity });
  check(/blur\(/.test(s.before.backdrop) && /blur\(/.test(s.after.backdrop) && /gradient/.test(s.before.mask) && /gradient/.test(s.after.mask),
    "two blur layers, each under a gradient mask (the blur fades out)", { before: s.before, after: s.after });
  check(s.presses.filter((p) => p.y < 40).every((p) => p.drag && p.hit === "d-insp-top"), "scrolled: the top strip still drags the window, whatever is under it", s.presses);
  check(s.presses.filter((p) => p.y >= 40).every((p) => !p.drag), "scrolled: the info below the strip does not drag", s.presses);
  // A field that has scrolled under the strip: the press on it is the strip's (drag), not the field's.
  const under = await t.js(`(() => {
    const p = document.querySelector("#d-insp-panel"), f = document.querySelector("#i-name");
    p.scrollTop += f.getBoundingClientRect().top - 14; // the title field now straddles y = 20
    const r = f.getBoundingClientRect(), el = document.elementFromPoint(Math.round(r.left + r.width / 2), 20);
    return { fieldTop: r.top, fieldBottom: r.bottom, hit: el && el.id };
  })()`);
  check(under.fieldTop < 20 && under.fieldBottom > 20 && under.hit === "d-insp-top", "a field scrolled under the strip is covered by it", under);
  await shot("insp-scrolled");

  await t.js(`document.querySelector("#d-insp-panel").scrollTop = 0; true`);
  await wait(500);
  s = await state(x, [20]);
  check(!s.scrolled && s.before.opacity === "0", "back at the top: the blur layers are off again", { scrolled: s.scrolled });
  if (t.errors.length) console.log("  page errors: " + t.errors.slice(0, 3).join(" · "));
} finally {
  if (br) await br.close();
  srv.close();
  await wait(300);
  rmrf(tmp);
}
process.exit(failed ? 1 : 0);
