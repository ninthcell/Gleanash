// The embedded players of link items in the real desktop app, against the real
// sites: NEEDS THE NETWORK, so it is no sweep suite; run it by hand after a change to the player or when a site
// changes. Test mode, temporary profile and library; a muted window, unfocused in the bottom-right corner, driven
// through CDP only (mouse events into the webview, nothing to the desktop). No browser is ever opened: a test run
// only records what would go to it.
//
//   node desktop-tauri/tools/e2e-embed.mjs [shot dir]      (GL_EXE: another gleanash-desktop.exe; ONLY=vimeo,x-video: those alone)
//
// Each of YouTube, Bilibili, Vimeo and an X video post: the link imported, ▶ pressed, and the <video> inside the player's
// frame moving on. Then the video of an X post with photos (X opens x.com for it: the address must be recorded, not
// opened), and what a player's frame can reach of the app. WebView2 puts Tauri's scripts into every frame, so the
// objects are there: a command through them must be refused on both of Tauri's paths, and `POST gl.localhost/ipc` too.
import fs from "node:fs"; import os from "node:os"; import path from "node:path";
import { spawn, execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { connect } from "./cdp.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const exe = process.env.GL_EXE || path.join(HERE, "..", "..", "target", "release", "gleanash-desktop.exe");
const SHOTS = path.resolve(process.argv[2] || path.join(HERE, "..", "..", "target", "e2e-embed"));
fs.mkdirSync(SHOTS, { recursive: true });
const TMP = fs.mkdtempSync(path.join(os.tmpdir(), "gl-embed-"));
const PROFILE = path.join(TMP, "app"), LIB = path.join(TMP, "lib");
const PORT = 9760 + (process.pid % 90), J = JSON.stringify, sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const SITES = [
  { name: "youtube", url: "https://www.youtube.com/watch?v=M7lc1UVf-VE" },
  { name: "bilibili", url: "https://www.bilibili.com/video/BV1uv411q7Mv" },
  // (a DRM-protected Vimeo video, such as Vimeo's own https://vimeo.com/76979871, does not play here: WebView2 has
  // no decryption module, the player says "NoSupportedCDM")
  { name: "vimeo", url: "https://vimeo.com/22439234" },
  { name: "x-video", url: "https://x.com/SpaceX/status/1649172873494556679" },
  { name: "x-mixed", url: "https://x.com/SpaceX/status/1960535661984817592", mixed: true },
];
// ONLY=vimeo,youtube: those sites alone.
const ONLY = process.env.ONLY ? process.env.ONLY.split(",") : null;
let fails = 0;
const check = (ok, what, got) => { console.log(`${ok ? "ok  " : "FAIL"} ${what}  ${got === undefined ? "" : J(got).slice(0, 900)}`); if (!ok) fails++; return ok; };
fs.mkdirSync(PROFILE, { recursive: true });
fs.writeFileSync(path.join(PROFILE, "desktop-beta.json"), J({ tray_hint_shown: true }));

/** The browser's own DevTools connection: the players' frames are other processes, each its own target. */
async function browserTargets(port) {
  const v = await (await fetch(`http://127.0.0.1:${port}/json/version`)).json();
  const ws = new WebSocket(v.webSocketDebuggerUrl);
  await new Promise((r, j) => { ws.onopen = r; ws.onerror = j; });
  let id = 0;
  const pending = new Map();
  ws.onmessage = (m) => { const d = JSON.parse(m.data); if (d.id && pending.has(d.id)) { pending.get(d.id)(d); pending.delete(d.id); } };
  const send = (method, params = {}, sessionId) => new Promise((res) => {
    const i = ++id;
    const timer = setTimeout(() => { pending.delete(i); res({ error: { message: "timeout " + method } }); }, 30000);
    pending.set(i, (d) => { clearTimeout(timer); res(d); });
    ws.send(J({ id: i, method, params, sessionId }));
  });
  const sessions = new Map();
  /** The frame of `host` (attached once). */
  const frame = async (host) => {
    const t = ((await send("Target.getTargets")).result.targetInfos || []).find((x) => x.type === "iframe" && x.url.startsWith(`https://${host}/`));
    if (!t) return null;
    if (!sessions.has(t.targetId)) sessions.set(t.targetId, (await send("Target.attachToTarget", { targetId: t.targetId, flatten: true })).result.sessionId);
    const sid = sessions.get(t.targetId);
    return {
      url: t.url,
      send: (m, p) => send(m, p, sid),
      js: async (expression) => { const r = await send("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true }, sid); return r.result && r.result.result ? r.result.result.value : { error: J(r.error || r.result).slice(0, 300) }; },
    };
  };
  return { frame, close: () => ws.close() };
}

const screen = () => { try { const [r, b] = execFileSync("powershell", ["-NoProfile", "-Command", 'Add-Type -AssemblyName System.Windows.Forms; $a=[System.Windows.Forms.Screen]::PrimaryScreen.WorkingArea; "$($a.Right),$($a.Bottom)"'], { encoding: "utf8" }).trim().split(",").map(Number); return `${r - 1000},${b - 660},980,640`; } catch { return "40,40,980,640"; } };
// Muted; and a window Windows thinks is covered never requests its media (e2e-mvhevc.mjs).
const BROWSER_ARGS = `--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,CalculateNativeWinOcclusion --disable-backgrounding-occluded-windows --disable-renderer-backgrounding --mute-audio --remote-debugging-port=${PORT}`;
const marks = [];
const p = spawn(exe, ["--library", LIB, "--cdp", String(PORT), "--pos", screen(), "--no-sync"], { env: { ...process.env, GLEANASH_APPDATA: PROFILE, GLEANASH_TEST_CONTROL: "1", WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: BROWSER_ARGS }, stdio: ["ignore", "pipe", "ignore"] });
let out = "";
p.stdout.on("data", (d) => { out += d; let i; while ((i = out.indexOf("\n")) >= 0) { const l = out.slice(0, i).trim(); out = out.slice(i + 1); if (l.startsWith("@")) { try { marks.push(JSON.parse(l.slice(1))); } catch (_) { /* not a mark */ } } } });
const marked = (name) => marks.filter((m) => m.mark === name).map((m) => m.x);

let c = null, b = null;
try {
  for (let i = 0; ; i++) {
    if (i > 100) throw new Error("the app did not show its page");
    c = await connect(PORT, { timeout: 60000 });
    try { if (await c.evaluate(`(async () => { const t = performance.now(); while (!(typeof DS !== "undefined" && window.HMUI && document.querySelector("#w-create")) && performance.now() - t < 20000) await new Promise(r => setTimeout(r, 25)); return !!document.querySelector("#w-create"); })()`)) break; } catch (e) { if (i > 10) throw e; }
    c.close(); await sleep(300);
  }
  console.log("# " + await c.evaluate("navigator.userAgent"));
  await c.evaluate(`(async () => {
    const q = (s) => document.querySelector(s), until = async (s) => { const t = performance.now(); while (!q(s)) { if (performance.now() - t > 20000) throw new Error("no " + s); await new Promise((r) => setTimeout(r, 50)); } return q(s); };
    const type = (s, v) => { const e = q(s); e.value = v; e.dispatchEvent(new Event("input", { bubbles: true })); };
    (await until("#w-create")).click(); await until("#lf");
    HMUI.DK.pick = ${J(LIB)}; q("#dir").textContent = ${J(LIB)}; type("#lib-name", "embeds"); type("#pw", "embed-e2e-password"); type("#pw2", "embed-e2e-password"); q("#lf").requestSubmit();
    await until("#d-toolbar");
    window.__csp = []; addEventListener("securitypolicyviolation", (e) => __csp.push(e.violatedDirective + " " + e.blockedURI));
    return true; })()`);
  b = await browserTargets(PORT);

  /** A real click (a user gesture) at (x, y) of the app's page, which routes it into a frame under that point. */
  const click = async (x, y) => {
    await c.send("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
    await sleep(150);
    for (const type of ["mousePressed", "mouseReleased"]) await c.send("Input.dispatchMouseEvent", { type, x, y, button: "left", buttons: 1, clickCount: 1 });
  };
  const rect = (sel) => c.evaluate(`(() => { const e = document.querySelector(${J(sel)}); if (!e) return null; const r = e.getBoundingClientRect(); return { x: r.x, y: r.y, w: r.width, h: r.height }; })()`);
  const shot = async (name) => { const r = await c.send("Page.captureScreenshot", { format: "png" }); fs.writeFileSync(path.join(SHOTS, name + ".png"), Buffer.from(r.data, "base64")); };
  const VIDEOS = `[...document.querySelectorAll("video")].map((v) => ({ t: +v.currentTime.toFixed(2), paused: v.paused, w: v.videoWidth, h: v.videoHeight })).filter((v) => v.w || v.t)`;
  /** Where to click in the frame to start its video: the player of an X post, else the video, else the middle. */
  const PLAY_AT = `(() => { const e = ['[data-testid="videoPlayer"], [data-testid="videoComponent"]', '.ytp-large-play-button', '.bpx-player-ctrl-play', '[aria-label*="Play" i], [aria-label*="재생"]', "video"].map((q) => document.querySelector(q)).find((x) => x && x.getBoundingClientRect().width > 0) || document.documentElement;
    const r = e.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2, on: e.tagName + (e.dataset.testid ? " " + e.dataset.testid : "") }; })()`;
  const slide = `.viewer .slide:nth-child(2)`;
  let videoItem = null;

  for (const s of SITES.filter((x) => !ONLY || ONLY.includes(x.name))) {
    console.log(`\n# ${s.name}: ${s.url}`);
    const r = await c.evaluate(`DS.importUrl(${J(s.url)}).then(() => "ok", (e) => String(e.message || e))`);
    // (the stored address may be the one a redirect ended at: the content is what embedLink names)
    const find = (ms, links) => c.evaluate(`(async () => { const want = embedLink(${J(s.url)}).canonical, t = performance.now(); for (;;) { const it = (HMUI.S.list || []).find((i) => (embedLink(i.url) || {}).canonical === want && (!${links} || i.ext === "url")); if (it && (it.has_thumb || performance.now() - t > ${ms})) return { id: it.id, ext: it.ext, name: it.name, url: it.url, has_thumb: it.has_thumb }; if (performance.now() - t > ${ms}) return null; await new Promise((r) => setTimeout(r, 300)); } })()`);
    let found = await find(45000, false);
    console.log(`     imported: ${J(found || r)}`);
    if (s.mixed && found && found.ext !== "url" && videoItem) {
      // A post with photos comes in as a picture (its og:image is a photo). A link item at that address: the video
      // post's link item, its address changed (§3.4: it stays a link item).
      console.log("     (a post with photos is imported as a picture; the video post's link item gets its address instead)");
      await c.evaluate(`DS.edit([${J(videoItem)}], { url: ${J(s.url)} })`);
      found = await find(8000, true);
    }
    if (!check(found && found.ext === "url", "a link item", found || await c.evaluate(`(HMUI.S.list || []).map((i) => [i.ext, i.url])`))) continue;
    if (s.name === "x-video") videoItem = found.id;
    await c.evaluate(`HMUI.openViewer(${J(found.id)})`);
    await sleep(1500);
    const before = await c.evaluate(`({ frames: document.querySelectorAll("iframe").length, play: !!document.querySelector("${slide} .lk-play") })`);
    check(before.play && before.frames === 0, "▶ and no iframe", before);
    const btn = await rect(`${slide} .lk-play`);
    await click(btn.x + btn.w / 2, btn.y + btn.h / 2);
    const src = await c.evaluate(`(document.querySelector("${slide} iframe") || {}).src || ""`);
    check(!!src, "the iframe", src);
    const host = new URL(src).host;
    await sleep(8000);
    let f = await b.frame(host);
    if (!check(!!f, "the frame loaded (on_navigation does not stop it)", host)) { await shot(s.name); continue; }
    const box = await rect(`${slide} iframe`);
    console.log(`     iframe ${Math.round(box.w)}x${Math.round(box.h)}; referrer in it: ${J(await f.js("document.referrer"))}`);
    const marksBefore = marked("open_url").length;
    // The player's own errors and its video's, shown when it does not play.
    await f.js(`(() => { window.__glErrs = []; const add = (x) => __glErrs.length < 20 && __glErrs.push(String(x).slice(0, 300));
      addEventListener("error", (e) => add("error: " + (e.message || (e.target && e.target.tagName))), true);
      addEventListener("unhandledrejection", (e) => add("rejection: " + (e.reason && (e.reason.stack || e.reason))));
      const ce = console.error; console.error = (...a) => { add("console: " + a.map(String).join(" ")); ce.apply(console, a); };
      for (const v of document.querySelectorAll("video")) v.addEventListener("error", () => add("video: " + (v.error && v.error.code + " " + v.error.message)));
      return true; })()`);
    let v = await f.js(VIDEOS);
    if (!(v.length && !v[0].paused)) {
      const at = await f.js(PLAY_AT);
      // (an X post taller than the window: bring its video into view first)
      await c.evaluate(`(() => { const m = document.querySelector("${slide} .lk-media.post"); if (m) m.scrollTop = Math.max(0, ${at.y} - m.clientHeight / 2); return true; })()`);
      await sleep(300);
      const now = await rect(`${slide} iframe`);
      console.log(`     click in the player on ${at.on}`);
      await click(now.x + at.x, now.y + at.y);
      await sleep(5000);
      if (!s.mixed && marked("open_url").length > marksBefore) console.log(`     the click asked for a new window: ${J(marked("open_url").slice(marksBefore))}`);
    }
    if (s.mixed) {
      await sleep(3000);
      const opened = marked("open_url").slice(marksBefore);
      check(opened.length >= 1 && /^https:\/\/(x|twitter)\.com\//.test(opened[0].url), "the video of a mixed post asks for a new window: recorded for the browser", opened);
      await shot(s.name);
    } else {
      f = (await b.frame(host)) || f;
      const a = (await f.js(VIDEOS))[0];
      await sleep(6000);
      const z = (await f.js(VIDEOS))[0];
      await shot(s.name);
      const why = async () => ({ text: await f.js(`document.body.innerText.slice(0, 200)`), errors: await f.js(`window.__glErrs`) });
      check(a && z && z.t > a.t + 2, "plays", { first: a, later: z, ...(a && z && z.t > a.t + 2 ? {} : await why()) });
      if (z) console.log(`     RESULT ${s.name}: ${z.w}x${z.h}, at ${z.t} s (was ${a && a.t} s 6 s before)`);
    }
    if (s.name === "x-video" || s.mixed) {
      const h = await c.evaluate(`document.querySelector("${slide} iframe").style.height`);
      check(/px$/.test(h), "the post set its own height", { style: h, box: await rect(`${slide} iframe`) });
    }
    check((await f.js(`Object.isFrozen(Object.prototype)`)) === false, "the player's Object.prototype is not frozen");
    // What this site's frame can reach of the app. Its CSP is its own to write, so it is bypassed here.
    await f.send("Page.enable");
    await f.send("Page.setBypassCSP", { enabled: true });
    // Tauri's own invoke, on its protocol and then (fetch broken, as a frame may do) on its postMessage path.
    const invoked = await f.js(`(async () => {
      if (!window.__TAURI_INTERNALS__ || !__TAURI_INTERNALS__.invoke) return { none: true };
      const attempt = (how) => Promise.race([__TAURI_INTERNALS__.invoke("gl_json", { req: { v: 1, id: "f", cmd: "address", url: "https://frame.invalid/${s.name}/" + how } }).then(() => "ANSWERED", (e) => "refused: " + String(e).slice(0, 80)), new Promise((r) => setTimeout(() => r("no answer"), 3000))]);
      const protocol = await attempt("protocol");
      const real = window.fetch; window.fetch = () => Promise.reject(new Error("broken"));
      const message = await attempt("message");
      window.fetch = real;
      return { protocol, message }; })()`);
    check(invoked.none || (invoked.protocol !== "ANSWERED" && invoked.message !== "ANSWERED"), "a Tauri command from the frame is not answered", invoked);
    const refusedBefore = marked("ipc_refused").length;
    const sent = await f.js(`fetch("http://gl.localhost/ipc", { method: "POST", mode: "no-cors", headers: { "Content-Type": "text/plain" }, body: JSON.stringify({ v: 1, id: "x", cmd: "address", url: "https://frame.invalid/${s.name}" }) }).then(() => "sent", (e) => "failed: " + e.message)`);
    await sleep(1500);
    const refused = marked("ipc_refused").slice(refusedBefore);
    const added = await c.evaluate(`DS.reload ? DS.reload().then(() => (HMUI.S.list || []).filter((i) => i.url.includes("frame.invalid")).length) : (HMUI.S.list || []).filter((i) => i.url.includes("frame.invalid")).length`);
    check(added === 0, "no command sent from the frame did anything", { fetch: sent, reachedAndRefused: refused, added });
    if (s.name === "youtube") {
      // A window asked for by script alone (no click for 5 s): does WebView2 pass it on?
      await sleep(5000);
      const n = marked("open_url").length;
      const w = await f.js(`String(window.open("https://example.com/no-gesture", "_blank"))`);
      await sleep(1500);
      console.log(`     window.open without a gesture: returned ${w}, recorded ${J(marked("open_url").slice(n))}`);
    }
    await c.evaluate(`document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }))`);
    await sleep(800);
    check(await c.evaluate(`!document.querySelector("iframe")`) && !(await b.frame(host)), "closing the viewer removes the frame");
  }
  const own = await c.evaluate(`fetch("http://gl.localhost/ipc", { method: "POST", headers: { "Content-Type": "text/plain" }, body: JSON.stringify({ v: 1, id: "own", cmd: "status" }) }).then(async (r) => ({ status: r.status, ok: (await r.json()).ok }), (e) => ({ error: e.message }))`);
  check(own.status === 200 && own.ok, "the app's own page still reaches POST /ipc", own);
  check(await c.evaluate(`Object.isFrozen(Object.prototype)`), "the app's own Object.prototype is frozen");
  check((await c.evaluate(`JSON.stringify(__csp)`)) === "[]", "no policy violation in the app's page", await c.evaluate(`__csp`));
} catch (e) {
  console.error(e);
  fails++;
} finally {
  if (b) b.close();
  if (c) c.close();
  try { execFileSync("taskkill", ["/T", "/F", "/PID", String(p.pid)], { stdio: "ignore" }); } catch (_) { /* gone */ }
  for (let i = 0; i < 40; i++) { try { fs.rmSync(TMP, { recursive: true, force: true }); break; } catch (_) { await sleep(500); } }
}
console.log(fails ? `\n${fails} FAILED` : "\nall passed");
process.exit(fails ? 1 : 0);
