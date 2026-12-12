// The open-source notice (설정 / 더 보기 → 오픈소스 라이선스, web/js/5c-install.js openLicenses) in headless Edge.
// Desktop layout (a made-up `window.__TAURI__`, like desk_side_scroll.mjs): the settings' link opens the sheet, the list
// has every package of web/third-party-licenses.json, an opened entry shows its licence text word for word, the search
// field filters by name. Then the phone layout (no shell): the sheet opens from the first screen's code and loads the
// same asset.
//   node web/tests/licenses.mjs [--port 8979] [--shots DIR]   (--shots: a PNG of each layout's sheet with jsQR open)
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
const PORT = +arg("port", 0);
const SHOTS = arg("shots", "");
const LIC = JSON.parse(fs.readFileSync(path.join(ROOT, "web", "third-party-licenses.json"), "utf8"));
const JSQR = LIC.packages.find((p) => p.name === "jsQR");
const JSQR_I = LIC.packages.indexOf(JSQR);

const TRANSPORT = `
window.__TAURI__ = {
  core: {
    invoke: async (cmd, payload) => {
      if (cmd !== "gl") return { maximized: false, on_top: false, focused: true, demo: false };
      const env = JSON.parse(new TextDecoder().decode(payload));
      const answer = () => {
        switch (env.cmd) {
          case "status": return { state: "open", name: "내 스크랩북", demo: false };
          case "folders": return [];
          case "counts": return { all: 0, uncat: 0, untagged: 0, trash: 0, tags: [], exts: [], folders: {} };
          case "info": return { device: "DESKTOP", dir: "C:\\\\Pictures\\\\Gleanash", hidden: 0, broken: 0, needs_key: [] };
          case "sync_status": return { relay: true, running: true, role: "archive", local_only: 0, wanted: 0, parked: 0, error: "", diverged: false, transfers: [], peers: [] };
          case "settings": return { lang: "ko", relay: "", keep_running: true, dpapi: true, remember_key: true, direct: true };
          case "space": return { full: null, read_only: false, unsaved: false, text: "" };
          case "devices": return [];
          case "members": return [];
          case "member_state": return { me: "m1" };
          case "backup": return { dest: "", every: "off", last: null, archives_unseen: [] };
          case "list": return { rev: 1, total: 0, offset: 0, items: [] };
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

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-licenses-"));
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
/** The checks of an open sheet, the same on both layouts. */
async function sheetChecks(t, where) {
  check(!!(await t.until(`document.querySelectorAll("#licenses .lic").length > 0`, 15000)), `${where}: the list loads`);
  check((await t.js(`document.querySelectorAll("#licenses .lic").length`)) === LIC.packages.length, `${where}: one entry per package`, LIC.packages.length);
  await t.js(`document.querySelector('#licenses .lic[data-i="${JSQR_I}"]').open = true; true`);
  await t.until(`!!document.querySelector('#licenses .lic[data-i="${JSQR_I}"] .lic-text')`, 5000);
  const text = await t.js(`document.querySelector('#licenses .lic[data-i="${JSQR_I}"] .lic-text').textContent`);
  check(text === LIC.texts[JSQR.files[0].text], `${where}: an opened entry shows its licence file word for word (jsQR)`);
  await t.js(`(() => { const q = document.querySelector("#lic-q"); q.value = "jsqr"; q.dispatchEvent(new Event("input")); return true; })()`);
  const shown = await t.js(`[...document.querySelectorAll("#licenses .lic")].filter((d) => !d.hidden).map((d) => d.dataset.name)`);
  check(shown.length === 1 && shown[0] === "jsqr", `${where}: the search field filters by name`, shown);
  if (SHOTS) {
    await wait(400);
    fs.mkdirSync(SHOTS, { recursive: true });
    const r = await t.s("Page.captureScreenshot", { format: "png" });
    fs.writeFileSync(path.join(SHOTS, `licenses-${where}.png`), Buffer.from(r.result.data, "base64"));
  }
}
try {
  br = await browser({ exe: EDGE, profile: path.join(tmp, "profile"), base: srv.base });
  const t = await br.tab();
  await t.s("Emulation.setDeviceMetricsOverride", { width: 1200, height: 800, deviceScaleFactor: 1, mobile: false });
  await t.s("Page.addScriptToEvaluateOnNewDocument", { source: TRANSPORT });
  await t.go("/");
  if (!(await t.until(`!!document.querySelector("#d-settings")`, 30000))) throw new Error("the desktop layout did not draw: " + JSON.stringify(t.errors.concat(t.logs).slice(-4)));
  await t.js(`document.querySelector("#d-settings").click(); true`);
  check(!!(await t.until(`!!document.querySelector("#settings #legal-oss")`, 10000)), "desktop: the settings shows the open-source licences link");
  await t.js(`document.querySelector("#settings #legal-oss").click(); true`);
  await sheetChecks(t, "desktop");
  if (t.errors.length) console.log("  page errors: " + t.errors.slice(0, 3).join(" · "));

  const p = await br.tab();
  await p.s("Emulation.setDeviceMetricsOverride", { width: 390, height: 800, deviceScaleFactor: 2, mobile: true });
  await p.go("/");
  if (!(await p.until(`typeof openLicenses === "function" && document.readyState === "complete"`, 30000))) throw new Error("the phone page did not load");
  check((await p.js(`legalLinksHtml().includes('id="legal-oss"')`)), "phone: the links under the build line include the licences link");
  await p.js(`openLicenses(); true`);
  await sheetChecks(p, "phone");
  if (p.errors.length) console.log("  page errors: " + p.errors.slice(0, 3).join(" · "));
} finally {
  if (br) await br.close();
  srv.close();
  await wait(300);
  rmrf(tmp);
}
process.exit(failed ? 1 : 0);
