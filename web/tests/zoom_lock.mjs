// The page does not zoom; the picture viewer does. Two checks:
//   - the declarations: index.html's viewport refuses the browser's zoom
//     (Chrome/Android), style.css keeps the page at `touch-action: pan-x pan-y`
//     while the viewer keeps `none` (its own pinch, 4-viewer.js), and
//     build.mjs ships js/0-zoom.js in app.js;
//   - in headless Edge, that script on a fixture with the real stylesheet:
//     a two-finger touchmove, Safari's gesture events and a quick second tap
//     are cancelled on the page, and pass through inside `.viewer`
//     (a text field also keeps its second tap).
//   node web/tests/zoom_lock.mjs [browser.exe]
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
let fails = 0;
const check = (ok, what, got) => {
  console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 400)));
  if (!ok) fails++;
};

const HTML = fs.readFileSync(path.join(ROOT, "web", "index.html"), "utf8");
const CSS = fs.readFileSync(path.join(ROOT, "web", "style.css"), "utf8");
const BUILD = fs.readFileSync(path.join(ROOT, "web", "build.mjs"), "utf8");
const ZOOM = fs.readFileSync(path.join(ROOT, "web", "js", "0-zoom.js"), "utf8");

const viewport = (HTML.match(/<meta name="viewport" content="([^"]*)"/) || [])[1] || "";
const jsFiles = (BUILD.match(/const JS_FILES = \[[^\]]*\]/) || [])[0] || "";
check(/user-scalable\s*=\s*no/.test(viewport), "index.html: the viewport refuses the browser's zoom", viewport);
check(/maximum-scale\s*=\s*1/.test(viewport), "index.html: the viewport is pinned at 1", viewport);
check(/(?:^|\n)html\s*\{[^}]*touch-action:\s*pan-x pan-y/.test(CSS), "style.css: the page is pan-only (no pinch, no double-tap zoom)");
check(/\.viewer\s*\{[^}]*touch-action:\s*none/.test(CSS), "style.css: the viewer keeps the pinch (touch-action: none)");
check(/"0-zoom\.js"/.test(jsFiles), "build.mjs: js/0-zoom.js goes into app.js", jsFiles);

const FIXTURE = `<!doctype html><html lang="ko"><head><meta charset="utf-8">
<meta name="viewport" content="${viewport}">
<link rel="stylesheet" href="/style.css"></head><body>
<button class="btn" id="btn">저장</button>
<input id="input" value="검색">
<div class="card" id="card"><span class="name">이름.jpg</span></div>
<div class="viewer" id="viewer"><div class="slide"><img id="photo" alt=""></div></div>
<script src="/0-zoom.js"></script>
</body></html>`;

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-zoom-"));
fs.writeFileSync(path.join(tmp, "style.css"), CSS);
fs.writeFileSync(path.join(tmp, "0-zoom.js"), ZOOM);
fs.writeFileSync(path.join(tmp, "index.html"), FIXTURE);
fs.writeFileSync(path.join(tmp, "_headers"), "");
let srv = null, br = null;
try {
  srv = await serveDist(tmp, 0);
  const profile = path.join(tmp, "profile");
  fs.mkdirSync(profile);
  br = await browser({ exe: EXE, profile, base: srv.base });
  const a = await br.tab();
  await a.go("/");
  const got = await a.js(`(() => {
    // A touch event as the browser would send it: our listeners only read
    // \`touches\` and \`changedTouches\`, so a plain cancelable Event carries them.
    const ev = (type, target, touches, changed = []) => {
      const e = new Event(type, { cancelable: true, bubbles: true });
      Object.defineProperty(e, "touches", { value: touches });
      Object.defineProperty(e, "changedTouches", { value: changed });
      target.dispatchEvent(e);
      return e.defaultPrevented;
    };
    const $ = (s) => document.querySelector(s);
    const two = [{}, {}], one = [{}], none = [];
    const at = (x, y) => ({ clientX: x, clientY: y });
    return {
      root: getComputedStyle(document.documentElement).touchAction,
      body: getComputedStyle(document.body).touchAction,
      viewer: getComputedStyle($("#viewer")).touchAction,
      pinchPage: ev("touchmove", $("#card"), two),
      pinchViewer: ev("touchmove", $("#photo"), two),
      pan: ev("touchmove", $("#card"), one),
      gesturePage: ev("gesturestart", $("#card"), two),
      gestureViewer: ev("gesturestart", $("#photo"), two),
      gestureChangePage: ev("gesturechange", $("#card"), two),
      tap1: ev("touchend", $("#btn"), none, [at(10, 10)]),
      tap2: ev("touchend", $("#btn"), none, [at(11, 11)]),
      apart1: ev("touchend", $("#btn"), none, [at(10, 10)]),
      apart2: ev("touchend", $("#card"), none, [at(120, 400)]),
      field1: ev("touchend", $("#input"), none, [at(10, 10)]),
      field2: ev("touchend", $("#input"), none, [at(10, 10)]),
      viewerTap1: ev("touchend", $("#photo"), none, [at(10, 10)]),
      viewerTap2: ev("touchend", $("#photo"), none, [at(10, 10)]),
      twoAtOnce: ev("touchend", $("#btn"), none, [at(10, 10), at(50, 50)]),
    };
  })()`);
  if (typeof got === "string") { console.log("  " + got); fails++; }
  else {
    check(got.root === "pan-x pan-y", "computed: the page allows panning only", got.root);
    check(got.body === "auto", "computed: body itself sets no touch-action (the page's rule is on <html>)", got.body);
    check(got.viewer === "none", "computed: the viewer keeps every gesture for its own pinch", got.viewer);
    check(got.pinchPage === true, "a two-finger touchmove on the page is cancelled");
    check(got.pinchViewer === false, "…and passes through inside the viewer");
    check(got.pan === false, "one finger still scrolls the page");
    check(got.gesturePage === true && got.gestureChangePage === true, "iOS gesture events on the page are cancelled");
    check(got.gestureViewer === false, "…and pass through inside the viewer");
    check(got.tap1 === false && got.tap2 === true, "a quick second tap at the same spot is cancelled (no zoom)");
    check(got.apart1 === false && got.apart2 === false, "quick taps on different buttons are both kept");
    check(got.field1 === false && got.field2 === false, "a text field keeps its second tap (word selection)");
    check(got.viewerTap1 === false && got.viewerTap2 === false, "the viewer keeps its second tap (double-tap zoom)");
    check(got.twoAtOnce === false, "two fingers landing at once is not a double tap");
  }
} finally {
  if (br) await br.close();
  if (srv) srv.close();
  await rmrf(tmp);
}
console.log(fails ? `${fails} failed` : "all ok");
process.exit(fails ? 1 : 0);
