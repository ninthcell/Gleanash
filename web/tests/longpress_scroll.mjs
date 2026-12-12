// A long press in a scrolled grid of many pictures (with previews) must leave the pictures on screen.
// The long press draws the grid anew; the page is put back to its place in the same frame it was clamped to the top,
// so no scroll event follows. The cards chosen for the top then stayed on a page scrolled far down: an empty screen.
//   node web/tests/longpress_scroll.mjs [path/to/msedge.exe] [--port N]
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const PORT = +(argv[argv.indexOf("--port") + 1] || 0) || 0;
const N = +(process.env.LP_N || 240);
let fails = 0;
const check = (ok, what, got) => {
  console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 400)));
  if (!ok) fails++;
  return ok;
};

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-lp-"));
const DIST = path.join(tmp, "dist");
const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${DIST}`], { encoding: "utf8" });
if (r.status !== 0) { console.error(r.stderr || r.stdout); process.exit(1); }
const srv = await serveDist(DIST, PORT);
let br = null;

// What the grid shows now: the cards in the viewport, and how many of them have a decoded picture on.
const SHOWN = `(() => {
  const out = { cards: 0, withImg: 0, loaded: 0, hidden: 0, y: window.scrollY, nodes: document.querySelectorAll("#grid .card").length };
  for (const c of document.querySelectorAll("#grid .card")) {
    if (c.style.display === "none") continue;
    const r = c.getBoundingClientRect();
    if (r.bottom < 0 || r.top > innerHeight) continue;
    out.cards++;
    const im = c.querySelector("img");
    if (im) { out.withImg++; if (im.complete && im.naturalWidth > 0 && !c.classList.contains("ld")) out.loaded++; }
  }
  return out;
})()`;

try {
  br = await browser({ exe: EXE, profile: path.join(tmp, "profile"), base: srv.base });
  const t = await br.tab();
  await t.s("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
  await t.s("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  await t.s("Page.bringToFront");
  await t.go("/");
  check(await t.until(`!!document.querySelector("#w-create")`, 20000), "the first screen is up");
  await t.js(`createLibrary("lp test", "lp password 1")`);
  check(await t.until(`!!L.store && !!S.lib`, 40000), "the library is made");
  await t.js("enterLibrary()");
  check(await t.until(`!!document.querySelector("#fab")`, 20000), "the phone shell is up");
  const made = await t.js(`(async () => {
    const mk = (w, h, c) => new Promise((res) => { const cv = document.createElement("canvas"); cv.width = w; cv.height = h; const g = cv.getContext("2d");
      const gr = g.createLinearGradient(0, 0, w, h); gr.addColorStop(0, c[0]); gr.addColorStop(1, c[1]); g.fillStyle = gr; g.fillRect(0, 0, w, h); cv.toBlob(res, "image/jpeg", 0.8); });
    const files = [];
    for (let i = 0; i < ${N}; i++) {
      const h = (i * 47) % 360;
      files.push(new File([await mk(160 + (i % 3) * 40, 160 + ((i * 7) % 5) * 40, ["hsl(" + h + ",80%,60%)", "hsl(" + ((h + 90) % 360) + ",70%,30%)"])], "pic" + i + ".jpg", { type: "image/jpeg" }));
    }
    await uploadFiles(files, { folders: [], tags: [] });
    return S.lib.items.length; })()`);
  check(made === N, "many pictures added", made);
  await t.until(`!!document.querySelector(".sheet.open")`, 8000);
  await t.js(`closeAll()`);
  check(await t.until(`!document.querySelector(".scrim.open")`, 8000), "the upload sheet is closed", await t.js(`document.querySelector(".scrim.open") && document.querySelector(".scrim.open").outerHTML.slice(0, 300)`));
  await t.js(`refresh()`);
  check(await t.until(`document.querySelectorAll("#grid .card img").length > 3`, 20000), "the grid shows previews");
  await wait(1500);
  const before0 = await t.js(SHOWN);
  check(before0.loaded > 0 && before0.loaded === before0.cards, "the top of the grid is all loaded", before0);

  // Scroll far down (the way a finger does), let the previews come.
  await t.js(`window.scrollTo(0, Math.floor((document.documentElement.scrollHeight - innerHeight) * 0.6))`);
  await wait(1500);
  const before = await t.js(SHOWN);
  check(before.y > 1500 && before.cards > 3 && before.loaded === before.cards, "scrolled far down, every card in view is loaded", before);

  const mid = await t.js(`(() => { for (const c of document.querySelectorAll("#grid .card")) { const r = c.getBoundingClientRect(); if (r.top > 250 && r.bottom < 600 && document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2)?.closest(".card") === c) return { x: r.left + r.width / 2, y: r.top + r.height / 2 }; } return null; })()`);
  await t.s("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: mid.x, y: mid.y }] });
  await wait(620);
  const samples = [];
  for (let k = 0; k < 6; k++) { samples.push(await t.js(SHOWN)); await wait(60); }
  await t.s("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  check(await t.until(`!!document.querySelector("#b-cancel")`, 3000), "the long press opens the selection");
  await wait(1500);
  const after = await t.js(SHOWN);
  check(Math.abs(after.y - before.y) < 40, "the page stays where it was", [before.y, after.y]);
  check(after.cards >= before.cards - 1 && after.loaded === after.cards, "every card in view shows its picture after the long press", after);
  check(samples.every((s) => s.cards >= before.cards - 1), "and the cards were never gone while it happened", samples);

  // And once more with the selection open (a second long press, then the end of the selection).
  await t.js(`history.back()`);
  await wait(1500);
  const end = await t.js(SHOWN);
  check(Math.abs(end.y - before.y) < 40 && end.cards >= before.cards - 1 && end.loaded === end.cards, "and after the selection ends", end);
} catch (e) {
  console.error(e);
  fails++;
} finally {
  if (br) await br.close();
  srv.close();
  await rmrf(tmp);
}
console.log(fails ? `\n${fails} FAILED` : "\nall passed");
process.exit(fails ? 1 : 0);
