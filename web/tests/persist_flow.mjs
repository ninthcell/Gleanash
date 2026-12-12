// Storage persistence in the web app (real headless Edge), with `navigator.storage.persisted/persist` replaced:
//   1. L.persist: "yes" / "no" in a Chromium tab; WebKit's false (iPhone, iPad, Mac Safari) is "unknown" (raw value kept); no API and the demo are "unknown".
//   2. The device list's storage line: "protected" / "not protected" (with "앱으로 설치" in a Chromium tab); none for "unknown".
//   3. persist() is asked again by the first add that leaves an original only on this device (not by the second, not when already "yes").
//   4. The WebKit notice: once per device when the installed app first enters the scrapbook (iPhone, iPad, Mac wording), not in a tab,
//      never on Chromium; the device list's row opens it again; the first screen's one line under "연결하기" on WebKit only.
//   node web/tests/persist_flow.mjs [browser.exe] [--port N]
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const opt = (k, d) => { const i = argv.indexOf(k); return i >= 0 ? argv[i + 1] : d; };
const PORT = +opt("--port", process.env.RX_PORT_BASE ? +process.env.RX_PORT_BASE + 9 : 8963);
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 600))); if (!ok) fails++; return ok; };

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-persist-"));
const OUT = path.join(tmp, "dist");
const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${OUT}`], { encoding: "utf8" });
if (r.status !== 0) { console.error(r.stderr); process.exit(1); }
const srv = await serveDist(OUT, PORT);
const profile = path.join(tmp, "profile");
fs.mkdirSync(profile);
const br = await browser({ exe: EXE, profile, base: srv.base });

const UA = {
  iphone: { userAgent: "Mozilla/5.0 (iPhone; CPU iPhone OS 18_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.5 Mobile/15E148 Safari/604.1", platform: "iPhone" },
  // Chrome on an iPhone is WebKit too (CriOS).
  iphoneChrome: { userAgent: "Mozilla/5.0 (iPhone; CPU iPhone OS 18_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) CriOS/137.0.7151.51 Mobile/15E148 Safari/604.1", platform: "iPhone" },
  ipad: { userAgent: "Mozilla/5.0 (iPad; CPU OS 18_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.5 Mobile/15E148 Safari/604.1", platform: "iPad" },
  mac: { userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.5 Safari/605.1.15", platform: "MacIntel" },
};
/**
 * A new tab in its own browser context (fresh storage unless `context`), as `ua` (a key of UA, or the real Edge), installed
 * (`standalone`) or in a tab. `persisted()` answers `__p.persisted` and `persist()` counts its calls and grants when `__p.grant`.
 */
async function open({ ua, standalone = false, persisted = false, grant = false, api = true, context, url = "/" } = {}) {
  const ctx = context || (await br.newContext());
  const t = await br.tab({ context: ctx });
  if (ua) await t.s("Emulation.setUserAgentOverride", UA[ua]);
  let src = `window.__p = { persisted: ${persisted}, grant: ${grant}, calls: 0 };`;
  // Own properties over the real StorageManager's methods (the store keeps using the rest of it: OPFS, estimate).
  if (api) src += `Object.assign(navigator.storage, {
      persisted: async () => __p.persisted,
      persist: async () => { __p.calls++; if (__p.grant) __p.persisted = true; return __p.persisted; },
    });`;
  else src += `Object.assign(navigator.storage, { persisted: undefined, persist: undefined });`;
  if (ua === "mac") src += `Object.defineProperty(Navigator.prototype, "maxTouchPoints", { get: () => 0 });`;
  if (standalone) src += `Object.defineProperty(Navigator.prototype, "standalone", { get: () => true });
    const mm = window.matchMedia.bind(window);
    window.matchMedia = (q) => /display-mode:\\s*standalone/.test(q) ? Object.assign(mm("all"), { matches: true, media: q }) : mm(q);`;
  await t.s("Page.addScriptToEvaluateOnNewDocument", { source: src });
  await t.go(url);
  t.ctx = ctx;
  return t;
}
const pic = `(async () => { const c = document.createElement("canvas"); c.width = c.height = 16; const x = c.getContext("2d"); x.fillStyle = "#" + Math.floor(Math.random() * 0xffffff).toString(16).padStart(6, "0"); x.fillRect(0, 0, 16, 16);
  return new File([await new Promise((r) => c.toBlob(r, "image/png"))], "p" + Math.random() + ".png", { type: "image/png" }); })()`;
/** A library on this tab, entered as the first screen does after a connect (`enterLibrary`). */
async function library(t) {
  await t.js(`createLibrary("persist test", "persist password 1")`);
  if (!(await t.until(`!!L.store && !!S.lib`, 20000))) return false;
  await t.js(`void enterLibrary()`);
  return t.until(`!!document.querySelector(".topbar, #tabbar, .tabbar, #main")`, 10000);
}
const line = (t) => t.js(`(() => { const e = document.querySelector("#dev-persist-line"); return e ? { text: e.textContent.trim(), state: e.dataset.persist, install: !!e.querySelector("#dev-persist-install") } : null; })()`);
/** The device list, with the storage section drawn (and its persisted() read again). */
async function devices(t) {
  await t.js(`openDevices()`);
  await t.until(`!!document.querySelector("#dev-storage-line")`, 8000);
  await new Promise((r) => setTimeout(r, 300));
}
// A layer closes through the history (asynchronously): one at a time.
const closeAll = async (t) => { for (let i = 0; i < 6 && await t.js(`layers.length`); i++) { await t.js(`closeTop()`); await new Promise((r) => setTimeout(r, 450)); } };
const noticeOpen = (t) => t.until(`!!document.querySelector("#webkit-notice")`, 5000);

try {
  // ---------------------------------------------------------------- Chromium tab (this Edge)
  console.log("Chromium tab: persisted() false is trusted");
  let t = await open({ persisted: false, grant: false });
  check(await library(t), "library created");
  check(await t.until(`L.persist === "no"`), "L.persist is 'no'", await t.js(`L.persist`));
  check(await t.js(`L.persistRaw`) === false, "the raw value is kept");
  check(t.logs.some((l) => /persisted\(\)/.test(l) && /false/.test(l)), "and the console says it (diagnosis)", t.logs.slice(-5));
  await devices(t);
  let ln = await line(t);
  check(ln && ln.state === "no" && /보호되지 않음/.test(ln.text) && ln.install, "device list: 'not protected' with the install button (Chromium tab)", ln);
  check(await t.js(`(() => { const b = document.querySelector("#dev-persist-install").getBoundingClientRect(), p = document.querySelector("#dev-persist-line"), r = document.createRange(); r.selectNodeContents(p.firstChild); return b.top >= r.getBoundingClientRect().bottom - 1; })()`), " the button is on its own line under the sentence");
  check(await t.js(`(() => { const a = document.querySelector("#dev-storage-line"), b = document.querySelector("#dev-persist-line"); return a.nextElementSibling === b; })()`), "the line sits right under the stored-sizes line");
  check(await t.js(`!document.querySelector("#dev-storage-mode") && !document.querySelector("#webkit-notice")`), "no WebKit row or notice on Chromium");
  await t.js(`__p.persisted = true; document.querySelector("#dev-storage").dataset.x = ""; STORAGE_UI.at = 0; storageRefresh()`);
  check(await t.until(`L.persist === "yes" && /보호됨$/.test(document.querySelector("#dev-persist-line").textContent.trim())`), "persisted() true: the line says protected", await line(t));
  ln = await line(t);
  check(ln && ln.state === "yes" && !ln.install, "…without the install button", ln);
  await closeAll(t);

  console.log("persist() again at the first add that leaves an original only here");
  await t.js(`__p.persisted = false; __p.grant = true; __p.calls = 0; readPersist()`);
  check(await t.until(`L.persist === "no"`), "state 'no' again");
  const before = await t.js(`syncLocalOnly().pictures`);
  check(before === 0, "nothing is only on this device yet", before);
  await t.js(`void (window.__u1 = (async () => uploadFiles([await ${pic}], { folders: [], tags: [] }))())`);
  check(await t.until(`__p.calls === 1`), "the first add asks persist() once", await t.js(`__p.calls`));
  check(await t.until(`L.persist === "yes"`), "and takes the answer (granted: 'yes')", await t.js(`L.persist`));
  await t.js(`window.__u1`);
  check(await t.until(`syncLocalOnly().pictures === 1`, 10000), "the picture is only on this device now", await t.js(`syncLocalOnly().pictures`));
  await closeAll(t);
  await t.js(`__p.persisted = false; __p.grant = false; readPersist()`);
  await t.until(`L.persist === "no"`);
  await t.js(`void (window.__u2 = (async () => uploadFiles([await ${pic}], { folders: [], tags: [] }))())`);
  await t.js(`window.__u2`);
  check(await t.js(`__p.calls`) === 1, "a second add (something is already only here) does not ask again", await t.js(`__p.calls`));
  await closeAll(t);
  // Already granted: no call (a fresh library state: pretend nothing is only here).
  await t.js(`__p.persisted = true; __p.calls = 0; readPersist()`);
  await t.until(`L.persist === "yes"`);
  await t.js(`(() => { const d = DS.localOnly; DS.localOnly = d; L.localOnly.clear(); if (SYNC.st) SYNC.st.local_only = []; })()`);
  await t.js(`persistOnFirstAdd()`);
  check(await t.js(`__p.calls`) === 0, "already 'yes': no call", await t.js(`__p.calls`));
  await t.close();

  console.log("no persist API, and the demo");
  t = await open({ api: false });
  check(await library(t) && await t.js(`L.persist`) === "unknown", "no persisted()/persist(): 'unknown'", await t.js(`L.persist`));
  await t.close();
  t = await open({ persisted: true, url: "/?demo" });
  check(await t.until(`L.demo === true`, 20000), "the demo opens");
  check(await t.js(`readPersist()`) === "unknown", "the demo: 'unknown' even when persisted() says true", await t.js(`L.persist`));
  await t.close();

  // ---------------------------------------------------------------- WebKit
  console.log("WebKit: persisted() false cannot be trusted");
  for (const [name, ua, dev, os] of [["iPhone", "iphone", "iPhone", "iOS"], ["iPhone Chrome (CriOS)", "iphoneChrome", "iPhone", "iOS"], ["iPad", "ipad", "iPad", "iPadOS"], ["Mac Safari Dock app", "mac", "Mac", "macOS"]]) {
    console.log(" " + name);
    t = await open({ ua, standalone: true, persisted: false, grant: false });
    // The first screen: the one line under the connect button.
    check(await t.until(`!!document.querySelector("#w-join")`, 15000), "first screen");
    check(await t.js(`!!document.querySelector("#webkit-connect-note") && document.querySelector("#w-join").compareDocumentPosition(document.querySelector("#webkit-connect-note")) & Node.DOCUMENT_POSITION_FOLLOWING`) > 0, "the one-line version is under the connect button");
    check(/사진 앱에서 지우지 마세요/.test(await t.js(`document.querySelector("#webkit-connect-note").textContent`)), "…with its words");
    check(await library(t), "library created (entered)");
    check(await t.until(`L.persist === "unknown"`) && await t.js(`L.persistRaw`) === false, "false is 'unknown', the raw false is kept", await t.js(`[L.persist, L.persistRaw]`));
    check(await noticeOpen(t), "the notice opens when the installed app enters the scrapbook");
    const txt = await t.js(`document.querySelector("#webkit-notice").textContent`);
    check(txt.includes(`이 ${dev}에 저장되는 방식`) && txt.includes(`${dev} 저장 공간이 아주 부족해지면 ${os}가`), `its words name the ${dev} and ${os}`, txt);
    check(/보관 PC를 켜고/.test(txt) && /사진 앱에서 지우지 마세요/.test(txt), "…and the two things to do");
    check(await t.js(`document.querySelectorAll("#webkit-notice .body-text .oh-ic svg").length === 2 && !!document.querySelector("#webkit-notice-only-here .oh-ic svg")`), "…with the sign of the cards in the paragraph about photos only on this device, and in the one about what to do");
    check(await t.js(`!!document.querySelector("#webkit-notice-mac")`) === (ua === "mac"), "the Chrome/Edge line is on the Mac version only");
    check(await t.js(`localStorage.getItem("webkitStorageNotice")`) === "1", "shown is remembered in localStorage");
    await t.js(`document.querySelector("#webkit-notice-ok").click()`);
    check(await t.until(`!document.querySelector("#webkit-notice")`, 5000), "'알겠습니다' closes it");
    await devices(t);
    check(await t.js(`!document.querySelector("#dev-persist-line")`), "device list: no protection line (unknown)");
    check(await t.js(`!!document.querySelector("#dev-storage-mode")`), "device list: the row '이 기기의 저장 방식'");
    await t.js(`document.querySelector("#dev-storage-mode").click()`);
    check(await noticeOpen(t), "the row opens the same notice");
    await closeAll(t);
    // Once only: entered again (a reload), it does not come back.
    await t.go("/");
    check(await t.until(`!!L.store && !!S.lib`, 20000), "reopened");
    await new Promise((r) => setTimeout(r, 2500));
    check(await t.js(`!document.querySelector("#webkit-notice")`), "the second time in, no notice");
    // persisted() true is believed, even on WebKit.
    await t.js(`__p.persisted = true; readPersist()`);
    check(await t.until(`L.persist === "yes"`), "WebKit's true is 'yes'");
    await devices(t);
    ln = await line(t);
    check(ln && ln.state === "yes" && !ln.install, "…and the line shows 'protected'", ln);
    await t.close();
  }

  console.log("a Safari tab (temporary mode) gets no notice");
  t = await open({ ua: "iphone", standalone: false, persisted: false });
  await t.until(`!!document.querySelector("#gate-temp")`, 15000);
  await t.js(`document.querySelector("#gate-temp").click()`);
  check(await t.until(`!!document.querySelector("#w-join")`), "continued in the tab");
  check(await library(t), "library created");
  await new Promise((r) => setTimeout(r, 2500));
  check(await t.js(`!document.querySelector("#webkit-notice") && localStorage.getItem("webkitStorageNotice") === null`), "no notice in a tab (the gate, the banner and the first-add question are there)");
  await t.close();

  console.log("Chromium first screen: no WebKit line");
  t = await open({ persisted: true });
  check(await t.until(`!!document.querySelector("#w-join")`, 15000) && await t.js(`!document.querySelector("#webkit-connect-note")`), "no one-line notice");
  await t.close();

  check(true, "done");
} finally {
  await br.close();
  srv.close && srv.close();
  await rmrf(tmp);
}
console.log(fails ? `${fails} FAILED` : "all ok");
process.exit(fails ? 1 : 0);
