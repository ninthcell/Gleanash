// Video previews (web/js/5-upload.js makePreview, 5h-video.js the queue), in
// real headless Edge with the app as deployed (web/build.mjs, CSP, its service
// worker):
//  1. a video added here gets its frame as it is added: one commit, the real
//     shape at once, a 640-pixel JPEG sealed under the item's file key
//  2. a video added without a preview (what the desktop shell and Eagle bring
//     in) gets one lazily, from the original streamed by range through the
//     service worker (/__orig/, never decrypted whole): one extraction, one
//     commit, the card shows it, and no long task on the way
//  3. a video this browser cannot play keeps its badge: one attempt, no retry
//  4. a fast scroll decodes nothing; once it stops, the frame is made
// And before them, a picture added here: its record has the palette and the share of each colour (`palette_w`);
//  0. an SVG gets a PNG preview (alpha kept) through an <img>: at add here (`makePreview`), and lazily when
//     added without one (as the desktop adds it: its decoder does not read SVG); a viewBox-only SVG takes its
//     size from the viewBox; a script and an outside image in the SVG do not run or taint the canvas; a broken
//     SVG keeps its placeholder after one attempt
//  0b. an AVIF added without a preview (the desktop's decoder does not read it) gets one lazily from the
//     original held here; a file the browser cannot decode keeps its placeholder after one attempt
//
//   node web/tests/video_thumb.mjs [browser.exe] [--port 8931]
// Needs ffmpeg for the test videos (the steps are skipped without it).
import { spawnSync, execFileSync } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const PW = "video preview password";
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 600))); if (!ok) fails++; return ok; };
const R = {};

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-vthumb-"));
const OUT = path.join(tmp, "dist");
const b = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${OUT}`], { encoding: "utf8" });
if (b.status !== 0) { console.error(b.stderr); process.exit(1); }

// The videos, served beside the app (the page fetches them as a person's files).
const mk = (name, size, secs) => {
  try {
    execFileSync("ffmpeg", ["-v", "error", "-y", "-f", "lavfi", "-i", `testsrc2=size=${size}:rate=30`, "-t", String(secs),
      "-c:v", "libvpx", "-deadline", "realtime", "-cpu-used", "8", "-b:v", "2M", "-g", "30", path.join(OUT, name)]);
    return true;
  } catch (_) { return false; }
};
const haveVideo = mk("clip-a.webm", "1280x720", 3) && mk("clip-b.webm", "640x360", 2);
if (!haveVideo) console.log("  (no ffmpeg: the video steps are skipped)");
// An AVIF still: the desktop's decoder does not read it, the browser does.
const haveAvif = (() => {
  try {
    execFileSync("ffmpeg", ["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=320x200", "-frames:v", "1", "-c:v", "libaom-av1", "-still-picture", "1", path.join(OUT, "pic.avif")]);
    return true;
  } catch (_) { return false; }
})();
if (!haveAvif) console.log("  (no ffmpeg with libaom: the AVIF step is skipped)");

const srv = await serveDist(OUT);
// The desktop's case: the original on another origin (http://gl.localhost there) with CORS
// answered, and the page's CSP naming that origin (as desktop-tauri/tauri.conf.json does).
const xo = http.createServer((req, rsp) => {
  const file = path.join(OUT, "clip-a.webm"), size = fs.statSync(file).size;
  const h = { "Access-Control-Allow-Origin": "*", "Content-Type": "video/webm", "Accept-Ranges": "bytes" };
  if (req.method === "OPTIONS") { rsp.writeHead(204, { ...h, "Access-Control-Allow-Headers": "Range", "Access-Control-Allow-Methods": "GET, HEAD" }); return rsp.end(); }
  const m = /bytes=(\d+)-(\d*)/.exec(req.headers.range || "");
  if (m) {
    const start = +m[1], end = m[2] ? +m[2] : size - 1;
    rsp.writeHead(206, { ...h, "Content-Range": `bytes ${start}-${end}/${size}`, "Content-Length": end - start + 1 });
    return fs.createReadStream(file, { start, end }).pipe(rsp);
  }
  rsp.writeHead(200, { ...h, "Content-Length": size });
  fs.createReadStream(file).pipe(rsp);
});
await new Promise((r) => xo.listen(0, "127.0.0.1", r));
const XPORT = xo.address().port;
{
  const hdr = path.join(OUT, "_headers");
  fs.writeFileSync(hdr, fs.readFileSync(hdr, "utf8").replace("media-src 'self' blob:", `media-src 'self' blob: http://127.0.0.1:${XPORT}`));
}
const profile = fs.mkdtempSync(path.join(tmp, "profile-"));
const br = await browser({ exe: EXE, profile, base: srv.base });
try {
  const a = await br.tab();
  await a.go("/");
  check(await a.until(`!!document.querySelector("#w-create")`), "first screen");
  await a.js(`document.querySelector("#w-create").click()`);
  await a.js(`document.querySelector("#lib-name").value = "동영상"; document.querySelector("#pw").value = ${JSON.stringify(PW)}; document.querySelector("#pw2").value = ${JSON.stringify(PW)}; document.querySelector("#lb").click()`);
  check(await a.until(`!!document.querySelector("#fab")`, 60000), "library created");
  check(await a.until(`!!navigator.serviceWorker.controller`, 30000), "the service worker controls the page");

  // ---------------------------------------------------------------- a picture: its palette and shares
  const pic = await a.js(`(async () => {
    const c = new OffscreenCanvas(48, 48), x = c.getContext("2d");
    x.fillStyle = "rgb(200,10,10)"; x.fillRect(0, 0, 36, 48);
    x.fillStyle = "rgb(10,10,200)"; x.fillRect(36, 0, 12, 48);
    const file = new File([await c.convertToBlob({ type: "image/png" })], "two.png", { type: "image/png" });
    const id = await addLocalFile(file, {}, await makePreview(file));
    await refreshLib();
    const it = itemById(id);
    return { palette: it.palette, palette_w: it.palette_w };
  })()`);
  check(JSON.stringify(pic) === '{"palette":[[200,10,10],[10,10,200]],"palette_w":[75,25]}', "a picture added here records its colours and the share of each", pic);

  // ---------------------------------------------------------------- 0. SVG previews: rasterized through <img>
  console.log("0: an SVG gets a PNG preview through <img> (alpha kept, viewBox, broken once)");
  {
    // The web upload path (makePreview): own width/height, PNG with alpha, palette; a script and an outside image are blocked.
    const up = await a.js(`(async () => {
      const svg = '<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100" viewBox="0 0 200 100"><script>window.__svgScript = 1;</script><image href="http://127.0.0.1:9/x.png" width="10" height="10"/><rect width="100" height="100" fill="rgb(200,10,10)"/></svg>';
      const file = new File([svg], "upload.svg", { type: "image/svg+xml" });
      const prev = await makePreview(file);
      if (!prev) return { error: "no preview" };
      const id = await addLocalFile(file, {}, prev);
      await refreshLib();
      const it = itemById(id);
      const bmp = await createImageBitmap(prev.thumb);
      const cv = new OffscreenCanvas(bmp.width, bmp.height), x = cv.getContext("2d");
      x.drawImage(bmp, 0, 0);
      const alpha = [x.getImageData(50, 50, 1, 1).data[3], x.getImageData(150, 50, 1, 1).data[3]];
      return { id, w: it.width, h: it.height, has_thumb: it.has_thumb, type: prev.thumb.type, thumb: [bmp.width, bmp.height], alpha, palette: it.palette, script: window.__svgScript || 0 };
    })()`);
    check(up && up.has_thumb && up.w === 200 && up.h === 100, "an SVG added here (makePreview) gets its own size in the record", up);
    check(up && up.type === "image/png" && up.thumb && up.thumb[0] === 200 && up.thumb[1] === 100 && up.palette && up.palette.length === 1 && up.palette[0].join() === "200,10,10", "a PNG preview with its palette", up);
    check(up && up.alpha && up.alpha[0] === 255 && up.alpha[1] === 0, "alpha kept (opaque half, transparent half)", up && up.alpha);
    check(up && up.script === 0, "a script in the SVG did not run (<img> blocks it)", up && up.script);

    // The queue path: an SVG added without a preview (as the desktop adds it: its decoder does not read SVG).
    const q = await a.js(`(async () => {
      window.__svgType = "";
      const sp0 = DS.setPreview;
      DS.setPreview = async (it, p) => { if (it.mime === "image/svg+xml") window.__svgType = p.thumb.type; return sp0.call(DS, it, p); };
      const svg = '<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100" viewBox="0 0 200 100"><rect width="100" height="100" fill="rgb(10,150,20)"/></svg>';
      const file = new File([svg], "queued.svg", { type: "image/svg+xml" });
      const id = await addLocalFile(file, {}, null);
      await refreshLib();
      refresh();
      return { id, before: itemById(id).has_thumb };
    })()`);
    check(q && q.before === false, "added without a preview (as the desktop adds an SVG)", q);
    check(await a.until(`itemById(${JSON.stringify(q.id)}).has_thumb === true`, 30000), "the queue made one for the visible card from the original held here");
    const qMade = await a.js(`(async () => {
      const it = itemById(${JSON.stringify(q.id)});
      const u = await thumbURL(it);
      const img = await new Promise((res) => { const i = new Image(); i.onload = () => res(i); i.onerror = () => res(null); i.src = u; });
      if (!img) return { error: "no thumb image" };
      const c = document.createElement("canvas"); c.width = img.naturalWidth; c.height = img.naturalHeight;
      const x = c.getContext("2d"); x.drawImage(img, 0, 0);
      const alpha = [x.getImageData(50, 50, 1, 1).data[3], x.getImageData(150, 50, 1, 1).data[3]];
      return { w: it.width, h: it.height, type: window.__svgType, thumb: [img.naturalWidth, img.naturalHeight], alpha, palette: it.palette, sealed: await L.store.blobs.has(it.id, "thumb") };
    })()`);
    check(qMade && qMade.w === 200 && qMade.h === 100 && qMade.type === "image/png" && qMade.thumb[0] === 200 && qMade.thumb[1] === 100 && qMade.alpha[0] === 255 && qMade.alpha[1] === 0 && qMade.palette.length > 0 && qMade.sealed, "the preview has the SVG's size, PNG alpha, palette and is sealed", qMade);

    // A viewBox-only SVG (no width/height attributes): Chromium decodes it at 300 × 150, so its viewBox must set the size.
    const vb = await a.js(`(async () => {
      const svg = '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 800 200"><rect width="400" height="200" fill="rgb(10,10,200)"/></svg>';
      const file = new File([svg], "viewbox.svg", { type: "image/svg+xml" });
      const prev = await makePreview(file);
      if (!prev) return { error: "no preview" };
      const bmp = await createImageBitmap(prev.thumb);
      const cv = new OffscreenCanvas(bmp.width, bmp.height), x = cv.getContext("2d");
      x.drawImage(bmp, 0, 0);
      return { w: prev.width, h: prev.height, type: prev.thumb.type, thumb: [bmp.width, bmp.height], alpha: [x.getImageData(100, 100, 1, 1).data[3], x.getImageData(600, 100, 1, 1).data[3]] };
    })()`);
    check(vb && vb.w === 800 && vb.h === 200, "a viewBox-only SVG takes its size from the viewBox", vb);
    check(vb && vb.type === "image/png" && vb.thumb && vb.thumb[0] === 640 && vb.thumb[1] === 160 && vb.alpha && vb.alpha[0] === 255 && vb.alpha[1] === 0, "…scaled to 640 px on its long edge, PNG with alpha", vb);
    const none = await a.js(`(async () => {
      const file = new File(['<svg xmlns="http://www.w3.org/2000/svg"><rect width="40" height="40" fill="rgb(1,2,3)"/></svg>'], "nosize.svg", { type: "image/svg+xml" });
      const prev = await makePreview(file);
      return prev ? { w: prev.width, h: prev.height } : null;
    })()`);
    check(none && none.w === 300 && none.h === 150, "an SVG with neither width/height nor viewBox uses the 300 × 150 default", none);

    // A broken SVG: null from makePreview, and the queue tries once and keeps the placeholder with the reason.
    const bad = await a.js(`(async () => {
      const file = new File(['<svg xmlns="http://www.w3.org/2000/svg"><rect'], "broken.svg", { type: "image/svg+xml" });
      const direct = await makePreview(file);
      window.__svgCalls = 0;
      const orig = svgPreviewFrom;
      svgPreviewFrom = async (...a) => { window.__svgCalls++; return orig(...a); };
      window.__svgRestore = () => { svgPreviewFrom = orig; };
      const id = await addLocalFile(file, {}, null);
      await refreshLib();
      refresh();
      return { id, direct };
    })()`);
    check(bad && bad.direct === null, "a broken SVG gives no preview from makePreview", bad);
    check(await a.until(`VP.failed.has(${JSON.stringify(bad.id)})`, 15000), "a broken SVG: one attempt, remembered");
    const badDone = await a.js(`(async () => {
      const id = ${JSON.stringify(bad.id)};
      videoPreviewWant([id]); videoPreviewWant([id]);
      await new Promise((r) => setTimeout(r, 600));
      window.__svgRestore();
      return { calls: window.__svgCalls, has_thumb: itemById(id).has_thumb, why: videoPreviewWhy(id) };
    })()`);
    check(badDone && badDone.calls === 1 && badDone.has_thumb === false && /^decode/.test(badDone.why), "…tried once (no retry), keeps its placeholder and the reason", badDone);
    await a.until(`!VP.busy && VP.queue.length === 0`, 20000);
    const svgCsp = await a.js("JSON.stringify(window.__csp || [])");
    check(svgCsp === "[]" && !a.errors.length, "SVG previews made no CSP violation (img-src blob:) or script error", { csp: svgCsp, errors: a.errors });
  }

  if (haveAvif) {
    // ---------------------------------------------------------------- 0b. a picture added without a preview (an AVIF from the desktop)
    console.log("0b: a picture added without a preview gets one where it is shown");
    const av = await a.js(`(async () => {
      const file = new File([await (await fetch("/pic.avif")).blob()], "pic.avif", { type: "image/avif" });
      const id = await addLocalFile(file, {}, null);
      const junk = await addLocalFile(new File([new TextEncoder().encode("not a picture at all")], "junk.avif", { type: "image/avif" }), {}, null);
      await refreshLib();
      refresh();
      return { id, junk, before: itemById(id).has_thumb };
    })()`);
    check(av && av.before === false, "added without a preview (as the desktop adds an AVIF)", av);
    check(await a.until(`itemById(${JSON.stringify(av.id)}).has_thumb === true`, 30000), "the queue made one for the visible card from the original held here");
    const avMade = await a.js(`(async () => {
      const it = itemById(${JSON.stringify(av.id)});
      const u = await thumbURL(it);
      const img = await new Promise((res) => { const i = new Image(); i.onload = () => res([i.naturalWidth, i.naturalHeight]); i.onerror = () => res(null); i.src = u; });
      return { w: it.width, h: it.height, thumb: img, palette: it.palette.length, sealed: await L.store.blobs.has(it.id, "thumb") };
    })()`);
    check(avMade && avMade.w === 320 && avMade.h === 200 && avMade.thumb && avMade.thumb[0] === 320 && avMade.palette > 0 && avMade.sealed, "the preview has the picture's size and palette, sealed here", avMade);
    check(await a.until(`VP.failed.has(${JSON.stringify(av.junk)})`, 15000), "a file the browser cannot decode: one attempt, remembered");
    check(await a.js(`itemById(${JSON.stringify(av.junk)}).has_thumb === false && /^decode/.test(videoPreviewWhy(${JSON.stringify(av.junk)}))`), "…it keeps its placeholder, with the reason");
    await a.until(`!VP.busy && VP.queue.length === 0`, 20000);
  }

  if (haveVideo) {
    // ---------------------------------------------------------------- 1. added here: the frame is made first
    console.log("1: a video added here gets its frame as it is added");
    const one = await a.js(`(async () => {
      const file = new File([await (await fetch("/clip-a.webm")).blob()], "clip-a.webm", { type: "video/webm" });
      const t0 = performance.now();
      const prev = await makePreview(file);
      const ms = performance.now() - t0;
      if (!prev) return { error: "no preview" };
      const id = await addLocalFile(file, { tags: ["video"] }, prev);
      await refreshLib();
      const it = itemById(id);
      const u = await thumbURL(it);
      const img = await new Promise((res) => { const i = new Image(); i.onload = () => res([i.naturalWidth, i.naturalHeight]); i.onerror = () => res(null); i.src = u; });
      return { ms, id, has_thumb: it.has_thumb, w: it.width, h: it.height, thumb: img, palette: it.palette.length, shares: it.palette_w.length, sum: it.palette_w.reduce((s, w) => s + w, 0), type: prev.thumb.type, bytes: prev.thumb.size,
        sealed: await L.store.blobs.has(id, "thumb") };
    })()`);
    R.added = one;
    console.log("   ", JSON.stringify(one));
    check(one && one.has_thumb === true, "the item has a preview in its first commit (no second write, no reflow)", one);
    check(one && one.w === 1280 && one.h === 720, "its shape is the video's (1280 × 720), not a square", one);
    check(one && one.thumb && one.thumb[0] === 640 && one.thumb[1] === 360, "the preview is 640 × 360", one);
    check(one && one.type === "image/jpeg" && one.bytes < 200000 && one.palette > 0 && one.shares === one.palette && one.sum === 100, "a small JPEG with a palette and a share per colour", one);
    check(one && one.sealed === true, "sealed in the store under the item's file key");
    check(one && one.ms < 3000, `the frame took ${one && Math.round(one.ms)} ms`);

    // ---------------------------------------------------------------- 2. no preview: made lazily, from the stream
    console.log("2: a video added without a preview gets one where it is shown");
    const two = await a.js(`(async () => {
      window.__vp = { streams: [], calls: 0, set: 0 };
      const so = DS.streamOriginal, sp = DS.setPreview;
      DS.streamOriginal = async (it) => { window.__vp.calls++; const r = await so.call(DS, it); if (r) window.__vp.streams.push(r.url); return r; };
      DS.setPreview = async (it, p) => { window.__vp.set++; return sp.call(DS, it, p); };
      window.__long = [];
      try { new PerformanceObserver((l) => { for (const e of l.getEntries()) window.__long.push(Math.round(e.duration)); }).observe({ entryTypes: ["longtask"] }); } catch (_) {}
      const file = new File([await (await fetch("/clip-b.webm")).blob()], "clip-b.webm", { type: "video/webm" });
      const id = await addLocalFile(file, {}, null);
      await refreshLib();
      refresh();
      return { id, before: itemById(id).has_thumb };
    })()`);
    check(two && two.before === false, "added without a preview (as the desktop shell adds it)", two);
    const t2 = Date.now();
    check(await a.until(`itemById(${JSON.stringify(two.id)}).has_thumb === true`, 30000), "the queue made one for the visible card");
    R.made_ms = Date.now() - t2;
    console.log("    from draw to preview:", R.made_ms, "ms");
    const made = await a.js(`(async () => {
      const it = itemById(${JSON.stringify(two.id)});
      const u = await thumbURL(it);
      const img = await new Promise((res) => { const i = new Image(); i.onload = () => res([i.naturalWidth, i.naturalHeight]); i.onerror = () => res(null); i.src = u; });
      return { w: it.width, h: it.height, thumb: img, calls: window.__vp.calls, streams: window.__vp.streams, set: window.__vp.set, long: window.__long, failed: [...VP.failed],
        cards: [...document.querySelectorAll(".card img")].filter((i) => i.src.startsWith("blob:") && i.naturalWidth > 0).length };
    })()`);
    R.made = made;
    console.log("   ", JSON.stringify(made));
    check(made && made.w === 640 && made.h === 360 && made.thumb && made.thumb[0] === 640, "the frame has the video's shape and preview size", made);
    check(made && made.calls === 1 && made.set === 1, "one extraction, one write", made);
    check(made && made.streams.length === 1 && made.streams[0].startsWith("/__orig/"), "the original was streamed by range (nothing decrypted whole)", made);
    check(made && made.long.every((ms) => ms < 150), "no long task on the way (a dropped frame would show here)", made && made.long);
    check(made && made.cards >= 2, "the grid shows both previews", made);

    // ---------------------------------------------------------------- 3. a codec this browser cannot play
    console.log("3: a video it cannot play keeps its badge");
    const bad = await a.js(`(async () => {
      const bytes = new Uint8Array([0, 0, 0, 0x18, 0x66, 0x74, 0x79, 0x70, 0x6d, 0x70, 0x34, 0x32, 32, 110, 111, 116, 32, 97, 32, 118, 105, 100, 101, 111]);
      const id = await addLocalFile(new File([bytes], "clip-c.mp4", { type: "video/mp4" }), {}, null);
      await refreshLib();
      refresh();
      return id;
    })()`);
    check(await a.until(`VP.failed.has(${JSON.stringify(bad)})`, 15000), "one attempt, remembered for this session");
    check(await a.js(`itemById(${JSON.stringify(bad)}).has_thumb === false`), "no preview: the card keeps its badge");
    const why = await a.js(`videoPreviewWhy(${JSON.stringify(bad)})`);
    check(/^metadata: error 4/.test(why), "the reason is kept for the info sheet (the stage and the media error)", why);
    // A hang or another failure gets one more try with the element in the page; "cannot play" does not (it would only repeat).
    const retry = await a.js(`(async () => { const calls = []; const o = document.body.appendChild; const out = {}; const t0 = performance.now();
      const orig = document.createElement.bind(document); let n = 0; document.createElement = (tag) => { const e = orig(tag); if (tag === "video") n++; return e; };
      const p = await videoPreviewFrom("/index.html", { out }); document.createElement = orig; return { p, n, ms: Math.round(performance.now() - t0), why: out.why }; })()`);
    check(retry && retry.p === null && retry.n === 1, "an undecodable file is tried once, not twice", retry);

    // ---------------------------------------------------------------- 4. a fast scroll decodes nothing
    console.log("4: a fast scroll decodes nothing");
    await a.until(`!VP.busy && VP.queue.length === 0`, 20000);
    const four = await a.js(`(async () => {
      const file = new File([await (await fetch("/clip-a.webm")).blob()], "clip-d.webm", { type: "video/webm" });
      const id = await addLocalFile(file, {}, null);
      await refreshLib();
      const before = window.__vp.calls;
      FAST.on = true;
      videoPreviewWant([id]);
      return { id, before };
    })()`);
    await wait(1500);
    check(await a.js(`window.__vp.calls === ${four.before} && !VP.busy`), "nothing was decoded while the scroll was fast");
    await a.js(`FAST.on = false;`);
    check(await a.until(`itemById(${JSON.stringify(four.id)}).has_thumb === true`, 30000), "…and it is made once the scroll stops");

    // ---------------------------------------------------------------- 5. the desktop's case: another origin
    console.log("5: an original on another origin (the desktop's gl.localhost) makes a frame too");
    const x = await a.js(`(async () => { const t0 = performance.now(); const p = await videoPreviewFrom("http://127.0.0.1:${XPORT}/clip-a.webm"); return p ? { w: p.width, h: p.height, bytes: p.thumb.size, type: p.thumb.type, ms: Math.round(performance.now() - t0) } : null; })()`);
    R.other_origin = x;
    console.log("   ", JSON.stringify(x));
    check(x && x.w === 1280 && x.bytes > 1000 && x.type === "image/jpeg", "a cross-origin original gives a frame (CORS answered, the canvas is not tainted)", x);

    // The retry's way (the element in the page, hidden) makes the same frame and leaves nothing behind.
    const att = await a.js(`(async () => { const p = await videoPreviewTry("/clip-a.webm", {}, {}, true); return { w: p && p.width, h: p && p.height, left: document.querySelectorAll("body > video").length }; })()`);
    check(att && att.w === 1280 && att.h === 720 && att.left === 0, "the in-page try makes the frame and removes its element", att);

    const csp = await a.js("JSON.stringify(window.__csp || [])");
    check(csp === "[]" && !a.errors.length, "no script errors or CSP violations", { csp, errors: a.errors });
  }
} catch (e) {
  console.log("  FAIL", e && e.stack);
  fails++;
} finally {
  await br.close();
  srv.close();
  xo.close();
  await rmrf(tmp);
}
fs.mkdirSync(path.join(ROOT, "target"), { recursive: true });
fs.writeFileSync(path.join(ROOT, "target", "video_thumb.json"), JSON.stringify(R, null, 2));
console.log(fails ? `${fails} failed` : "video_thumb: all passed");
process.exit(fails ? 1 : 0);
