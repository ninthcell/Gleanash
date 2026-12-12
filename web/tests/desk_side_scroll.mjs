// The desktop sidebar keeps its scroll position when it is drawn again (headless Edge).
// A new item changes the counts, which redraws #d-side; the list used to jump back to the top.
// This test scrolls the sidebar's list down, redraws it (the counts event, a folder-tree toggle)
// and checks the scroll position is the same. A second pass opens the demo scrapbook (status `demo`) and checks
// that the device entry points are not offered (the demo never connects to another device).
//   node web/tests/desk_side_scroll.mjs [--port 8979]
// Like desk_drag.mjs the page runs with `window.__TAURI__` answering from a small made-up
// library with many folders; the screen code and the stylesheet are the ones the shell embeds.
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
const W = 1200, H = 600;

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
          case "status": return { state: "open", name: "내 스크랩북", demo: localStorage.getItem("testDemo") === "1" };
          case "folders": return Array.from({ length: 60 }, (_, i) => ({ id: "f-" + i, name: "folder " + i, parent: null, color: "", locked: false, open: false }));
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

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-desk-side-scroll-"));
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
  if (!(await t.until(`!!document.querySelector("#d-side .d-scroll .d-row[data-folder]") && document.querySelectorAll(".card").length >= 8`, 30000))) {
    throw new Error("the desktop layout did not draw: " + JSON.stringify(t.errors.concat(t.logs).slice(-4)));
  }
  await wait(500);
  const sc = `document.querySelector("#d-side .d-scroll")`;
  const max = await t.js(`${sc}.scrollHeight - ${sc}.clientHeight`);
  check(max > 200, "the sidebar list overflows (there is something to scroll)", { max });
  const want = await t.js(`(() => { const s = ${sc}; s.scrollTop = 300; return s.scrollTop; })()`);
  check(want > 0, "the sidebar list scrolled down", { want });
  await t.js(`deskEvent({ t: "counts" })`);
  await wait(100);
  check((await t.js(`${sc}.scrollTop`)) === want, "a counts event redraws the sidebar and keeps the scroll position");
  await t.js(`renderSidebar()`);
  check((await t.js(`${sc}.scrollTop`)) === want, "a second redraw keeps it too");
  // The demo scrapbook offers no way to add a device or to set up syncing.
  check((await t.js(`!!document.querySelector("#d-sync")`)) === true, "a normal scrapbook shows the sync pill in the sidebar");
  await t.js(`localStorage.setItem("testDemo", "1"); true`);
  await t.go("/");
  if (!(await t.until(`!!document.querySelector("#d-side .d-demo")`, 30000))) throw new Error("the demo layout did not draw");
  check((await t.js(`!document.querySelector("#d-sync")`)), "the demo hides the sync pill (add device / device list)");
  await t.js(`document.querySelector("#d-settings").click(); true`);
  check(!!(await t.until(`!!document.querySelector("#settings #s-close")`, 10000)), "the demo's settings opens");
  check((await t.js(`!document.querySelector("#settings #s-devices")`)), "the demo's settings has no devices entry");
  check((await t.js(`(() => { const g = document.querySelector("#settings .d-fields"); return !!g && g.hidden && getComputedStyle(g).display === "none" && document.querySelector("#settings #s-save").hidden; })()`)), "the demo's settings hides the sync settings and their save button");
  if (t.errors.length) console.log("  page errors: " + t.errors.slice(0, 3).join(" · "));
} finally {
  if (br) await br.close();
  srv.close();
  await wait(300);
  rmrf(tmp);
}
process.exit(failed ? 1 : 0);
