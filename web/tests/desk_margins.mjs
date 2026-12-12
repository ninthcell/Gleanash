// Margins of the desktop dialogs (html.desk, web/js/7-desktop.js) in headless Edge with a
// made-up library: every dialog is opened, screenshotted into target/shots-desktop/
// (git-ignored) and measured against the phone's rhythm (web/style.css, the base rules):
//   - rounded boxes (.group, .list, .notice, .pair-box) that follow each other in the same
//     parent are at least 8 px apart (the phone stacks them 10-12 px apart; touching boxes
//     look like a rendering glitch), and no two of them overlap;
//   - a control with its own capsule (a chip, a button, a field, the language select) has at least 8 px of room
//     above and below it inside its row (the phone's chips sit 12 px from the card's edge).
// The Tauri shell itself opens no window on a machine without a display,
// so the desktop page is driven as in desk_shots.mjs, with `window.__TAURI__` answering the
// command surface; the screen code and the stylesheet are the ones the shell embeds.
//   node web/tests/desk_margins.mjs [--port 8980] [--out target/shots-desktop] [--suffix after]
// Prints one line per dialog; exits non-zero when a measured gap is too small.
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
const SUFFIX = arg("suffix", "after");
const W = 1100, H = 900;
const MIN_GAP = 8;

const TRANSPORT = `
window.__TAURI__ = {
  core: {
    invoke: async (cmd, payload) => {
      if (cmd !== "gl") return { maximized: false, on_top: false, focused: true, demo: false };
      const env = JSON.parse(new TextDecoder().decode(payload));
      const answer = () => {
        switch (env.cmd) {
          case "status": return { state: "open", name: "Cola", demo: false };
          case "folders": return [];
          case "counts": return { all: 0, uncat: 0, untagged: 0, trash: 0, tags: [], exts: [], folders: {} };
          case "info": return { device: "DESKTOP-8F3K", dir: "C:\\\\Users\\\\halla\\\\Pictures\\\\Cola", hidden: 0, broken: 0, needs_key: [] };
          case "sync_status": return { relay: true, running: true, role: "archive", local_only: 0, wanted: 0, parked: 0, error: "", diverged: false, transfers: [], peers: [] };
          case "settings": return { lang: "ko", relay: "wss://relay.example.workers.dev", web_origin: "https://go.example.app", keep_running: true, autostart: true, dpapi: true, remember_key: true, direct: true };
          case "space": return { full: null, read_only: false, unsaved: false, text: "" };
          case "devices": return [{ id: "dev-this", name: "DESKTOP-8F3K", kind: "desktop", role: "archive", this: true, member: "m1", connected: true, direct: false, sync: "in_sync" },
            { id: "dev-mac", name: "MacBook Air", kind: "mac", role: "cache", member: "m1", connected: true, direct: false, sync: "in_sync" }];
          case "members": return [{ id: "m1", name: "내 PC" }];
          case "member_state": return { me: "m1" };
          case "backup": return { dest: "D:\\\\Backups\\\\Cola", every: "daily", last: null, archives_unseen: [] };
          case "export_probe": return { items: 254, bytes: 222900000, folders: 7, missing: 0, locked_closed: 0, multi_folder: 0, unlocked: [], trashed: 3 };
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

// [file name, expression that opens the dialog, the id its sheet gets (or "" for the top sheet)]
const DIALOGS = [
  ["settings", `openDeskSettings()`],
  ["export-archive", `openExport("archive")`],
  ["export-eagle", `openExport("eagle")`],
  ["export-folder", `openExport("folder")`],
  ["import", `openImport()`],
  ["devices", `openDevices()`],
  ["backup", `openBackup()`],
  ["change-password", `openChangePassword()`],
  ["export-result", `xfExportResult({ path: "D:\\Out\\Cola", format: "eagle", items: 254, files: 254, bytes: 222900000, skipped_missing: 2, seconds: 3.4 })`],
  ["import-result", `xfImportResult("x", { added: 120, merged: 3, unchanged: 1, folders_created: 4, folders_reused: 1, failed: 0, seconds: 3.2, wrong_password: ["보안"], protected: [{ id: "f1", name: "비공개" }] })`],
  ["archive-import", `archiveImportSheet("D:\\Out\\cola.gleanash", "pw", { name: "cola.gleanash", items: 254, folders: 7, bytes: 222900000, already: 3, trashed: 2, locked: [{ id: "f1", name: "비공개" }], locked_items: 5 })`],
];

const MEASURE = `(() => {
  const sheets = [...document.querySelectorAll(".sheet.open")];
  const sh = sheets[sheets.length - 1];
  if (!sh) return null;
  const R = (e) => e.getBoundingClientRect();
  const boxes = [...sh.querySelectorAll(".group, .list, .notice, .pair-box, .dlg-toggle")].filter((e) => R(e).height > 0);
  const gaps = [];
  for (const e of boxes) {
    const prev = e.previousElementSibling;
    if (!prev || !boxes.includes(prev)) continue;
    gaps.push({ a: prev.id || prev.className, b: e.id || e.className, gap: +(R(e).top - R(prev).bottom).toFixed(1) });
  }
  const controls = [];
  for (const c of sh.querySelectorAll(".row .chip, .row select, .row .btn, .row input:not([type=checkbox]):not([type=radio])")) {
    const row = c.closest(".row"), rr = R(row), cr = R(c);
    if (!cr.height) continue; // a control in a hidden row (the relay QR of a library with no relay) has no room to measure
    controls.push({ what: (c.textContent || c.id || c.tagName).trim().slice(0, 12), above: +(cr.top - rr.top).toFixed(1), below: +(rr.bottom - cr.bottom).toFixed(1) });
  }
  const r = R(sh);
  return { rect: [r.left, r.top, r.width, r.height], gaps, controls };
})()`;

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-desk-margins-"));
const DIST = path.join(tmp, "dist");
const built = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${DIST}`], { encoding: "utf8", env: process.env });
if (built.status !== 0) {
  console.error(built.stderr || built.stdout);
  process.exit(1);
}
const srv = await serveDist(DIST, PORT);
let br = null, failed = 0;
try {
  br = await browser({ exe: EDGE, profile: path.join(tmp, "profile"), base: srv.base });
  const t = await br.tab();
  await t.s("Emulation.setDeviceMetricsOverride", { width: W, height: H, deviceScaleFactor: 1, mobile: false });
  await t.s("Page.addScriptToEvaluateOnNewDocument", { source: TRANSPORT });
  await t.go("/");
  if (!(await t.until(`!!document.querySelector("#d-side")`, 30000))) {
    throw new Error("the desktop layout did not draw: " + JSON.stringify(t.errors.concat(t.logs).slice(-4)));
  }
  fs.mkdirSync(OUT, { recursive: true });
  for (const [name, open] of DIALOGS) {
    await t.js(`${open}; true`);
    await wait(700);
    const m = await t.js(MEASURE);
    if (!m) { failed++; console.log(`FAIL ${name}: no dialog opened`); continue; }
    const [x, y, w, h] = m.rect;
    const pad = 24;
    const clip = { x: Math.max(0, x - pad), y: Math.max(0, y - pad), width: Math.min(W, w + 2 * pad), height: Math.min(H, h + 2 * pad), scale: 1 };
    const shot = await t.s("Page.captureScreenshot", { format: "png", clip });
    if (!shot.result) throw new Error("captureScreenshot: " + JSON.stringify(shot.error));
    fs.writeFileSync(path.join(OUT, `margins-${name}-${SUFFIX}.png`), Buffer.from(shot.result.data, "base64"));
    const badGap = m.gaps.filter((g) => g.gap < MIN_GAP);
    const badCtl = m.controls.filter((c) => Math.min(c.above, c.below) < MIN_GAP);
    const ok = !badGap.length && !badCtl.length;
    failed += ok ? 0 : 1;
    console.log(`${ok ? "ok  " : "FAIL"} ${name}: box gaps [${m.gaps.map((g) => g.gap).join(", ")}], control room [${m.controls.map((c) => c.above + "/" + c.below).join(", ")}]`);
    await t.js(`while (document.querySelector(".sheet.open")) closeTop(); true`);
    await wait(300);
  }
} finally {
  if (br) await br.close();
  srv.close();
  await wait(300);
  rmrf(tmp);
}
if (failed) console.error(`${failed} dialog(s) have margins under ${MIN_GAP} px`);
process.exit(failed ? 1 : 0);
