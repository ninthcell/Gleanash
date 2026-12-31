// The "only on this device" warning in the web app (real headless Edge): the warning steps for originals that are only on
// this device, with `Date.now` skewed and the `localonly` store's `at` set by hand, the archive devices stubbed (`DS.archives`, `DS.devices`):
//   1. Step 1: a chip in the top band ("이 기기에만 {n}개"), neutral; it opens the device list, which has no notice yet.
//   2. Step 2 (a day old; or `L.persist` "no"; or an archive reachable only through the tunnel for a large original): the band turns warn,
//      the device list gets the notice at its top. "unknown" (WebKit) does not raise the step.
//   3. Step 3 (a week old; or no archive device): a closable sheet, at most once a day; "보관 기기 추가 방법" opens the add-device sheet.
//   4. An archive confirming (the original leaves `localonly`): chip and notice go.
//   5. Right after an add with no archive connected: the one-line notice, the first 3 times only.
//   6. One band for temporary mode and the chip; nothing in the demo.
//   node web/tests/only_here_flow.mjs [browser.exe] [--port N]
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const opt = (k, d) => { const i = argv.indexOf(k); return i >= 0 ? argv[i + 1] : d; };
const PORT = +opt("--port", process.env.RX_PORT_BASE ? +process.env.RX_PORT_BASE + 11 : 8965);
const SHOTS = opt("--shots", "");
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 600))); if (!ok) fails++; return ok; };
const wait = (ms) => new Promise((r) => setTimeout(r, ms));
const PHONE = { width: 390, height: 844, deviceScaleFactor: 2, mobile: true };
const HOUR = 3600e3, DAY = 24 * HOUR;

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-onlyhere-"));
const OUT = path.join(tmp, "dist");
const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${OUT}`], { encoding: "utf8" });
if (r.status !== 0) { console.error(r.stderr); process.exit(1); }
const srv = await serveDist(OUT, PORT);
const profile = path.join(tmp, "profile");
fs.mkdirSync(profile);
const br = await browser({ exe: EXE, profile, base: srv.base });

const UA = {
  iphone: { userAgent: "Mozilla/5.0 (iPhone; CPU iPhone OS 18_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.5 Mobile/15E148 Safari/604.1", platform: "iPhone" },
};
/** A tab in its own browser context: `persisted()` answers `__p.persisted`; `Date.now` plus `__skew`. */
async function open({ ua, standalone = false, persisted = true, url = "/", temporaryOk = false } = {}) {
  const ctx = await br.newContext();
  const t = await br.tab({ context: ctx });
  if (ua) await t.s("Emulation.setUserAgentOverride", UA[ua]);
  await t.s("Emulation.setDeviceMetricsOverride", PHONE);
  let src = `window.__p = { persisted: ${persisted} }; window.__skew = 0; { const real = Date.now.bind(Date); Date.now = () => real() + window.__skew; }
    Object.assign(navigator.storage, { persisted: async () => __p.persisted, persist: async () => __p.persisted });`;
  if (temporaryOk) src += `sessionStorage.setItem("temporaryOk", "1"); localStorage.setItem("temporaryAddOk", "1");`;
  if (standalone) src += `Object.defineProperty(Navigator.prototype, "standalone", { get: () => true });
    const mm = window.matchMedia.bind(window);
    window.matchMedia = (q) => /display-mode:\\s*standalone/.test(q) ? Object.assign(mm("all"), { matches: true, media: q }) : mm(q);`;
  await t.s("Page.addScriptToEvaluateOnNewDocument", { source: src });
  await t.go(url);
  return t;
}
const pic = `(async () => { const c = document.createElement("canvas"); c.width = c.height = 16; const x = c.getContext("2d"); x.fillStyle = "#" + Math.floor(Math.random() * 0xffffff).toString(16).padStart(6, "0"); x.fillRect(0, 0, 16, 16);
  return new File([await new Promise((r) => c.toBlob(r, "image/png"))], "p" + Math.random() + ".png", { type: "image/png" }); })()`;
async function library(t) {
  await t.js(`createLibrary("only here test", "only here password 1")`);
  if (!(await t.until(`!!L.store && !!S.lib`, 20000))) return false;
  await t.js(`void enterLibrary()`);
  return t.until(`!!document.querySelector("#content")`, 10000);
}
const closeAll = async (t) => { for (let i = 0; i < 6 && await t.js(`layers.length`); i++) { await t.js(`closeTop()`); await wait(450); } };
/** Add one picture (the saved sheet is closed again). */
async function add(t) {
  await t.js(`void (window.__u = (async () => uploadFiles([await ${pic}], { folders: [], tags: [] }))())`);
  await t.js(`window.__u`);
  await wait(500);
  await closeAll(t);
}
/** The archive devices, stubbed: none, one not connected, one connected. */
const archives = (t, mode) => t.js(`(() => {
  const A = ${JSON.stringify(mode)};
  DS.archives = () => (A === "none" ? [] : [{ id: "pc", name: "PC" }]);
  if (!window.__realDevices) window.__realDevices = DS.devices;
  const d = window.__realDevices;
  DS.devices = () => d().filter((x) => x.role !== "archive").concat(A === "none" ? [{ id: "ph", name: "Phone", role: "cache", connected: false, kind: "web", path: "", sync: "", transfers: [] }] : [{ id: "pc", name: "PC", role: "archive", connected: A === "connected", kind: "windows", path: "relay", sync: "in_sync", transfers: [] }]);
  updateLocalOnly();
})()`);
const band = (t) => t.js(`(() => { const b = document.querySelector("#temp-banner"), c = b && b.querySelector("#tb-only"); return b ? { n: document.querySelectorAll("#temp-banner").length, warn: b.classList.contains("warn"), info: b.classList.contains("tb-info"), chip: c ? c.textContent.trim() : "", stage: c ? c.dataset.stage : "", text: b.textContent } : null; })()`);
const skew = async (t, ms) => { await t.js(`window.__skew = ${ms}; updateLocalOnly()`); };
const shot = async (t, name) => { if (!SHOTS) return; const r = await t.s("Page.captureScreenshot", { format: "png" }); fs.mkdirSync(SHOTS, { recursive: true }); fs.writeFileSync(path.join(SHOTS, name), Buffer.from(r.result.data, "base64")); };
const sheetOpen = (t) => t.js(`!!document.querySelector("#only-here-sheet")`);

try {
  console.log("Chromium tab: the steps");
  let t = await open({ persisted: true });
  check(await library(t), "library created");
  check(await band(t) === null, "step 0: nothing only here, no band");
  await archives(t, "idle");
  await add(t);
  check(await t.until(`syncLocalOnly().pictures === 1`, 10000), "one original is only on this device", await t.js(`syncLocalOnly().pictures`));
  const lo = await t.js(`(() => { const l = syncLocalOnly(); return { bytes: l.bytes, oldest: l.oldest, now: Date.now() }; })()`);
  check(lo.bytes > 0 && lo.oldest > 0 && lo.now - lo.oldest < 60000, "syncLocalOnly(): its size and the time it was added here", lo);
  check(await t.js(`(async () => (await DS.storageUsage()).onlyHere === syncLocalOnly().bytes)()`), "the size is the stored (sealed) one: the same number as the storage line's 'only on this device'", await t.js(`(async () => [(await DS.storageUsage()).onlyHere, syncLocalOnly().bytes, S.lib.items[0].size])()`));
  check(await t.js(`onlyHereState().stage`) === 1, "step 1: young, protected, an archive known, nothing blocked", await t.js(`onlyHereState()`));
  let b = await band(t);
  check(b && b.n === 1 && b.chip === "이 기기에만 1개" && b.info && !b.warn && b.stage === "1", "the chip, neutral, alone in the band", b);
  await shot(t, "step1.png");
  // A wide window (a Chromium browser on a PC): the band sits above the page, nothing overlaps it.
  await t.s("Emulation.setDeviceMetricsOverride", { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
  await wait(400);
  const over = await t.js(`(() => { const b = document.querySelector("#temp-banner").getBoundingClientRect(); return [...document.querySelectorAll("#content, .topbar, .sidebar, #drawer, .side, aside, header")].filter((e) => e.getClientRects().length && e.getBoundingClientRect().top < b.bottom - 1 && e.getBoundingClientRect().bottom > b.top && getComputedStyle(e).position !== "static").map((e) => e.tagName + "#" + e.id + "." + e.className + " " + Math.round(e.getBoundingClientRect().top)); })()`);
  await shot(t, "step1-wide.png");
  check(over.length === 0, "wide window: no positioned page part under the band", over);
  await t.s("Emulation.setDeviceMetricsOverride", PHONE);
  // The sign is on the card whatever the view option says, and the chip opens the view of these originals.
  check(await t.js(`S.badges === false`), "the view option 'rating and state marks' is off (its default)");
  await t.js(`document.querySelector("#tb-only").click()`);
  check(await t.until(`S.view === "onlyhere" && !document.querySelector("#devices")`, 5000), "the chip opens the view of the originals only on this device", await t.js(`S.view`));
  check(await t.until(`document.querySelectorAll("#content .card").length === 1`, 5000), "…with the one item", await t.js(`document.querySelectorAll("#content .card").length`));
  check(await t.js(`document.querySelector("#lh-h1").textContent === t("이 기기에만 있음")`), "…titled 'only on this device'");
  const note = await t.js(`(() => { const n = document.querySelector("#oh-view-note"); return n ? { text: n.textContent.trim(), icon: !!n.querySelector(".oh-ic svg"), first: n === document.querySelector("#content").firstElementChild || n.nextElementSibling === document.querySelector("#content .grid") } : null; })()`);
  check(note && note.icon && note.first && note.text === (await t.js(`t("{0} 표시가 있는 사진은 보관 기기가 받아 갈 때까지 이 기기에만 있습니다.", "")`)).trim(), "…one line on top with the sign in it", note);
  check(await t.js(`!!document.querySelector("#content .card .c-mark svg")`) && await t.js(`document.querySelector("#content .card .c-mark").getAttribute("aria-label") === t("이 기기에만 있음")`), "the card carries the sign, with the view option off");
  await shot(t, "view.png");
  await t.js(`setView("all")`);
  await t.until(`S.view === "all"`, 5000);
  check(await t.until(`!!document.querySelector("#content .card .c-mark")`, 5000), "the grid of all items shows the sign too (option off)");
  check(await t.js(`!document.querySelector("#content .card .c-stars") && document.querySelectorAll("#content .card .c-mark").length === 1`), "…and only that sign (the other marks and the stars follow the option)");
  await shot(t, "grid-sign.png");
  await t.js(`openInfo(S.list[0], () => {})`);
  check(await t.until(`!!document.querySelector("#i-orig .oh-ic svg") && document.querySelector("#i-orig").textContent.trim() === t("이 기기에만 있음")`, 5000), "the info sheet's 'original' row: the sign, then 'only on this device'", await t.js(`(document.querySelector("#i-orig") || {}).innerHTML`));
  await wait(500);
  await shot(t, "info.png");
  await closeAll(t);
  await t.js(`openDevices()`);
  await t.until(`!!document.querySelector("#devices")`, 5000);
  check(await t.js(`!document.querySelector("#dev-only-here-alert") && !!document.querySelector("#dev-only-here")`), "step 1: no notice at its top (the line stays)");
  check(await t.js(`!!document.querySelector("#dev-only-here .oh-ic svg") && /^카드에\\s+표시가 있는 사진 1개는/.test(document.querySelector("#dev-only-here").textContent.trim())`), "the device list's line has the sign in its sentence", await t.js(`document.querySelector("#dev-only-here").textContent`));
  await shot(t, "device-line.png");
  await t.js(`document.querySelector("#dev-only-here").click()`);
  check(await t.until(`S.view === "onlyhere" && !document.querySelector("#devices")`, 5000), "the line opens the view of them");
  await t.js(`setView("all")`);
  await t.until(`S.view === "all"`, 5000);
  await closeAll(t);

  // Step 2: a day old.
  await skew(t, 25 * HOUR);
  b = await band(t);
  check(await t.js(`onlyHereState().stage`) === 2 && b && b.warn && !b.info && b.stage === "2", "step 2 after a day: the band turns warn", b);
  await t.js(`openDevices()`);
  await t.until(`!!document.querySelector("#dev-only-here-alert")`, 5000);
  const al = await t.js(`(() => { const a = document.querySelector("#dev-only-here-alert"); const body = document.querySelector("#devices-body"); return a ? { text: a.textContent.trim(), first: body.firstElementChild === a, icon: !!a.querySelector(".oh-ic svg"), view: !!a.querySelector("#dev-only-here-view") } : null; })()`);
  check(al && al.first && /^카드에\s+표시가 있는 사진 1개\([^)]+\)가 아직 이 기기에만 있습니다\. 보관 기기를 켜고 이 앱을 열어 두세요\. 넘어가기 전에는 사진 앱에서 지우지 마세요\.\s*이 사진 보기$/.test(al.text) && al.icon && al.view, "the device list's notice, at its very top, with the sign, count and size, and a way to the view", al);
  check(await t.js(`!!document.querySelector("#dev-only-here") && document.querySelector("#devices-body").firstElementChild.compareDocumentPosition(document.querySelector("#dev-only-here")) & Node.DOCUMENT_POSITION_FOLLOWING`) > 0, "…above the old rows");
  await t.js(`document.querySelector("#toast") && document.querySelector("#toast").remove()`);
  await wait(300);
  await shot(t, "step2-devices.png");
  await closeAll(t);
  await shot(t, "step2.png");
  check(!(await sheetOpen(t)), "no sheet at step 2");

  // Step 2 by other causes (a young original).
  await skew(t, 0);
  check(await t.js(`onlyHereState().stage`) === 1, "back to a young original: step 1");
  await t.js(`__p.persisted = false; readPersist()`);
  await t.until(`L.persist === "no"`);
  await t.js(`updateLocalOnly()`);
  check(await t.js(`onlyHereState().stage`) === 2 && (await band(t)).warn, "step 2: the browser does not protect the data (L.persist 'no')", await t.js(`[L.persist, onlyHereState().stage]`));
  await t.js(`__p.persisted = true; readPersist()`);
  await t.until(`L.persist === "yes"`);
  check(await t.js(`onlyHereState({ pictures: 1, oldest: Date.now() - ${HOUR}, bytes: 1, blocked: { n: 1, bytes: 9 } }).stage`) === 2, "step 2: an archive is connected but a large original waits for a direct path (blocked > 0)");
  check(await t.js(`onlyHereState({ pictures: 1, oldest: Date.now() - ${HOUR}, bytes: 1, blocked: { n: 0, bytes: 0 } }).stage`) === 1, "…and 0 blocked is step 1");
  check(await t.js(`onlyHereState({ pictures: 1, oldest: Date.now() - ${24 * HOUR - 5000}, bytes: 1 }).stage`) === 1 && await t.js(`onlyHereState({ pictures: 1, oldest: Date.now() - ${24 * HOUR}, bytes: 1 }).stage`) === 2, "the line is 24 hours");
  check(await t.js(`onlyHereState({ pictures: 1, oldest: Date.now() - ${7 * DAY - 5000}, bytes: 1 }).stage`) === 2 && await t.js(`onlyHereState({ pictures: 1, oldest: Date.now() - ${7 * DAY}, bytes: 1 }).stage`) === 3, "…and 7 days for step 3");

  // Step 3: a week old: the sheet, once a day.
  await skew(t, 8 * DAY);
  check(await t.until(`!!document.querySelector("#only-here-sheet")`, 5000), "step 3 after a week: the sheet opens");
  const sh = await t.js(`(() => { const s = document.querySelector("#only-here-sheet"); return { text: s.textContent, how: !!s.querySelector("#oh-how"), close: !!s.querySelector("#oh-close"), view: !!s.querySelector("#oh-view"), icon: !!s.querySelector(".oh-ic svg") }; })()`);
  check(/사진 1개\(.+\)가 아직 이 기기에만 있습니다/.test(sh.text) && sh.how && sh.close && sh.view && sh.icon && /보관 기기 추가 방법/.test(sh.text), "the same words, 'how to add an archive device' and a close button", sh);
  check((await band(t)).warn, "the band stays warn at step 3");
  await wait(700); // the sheet has slid in
  await shot(t, "step3.png");
  await t.js(`document.querySelector("#oh-close").click()`);
  await wait(500);
  check(!(await sheetOpen(t)) && +(await t.js(`localStorage.getItem("onlyHereSheetAt")`)) > 0, "closed; the time is kept on this device");
  await t.js(`updateLocalOnly()`);
  await wait(400);
  check(!(await sheetOpen(t)), "not again the same day");
  await t.js(`window.__skew += 23 * ${HOUR}; updateLocalOnly()`);
  await wait(400);
  check(!(await sheetOpen(t)), "…not 23 hours later either");
  await t.js(`window.__skew += 2 * ${HOUR}; updateLocalOnly()`);
  check(await t.until(`!!document.querySelector("#only-here-sheet")`, 5000), "a day after: the sheet again");
  await t.js(`document.querySelector("#oh-how").click()`);
  check(await t.until(`!!document.querySelector("#add-device")`, 5000), "'보관 기기 추가 방법' opens the add-device sheet");
  await closeAll(t);
  // the step 3 sheet and the step 2 notice open the view too
  await t.js(`localStorage.removeItem("onlyHereSheetAt"); updateLocalOnly()`);
  check(await t.until(`!!document.querySelector("#only-here-sheet")`, 5000), "the sheet comes again (the time cleared)");
  await t.js(`document.querySelector("#oh-view").click()`);
  check(await t.until(`S.view === "onlyhere" && !document.querySelector("#only-here-sheet")`, 5000), "'이 사진 보기' in the sheet opens the view");
  await t.js(`setView("all")`);
  await t.until(`S.view === "all"`, 5000);
  await t.js(`openDevices()`);
  await t.until(`!!document.querySelector("#dev-only-here-alert")`, 5000);
  await t.js(`document.querySelector("#dev-only-here-view").click()`);
  check(await t.until(`S.view === "onlyhere" && !document.querySelector("#devices")`, 5000), "'이 사진 보기' in the device list's notice opens the view");
  await t.js(`setView("all")`);
  await t.until(`S.view === "all"`, 5000);
  await closeAll(t);

  // Step 3 by no archive device (a scrapbook of this device alone is not asked about: nothing else to say "none" of).
  await skew(t, 0);
  await t.js(`localStorage.removeItem("onlyHereSheetAt")`);
  await t.js(`window.__realDevices = window.__realDevices || DS.devices; DS.archives = () => []; DS.devices = () => window.__realDevices().filter((x) => x.role !== "archive")`);
  await t.js(`updateLocalOnly()`);
  await wait(300);
  check(await t.js(`onlyHereState().stage`) === 1 && !(await sheetOpen(t)), "this device alone (no other device known): not step 3 for lack of an archive");
  await archives(t, "idle");
  check(await t.js(`onlyHereState().stage`) === 1, "young and an archive is known: step 1 again");
  await archives(t, "none");
  check(await t.js(`onlyHereState().stage`) === 3 && await t.until(`!!document.querySelector("#only-here-sheet")`, 5000), "step 3: the scrapbook has no archive device (even when young)", await t.js(`onlyHereState()`));
  await closeAll(t);
  await archives(t, "idle");

  // An archive confirms: it goes.
  await skew(t, 30 * HOUR);
  check((await band(t)).warn, "warn again at 30 hours");
  await t.js(`setView("onlyhere")`);
  check(await t.until(`S.view === "onlyhere" && document.querySelectorAll("#content .card").length === 1`, 5000), "the view lists the item before it is confirmed");
  await t.js(`(async () => { const ids = [...L.localOnly]; await L.store.removeLocal(ids); for (const id of ids) { L.localOnly.delete(id); L.localAt.delete(id); } updateLocalOnly(); })()`);
  check(await t.until(`!!document.querySelector("#oh-empty")`, 5000) && await t.js(`document.querySelector("#oh-empty").textContent === t("모두 보관 기기로 넘어갔습니다") && !document.querySelector("#oh-view-note")`), "…and when an archive confirmed it, the view is empty with 'everything has moved over'");
  await shot(t, "view-empty.png");
  await t.js(`setView("all")`);
  await t.until(`S.view === "all"`, 5000);
  check(await t.until(`!document.querySelector("#content .card .c-mark")`, 5000), "…and the sign is gone from the card");
  check(await t.until(`!document.querySelector("#temp-banner")`, 5000) && !(await t.js(`document.documentElement.classList.contains("has-tb")`)), "an archive confirmed it: the band is gone");
  await t.js(`openDevices()`);
  await wait(600);
  check(await t.js(`!document.querySelector("#dev-only-here-alert") && !document.querySelector("#dev-only-here")`), "…and the device list's notice");
  await closeAll(t);

  // The `at` of a record comes from IndexedDB after a reload.
  console.log("the time of adding comes from IndexedDB `localonly` and survives a reload");
  await skew(t, 0);
  await archives(t, "idle");
  await add(t);
  const old = Date.now() - 3 * DAY;
  await t.js(`(async () => { const id = [...L.localOnly][0]; const tx = L.store.db.transaction("localonly", "readwrite"); tx.objectStore("localonly").put({ at: ${old} }, id); await new Promise((r) => (tx.oncomplete = r)); await loadLocalOnly(L.store); updateLocalOnly(); })()`);
  check(Math.abs(await t.js(`syncLocalOnly().oldest`) - old) < 1000, "the oldest comes from the store's `at`", await t.js(`syncLocalOnly().oldest`));
  check(await t.js(`onlyHereState().stage`) === 2, "three days old: step 2", await t.js(`onlyHereState()`));
  await t.go("/");
  check(await t.until(`!!L.store && !!S.lib && syncLocalOnly().pictures === 1`, 20000), "reloaded: the original is still only here");
  check(Math.abs(await t.js(`syncLocalOnly().oldest`) - old) < 1000, "…with the same time", await t.js(`syncLocalOnly().oldest`));
  check(await t.until(`!!document.querySelector("#tb-only")`, 5000) && (await band(t)).warn, "…and the band comes back warn at the start (no archive device known yet or three days)", await band(t));
  await t.close();

  // Adds: the one-line notice, 3 times.
  console.log("right after an add, with no archive connected");
  t = await open({ persisted: true });
  check(await library(t), "library created");
  await archives(t, "idle");
  const toasts = [];
  let toastIcon = false;
  for (let i = 1; i <= 4; i++) {
    await t.js(`document.querySelector("#toast") && document.querySelector("#toast").remove()`);
    await add(t);
    await wait(1200);
    if (i === 1) { await shot(t, "add-notice.png"); toastIcon = await t.js(`!!document.querySelector("#toast .oh-ic svg")`); }
    toasts.push(await t.js(`(document.querySelector("#toast") || { textContent: "" }).textContent`));
  }
  check(/^카드에 +표시가 있는 사진은 보관 기기가 받을 때까지 이 기기에만 있습니다\. 사진 앱에서 지우지 마세요\.$/.test(toasts[0]), "add 1: the notice", toasts);
  check(toastIcon, "the notice has the sign in it (drawn in the toast)");
  check(/보관 기기가 받을 때까지/.test(toasts[1]) && /보관 기기가 받을 때까지/.test(toasts[2]), "add 2 and 3: again");
  check(!/보관 기기가 받을 때까지/.test(toasts[3]) && await t.js(`localStorage.getItem("onlyHereAddNotice")`) === "3", "add 4: no more (3 per device)", [toasts[3], await t.js(`localStorage.getItem("onlyHereAddNotice")`)]);
  await t.close();
  t = await open({ persisted: true });
  await library(t);
  await archives(t, "connected");
  await add(t);
  await wait(1200);
  check(await t.js(`!/보관 기기가 받을 때까지/.test((document.querySelector("#toast") || { textContent: "" }).textContent) && localStorage.getItem("onlyHereAddNotice") === null`), "with an archive connected: no notice (and not counted)");
  await t.close();

  // WebKit: unknown does not raise the step.
  console.log("WebKit: persisted() false is 'unknown' and does not raise the step");
  t = await open({ ua: "iphone", standalone: true, persisted: false });
  check(await library(t), "library created");
  await archives(t, "idle");
  await wait(1500);
  await closeAll(t);
  await add(t);
  check(await t.js(`L.persist`) === "unknown" && await t.js(`onlyHereState().stage`) === 1, "unknown: step 1", await t.js(`[L.persist, onlyHereState().stage]`));
  b = await band(t);
  check(b && b.info && !b.warn, "the chip stays neutral", b);
  await t.close();

  // One band with temporary mode (a Safari tab).
  console.log("a Safari tab: one band for temporary mode and the chip");
  t = await open({ ua: "iphone", standalone: false, persisted: false, temporaryOk: true });
  check(await library(t), "library created");
  await t.js(`showTempBanner()`);
  b = await band(t);
  check(b && b.n === 1 && /임시 모드/.test(b.text) && !b.chip && !b.warn, "temporary mode alone: its words, no chip, not warn", b);
  await archives(t, "idle");
  await add(t);
  await closeAll(t);
  b = await band(t);
  check(b && b.n === 1 && /임시 모드/.test(b.text) && b.chip === "이 기기에만 1개" && !b.warn && !b.info, "an original only here: one band with both", b);
  await shot(t, "temp-step1.png");
  await skew(t, 2 * DAY);
  b = await band(t);
  check(b && b.n === 1 && /임시 모드/.test(b.text) && b.warn && b.stage === "2", "two days: the same band turns warn", b);
  await shot(t, "temp-step2.png");
  await t.js(`document.querySelector("#tb-only").click()`);
  check(await t.until(`S.view === "onlyhere"`, 5000), "the chip opens the view here too");
  await closeAll(t);
  await t.js(`document.querySelector("#tb-add").click()`);
  check(await t.until(`document.querySelectorAll(".sheet.open .step").length === 3`, 5000), "'Add to Home Screen' still works");
  await closeAll(t);
  await t.js(`hideTempBanner()`);
  check(await t.js(`!!document.querySelector("#tb-only") && !/임시 모드/.test(document.querySelector("#temp-banner").textContent)`), "temporary mode off (public PC): the band keeps only the chip state, none of its words");
  await t.close();

  // The pause switch, the 4 GiB warning and reason, the screen kept on while originals go.
  console.log("pause sending originals, over 4 GiB, the wake lock");
  t = await open({ persisted: true });
  check(await library(t), "library created");
  await archives(t, "connected");
  await add(t);
  check(await t.until(`syncLocalOnly().pictures === 1`, 10000), "one original only here");
  await t.js(`openDevices()`);
  await t.until(`!!document.querySelector("#devices")`, 5000);
  check(await t.js(`!!document.querySelector("#dev-hold") && !document.querySelector("#dev-hold").checked`), "the device list has the pause switch, off");
  await t.js(`(() => { const h = document.querySelector("#dev-hold"); h.checked = true; h.dispatchEvent(new Event("change")); })()`);
  check(await t.until(`(async () => (await L.store.settings()).holdOriginals === true && SYNC.holdOriginals === true)()`, 5000), "turning it on stores the setting");
  check(await t.until(`!SYNC.engine || SYNC.engine.o.cfg.hold_originals === true`, 5000), "…and the engine runs with it", await t.js(`SYNC.engine && SYNC.engine.o.cfg`));
  await closeAll(t);
  await t.js(`openDevices()`);
  await t.until(`!!document.querySelector("#devices")`, 5000);
  check(await t.until(`document.querySelector("#dev-hold") && document.querySelector("#dev-hold").checked && /사진 1개의 원본이/.test(document.querySelector("#dev-hold-note").textContent)`, 5000), "opened again: on, and it says what waits", await t.js(`document.querySelector("#dev-hold-row") && document.querySelector("#dev-hold-row").textContent`));
  await t.js(`(() => { const h = document.querySelector("#dev-hold"); h.checked = false; h.dispatchEvent(new Event("change")); })()`);
  check(await t.until(`(async () => (await L.store.settings()).holdOriginals === false && !SYNC.holdOriginals)()`, 5000), "turned off again");
  await closeAll(t);
  // Over 4 GiB sealed: the size rule, the question before an add, the reason in the info sheet.
  check(await t.js(`tooBigToSend(4 * 2 ** 30) && tooBigToSend(4 * 2 ** 30 - 1024) && !tooBigToSend(4e9) && !tooBigToSend(0)`), "tooBigToSend: the sealed size against 4 GiB");
  await t.js(`void (window.__big = confirmTooBigForAdd([{ name: "trip.mov", size: 5 * 2 ** 30 }]))`);
  check(await t.until(`[...document.querySelectorAll(".sheet.open")].some((x) => /4GiB가 넘는 파일은/.test(x.textContent))`, 5000), "adding a file over 4 GiB asks first");
  await closeAll(t);
  check(!(await t.js(`window.__big`)), "…and closing the question adds nothing");
  check(await t.js(`confirmTooBigForAdd([{ name: "a.jpg", size: 1e6 }])`) === true, "a small file is not asked about");
  const id = await t.js(`S.lib.items[0].id`);
  await t.js(`(() => { const it = S.lib.items[0]; it.size = 5 * 2 ** 30; openInfo(it); })()`);
  check(await t.until(`(document.querySelector("#i-orig") || {}).textContent && document.querySelector("#i-orig").textContent.includes(tooBigText())`, 5000), "the info sheet says why it stays only here", await t.js(`(document.querySelector("#i-orig") || {}).textContent`));
  await closeAll(t);
  await t.js(`DS.reload && DS.reload()`);
  // The wake lock (stubbed): taken while an original waits and an archive is ready, given back and "you can close" when none is left.
  await t.js(`(() => { window.__wl = []; Object.defineProperty(navigator, "wakeLock", { configurable: true, value: { request: async () => { const l = new EventTarget(); l.released = false; l.release = async () => { l.released = true; }; window.__wl.push(l); return l; } } }); })()`);
  await t.js(`(() => { SYNC.st = { ...(SYNC.st || {}), peers: [{ peer: "x", device: "pc", role: "archive", sync: "in_sync", transfers: [] }] }; L.lastLo = { pictures: 1, blocked: { n: 0 } }; syncWakeUpdate(); })()`);
  check(await t.until(`window.__wl.length === 1 && !window.__wl[0].released`, 3000), "an original waits, an archive is there: the screen is kept on", await t.js(`window.__wl.length`));
  await t.js(`(() => { SYNC.holdOriginals = true; syncWakeUpdate(); })()`);
  check(await t.until(`window.__wl[0].released`, 3000), "paused: the lock is given back");
  await t.js(`(() => { SYNC.holdOriginals = false; syncWakeUpdate(); })()`);
  check(await t.until(`window.__wl.length === 2 && !window.__wl[1].released`, 3000), "resumed: taken again");
  await t.js(`(() => { L.lastLo = { pictures: 0, blocked: { n: 0 } }; syncWakeUpdate(); })()`);
  check(await t.until(`window.__wl[1].released`, 3000), "the last one went: the lock is given back");
  check(await t.until(`[...document.querySelectorAll(".toast, #toast")].some((x) => x.textContent.includes("모두 넘어갔습니다"))`, 3000), "…and the person is told they may close the app", await t.js(`[...document.querySelectorAll(".toast, #toast")].map((x) => x.textContent)`));
  check(id.length > 0, "(the item)");
  await t.close();

  // The demo.
  console.log("the demo");
  t = await open({ persisted: true, url: "/?demo" });
  check(await t.until(`L.demo === true`, 20000), "the demo opens");
  await wait(1500);
  check(await t.js(`onlyHereState().stage === 0 && !document.querySelector("#temp-banner")`), "no band, step 0");
  await t.close();

  check(true, "done");
} finally {
  await br.close();
  srv.close && srv.close();
  await rmrf(tmp);
}
console.log(fails ? `${fails} FAILED` : "all ok");
process.exit(fails ? 1 : 0);
