// The direct connection card on the library's first screen (web/js/5h-lanhelp.js)
// on an Android Chrome user agent:
//   - permission "prompt", no direct success yet: the Android app-permission card
//     shows once; 확인 방법 lists the steps; 닫기 is remembered on this phone;
//   - permission "denied": the site-block card shows; a block closed stays closed
//     until the permission changes, then the waiting card shows;
//   - a direct status (a data channel opened) closes the card, is remembered, and
//     the 기기 tab says "PC · 직접 연결됨"; 직접 연결 도움말 shows the steps again.
//
//   node web/tests/lan_help.mjs [browser.exe]
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 500))); if (!ok) fails++; return ok; };

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-lan-"));
const OUT = path.join(tmp, "dist");
const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${OUT}`], { encoding: "utf8" });
if (r.status !== 0) { console.error(r.stderr || r.stdout); process.exit(1); }
console.log("  " + r.stdout.trim());
const srv = await serveDist(OUT);
const ANDROID_UA = "Mozilla/5.0 (Linux; Android 17; Pixel 9) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Mobile Safari/537.36";
let b = null;
try {
  b = await browser({ exe: EXE, profile: fs.mkdtempSync(path.join(tmp, "profile-")), base: srv.base });
  const t = await b.tab();
  await t.s("Emulation.setUserAgentOverride", { userAgent: ANDROID_UA, platform: "Linux armv8l" });
  // The permission this page sees: window.__lnaPerm, default "prompt".
  await t.s("Page.addScriptToEvaluateOnNewDocument", { source: `
    window.__lnaPerm = localStorage.getItem("__lnaTestPerm") || "prompt";
    try {
      Permissions.prototype.query = function () {
        const st = { state: window.__lnaPerm || "prompt", onchange: null, addEventListener() {}, removeEventListener() {} };
        return Promise.resolve(st);
      };
    } catch (_) { /* no Permissions API */ }
  ` });

  console.log("first screen: prompt, no direct success");
  await t.go("/");
  check(await t.until(`!!document.querySelector("#lf #w-create")`), "first screen: create / join");
  await t.js(`document.querySelector("#w-create").click()`);
  await t.js(`document.querySelector("#lib-name").value = "lan"; document.querySelector("#pw").value = "library password"; document.querySelector("#pw2").value = "library password"; document.querySelector("#lb").click()`);
  check(await t.until(`!!document.querySelector("#fab") && !!S.lib`, 40000), "library created");
  check(await t.until(`document.querySelector("#lna-card") && document.querySelector("#lna-card").dataset.kind === "android"`), "Android app-permission card on the first screen");
  const title = await t.js(`document.querySelector("#lna-card b").textContent`);
  check(title === "같은 네트워크 상의 PC와 직접 연결하려면", "card title", title);
  check(await t.js(`document.querySelector("#lna-card").textContent.includes("주변 기기") && document.querySelector("#lna-close").textContent === "닫기"`), "card names 주변 기기 and can be closed");
  check(await t.js(`!document.querySelector("#lna-card").textContent.includes("직접 연결을 사용하지 않아도")`), "no relay reassurance on the card");

  console.log("확인 방법: the steps in a sheet");
  await t.js(`document.querySelector("#lna-how").click()`);
  check(await t.until(`!!document.querySelector("#lan-help")`), "help sheet opened");
  const steps = await t.js(`[...document.querySelectorAll("#lan-help .lan-help li")].map((x) => x.textContent)`);
  check(Array.isArray(steps) && steps.length === 4 && /Android 설정을 엽니다/.test(steps[0]) && /Chrome/.test(steps[1]) && /주변 기기/.test(steps[2]), "four Android steps, from Settings → Apps → Chrome", steps);
  await t.js(`document.querySelector("#lna-help-close").click()`);
  check(await t.until(`!document.querySelector("#lan-help")`), "help sheet closed");

  console.log("닫기: remembered on this phone");
  await t.js(`document.querySelector("#lna-close").click()`);
  check(await t.until(`!document.querySelector("#lna-card")`), "card closed");
  check(await t.js(`localStorage.getItem("lnaHintClosed") === "1" && localStorage.getItem("lnaDirectOk") === null`), "닫기 stored per phone, no direct success yet");
  await t.s("Page.reload");
  check(await t.until(`!!document.querySelector("#fab") && !!S.lib`, 30000), "reopened");
  await wait(800);
  check(await t.js(`!document.querySelector("#lna-card")`), "the Android card does not return after 닫기");

  console.log("site permission denied");
  await t.js(`window.__lnaPerm = "denied"; localStorage.setItem("__lnaTestPerm", "denied"); localStorage.removeItem("lnaDeniedClosed"); localStorage.removeItem("lnaHintClosed"); localStorage.removeItem("lnaDirectOk"); lnaOnLibrary()`);
  check(await t.until(`document.querySelector("#lna-card") && document.querySelector("#lna-card").dataset.kind === "denied"`), "site-block card");
  const denied = await t.js(`document.querySelector("#lna-card").textContent`);
  check(/이 사이트의 로컬 네트워크 접근이 차단되어 있어요/.test(denied) && /사이트 권한을 변경해 주세요/.test(denied) && !/릴레이/.test(denied), "site-block text asks for the site permission, with no relay line", denied);

  console.log("back from settings: granted, waiting for the PC");
  await t.js(`window.__lnaPerm = "granted"; localStorage.setItem("__lnaTestPerm", "granted"); lnaOnVisible()`);
  check(await t.until(`document.querySelector("#lna-card") && document.querySelector("#lna-card").dataset.kind === "waiting"`), "waiting card after the permission changed");
  const waiting = await t.js(`document.querySelector("#lna-card").textContent`);
  check(/PC가 온라인이 되면 직접 연결을 확인합니다/.test(waiting), "no PC online: the wait is said", waiting);
  check(await t.js(`localStorage.getItem("lnaDeniedClosed") === null`), "a new block would show again (the closed flag was cleared)");

  console.log("a new block after a closed notice, and a closed block");
  await t.js(`window.__lnaPerm = "denied"; localStorage.setItem("__lnaTestPerm", "denied"); lnaOnLibrary()`);
  check(await t.until(`document.querySelector("#lna-card") && document.querySelector("#lna-card").dataset.kind === "denied"`), "a block observed again shows its card");
  await t.js(`document.querySelector("#lna-close").click()`);
  check(await t.until(`!document.querySelector("#lna-card")`), "site-block card closed");
  check(await t.js(`localStorage.getItem("lnaDeniedClosed") === "1" && localStorage.getItem("lnaHintClosed") === "1"`), "closed block remembered (and no Android card after it)");
  await t.js(`lnaOnLibrary()`);
  await wait(600);
  check(await t.js(`!document.querySelector("#lna-card")`), "a closed site block does not return while it is still denied");
  await t.js(`window.__lnaPerm = "granted"; localStorage.setItem("__lnaTestPerm", "granted"); lnaOnLibrary()`);
  await wait(600);
  check(await t.js(`!document.querySelector("#lna-card")`), "after a closed notice, the Android card does not appear once the block is gone");

  console.log("a direct data channel opened");
  const direct = await t.js(`(() => { SYNC.st = { peers: [{ device: "pc1", kind: "desktop", role: "archive", path: "direct", sync: "in_sync", transfers: [] }] }; lnaOnStatus(); return { card: LNA.card, ok: localStorage.getItem("lnaDirectOk") }; })()`);
  check(direct.card === "" && direct.ok === "1", "card closed and the direct success remembered", direct);
  const noCard = await t.js(`!document.querySelector("#lna-card")`);
  check(noCard, "no card left on the screen");
  await t.js(`(() => { DS.devices = () => [{ id: "pc1", name: "PC", kind: "desktop", role: "archive", this: false, created: 0, member: null, by: "", gone: false, canDisconnect: false, connected: true, path: "direct", sync: "in_sync", transfers: [] }]; openDevices(); return true; })()`);
  check(await t.until(`!!document.querySelector("#devices #dev-tab-list")`), "device list sheet drawn");
  const row = await t.js(`({ t: document.querySelector("#dev-tab-list").textContent, ok: !!document.querySelector(".dev-direct-ok") })`);
  check(row.ok && /PC · 직접 연결됨/.test(row.t), "the device row says PC · 직접 연결됨", row);
  await t.js(`document.querySelector("#dev-lan-help").click()`);
  check(await t.until(`!!document.querySelector("#lan-help")`), "직접 연결 도움말 opens the steps again");
  const both = await t.js(`document.querySelectorAll("#lan-help .lan-help").length`);
  check(both === 2, "both the Android app and the site permission steps are there", both);
  await t.js(`document.querySelector("#lna-help-close").click()`);
  check(await t.until(`!document.querySelector("#lan-help")`), "help sheet closed");

  const csp = await t.js(`JSON.stringify(window.__csp || [])`);
  check(csp === "[]" && !t.errors.length, "no script errors or CSP violations", { csp, errors: t.errors });
} finally {
  if (b) await b.close();
  srv.close();
  try { fs.rmSync(tmp, { recursive: true, force: true }); } catch (_) { /* held */ }
}
console.log(fails ? `\n${fails} failed` : "\nall ok");
process.exit(fails ? 1 : 0);
