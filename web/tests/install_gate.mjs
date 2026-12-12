// The static web app (web/dist, as deployed to Cloudflare Pages) in headless
// Edge/Chrome (DevTools protocol), served by a tiny local server that applies
// the generated _headers (so the Content-Security-Policy is exercised too).
// Checks the Safari "temporary mode" UX (gate,
// pairing-code variant, banner (no local-only count), one-time add confirmation,
// "continue temporarily" for this session only), that an installed app
// (standalone) and desktop Chrome see none of it, the manual service-worker
// update and the Android share target.
//   node web/tests/install_gate.mjs <browser.exe> [shots dir]
import { spawn, spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";

const [browser, shots] = process.argv.slice(2);
if (!browser) { console.error("usage: node web/tests/install_gate.mjs <browser.exe> [shots dir]"); process.exit(2); }
const here = path.dirname(fileURLToPath(import.meta.url));
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-static-"));
const profile = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-browser-"));
let fails = 0;
const check = (ok, what, extra) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || extra === undefined ? "" : "  — got " + JSON.stringify(extra))); if (!ok) fails++; };
const wait = (ms) => new Promise((r) => setTimeout(r, ms));

// ---- build: web/dist (what gets deployed) and a second, different build for the update check
const build = (args) => {
  const r = spawnSync(process.execPath, [path.join(here, "..", "build.mjs"), ...args], { encoding: "utf8" });
  if (r.status !== 0) throw new Error("build failed: " + r.stderr + r.stdout);
  return r.stdout.trim();
};
console.log("  " + build([]));
const DIST = path.join(here, "..", "dist");
const NEXT = path.join(tmp, "next");
build([`--out=${NEXT}`, "--relay=wss://relay.example.test"]);
const versionOf = (dir) => JSON.parse(fs.readFileSync(path.join(dir, "version.json"), "utf8")).version;
const V1 = versionOf(DIST), V2 = versionOf(NEXT);

// ---- a small "Cloudflare Pages": static files + the _headers rules
let root = DIST;
function headersFor(p) {
  const out = {};
  let rule = null;
  for (const line of fs.readFileSync(path.join(root, "_headers"), "utf8").split(/\r?\n/)) {
    if (!line.trim() || line.startsWith("#")) continue;
    if (!/^\s/.test(line)) { const pat = line.trim(); rule = pat.endsWith("*") ? p.startsWith(pat.slice(0, -1)) : p === pat; continue; }
    if (rule) { const i = line.indexOf(":"); out[line.slice(0, i).trim()] = line.slice(i + 1).trim(); }
  }
  return out;
}
const MIME = { ".html": "text/html; charset=utf-8", ".js": "text/javascript; charset=utf-8", ".css": "text/css; charset=utf-8", ".svg": "image/svg+xml", ".png": "image/png", ".ico": "image/x-icon", ".json": "application/json", ".webmanifest": "application/manifest+json", ".txt": "text/plain" };
const web = http.createServer((req, res) => {
  const p = decodeURIComponent(new URL(req.url, "http://x").pathname);
  const file = path.join(root, p === "/" ? "index.html" : p);
  if (!file.startsWith(root) || p.startsWith("/_") || !fs.existsSync(file) || fs.statSync(file).isDirectory()) { res.statusCode = 404; return res.end("not found"); }
  res.writeHead(200, { "Content-Type": MIME[path.extname(file)] || "application/octet-stream", ...headersFor(p) });
  res.end(fs.readFileSync(file));
});
await new Promise((r) => web.listen(0, "127.0.0.1", r));
const base = `http://localhost:${web.address().port}`;

