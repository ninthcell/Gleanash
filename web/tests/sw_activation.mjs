// When does a downloaded new build take over? web/sw.js never calls skipWaiting() by itself, and the page switches
// on the person's "Update" tap. But a browser also activates a waiting service worker on its
// own once no page of the old one is open any more. This test measures that in real headless Edge/Chrome:
//   1. a new build waits (the offer shows, the old build still controls the open page);
//   2. a reload of the open tab does not switch (the old page is still open while the new one loads);
//   3. close every tab, open the app again with no "Update" tap: which build runs?
//   4. the same after the whole browser is closed and started again on the same profile.
//
//   node web/tests/sw_activation.mjs [browser.exe]
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { browser, serveDist, wait, EDGE } from "./cdp.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const EXE = process.argv.slice(2).find((a) => a.endsWith(".exe") || a.includes("/")) || EDGE;
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-swact-"));
const profile = fs.mkdtempSync(path.join(tmp, "profile-"));
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got))); if (!ok) fails++; return ok; };
const build = (out, relay) => {
  const r = spawnSync(process.execPath, [path.join(here, "..", "build.mjs"), `--out=${out}`, `--relay=${relay}`], { encoding: "utf8" });
  if (r.status !== 0) throw new Error("build failed: " + r.stderr + r.stdout);
};
const A = path.join(tmp, "a"), B = path.join(tmp, "b");
build(A, "wss://relay-a.example.test");
build(B, "wss://relay-b.example.test");
const versionOf = (dir) => JSON.parse(fs.readFileSync(path.join(dir, "version.json"), "utf8")).version;
const V1 = versionOf(A), V2 = versionOf(B);
check(V1 !== V2, "two different builds", [V1, V2]);
console.log(`  build 1 = ${V1}, build 2 = ${V2}`);

const srv = await serveDist(A);
let br = null;
const pageVersion = (t) => t.js(`document.querySelector('meta[name="gleanash-version"]')?.content`);
// What the registration holds right now: the active worker's own version (it answers "version"), whether one waits.
const swState = (t) => t.js(`(async () => {
  const reg = await navigator.serviceWorker.getRegistration();
  const ask = (w) => new Promise((res) => { if (!w) return res(null); const ch = new MessageChannel(); ch.port1.onmessage = (e) => res(e.data); w.postMessage({ type: "version" }, [ch.port2]); setTimeout(() => res("no answer"), 3000); });
  return { active: await ask(reg && reg.active), waiting: await ask(reg && reg.waiting), controller: await ask(navigator.serviceWorker.controller) };
})()`);
const visible = (sel) => `(() => { const e = document.querySelector(${JSON.stringify(sel)}); return !!e && !e.hidden && e.getClientRects().length > 0; })()`;
try {
  br = await browser({ exe: EXE, profile, base: srv.base });
  let t = await br.tab();
  await t.go("/");
  check(await t.until(`!!navigator.serviceWorker.controller || navigator.serviceWorker.getRegistration().then((r) => !!(r && r.active))`, 20000), "first build installed");
  // The first install does not control the page it was installed from (it claims on activate); reload once so that the page is controlled.
  await t.go("/");
  check(await t.until(`!!navigator.serviceWorker.controller`, 20000), "page controlled by the first build");
  check((await pageVersion(t)) === V1, "page runs build 1", await pageVersion(t));

  srv.setRoot(B);
  await t.js(`navigator.serviceWorker.getRegistration().then((r) => r.update())`);
  check(await t.until(visible("#update-bar"), 20000), "build 2 downloaded: the offer shows");
  let st = await swState(t);
  check(st.active === V1 && st.waiting === V2, "build 1 active, build 2 waiting", st);

  // 2. a reload of the open tab
  await t.s("Page.reload");
  await t.until(`document.readyState === "complete" && !!document.querySelector("#lf")`);
  check((await pageVersion(t)) === V1, "a reload does not switch (the offer stays)", await pageVersion(t));

  // 3. every tab closed, the app opened again, no tap on "Update"
  await t.close();
  await wait(8000); // the browser lets go of the old page, then activates the waiting worker
  t = await br.tab();
  await t.go("/");
  await t.until(`!!navigator.serviceWorker.controller`, 20000);
  await wait(1500);
  const afterTab = { page: await pageVersion(t), sw: await swState(t), offer: await t.js(visible("#update-bar")) };
  console.log("  [measured] after closing every tab and opening again: " + JSON.stringify(afterTab));
  const switchedByTab = afterTab.sw.active === V2;
  check(switchedByTab && afterTab.page === V2 && !afterTab.sw.waiting, "every tab closed, app opened again: the downloaded build runs without the Update tap", afterTab);
  await t.close();

  // 4. the whole browser closed and started again on the same profile
  await br.close();
  br = null;
  for (let i = 0; i < 4 && !br; i++) { // the old browser must let go of the profile first
    await wait(5000);
    try { br = await browser({ exe: EXE, profile, base: srv.base }); } catch (_) { /* profile still locked */ }
  }
  if (!br) throw new Error("browser did not start again on the profile");
  t = await br.tab();
  await t.go("/");
  await t.until(`!!navigator.serviceWorker.controller`, 20000);
  await wait(1500);
  const afterBrowser = { page: await pageVersion(t), sw: await swState(t), offer: await t.js(visible("#update-bar")) };
  console.log("  [measured] after closing the browser and starting it again: " + JSON.stringify(afterBrowser));
  check(afterBrowser.sw.active === V2 && afterBrowser.page === V2, "browser closed and started again: the downloaded build runs without the Update tap", afterBrowser);
} catch (e) {
  console.log("  FAIL exception: " + (e.stack || e));
  fails++;
} finally {
  if (br) await br.close();
  srv.close();
  await wait(500);
  try { fs.rmSync(tmp, { recursive: true, force: true }); } catch (_) { /* browser still closing */ }
}
console.log(fails ? `${fails} FAILED` : "done");
process.exit(fails ? 1 : 0);
