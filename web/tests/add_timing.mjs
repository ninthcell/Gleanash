// How long adding one file takes in the web app: the number the add's progress sheet delay
// (ADD_PROGRESS_DELAY, web/js/5-upload.js) is chosen against. Headless Edge, a new library; each kind of
// file is added a few times through DS.addFile (preview + seal + commit, what uploadFiles waits for), each
// time with different bytes (no merge with an earlier add), at full speed and with the CPU slowed 4x and 6x
// (DevTools' throttling: roughly a mid-range and a low-end phone).
//
//   node web/tests/add_timing.mjs [browser.exe] [--runs 3]
//
// Nothing is asserted; it prints a table (median and max per kind and speed, in ms).
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const RUNS = +(argv[argv.indexOf("--runs") + 1] || 0) || 3;

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-add-timing-"));
const DIST = path.join(tmp, "dist");
const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${DIST}`], { encoding: "utf8" });
if (r.status !== 0) { console.error(r.stderr || r.stdout); process.exit(1); }
const srv = await serveDist(DIST, 0);
let br = null;

try {
  br = await browser({ exe: EXE, profile: path.join(tmp, "profile"), base: srv.base });
  const t = await br.tab();
  await t.go("/");
  await t.until(`!!document.querySelector("#w-create")`, 20000);
  await t.js(`createLibrary("timing", "timing password 1")`);
  await t.until(`!!L.store && !!S.lib`, 40000);
  await t.js(`enterLibrary()`);
  await t.until(`!!document.querySelector("#fab")`, 20000);

  // The files, made once in the page: photos (noise over gradients, so JPEG keeps them large, like a camera's),
  // a phone screenshot (PNG), a short video (canvas recording) and a large file the browser cannot preview.
  await t.js(`(async () => {
    const photo = async (W, H, q) => {
      const c = document.createElement("canvas"); c.width = W; c.height = H;
      const x = c.getContext("2d");
      const g = x.createLinearGradient(0, 0, W, H); g.addColorStop(0, "#3a6"); g.addColorStop(0.5, "#c84"); g.addColorStop(1, "#248");
      x.fillStyle = g; x.fillRect(0, 0, W, H);
      const tile = x.createImageData(512, 512);
      for (let i = 0; i < tile.data.length; i += 4) { const v = Math.random() * 255; tile.data[i] = v; tile.data[i + 1] = (v * 7) % 255; tile.data[i + 2] = 255 - v; tile.data[i + 3] = 40; }
      const tc = document.createElement("canvas"); tc.width = tc.height = 512; tc.getContext("2d").putImageData(tile, 0, 0);
      for (let y = 0; y < H; y += 512) for (let xx = 0; xx < W; xx += 512) x.drawImage(tc, xx, y);
      return new Promise((res) => c.toBlob(res, "image/jpeg", q));
    };
    const shot = async () => {
      const c = document.createElement("canvas"); c.width = 1080; c.height = 2400;
      const x = c.getContext("2d"); x.fillStyle = "#fff"; x.fillRect(0, 0, 1080, 2400);
      x.fillStyle = "#222"; x.font = "36px sans-serif";
      for (let y = 60; y < 2400; y += 64) x.fillText("A line of a chat screenshot, " + y, 40, y);
      return new Promise((res) => c.toBlob(res, "image/png"));
    };
    const video = async (secs) => {
      const c = document.createElement("canvas"); c.width = 1280; c.height = 720;
      const x = c.getContext("2d");
      const rec = new MediaRecorder(c.captureStream(30), { mimeType: "video/webm", videoBitsPerSecond: 4e6 });
      const parts = []; rec.ondataavailable = (e) => parts.push(e.data);
      rec.start(250);
      const end = performance.now() + secs * 1000;
      while (performance.now() < end) { x.fillStyle = "hsl(" + (performance.now() / 20 % 360) + ",60%,50%)"; x.fillRect(0, 0, 1280, 720); x.fillStyle = "#000"; x.fillRect((performance.now() / 5) % 1280, 300, 80, 80); await new Promise((r) => requestAnimationFrame(r)); }
      await new Promise((r) => { rec.onstop = r; rec.stop(); });
      return new Blob(parts, { type: "video/webm" });
    };
    const big = (mb) => { const a = new Uint8Array(mb * 1048576); for (let i = 0; i < a.length; i += 4096) a[i] = i & 255; return new Blob([a], { type: "application/octet-stream" }); };
    window.__kinds = {
      "photo 12 MP (4032x3024 JPEG)": { blob: await photo(4032, 3024, 0.92), name: "p12.jpg", type: "image/jpeg" },
      "photo 48 MP (8064x6048 JPEG)": { blob: await photo(8064, 6048, 0.9), name: "p48.jpg", type: "image/jpeg" },
      "screenshot (1080x2400 PNG)": { blob: await shot(), name: "s.png", type: "image/png" },
      "video 10 s (720p WebM)": { blob: await video(10), name: "v.webm", type: "video/webm" },
      "file 50 MB (no preview)": { blob: big(50), name: "b.bin", type: "application/octet-stream" },
    };
    window.__n = 0;
  })()`);
  const kinds = await t.js(`Object.entries(window.__kinds).map(([k, v]) => [k, v.blob.size])`);

  const rows = [];
  for (const rate of [1, 4, 6]) {
    await t.s("Emulation.setCPUThrottlingRate", { rate });
    for (const [kind, size] of kinds) {
      const ms = [];
      for (let i = 0; i < RUNS; i++) {
        // Different bytes each time (a few at the end; a picture still decodes): a fresh add, never a merge.
        ms.push(await t.js(`(async () => {
          const k = window.__kinds[${JSON.stringify(kind)}];
          const f = new File([k.blob, new Uint8Array([++window.__n & 255, (window.__n >> 8) & 255, Math.random() * 255 | 0, 7])], k.name, { type: k.type });
          const t0 = performance.now();
          await DS.addFile(f, { folders: [], tags: [] });
          return Math.round(performance.now() - t0);
        })()`));
      }
      ms.sort((a, b) => a - b);
      const row = { cpu: rate + "x", kind, MB: +(size / 1048576).toFixed(1), median: ms[ms.length >> 1], max: ms[ms.length - 1], all: ms.join(" ") };
      rows.push(row);
      console.log(`  ${row.cpu}  ${kind}  ${row.MB} MB: median ${row.median} ms, max ${row.max} ms  [${row.all}]`);
    }
  }
  await t.s("Emulation.setCPUThrottlingRate", { rate: 1 });
  console.table(rows);
} finally {
  if (br) await br.close();
  srv.close && srv.close();
  await rmrf(tmp);
}