// ---- browser (headless) and DevTools sessions
// A free DevTools port chosen by the browser (as in cdp.mjs: a fixed range can hit another test), no Edge sync.
const br = spawn(browser, ["--headless=new", "--disable-gpu", "--no-first-run", "--disable-sync", "--disable-extensions", "--remote-debugging-port=0", `--user-data-dir=${profile}`, "--lang=ko-KR", "--accept-lang=ko-KR", "about:blank"]);
let ver;
for (let i = 0; i < 100 && !ver; i++) { await wait(100); try { const port = fs.readFileSync(path.join(profile, "DevToolsActivePort"), "utf8").split(/\r?\n/)[0]; ver = await (await fetch(`http://127.0.0.1:${port}/json/version`)).json(); } catch (_) { /* not up yet */ } }
const ws = new WebSocket(ver.webSocketDebuggerUrl);
await new Promise((r) => (ws.onopen = r));
let seq = 0;
const pending = new Map(), listeners = [];
ws.onmessage = (m) => {
  const msg = JSON.parse(m.data);
  if (msg.id && pending.has(msg.id)) { pending.get(msg.id)(msg); pending.delete(msg.id); }
  else if (msg.method) for (const l of listeners) l(msg);
};
const send = (method, params = {}, sessionId) => new Promise((r) => { const id = ++seq; pending.set(id, r); ws.send(JSON.stringify({ id, method, params, sessionId })); });

