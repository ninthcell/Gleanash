// The embedded players in the viewer. Gleanash Go with real
// records in headless Edge. No network: every request that is not to this machine goes to a local proxy, which
// writes down the host and refuses it, so "nothing is asked of a site before ▶" is checked, not assumed.
// Also the `frame-src` of both content security policies (the generated `_headers`, the desktop's tauri.conf.json).
//
//   node web/tests/embed_viewer.mjs [browser.exe] [--port N] [--dist <built web dir>] [--shots <dir>]
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const arg = (k, d) => { const i = argv.indexOf("--" + k); return i >= 0 ? argv[i + 1] : d; };
const SHOTS = arg("shots", "");
let fails = 0;
const check = (ok, what, got) => {
  console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 600)));
  if (!ok) fails++;
  return ok;
};
const J = JSON.stringify;

// `'self'` is the app's own isolated PDF frame page (web/pdf-frame.html); the four players are the rest.
const FRAMES = "'self' https://www.youtube-nocookie.com https://player.bilibili.com https://player.vimeo.com https://platform.twitter.com";
const SANDBOX = "allow-scripts allow-same-origin allow-presentation allow-popups allow-popups-to-escape-sandbox";
const ALLOW = "autoplay; encrypted-media; picture-in-picture; fullscreen";
const X_ORIGIN = "https://platform.twitter.com";
/** The sites whose requests count (the browser's own background requests do not). */
const SITES = /youtube|youtu\.be|ytimg|googlevideo|bilibili|hdslb|vimeo|twitter|twimg|(^|\.)x\.com/;
const LINKS = {
  yt: "https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=42",
  shorts: "https://www.youtube.com/shorts/aaaaaaaaaaa",
  bl: "https://www.bilibili.com/video/BV1uv411q7Mv?p=2",
  vm: "https://vimeo.com/76979871#t=1m",
  x: "https://x.com/SpaceX/status/1649172873494556679",
  plain: "https://blog.example.com/post/42",
};
/** An X post without a preview yet. */
const X_BARE = "https://x.com/SpaceX/status/20";
const EMBEDS = {
  yt: "https://www.youtube-nocookie.com/embed/dQw4w9WgXcQ?start=42&playsinline=1&rel=0",
  shorts: "https://www.youtube-nocookie.com/embed/aaaaaaaaaaa?playsinline=1&rel=0",
  bl: "https://player.bilibili.com/player.html?bvid=BV1uv411q7Mv&p=2&t=0&high_quality=1&autoplay=0",
  vm: "https://player.vimeo.com/video/76979871?dnt=1#t=60s",
  x: "https://platform.twitter.com/embed/Tweet.html?id=1649172873494556679&dnt=true&theme=dark&lang=ko",
  addr: "https://www.youtube-nocookie.com/embed/bbbbbbbbbbb?playsinline=1&rel=0",
};

