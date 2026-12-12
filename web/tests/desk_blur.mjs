// The blur gradient over the gallery's drag strip: scroll the gallery so drawings pass under the
// toolbar and take a picture of the top of the window. `--tag before` switches the two blur layers off
// (`.d-toolbar::before/::after`), so the same page gives the picture without them. It also checks that the
// layers exist, blur with a mask (the blur fades out instead of ending at a line), sit behind the buttons
// and take no pointer events (a press on the toolbar's blank space still reaches the toolbar).
//   node web/tests/desk_blur.mjs [--port 8990] [--out target/shots-desktop] [--tag after|before]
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
const PORT = +arg("port", 8990);
const OUT = path.resolve(ROOT, arg("out", "target/shots-desktop"));
const TAG = arg("tag", "after");
const W = 1200, H = 760;

const PALETTE = ["245,214,170", "232,178,140", "160,199,228", "200,217,178", "228,183,168", "217,199,160", "181,199,217", "243,226,196"];
const ITEMS = Array.from({ length: 36 }, (_, i) => ({
  id: "demo" + String(i).padStart(2, "0"), name: "picture_" + i, ext: "jpg", mime: "image/jpeg", size: 400000, width: 1600, height: i % 3 ? 1000 : 1400,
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
const THUMB = `(it) => {
  const palette = ${JSON.stringify(PALETTE)};
  const i = +it.id.slice(4), c = palette[i % palette.length], w = 320, h = it.height > 1200 ? 450 : 200;
  let s = "";
  for (let k = 0; k < 14; k++) s += '<rect x="' + (k * 24) + '" y="0" width="12" height="' + h + '" fill="rgba(40,30,30,.45)"/>';
  for (let k = 1; k < 5; k++) s += '<circle cx="' + (w * 0.3 + k * 30) + '" cy="' + (h * 0.5) + '" r="' + (k * 16) + '" fill="none" stroke="rgba(255,255,255,.85)" stroke-width="3"/>';
  const svg = '<svg xmlns="http://www.w3.org/2000/svg" width="' + w + '" height="' + h + '"><rect width="' + w + '" height="' + h + '" fill="rgb(' + c + ')"/>' + s + '</svg>';
  return "data:image/svg+xml;charset=utf-8," + encodeURIComponent(svg);
}`;

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-desk-blur-"));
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
  await t.js(`document.querySelector("#main").scrollTop = 420; true`);
  if (TAG === "before") {
    await t.js(`(() => { const s = document.head.appendChild(document.createElement("style")); s.textContent = ".d-toolbar::before, .d-toolbar::after { display: none !important; }"; return true; })()`);
  }
  await wait(500);

  const info = await t.js(`(() => {
    const tb = document.querySelector("#d-toolbar"), r = tb.getBoundingClientRect();
    const st = (p) => { const c = getComputedStyle(tb, p); return { content: c.content, backdrop: c.backdropFilter || c.webkitBackdropFilter, mask: c.maskImage || c.webkitMaskImage, z: c.zIndex, pe: c.pointerEvents, display: c.display }; };
    const blank = document.elementFromPoint(r.left + r.width * 0.5, 6);
    return { box: [r.left, r.top, r.right, r.bottom], before: st("::before"), after: st("::after"), blankHit: blank && blank.id, scrolled: document.querySelector("#main").scrollTop };
  })()`);
  const on = info.before.display === "block" && info.after.display === "block";
  if (TAG === "before") check(!on, "before: the blur layers are switched off", info.before.display);
  else {
    check(on && /blur\(/.test(info.before.backdrop) && /blur\(/.test(info.after.backdrop), "two blur layers over the drag strip", { before: info.before.backdrop, after: info.after.backdrop });
    check(/gradient/.test(info.before.mask) && /gradient/.test(info.after.mask), "both layers fade out under a gradient mask", { before: info.before.mask, after: info.after.mask });
    check(info.before.z === "-1" && info.after.z === "-1" && info.before.pe === "none" && info.after.pe === "none", "layers sit behind the buttons and take no pointer events", { z: info.before.z, pe: info.before.pe });
  }
  check(info.blankHit === "d-toolbar", "a press on the toolbar's blank space still reaches the toolbar", info.blankHit);
  check(info.scrolled > 0, "the gallery is scrolled", info.scrolled);

  const shot = async (name, clip) => {
    const r = await t.s("Page.captureScreenshot", { format: "png", clip });
    if (!r.result) throw new Error("captureScreenshot: " + JSON.stringify(r.error));
    fs.mkdirSync(OUT, { recursive: true });
    fs.writeFileSync(path.join(OUT, name + ".png"), Buffer.from(r.result.data, "base64"));
    console.log("  " + name + ".png");
  };
  await shot(`blur-${TAG}`, { x: 0, y: 0, width: W, height: H, scale: 1 });
  await shot(`blur-${TAG}-top`, { x: 230, y: 0, width: 760, height: 150, scale: 2 });
  if (t.errors.length) console.log("  page errors: " + t.errors.slice(0, 3).join(" · "));
} finally {
  if (br) await br.close();
  srv.close();
  await wait(300);
  rmrf(tmp);
}
process.exit(failed ? 1 : 0);