const UA = {
  iphone: { userAgent: "Mozilla/5.0 (iPhone; CPU iPhone OS 18_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.5 Mobile/15E148 Safari/604.1", platform: "iPhone" },
  mac: { userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.5 Safari/605.1.15", platform: "MacIntel" },
};
/** A new tab in its own browser context (fresh storage unless `context` is given). */
async function tab({ ua, standalone = false, context } = {}) {
  const browserContextId = context || (await send("Target.createBrowserContext")).result.browserContextId;
  const { targetId } = (await send("Target.createTarget", { url: "about:blank", browserContextId })).result;
  const sid = (await send("Target.attachToTarget", { targetId, flatten: true })).result.sessionId;
  const s = (m, p) => send(m, p, sid);
  const errors = [];
  listeners.push((msg) => {
    if (msg.sessionId !== sid) return;
    if (msg.method === "Runtime.exceptionThrown") errors.push(msg.params.exceptionDetails.exception?.description || msg.params.exceptionDetails.text);
    if (msg.method === "Log.entryAdded" && msg.params.entry.level === "error" && msg.params.entry.source !== "network") errors.push(msg.params.entry.text);
  });
  await s("Page.enable"); await s("Runtime.enable"); await s("Log.enable");
  await s("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 2, mobile: ua === "iphone" });
  if (ua) await s("Emulation.setUserAgentOverride", UA[ua]);
  if (ua === "iphone") await s("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  let src = `window.__csp = []; addEventListener("securitypolicyviolation", (e) => __csp.push(e.violatedDirective + " " + e.blockedURI));`;
  // A Mac has no touch screen (an iPad also says "MacIntel", but with touch points); this PC may have one.
  if (ua === "mac") src += `Object.defineProperty(Navigator.prototype, "maxTouchPoints", { get: () => 0 });`;
  if (standalone) {
    // An app opened from the Home Screen: navigator.standalone (iOS) and display-mode: standalone.
    src += `Object.defineProperty(Navigator.prototype, "standalone", { get: () => true });
      const mm = window.matchMedia.bind(window);
      window.matchMedia = (q) => /display-mode:\\s*standalone/.test(q) ? Object.assign(mm("all"), { matches: true, media: q }) : mm(q);`;
  }
  await s("Page.addScriptToEvaluateOnNewDocument", { source: src });
  const js = async (expr) => {
    const r = (await s("Runtime.evaluate", { expression: expr, awaitPromise: true, returnByValue: true })).result;
    if (r && r.exceptionDetails) return "EXCEPTION " + (r.exceptionDetails.exception?.description || r.exceptionDetails.text);
    return r && r.result && r.result.value;
  };
  const until = async (expr, ms = 10000) => { const end = Date.now() + ms; while (Date.now() < end) { const v = await js(expr); if (v && !(typeof v === "string" && v.startsWith("EXCEPTION"))) return true; await wait(100); } return false; };
  const go = async (url) => { await s("Page.navigate", { url: base + url }); await until(`document.readyState === "complete" && !document.querySelector(".boot")`); };
  const shot = async (name) => { if (!shots) return; const r = await s("Page.captureScreenshot", { format: "png" }); fs.mkdirSync(shots, { recursive: true }); fs.writeFileSync(path.join(shots, name), Buffer.from(r.result.data, "base64")); };
  const close = () => send("Target.closeTarget", { targetId });
  return { s, js, until, go, shot, close, errors, browserContextId };
}
const visible = (sel) => `(() => { const e = document.querySelector(${JSON.stringify(sel)}); return !!e && !e.hidden && e.getClientRects().length > 0; })()`;
const noProblems = async (t, what) => {
  const csp = await t.js("JSON.stringify(window.__csp || [])");
  check(csp === "[]" && !t.errors.length, `${what}: no script errors or CSP violations`, { csp, errors: t.errors });
};

try {
  // ---------------------------------------------------------------- iPhone Safari tab
  console.log("iPhone Safari, in a tab (temporary mode)");
  let t = await tab({ ua: "iphone" });
  await t.go("/");
  check(await t.until(visible("#gate")), "the full-screen gate is shown first");
  check(!(await t.js(`!!document.querySelector("#lf, #pw")`)), "no login/pairing screen behind it");
  check(await t.js(`document.querySelector("#gate h2").textContent`) === "먼저 홈 화면에 추가해 주세요", "title (Korean, iOS)", await t.js(`document.querySelector("#gate h2").textContent`));
  check(/7일 동안 열지 않은 사이트의 데이터를 지웁니다/.test(await t.js(`document.querySelector(".gate-body").textContent`)), "explanation text");
  check(await t.js(`!!document.querySelector("#gate-how.primary") && !!document.querySelector("#gate-temp")`), "two buttons: 'how to add' (primary) and 'use temporarily'");
  check(!(await t.js(`!!document.querySelector("#gate-code")`)), "no pairing code without #j=");
  check(await t.js(visible("#wipe-hint")), "the 'Safari may have deleted data' line is on the first screen");
  check(await t.js(`document.querySelector(".build-id").textContent.trim()`) === "Gleanash Go " + V1, "build fingerprint shows the web app's name (Gleanash Go)", await t.js(`document.querySelector(".build-id").textContent`));
  check(await t.js(`document.querySelector('link[rel="manifest"]').getAttribute("href")`) === "/manifest-ko.webmanifest", "manifest in the page's language", await t.js(`document.querySelector('link[rel="manifest"]').getAttribute("href")`));
  // The app's name: the page, the iOS Home Screen name and every language's manifest say Gleanash Go.
  check(await t.js(`document.title`) === "Gleanash Go" && await t.js(`document.querySelector('meta[name="apple-mobile-web-app-title"]').content`) === "Gleanash Go", "page title and iOS Home Screen name are Gleanash Go");
  for (const lang of ["ko", "en", "ja", "zh"]) {
    const m = JSON.parse(fs.readFileSync(path.join(DIST, `manifest-${lang}.webmanifest`), "utf8"));
    check(m.name === "Gleanash Go" && m.short_name === "Gleanash Go", `manifest-${lang}.webmanifest name and short_name are Gleanash Go`, { name: m.name, short_name: m.short_name });
  }
  check(!(await t.js(visible("#gate-steps"))), "steps hidden until asked");
  await t.js(`document.querySelector("#gate-how").click()`);
  check(await t.until(visible("#gate-steps")) && !(await t.js(visible("#gate-how"))), "'how to add' shows the steps (in place of the button)");
  check(await t.js(`document.querySelectorAll("#gate-steps .step svg.ill").length`) === 3, "three illustrated steps (inline SVG)");
  check(/홈 화면에 추가/.test(await t.js(`document.querySelector("#gate-steps").textContent`)), "iOS steps mention 'Add to Home Screen'");
  check(!(await t.js(`!!document.querySelector("#temp-banner")`)), "no banner on the gate");
  await t.shot("gate-iphone.png");
  await noProblems(t, "gate");
  check(await t.js(`!document.documentElement.classList.contains("ios-app") && getComputedStyle(document.documentElement).getPropertyValue("--ios-top-blur").trim() === "0px"`) === true, "Safari tab: no extra room at the top (the browser's own chrome is above the page)");

  // continue temporarily -> login with banner; banner count
  await t.js(`document.querySelector("#gate-temp").click()`);
  check(await t.until(`!!document.querySelector("#lf")`), "'use temporarily' goes on to the login screen");
  check(await t.js(visible("#temp-banner")), "the temporary-mode banner is shown");
  check(await t.js(`!document.querySelector("#temp-banner .close, #temp-banner [aria-label=close]")`), "the banner has no close button");
  check(/임시 모드/.test(await t.js(`document.querySelector("#temp-banner").textContent`)) && /7일 동안 열지 않으면/.test(await t.js(`document.querySelector("#temp-banner").textContent`)), "banner text");
  check(await t.js(`!document.querySelector("#temp-banner").classList.contains("warn") && !document.querySelector("#temp-banner .tb-count")`), "banner without a count (no device-only count in banners)");
  check(await t.js(`parseFloat(getComputedStyle(document.documentElement).getPropertyValue("--tbh")) > 0`), "page content moved below the banner");
  check(await t.js(visible("#wipe-hint")), "wipe hint on the login screen too");
  await t.js(`setLocalOnlyCount(3)`);
  const warn = await t.js(`(() => { const b = document.querySelector("#temp-banner"); return { warn: b.classList.contains("warn"), count: b.dataset.count, text: b.textContent, local: TEMP.localOnly }; })()`);
  check(!warn.warn && warn.count === undefined && !/이 기기에만/.test(warn.text) && /임시 모드/.test(warn.text) && warn.local === 3, "setLocalOnlyCount(3): counted internally (TEMP); the banner's chip follows the real state (no library open here: none), see only_here_flow.mjs", warn);
  await t.shot("banner-local-only.png");
  await t.js(`setLocalOnlyCount(0)`);
  check(await t.js(`!document.querySelector("#temp-banner").classList.contains("warn") && !document.querySelector("#temp-banner .tb-count")`), "setLocalOnlyCount(0): back to normal");
  await t.js(`document.querySelector("#tb-add").click()`);
  check(await t.until(`[...document.querySelectorAll(".sheet.open .step")].length === 3`), "the banner's 'Add to Home Screen' opens the steps");
  await t.js(`closeTop()`); await wait(400);
  const menu = await t.js(`(() => { S.lib = new Plain(); renderShell(); refresh(); openMoreSheet();
    return { addhome: !!document.querySelector("#d-addhome"), install: !!document.querySelector("#d-install"), banner: !!document.querySelector("#temp-banner"),
      barBelow: document.querySelector(".topbar").getBoundingClientRect().top >= document.querySelector("#temp-banner").getBoundingClientRect().bottom - 1 }; })()`);
  check(menu.addhome && !menu.install && menu.banner && menu.barBelow, "library screen: banner stays above the top bar, the more sheet offers 'Add to Home Screen'", menu);
  await t.shot("menu-temporary.png");
  await t.js(`closeTop()`); await wait(400);

  // first add in temporary mode is confirmed once
  await t.js(`void (window.__r1 = uploadFiles([], {}).then(() => "returned"))`);
  check(await t.until(visible("#temp-add-confirm")), "first add in temporary mode asks for confirmation");
  check(!(await t.js(`!!document.querySelector("#u-title")`)), "nothing is added before the answer");
  await t.js(`document.querySelector("#ta-no").click()`);
  check(await t.until(`window.__r1.then((x) => x === "returned")`) && !(await t.js(`!!document.querySelector("#u-title")`)), "'Cancel' adds nothing");
  await wait(400);
  await t.js(`void (window.__r2 = confirmTemporaryAdd())`);
  check(await t.until(visible("#temp-add-confirm")), "asked again while never confirmed");
  await t.shot("confirm-add.png");
  await t.js(`document.querySelector("#ta-yes").click()`);
  check(await t.js(`window.__r2`) === true, "'Add anyway' goes on");
  await wait(400);
  check(await t.js(`confirmTemporaryAdd().then((r) => r && !document.querySelector("#temp-add-confirm"))`) === true, "asked only once");

  // the choice lasts for this session only
  await t.s("Page.reload"); await t.until(`document.readyState === "complete" && !document.querySelector(".boot")`);
  check(await t.until(`!!document.querySelector("#lf")`) && !(await t.js(`!!document.querySelector("#gate")`)), "after a reload in the same session: no gate");
  check(await t.js(visible("#temp-banner")), "…but the banner is still there");
  const t2 = await tab({ ua: "iphone", context: t.browserContextId });
  await t2.go("/");
  check(await t2.until(visible("#gate")), "a new session (new tab, same storage) shows the gate again");
  await noProblems(t, "temporary mode");
  await t2.close(); await t.close();

  // ---------------------------------------------------------------- pairing link in a tab
  console.log("iPhone Safari, opened from a pairing link");
  t = await tab({ ua: "iphone" });
  await t.go("/#j=k7qm-2xpa-9rtd");
  check(await t.until(visible("#gate-code")), "the gate shows the pairing code");
  check(await t.js(`document.querySelector("#gate-code-text").textContent`) === "K7QM-2XPA-9RTD", "the code, large", await t.js(`document.querySelector("#gate-code-text").textContent`));
  check(/추가한 앱을 열고 이 코드를 넣으세요/.test(await t.js(`document.querySelector("#gate-code").textContent`)), "'open the added app and enter this code'");
  check(await t.js(`!!document.querySelector("#gate-copy")`), "copy button");
  check(await t.js(`!!document.querySelector("#gate-how") && !!document.querySelector("#gate-temp")`), "same two buttons");
  await t.shot("gate-pairing.png");
  await noProblems(t, "pairing gate");
  await t.close();

  // ---------------------------------------------------------------- macOS Safari, English
  console.log("macOS Safari, English");
  t = await tab({ ua: "mac" });
  await t.go("/");
  await t.js(`localStorage.setItem("lang", "en"); location.reload()`);
  await wait(300);
  await t.until(`document.readyState === "complete" && !!document.querySelector("#gate")`);
  check(await t.js(`document.querySelector("#gate h2").textContent`) === "Add this to your Dock first", "macOS gate asks for the Dock (English)", await t.js(`document.querySelector("#gate h2").textContent`));
  await t.js(`document.querySelector("#gate-how").click()`);
  check(/Add to Dock/.test(await t.js(`document.querySelector("#gate-steps").textContent`)), "macOS steps: File → Add to Dock… → Add");
  check(await t.js(`document.querySelector('link[rel="manifest"]').getAttribute("href")`) === "/manifest-en.webmanifest", "English manifest");
  await t.shot("gate-mac-en.png");
  await noProblems(t, "macOS gate");
  await t.close();

  // ---------------------------------------------------------------- installed (standalone): none of it
  console.log("iPhone, opened from the Home Screen (standalone)");
  for (const url of ["/", "/#j=K7QM-2XPA-9RTD"]) {
    t = await tab({ ua: "iphone", standalone: true });
    await t.go(url);
    check(await t.until(`!!document.querySelector("#lf")`), `${url}: straight to the first screen`);
    const seen = await t.js(`["#gate", "#gate-code", "#temp-banner", "#wipe-hint"].filter((s) => document.querySelector(s))`);
    check(Array.isArray(seen) && seen.length === 0, `${url}: no gate, code, banner or wipe hint`, seen);
    check(await t.js(`ENV.standalone && !ENV.temporary`), `${url}: not temporary`);
    check(await t.js(`confirmTemporaryAdd().then((r) => r && !document.querySelector("#temp-add-confirm"))`) === true, `${url}: adding is not interrupted`);
    await noProblems(t, "standalone");
    await t.close();
  }

  // ---------------------------------------------------------------- the top edge of an installed app
  // Since iOS 27 the system blurs the top of an
  // installed app's screen. The buttons at the top stand below it.
  console.log("iPhone, opened from the Home Screen: the top edge");
  t = await tab({ ua: "iphone", standalone: true });
  await t.go("/");
  check(await t.until(`!!document.querySelector("#lf")`), "first screen");
  const edge = await t.js(`(() => {
    S.lib = new Plain(); renderShell(); refresh();
    const px = (v) => parseFloat(v) || 0;
    const room = px(getComputedStyle(document.documentElement).getPropertyValue("--ios-top-blur"));
    return { cls: document.documentElement.classList.contains("ios-app"), room,
      bar: px(getComputedStyle(document.querySelector(".topbar")).paddingTop),
      button: document.querySelector("#b-drawer").getBoundingClientRect().top,
      gradient: getComputedStyle(document.body, "::before").backgroundImage.includes("linear-gradient"),
      bodyBg: getComputedStyle(document.body).backgroundColor };
  })()`);
  // headless: the safe area is 0, so what is left is the room itself over the toolbar's own 12px
  check(!!edge && edge.cls && edge.room > 0, "installed iPhone app: .ios-app, with room for the system blur", edge);
  check(!!edge && edge.bar === 12 + edge.room && edge.button >= 12 + edge.room, "the toolbar's buttons stand below that room", edge);
  check(!!edge && edge.gradient && edge.bodyBg === "rgba(0, 0, 0, 0)", "the window gradient paints (body is transparent; body::before carries the gradient)", edge);
  await t.js(`openDrawer()`);
  check(await t.until(`!!document.querySelector("#drawer.open")`, 3000) && await t.js(`getComputedStyle(document.documentElement).overflow`) === "hidden", "the drawer locks the page, as on Android");
  const head = await t.js(`document.querySelector(".drawer-head h2").getBoundingClientRect().top`);
  check(head >= 16 + edge.room, "the drawer's title stands below the room too", head);
  await t.js(`closeAll()`);
  check(await t.until(`!document.querySelector("#drawer") && getComputedStyle(document.documentElement).overflow !== "hidden"`, 3000), "closing the drawer unlocks the page");
  await noProblems(t, "installed iPhone top edge");
  await t.close();

  // ---------------------------------------------------------------- desktop Chrome tab: none of it; update + share target
  console.log("desktop Chrome/Edge tab");
  t = await tab({});
  await t.go("/");
  check(await t.until(`!!document.querySelector("#lf")`), "first screen");
  check(await t.js(`!document.querySelector("#gate, #temp-banner, #wipe-hint") && ENV.chromium && !ENV.temporary`), "no Safari UX in Chrome");
  check(await t.until(`!!navigator.serviceWorker.controller`, 15000), "service worker installed and in control");
  // the menu (an empty library stands in for the data layer, which needs a server or peers)
  const menu2 = await t.js(`(() => { S.lib = new Plain(); renderShell(); refresh(); openMoreSheet();
    return { install: !!document.querySelector("#d-install"), addhome: !!document.querySelector("#d-addhome"), build: document.querySelector("#d-build").textContent,
    native: !!document.querySelector("#d-native-hint"), feedback: (() => { const a = document.querySelector("#more-sheet #feedback"); return a ? { href: a.getAttribute("href"), target: a.getAttribute("target"), text: a.innerText, last: !a.closest(".list").nextElementSibling } : null; })(), legal: [...document.querySelectorAll("#more-sheet #d-build .legal-link")].map((a) => [a.getAttribute("href"), a.getAttribute("target"), a.textContent]) }; })()`);
  check(menu2.install && !menu2.addhome && menu2.build.includes(V1), "more sheet: soft 'install as an app' hint and the build fingerprint", menu2);
  check(menu2.build.startsWith("Gleanash Go " + V1) && !menu2.native, "more sheet about area: 'Gleanash Go' + build, and no phone app line", menu2);
  check(menu2.feedback && menu2.feedback.href === "https://discord.gg/ys4zSmkFGK" && menu2.feedback.target === "_blank" && /디스코드에서 전달하기/.test(menu2.feedback.text) && menu2.feedback.last, "more sheet ends with the Discord feedback link (new tab)", menu2);
  check(JSON.stringify(menu2.legal) === JSON.stringify([["https://gleanash.ninthcellstudio.com/ko/privacy/", "_blank", "개인정보처리방침"], ["https://gleanash.ninthcellstudio.com/ko/terms/", "_blank", "이용약관"], ["#", null, "오픈소스 라이선스"]]), "the build line links the privacy policy, the terms of use (Korean pages, new tab) and the open-source licences", menu2.legal);
  await t.shot("menu-about.png");
  await t.go("/");

  // Android share target: a multipart POST navigation to /share (what Android
  // sends); the worker parks the files and opens the app with ?share=<stamp>.
  await t.js(`(() => {
    const f = document.createElement("form"); f.method = "POST"; f.action = "/share"; f.enctype = "multipart/form-data";
    const add = (name, value) => { const i = document.createElement("input"); i.name = name; i.value = value; f.append(i); };
    add("title", "t"); add("text", "look https://example.com/a.jpg");
    const file = document.createElement("input"); file.type = "file"; file.name = "files";
    const dt = new DataTransfer(); dt.items.add(new File([new Uint8Array([137, 80, 78, 71])], "a.png", { type: "image/png" })); file.files = dt.files;
    f.append(file); document.body.append(f); f.submit(); return true; })()`);
  await wait(300);
  check(await t.until(`/^\\?share=\\d+$/.test(location.search) && document.readyState === "complete"`), "share target: the app opens with ?share=", await t.js("location.href"));
  const shared = await t.js(`(async () => {
    const c = await caches.open("gleanash-share"); const keys = (await c.keys()).map((k) => new URL(k.url).pathname);
    const meta = await (await c.match(keys.find((k) => k.endsWith("/meta")) || "/none"))?.json();
    for (const k of await c.keys()) await c.delete(k);
    return { keys, meta }; })()`);
  check(shared && shared.keys.length === 2 && shared.meta && shared.meta.files === 1 && /example\.com/.test(shared.meta.text), "share target: file and text parked by the service worker", shared);
  await t.go("/");

  // manual update: a new build is downloaded and waits for "Update"
  root = NEXT;
  await t.js(`navigator.serviceWorker.getRegistration().then((r) => r.update())`);
  check(await t.until(visible("#update-bar"), 15000), "a new build shows 'new version available'");
  check(await t.until(`document.querySelector("#update-bar").textContent.includes(${JSON.stringify(V2)})`, 3000), "…with the new build's fingerprint");
  check(await t.js(`document.querySelector('meta[name="gleanash-version"]').content`) === V1, "still running the old build");
  await t.shot("update-bar.png");
  await t.s("Page.reload"); await t.until(`document.readyState === "complete" && !!document.querySelector("#lf")`);
  check(await t.js(`document.querySelector('meta[name="gleanash-version"]').content`) === V1, "a reload does not switch builds", await t.js(`document.querySelector('meta[name="gleanash-version"]').content`));
  check(await t.until(visible("#update-bar")), "the offer is still there after the reload");
  await t.js(`document.querySelector("#update-go").click()`);
  await wait(500);
  check(await t.until(`document.readyState === "complete" && document.querySelector('meta[name="gleanash-version"]')?.content === ${JSON.stringify(V2)}`, 15000), "'Update' switches to the new build");
  check(await t.until(`!!document.querySelector("#lf") && !document.querySelector("#update-bar")`), "new build running, no offer left");
  check(await t.js(`caches.keys().then((k) => k.filter((x) => x.startsWith("gleanash-shell-")).join())`) === "gleanash-shell-" + V2, "old app shell cache removed");
  check(V1 !== V2 && fs.readdirSync(path.join(NEXT, "assets")).join() !== fs.readdirSync(path.join(DIST, "assets")).join(), "different builds get different asset names");
  await noProblems(t, "desktop");
  await t.close();
} catch (e) {
  console.log("  FAIL exception: " + (e.stack || e));
  fails++;
} finally {
  ws.close();
  br.kill();
  web.close();
  await wait(800);
  for (const d of [tmp, profile]) { try { fs.rmSync(d, { recursive: true, force: true }); } catch (_) { /* browser still closing */ } }
}
console.log(fails ? `${fails} FAILED` : "all checks passed");
process.exit(fails ? 1 : 0);