// ------------------------------------------------------------------ the two policies
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-embed-"));
let OUT = arg("dist", "");
if (!OUT) {
  OUT = path.join(tmp, "dist");
  const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${OUT}`], { encoding: "utf8" });
  if (r.status !== 0) { console.error(r.stderr || r.stdout); process.exit(1); }
}
console.log("the content security policies");
const headers = fs.readFileSync(path.join(OUT, "_headers"), "utf8");
const csp = (headers.match(/Content-Security-Policy: (.*)/) || [])[1] || "";
const frameSrc = csp.split(";").map((s) => s.trim()).filter((s) => s.startsWith("frame-src"));
check(J(frameSrc) === J(["frame-src " + FRAMES]), "_headers: frame-src is this site and the four players", frameSrc);
check(/Referrer-Policy: no-referrer/.test(headers), "_headers: the page still sends no referrer");
const tauri = JSON.parse(fs.readFileSync(path.join(ROOT, "desktop-tauri", "tauri.conf.json"), "utf8")).app.security;
check(tauri.csp["frame-src"] === FRAMES, "tauri.conf.json: frame-src is this site and the four players", tauri.csp["frame-src"]);
// WebView2 would run Tauri's freeze in the players' frames too and break them; app.rs freezes the top frame itself.
check(tauri.freezePrototype === false && /\.initialization_script\(FREEZE_PROTOTYPE\)/.test(fs.readFileSync(path.join(ROOT, "desktop-tauri", "src", "app.rs"), "utf8")), "the desktop freezes Object.prototype in its own page only", tauri.freezePrototype);

// ------------------------------------------------------------------ the proxy that is the whole outside world
const asked = [];
const proxy = http.createServer((req, res) => { asked.push(new URL(req.url, "http://x").host); res.statusCode = 502; res.end(); });
proxy.on("connect", (req, socket) => { asked.push(req.url.replace(/:\d+$/, "")); socket.on("error", () => {}); socket.end("HTTP/1.1 502 Bad Gateway\r\n\r\n"); });
await new Promise((r) => proxy.listen(0, "127.0.0.1", r));
const siteRequests = () => [...new Set(asked.filter((h) => SITES.test(h)))];

const srv = await serveDist(OUT, +arg("port", 0) || 0);
let br = null;

const shot = async (t, name) => {
  if (!SHOTS) return;
  await wait(500);
  const r = await t.s("Page.captureScreenshot", { format: "png" });
  fs.mkdirSync(SHOTS, { recursive: true });
  fs.writeFileSync(path.join(SHOTS, name + ".png"), Buffer.from(r.result.data, "base64"));
  console.log("  " + name + ".png");
};

async function phone() {
  console.log("Gleanash Go (phone)");
  const t = await br.tab();
  await t.s("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
  await t.s("Page.bringToFront");
  await t.go("/");
  await t.js(`localStorage.setItem("lang", "ko"); localStorage.setItem("theme", "dark")`);
  await t.go("/");
  await t.js(`createLibrary("embeds", "embeds password 1")`);
  check(await t.until(`!!L.store && !!S.lib`, 40000), "library created");
  await t.js(`enterLibrary()`);
  check(await t.until(`!!document.querySelector("#b-more")`, 20000), "the phone shell is up");
  await t.js(`(async () => {
    const draw = (hue) => { const c = document.createElement("canvas"); c.width = 480; c.height = 270;
      const x = c.getContext("2d"); x.fillStyle = "hsl(" + hue + ",50%,45%)"; x.fillRect(0, 0, 480, 270);
      return new Promise((res) => c.toBlob(res, "image/png")); };
    let hue = 0;
    for (const [name, url] of Object.entries(${J(LINKS)})) {
      const id = HCrypto.newId(), fk = HCrypto.newFileKey();
      await L.store.blobs.put(id, "thumb", await HCrypto.sealFile(fk, id, "thumb", new Uint8Array(await (await draw(hue += 60)).arrayBuffer())));
      await writeOps(() => HCore.call("merge.set_link", { h: libH(), clock: L.clock, now: Date.now(), keys: openKeys(), id, fk, url, title: name, preview: { width: 480, height: 270, palette: [] } }), undefined, [id]);
    }
    await DS.addAddress("https://youtu.be/bbbbbbbbbbb", { name: "addr" });
    await DS.addAddress(${J(X_BARE)}, { name: "xbare" });
    await DS.addFile(new File([await draw(20)], "pic.png", { type: "image/png" }), {});
    await DS.reload();
    await DS.edit([S.lib.items.find((x) => x.name === "pic").id], { url: ${J(LINKS.yt)} });
    await DS.reload();
    refresh();
  })()`);
  check(await t.until(`S.list.length === 9`, 20000), "the nine items", await t.js(`S.list.map((x) => x.name)`));
  const ids = await t.js(`Object.fromEntries(S.list.map((x) => [x.name, x.id]))`);

  const slide = `document.querySelector("#v-track > :nth-child(2)")`;
  const frames = () => t.js(`document.querySelectorAll("iframe").length`);
  const state = () => t.js(`(() => { const s = ${slide}; return { play: !!s.querySelector(".lk-play"), offline: (s.querySelector(".lk-offline") || {}).textContent || "", frames: document.querySelectorAll("iframe").length }; })()`);
  const open = async (name) => {
    await t.js(`openViewer(S.list.findIndex((x) => x.id === ${J(ids[name])}))`);
    await t.until(`!!${slide} && !!${slide}.firstElementChild`, 4000);
  };
  const close = async () => { await t.js(`closeAll()`); await t.until(`!document.querySelector(".viewer") && !document.querySelector("#info-sheet")`, 4000); await wait(150); };
  const press = () => t.js(`(() => { ${slide}.querySelector(".lk-play").click(); return true; })()`);
  const frameOf = () => t.js(`(() => { const f = ${slide}.querySelector("iframe"); if (!f) return null; const r = f.getBoundingClientRect();
    return { src: f.getAttribute("src"), referrerpolicy: f.getAttribute("referrerpolicy"), sandbox: f.getAttribute("sandbox"), allow: f.getAttribute("allow"), fullscreen: f.hasAttribute("allowfullscreen"), w: r.width, h: r.height, all: document.querySelectorAll("iframe").length }; })()`);

  console.log("before ▶");
  for (const name of ["yt", "shorts", "bl", "vm", "x", "addr"]) {
    await open(name);
    await wait(250);
    const s = await state();
    check(s.play && s.frames === 0 && !s.offline, `${name}: ▶, no iframe`, s);
    if (name === "yt" || name === "addr") await shot(t, `viewer-${name}`);
    await close();
  }
  for (const name of ["plain", "pic"]) {
    await open(name);
    const s = await state();
    check(!s.play && s.frames === 0, `${name}: no ▶`, s);
    await close();
  }
  console.log("an X post has no \u25b6");
  const signs = await t.js(`Object.fromEntries(S.list.map((x) => [x.name, !!document.querySelector('.card[data-id="' + x.id + '"] .c-play')]))`);
  check(signs.yt && signs.vm && signs.addr && !signs.x && !signs.xbare, "the cards: \u25b6 on the others, none on X posts", signs);
  for (const name of ["x", "xbare"]) {
    await open(name);
    const b = await t.js(`(() => { const b = ${slide}.querySelector(".lk-play"); return { over: b.classList.contains("over"), svg: b.innerHTML.includes("M8.5 5.5v13"), text: b.textContent, label: b.getAttribute("aria-label") }; })()`);
    check(!b.svg && (name === "x" ? b.over && b.text === "" && b.label === "보기" : !b.over && b.text === "보기"), `${name}: ${name === "x" ? "only the preview" : "a button with words"}`, b);
    await shot(t, `viewer-${name}`);
    await close();
  }
  await wait(1000);
  check(siteRequests().length === 0, "nothing was asked of any of the sites", siteRequests());

  console.log("▶");
  for (const name of ["yt", "shorts", "bl", "vm", "x", "addr"]) {
    await open(name);
    await press();
    const f = await frameOf();
    check(f && f.src === EMBEDS[name] && f.all === 1, `${name}: one iframe, the player's address`, f);
    check(f && f.referrerpolicy === "strict-origin-when-cross-origin" && f.sandbox === SANDBOX && f.allow === ALLOW && f.fullscreen, `${name}: referrerpolicy, sandbox, allow`, f);
    check(await t.js(`(() => { const f = ${slide}.querySelector("iframe"); return !!f.dataset.canon && !!f.dataset.vid && f.dataset.canon.includes(f.dataset.vid); })()`), `${name}: the frame says which video it plays (a drag out of it is told by that)`);
    if (name === "x") check(f && f.w <= 550 && f.w > 300, "x: at most 550px wide", f);
    else {
      const want = name === "shorts" ? 9 / 16 : 16 / 9;
      check(f && Math.abs(f.w / f.h - want) < 0.02 && f.w > 150 && f.w <= 390, `${name}: ${name === "shorts" ? "9:16" : "16:9"}`, f);
    }
    if (name === "yt" || name === "shorts") await shot(t, `playing-${name}`);
    await close();
    check((await frames()) === 0, `${name}: closing the viewer removes it`);
  }
  await wait(1000);
  const sites = siteRequests().sort();
  check(J(sites) === J(["platform.twitter.com", "player.bilibili.com", "player.vimeo.com", "www.youtube-nocookie.com"]), "▶ asked the four players' hosts, no other", sites);
  const violations = await t.js(`JSON.stringify(__csp)`);
  check(violations === "[]", "no policy violation", violations);
  await t.js(`(() => { const f = document.createElement("iframe"); f.src = "https://example.com/"; document.body.appendChild(f); return true; })()`);
  check(await t.until(`__csp.some((v) => v.startsWith("frame-src"))`, 5000), "another site's frame is refused by frame-src");
  await t.js(`document.querySelector("iframe").remove()`);

  console.log("a finger on an X post's preview");
  const touch = async (x0, x1) => {
    const y = 300, at = (type, x) => t.s("Input.dispatchTouchEvent", { type, touchPoints: type === "touchEnd" ? [] : [{ x, y }] });
    await at("touchStart", x0);
    for (let k = 1; k <= 5 && x1 !== x0; k++) { await at("touchMove", x0 + (x1 - x0) * k / 5); await wait(20); }
    await at("touchEnd");
  };
  await open("x");
  await t.until(`${slide}.querySelector(".lk-img").naturalWidth > 0`, 8000);
  const xAt = await t.js(`S.list.findIndex((x) => x.id === ${J(ids.x)})`);
  await touch(...(xAt + 1 < 9 ? [320, 60] : [60, 320]));
  check(await t.until(`document.querySelector(".viewer").dataset.id !== ${J(ids.x)}`, 4000), "a swipe goes to the next item");
  check((await frames()) === 0, "\u2026and opens nothing");
  await close();
  await open("x");
  await t.until(`${slide}.querySelector(".lk-img").naturalWidth > 0`, 8000);
  await touch(195, 195);
  check(await t.until(`!!${slide}.querySelector("iframe")`, 4000), "a tap opens the post");
  check((await frameOf()).src === EMBEDS.x && await t.js(`!document.querySelector(".viewer").classList.contains("chrome-off")`), "\u2026in its place, the bars stay");
  await close();
  await open("xbare");
  await press();
  check(await t.until(`(${slide}.querySelector("iframe") || { src: "" }).src.includes("id=20&")`, 4000), "without a preview the button opens it");
  await close();

  console.log("another slide");
  await open("yt");
  const at = await t.js(`S.list.findIndex((x) => x.id === ${J(ids.yt)})`);
  const dir = at + 1 < 8 ? "ArrowRight" : "ArrowLeft";
  const key = (k) => t.js(`document.dispatchEvent(new KeyboardEvent("keydown", { key: ${J(k)}, bubbles: true }))`);
  await press();
  check((await frames()) === 1, "playing");
  await key(dir);
  check(await t.until(`document.querySelector(".viewer").dataset.id !== ${J(ids.yt)}`, 4000), "the next slide");
  check((await frames()) === 0, "the iframe is gone");
  await key(dir === "ArrowRight" ? "ArrowLeft" : "ArrowRight");
  await t.until(`document.querySelector(".viewer").dataset.id === ${J(ids.yt)}`, 4000);
  const back = await state();
  check(back.play && back.frames === 0, "back again: ▶, no iframe", back);

  console.log("the info sheet while playing");
  await press();
  await t.js(`window.__frame = ${slide}.querySelector("iframe"); document.querySelector(".viewer").openInfo()`);
  await t.until(`!!document.querySelector("#info-sheet #i-url")`, 4000);
  await t.js(`closeTop()`);
  await t.until(`!document.querySelector("#info-sheet")`, 4000);
  check(await t.js(`window.__frame.isConnected && document.querySelectorAll("iframe").length === 1`), "closed with nothing changed: the player stays");
  await t.js(`document.querySelector(".viewer").openInfo()`);
  await t.until(`!!document.querySelector("#info-sheet #i-url")`, 4000);
  await t.js(`(() => { const e = document.querySelector("#info-sheet #i-url"); e.value = ${J(LINKS.bl)}; e.dispatchEvent(new Event("change", { bubbles: true })); return true; })()`);
  await t.until(`itemById(${J(ids.yt)}).url === ${J(LINKS.bl)}`, 5000);
  await t.js(`closeTop()`);
  check(await t.until(`!document.querySelector("iframe") && !!${slide}.querySelector(".lk-play")`, 5000), "the address changed: ▶ again for the new one");
  await press();
  const moved = await frameOf();
  check(moved && moved.src === EMBEDS.bl, "…which it plays", moved);
  await close();

  console.log("an X post's height");
  await open("x");
  await press();
  const height = () => t.js(`${slide}.querySelector("iframe").getBoundingClientRect().height`);
  const before = await height();
  const resize = (origin, source, h) => t.js(`(() => { window.dispatchEvent(new MessageEvent("message", { origin: ${J(origin)}, source: ${source}, data: { "twttr.embed": { jsonrpc: "2.0", method: "twttr.private.resize", params: [{ width: 358, height: ${h} }] } } })); return true; })()`);
  const own = `${slide}.querySelector("iframe").contentWindow`;
  await t.js(`window.postMessage({ "twttr.embed": { method: "twttr.private.resize", params: [{ height: 111 }] } }, "*")`);
  await wait(200);
  check((await height()) === before, "a message the page itself posts changes nothing", await height());
  await resize("https://evil.example", own, 222);
  check((await height()) === before, "the player's window under another origin: nothing", await height());
  await resize(X_ORIGIN, "window", 333);
  check((await height()) === before, "X's origin from another window: nothing", await height());
  await resize(X_ORIGIN, own, 444);
  check((await height()) === 444, "the player's own message sets the height", await height());
  await resize(X_ORIGIN, own, 1500);
  const tall = await t.js(`(() => { const b = ${slide}.querySelector(".lk-media"); b.scrollTop = 10000; return { h: b.querySelector("iframe").getBoundingClientRect().height, box: b.clientHeight, scrolled: b.scrollTop }; })()`);
  check(tall.h === 1500 && tall.scrolled === 1500 - tall.box, "a post taller than the screen scrolls", tall);
  await close();

  console.log("without a network");
  await t.js(`Object.defineProperty(navigator, "onLine", { configurable: true, get: () => false })`);
  await open("yt");
  let s = await state();
  check(!s.play && s.offline === "인터넷에 연결하면 볼 수 있습니다" && s.frames === 0, "the note instead of ▶", s);
  await shot(t, "viewer-offline");
  await t.js(`delete navigator.onLine; dispatchEvent(new Event("online"))`);
  s = await state();
  check(s.play && !s.offline, "back online: ▶", s);
  await t.js(`Object.defineProperty(navigator, "onLine", { configurable: true, get: () => false }); dispatchEvent(new Event("offline"))`);
  s = await state();
  check(!s.play && !!s.offline, "offline again: the note", s);
  await t.js(`delete navigator.onLine`);
  await close();
  check(t.errors.length === 0, "no script error", t.errors.slice(0, 3));
}

try {
  br = await browser({ exe: EXE, profile: path.join(tmp, "profile"), base: srv.base, args: [`--proxy-server=127.0.0.1:${proxy.address().port}`] });
  await phone();
} catch (e) {
  console.error(e);
  fails++;
} finally {
  if (br) await br.close();
  srv.close();
  proxy.close();
  await rmrf(tmp);
}
console.log(fails ? `${fails} FAILED` : "all passed");
process.exit(fails ? 1 : 0);
