// How long the Go demo takes from `/?demo` to its first grid, in headless Edge at a phone's size.
//
//   node tools/demo-pack/measure.mjs [--runs 3] [--port 8996]
//
// For each condition (no throttle; a slow phone's CPU; the CPU plus a mobile network) it opens `/?demo` in a clean profile and
// reads, from the navigation start (performance.now()):
//   card    the first card whose preview is drawn
//   screen  the first screenful: at least 6 cards in the viewport, every one with its preview drawn
//   filled  every entry and board of demo.json is in (`DEMO.fill.done`)
//   shell   (for comparison, a run of `/`) the first screen's "connect" button: the app itself, before any demo content
// The numbers are for this machine's headless browser: the CPU rate and network are emulated by CDP, not a phone's. Run it on
// renderpc through rx (`tools/rx -- 'node tools/demo-pack/measure.mjs'`), nothing else heavy running.
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { ROOT } from "../../web/wasm.mjs";
import { browser, serveDist, rmrf } from "../../web/tests/cdp.mjs";

const argv = process.argv.slice(2);
const RUNS = +(argv[argv.indexOf("--runs") + 1] || 0) || 3;
const MB = (v) => v * 1e6 / 8; // Mbit/s -> bytes/s
const CASES = [
  { name: "no throttle", cpu: 1 },
  { name: "CPU 4x slower", cpu: 4 },
  { name: "CPU 4x slower, 20 Mbit/s, 40 ms", cpu: 4, net: { down: MB(20), lat: 40 } },
  { name: "CPU 4x slower, 5 Mbit/s, 100 ms", cpu: 4, net: { down: MB(5), lat: 100 } },
];

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-demo-measure-"));
const OUT = path.join(tmp, "dist");
const built = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${OUT}`], { encoding: "utf8" });
if (built.status !== 0) { console.error(built.stderr); process.exit(1); }
const srv = await serveDist(OUT);

const WATCH = `(() => {
  window.__T = {};
  const mark = (k) => { if (!(k in window.__T)) window.__T[k] = Math.round(performance.now()); };
  const drawn = (c) => { const i = c.querySelector("img"); return !!i && i.complete && i.naturalWidth > 0; };
  setInterval(() => {
    try {
      const cs = [...document.querySelectorAll(".card")];
      if (cs.some(drawn)) mark("card");
      const vis = cs.filter((c) => { const r = c.getBoundingClientRect(); return r.bottom > 0 && r.top < innerHeight; });
      if (vis.length >= 6 && vis.every(drawn)) mark("screen");
      if (typeof DEMO !== "undefined" && DEMO.fill && DEMO.fill.done) mark("filled");
      if (document.querySelector("#w-join")) mark("welcome");
    } catch (_) { /* the page is not up yet */ }
  }, 25);
})()`;

const median = (a) => [...a].sort((x, y) => x - y)[Math.floor(a.length / 2)];
const results = [];
try {
  for (const c of CASES) {
    const runs = [];
    for (let n = 0; n < RUNS + 1; n++) {
      const shell = n === RUNS; // one run of `/` last
      const profile = fs.mkdtempSync(path.join(tmp, "profile-"));
      const b = await browser({ profile, base: srv.base });
      try {
        const t = await b.tab();
        await t.s("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 3, mobile: true });
        await t.s("Emulation.setTouchEmulationEnabled", { enabled: true });
        await t.s("Network.enable", {});
        await t.s("Network.setCacheDisabled", { cacheDisabled: true });
        if (c.cpu !== 1) await t.s("Emulation.setCPUThrottlingRate", { rate: c.cpu });
        if (c.net) await t.s("Network.emulateNetworkConditions", { offline: false, latency: c.net.lat, downloadThroughput: c.net.down, uploadThroughput: c.net.down });
        await t.s("Page.addScriptToEvaluateOnNewDocument", { source: WATCH });
        await t.s("Page.navigate", { url: srv.base + (shell ? "/" : "/?demo") });
        const done = await t.until(shell ? `!!(window.__T && window.__T.welcome)` : `!!(window.__T && window.__T.filled)`, 240000);
        const T = await t.js(`window.__T`);
        const fill = await t.js(`typeof DEMO !== "undefined" && DEMO.fill ? { total: DEMO.fill.total, n: DEMO.fill.n, failed: DEMO.fill.failed } : null`);
        runs.push({ ...T, done, fill });
      } finally { await b.close(); }
    }
    const sh = runs.pop();
    const row = { name: c.name, card: median(runs.map((r) => r.card || NaN)), screen: median(runs.map((r) => r.screen || NaN)), filled: median(runs.map((r) => r.filled || NaN)), runs };
    results.push(row);
    console.log(`${c.name.padEnd(36)} first card ${String(row.card).padStart(6)} ms   first screen ${String(row.screen).padStart(6)} ms   all filled ${String(row.filled).padStart(6)} ms   shell ${sh.welcome} ms   (median of ${RUNS}; runs: ${runs.map((r) => `${r.card}/${r.screen}/${r.filled}`).join(", ")}; failed: ${runs.map((r) => r.fill && r.fill.failed).join(",")})`);
  }
} finally {
  srv.close();
  await rmrf(tmp).catch(() => {});
}
process.exit(0);
