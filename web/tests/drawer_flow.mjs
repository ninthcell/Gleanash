// The phone's navigation drawer: it slides over the page
// behind a scrim on every platform; a tap on the scrim, a left swipe on the
// drawer or on the scrim, and back close it. Also an iOS shell, which gets the
// same drawer, with the add button above the page.
//
//   node web/tests/drawer_flow.mjs [browser.exe] [--port 8851]
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const PORT = +(argv[argv.indexOf("--port") + 1] || 0) || 0;
let fails = 0;
const check = (ok, what, got) => {
  console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 400)));
  if (!ok) fails++;
  return ok;
};

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-drawer-"));
const DIST = path.join(tmp, "dist");
const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${DIST}`], { encoding: "utf8" });
if (r.status !== 0) { console.error(r.stderr || r.stdout); process.exit(1); }
const srv = await serveDist(DIST, PORT);
let br = null;

/** A phone-sized page with touch and (optionally) a shell platform set before the app script. */
async function phone(tab, platform) {
  await tab.s("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
  await tab.s("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  await tab.s("Page.bringToFront");
  if (platform) await tab.s("Page.addScriptToEvaluateOnNewDocument", { source: `window.__GLEANASH_SHELL__ = { platform: ${JSON.stringify(platform)} };` });
}
const openLibrary = async (tab) => {
  await tab.go("/");
  await tab.until(`!!document.querySelector("#w-create")`, 20000);
  await tab.js(`createLibrary("drawer test", "drawer password 1")`);
  await tab.until(`!!L.store && !!S.lib`, 40000);
  await tab.js(`enterLibrary()`);
  return tab.until(`!!document.querySelector("#fab")`, 20000);
};
const swipeRight = async (tab, x = 120, y = 400) => {
  await tab.s("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x, y }] });
  await tab.s("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x: x + 90, y: y + 4 }] });
  await tab.s("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x: x + 180, y: y + 8 }] });
  await tab.s("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
};
const tap = async (tab, x, y) => {
  await tab.s("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x, y }] });
  await tab.s("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
};
const stageX = (tab) => tab.js(`(() => { const t = getComputedStyle(document.querySelector("#stage")).transform; return t === "none" ? "none" : t; })()`);

try {
  br = await browser({ exe: EXE, profile: path.join(tmp, "profile"), base: srv.base });
  const t = await br.tab();
  await phone(t);
  check(await openLibrary(t), "library made (the phone shell is up)");

  const pageMeter = await t.latch(`!!document.querySelector(".page-meter > span.on")`); // the thumb shows for 650 ms after a scroll only
  await t.js(`document.querySelector("#content").style.minHeight = "1800px"; window.scrollTo(0, 70);`);
  check(await t.until(pageMeter, 8000), "the window's gallery shows a scroll thumb");
  const pageInset = await t.js(`innerWidth - document.querySelector(".page-meter > span").getBoundingClientRect().right`);
  check(Math.abs(pageInset - 6) <= 1, "the gallery thumb is inset from the viewport", pageInset);
  check(await t.until(`getComputedStyle(document.querySelector(".page-meter > span")).opacity === "0"`), "the gallery thumb fades out at rest");
  await t.js(`window.scrollTo(0, 0); document.querySelector("#content").style.minHeight = "";`);
  await t.js(`document.querySelector("#b-drawer").click()`);
  check(await t.until(`!!document.querySelector("#drawer") && !!document.querySelector(".drawer-scrim.open")`), "overlay: the drawer and its scrim are up");
  check((await stageX(t)) === "none", "overlay: the stage does not move");
  await wait(300);
  const drawerMeter = await t.latch(`!!document.querySelector("#drawer-in .scroll-meter > span.on")`);
  await t.js(`(() => {
    const drawer = document.querySelector("#drawer-in");
    drawer.appendChild(document.createElement("div")).style.height = "1200px";
    drawer.scrollTop = 100;
  })()`);
  check(await t.until(drawerMeter, 8000), "the drawer shows its own scroll thumb");
  const drawerInset = await t.js(`document.querySelector("#drawer-in").getBoundingClientRect().right - document.querySelector("#drawer-in .scroll-meter > span").getBoundingClientRect().right`);
  check(Math.abs(drawerInset - 6) <= 1, "the drawer thumb is inset from the drawer edge", drawerInset);
  await t.js(`document.querySelector(".drawer-scrim").click()`);
  check(await t.until(`!document.querySelector("#drawer")`, 3000), "overlay: a tap on the scrim closes it");

  // a left swipe on the drawer closes it (the same fixed 72px / flick rule as the sheets)
  await t.js(`document.querySelector("#b-drawer").click()`);
  check(await t.until(`!!document.querySelector("#drawer.open")`, 3000), "overlay: the drawer opens for a left swipe");
  await wait(300);
  const dr = await t.js(`(() => { const r = document.querySelector("#drawer").getBoundingClientRect(); return { x: r.x, y: r.y, w: r.width, h: r.height }; })()`);
  const lx = Math.round(dr.x + dr.w * 0.7), ly = Math.round(dr.y + Math.min(300, dr.h * 0.5));
  await t.s("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: lx, y: ly }] });
  for (let i = 1; i <= 4; i++) {
    await t.s("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x: lx - (100 * i) / 4, y: ly }] });
    await wait(12);
  }
  await t.s("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  check(await t.until(`!document.querySelector("#drawer")`, 3000), "overlay: a 100px left swipe closes the drawer");
  check(await t.until(`document.activeElement === document.querySelector("#b-drawer")`, 3000), "overlay: the menu button takes the focus back after a swipe");
  check((await t.js(`document.querySelector("#b-drawer").matches(":focus-visible")`)) === false, "overlay: a swipe leaves no focus ring on the menu button");

  // a left swipe on the empty page beside the drawer (the scrim) closes it too; a short one
  // snaps back and the next tap there still closes it at once
  const leftSwipe = async (x, y, dist, steps = 4) => {
    await t.s("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x, y }] });
    for (let i = 1; i <= steps; i++) {
      await t.s("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x: x - (dist * i) / steps, y }] });
      await wait(12);
    }
    await t.s("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  };
  await wait(600); // a swipe that closed it swallows clicks for 500 ms
  await t.js(`document.querySelector("#b-drawer").click()`);
  check(await t.until(`!!document.querySelector("#drawer.open")`, 3000), "overlay: the drawer opens for a scrim swipe");
  await wait(300);
  const sx0 = Math.round((dr.x + dr.w + 390) / 2 + 20); // inside the page strip beside the drawer
  check(sx0 > dr.x + dr.w && sx0 < 390 && sx0 - 100 > 0, "overlay: the scrim strip has room for a swipe", { sx0, dr });
  await leftSwipe(sx0, ly, 30);
  await wait(400);
  check(!!(await t.js(`!!document.querySelector("#drawer.open")`)), "overlay: a short left swipe on the scrim leaves it open");
  check(await t.js(`document.querySelector("#drawer").style.transform === ""`), "overlay: the drawer snapped back");
  await tap(t, sx0, ly);
  check(await t.until(`!document.querySelector("#drawer")`, 3000), "overlay: a tap on the scrim right after it closes at once");
  await t.js(`document.querySelector("#b-drawer").click()`);
  check(await t.until(`!!document.querySelector("#drawer.open")`, 3000), "overlay: the drawer opens again");
  await wait(300);
  await leftSwipe(sx0, ly, 100);
  check(await t.until(`!document.querySelector("#drawer")`, 3000), "overlay: a 100px left swipe on the scrim closes the drawer");

  // the right swipe opens it too
  await swipeRight(t);
  check(await t.until(`!!document.querySelector("#drawer") && !!document.querySelector(".drawer-scrim.open")`, 3000), "overlay: a right swipe on the grid opens it");
  await t.js(`closeAll()`);
  check(await t.until(`!document.querySelector("#drawer")`, 3000), "overlay: back/closeAll closes it");

  // the page lock: overflow hidden on <html>, an installed iOS app too
  await t.js(`document.querySelector("#b-drawer").click()`);
  check(await t.until(`!!document.querySelector("#drawer.open")`, 3000), "the drawer opens for the lock check");
  check((await t.js(`getComputedStyle(document.documentElement).overflow`)) === "hidden", "the page is locked with overflow hidden");
  check((await t.js(`(document.documentElement.classList.add("ios-app"), getComputedStyle(document.documentElement).overflow)`)) === "hidden", "installed iOS app: the page is locked the same way");
  await t.js(`document.documentElement.classList.remove("ios-app")`);
  await t.js(`history.back()`);
  check(await t.until(`!document.querySelector("#drawer")`, 3000), "back closes it");

  // ---------------------------------------------------------------- an iOS shell gets the same drawer
  const t2 = await br.tab();
  await phone(t2, "ios");
  await t2.go("/");
  const opened = await t2.until(`!!document.querySelector("#fab") && !!S.lib`, 40000);
  if (!opened) console.log("  [t2]", await t2.js(`JSON.stringify({ href: location.href, lib: typeof S !== "undefined" && !!S.lib, boot: !!document.querySelector(".boot"), other: !!document.querySelector("#othertab"), fatal: !!document.querySelector("#fatal"), welcome: !!document.querySelector("#w-create"), text: document.body.innerText.slice(0, 200) })`), t2.errors.slice(0, 3));
  check(opened, "the iOS shell opens the same library");
  // the add button stays above a page that is long enough to reach under it
  await t2.js(`document.querySelector("#content").style.minHeight = "1800px"`);
  check(await t2.until(`(() => { const f = document.querySelector("#fab"); const r = f.getBoundingClientRect(); const at = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2); return r.width > 0 && !!at && f.contains(at); })()`, 5000), "iOS: the add button is on top of the page");
  await swipeRight(t2);
  check(await t2.until(`!!document.querySelector("#drawer.open") && !!document.querySelector(".drawer-scrim.open")`, 3000), "iOS: a right swipe opens the drawer over a scrim");
  check((await stageX(t2)) === "none", "iOS: the stage does not move");
  await wait(300);
  await t2.s("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: lx, y: ly }] });
  for (let i = 1; i <= 4; i++) {
    await t2.s("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x: lx - (100 * i) / 4, y: ly }] });
    await wait(12);
  }
  await t2.s("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  check(await t2.until(`!document.querySelector("#drawer")`, 3000), "iOS: a left swipe on the drawer closes it");

  // the screen's left edge is the browser's own back gesture; the iPhone app has none and opens the drawer from there too,
  // all the way down the screen
  await wait(600);
  await t2.js(`document.querySelector("#content").style.minHeight = ""; window.scrollTo(0, 0);`);
  await t2.js(`document.querySelector("#content").innerHTML = "<div style='height:300px'></div>"`);
  const spots = await t2.js(`(() => { const m = document.querySelector("#main").getBoundingClientRect(); return { bar: Math.round(document.querySelector("#top").getBoundingClientRect().top + 30), grid: Math.round(m.top + 100), under: 800, end: m.bottom }; })()`);
  check(spots.end < spots.under - 20, "the list is short", spots);
  const open = () => t2.js(`!!document.querySelector("#drawer")`);
  await swipeRight(t2, 6, spots.grid);
  await wait(400);
  check(!(await open()), "in the browser a swipe from the left edge is not the drawer's");
  await t2.js(`Object.defineProperty(DS, "kind", { value: "tauri" }); bindDrawerSwipe();`);
  for (const at of ["bar", "grid", "under"]) {
    await swipeRight(t2, 6, spots[at]);
    check(await t2.until(`!!document.querySelector("#drawer.open")`, 3000), `the iPhone app: a swipe from the left edge opens the drawer (${at})`);
    await t2.js(`closeAll()`);
    check(await t2.until(`!document.querySelector("#drawer")`, 3000), `the iPhone app: and it closes again (${at})`);
  }
  await swipeRight(t2, 120, spots.under);
  await wait(400);
  check(!(await open()), "the iPhone app: beside the grid only the edge opens it");
  check(t.errors.length === 0, "no script errors", t.errors);
  check(t2.errors.length === 0, "no script errors in the iOS shell tab", t2.errors);
  await t2.close();
} finally {
  if (br) await br.close();
  srv.close();
  await rmrf(tmp);
}
console.log(fails ? `${fails} FAILED` : "all ok");
process.exit(fails ? 1 : 0);
