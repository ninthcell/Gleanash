// The inspector's preview of one selected picture is never cropped: the picture keeps its own aspect
// ratio. A wide picture fits the inspector's width, a tall or square one fits the preview's height.
//   node web/tests/desk_insp_fit.mjs [--port 8991] [--out target/shots-desktop] [--tag after|before]
// `--tag before` takes the pictures of the old preview (a 150 px box, cropped: the `fit` class is taken off) and checks nothing.
// Like desk_blur.mjs the page runs with `window.__TAURI__` answering from a small made-up library.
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
const TAG = arg("tag", "after");
const W = 1200, H = 760;

const SIZES = [[3000, 4000], [4000, 3000], [4000, 1000], [2000, 2000], [1000, 4000], [3000, 2000]];
const ITEMS = SIZES.map(([width, height], i) => ({
  id: "demo" + String(i).padStart(2, "0"), name: "picture_" + i, ext: "jpg", mime: "image/jpeg", size: 400000, width, height,
  tags: [], folders: [], annotation: "", url: "", star: 0, palette: [],
  added: 1763000000000 + i * 604800000, modified: 1763000000000 + i * 604800000, deleted: false, has_thumb: true, members: [], file: true,
}));
const COUNTS = { all: ITEMS.length, uncat: ITEMS.length, untagged: ITEMS.length, trash: 0, tags: [], exts: [["jpg", ITEMS.length]], folders: {} };
const TRANSPORT = `
window.__TAURI__ = {
  core: {
    invoke: async (cmd, payload) => {
      if (cmd !== "gl") return { maximized: false, on_top: false, focused: true, demo: false };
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
// A thumbnail of the entry's own aspect ratio (a drawing with a border, so a crop would show).
const THUMB = `(it) => {
  const w = 320, h = Math.round(320 * it.height / it.width);
  const svg = '<svg xmlns="http://www.w3.org/2000/svg" width="' + w + '" height="' + h + '"><rect width="' + w + '" height="' + h + '" fill="rgb(160,199,228)"/><rect x="3" y="3" width="' + (w - 6) + '" height="' + (h - 6) + '" fill="none" stroke="rgb(40,30,30)" stroke-width="6"/><circle cx="' + (w / 2) + '" cy="' + (h / 2) + '" r="' + (Math.min(w, h) / 3) + '" fill="rgb(245,214,170)"/></svg>';
  return "data:image/svg+xml;charset=utf-8," + encodeURIComponent(svg);
}`;

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-insp-fit-"));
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
  if (!(await t.until(`!!document.querySelector("#d-side") && document.querySelectorAll(".card").length >= 6`, 30000))) {
    throw new Error("the desktop layout did not draw: " + JSON.stringify(t.errors.concat(t.logs).slice(-4)));
  }
  await t.js(`DS.thumb = ${THUMB}; HMUI.refresh(); true`);
  await wait(600);
  await t.js(`(() => { if (!document.documentElement.classList.contains("insp-on")) toggleInspector(); return true; })()`); // open on the first start
  await wait(500);

  const shot = async (name) => {
    const r = await t.s("Page.captureScreenshot", { format: "png", clip: { x: W - 330, y: 0, width: 330, height: 420, scale: 2 } });
    if (!r.result) throw new Error("captureScreenshot: " + JSON.stringify(r.error));
    fs.mkdirSync(OUT, { recursive: true });
    fs.writeFileSync(path.join(OUT, name + ".png"), Buffer.from(r.result.data, "base64"));
    console.log("  " + name + ".png");
  };
  for (const [i, [w, h]] of SIZES.entries()) {
    const id = ITEMS[i].id;
    await t.js(`HMUI.select(["${id}"]); true`);
    if (!(await t.until(`(() => { const im = document.querySelector("#d-insp-panel #i-prev img"); return !!im && !!im.src && im.complete && im.naturalWidth > 0; })()`, 8000))) {
      check(false, `${w}x${h}: the preview drew`, t.errors.concat(t.logs).slice(-3));
      continue;
    }
    if (TAG === "before") await t.js(`document.querySelector("#d-insp-panel #i-prev").classList.remove("fit"); true`);
    await wait(150);
    if (TAG === "before") { await shot(`insp-fit-before-${w}x${h}`); continue; }
    const m = await t.js(`(() => {
      const im = document.querySelector("#d-insp-panel #i-prev img"), r = im.getBoundingClientRect(), box = document.querySelector("#d-insp-panel #i-prev").getBoundingClientRect();
      return { w: r.width, h: r.height, boxW: box.width, boxH: box.height, fit: getComputedStyle(im).objectFit };
    })()`);
    const ar = w / h, got = m.w / m.h, H_MAX = 220;
    check(Math.abs(got - ar) < 0.02, `${w}x${h}: the box keeps the picture's aspect ratio (no crop)`, { want: +ar.toFixed(3), got: +got.toFixed(3) });
    check(m.w <= m.boxW + 0.5 && m.h <= H_MAX + 0.5, `${w}x${h}: it fits inside the inspector's width and ${H_MAX}px of height`, m);
    if (ar >= 1 && H_MAX * ar > m.boxW) check(Math.abs(m.w - m.boxW) < 0.5, `${w}x${h}: a wide picture fits the width`, m);
    else check(Math.abs(m.h - H_MAX) < 0.5, `${w}x${h}: a tall or square picture fits the height`, m);
    await shot(`insp-fit-after-${w}x${h}`);
  }
  if (t.errors.length) console.log("  page errors: " + t.errors.slice(0, 3).join(" · "));
} finally {
  if (br) await br.close();
  srv.close();
  await wait(300);
  rmrf(tmp);
}
process.exit(failed ? 1 : 0);
