// The Mac app's page in its real WKWebView, from a start to a quit: what headless Chrome and the Windows shell cannot show.
//   - files of every kind the app takes get a preview (ImageIO, AVFoundation, and the page itself for PDF and SVG), the grid
//     draws them from gl://, and a photo's date taken is read
//   - a file named as macOS writes it (letters taken apart) is found by what a person types
//   - the viewer opens a picture, a video and a PDF (its reader is a sandboxed frame of `tauri://localhost`)
//   - the board crops a picture with the key a Mac keyboard sends for ⌥⇧⌘C
//   - frames load, the window's own page never leaves the app, a new window goes to the browser, YouTube has no ▶
//   - the window closed to the menu bar comes back with the same scrapbook, and all of the above still holds
// Own profile and scrapbook in a temporary folder, no network, no input: everything goes over the control channel (mac-app.mjs).
// The window is off the screen and never takes the focus.
//
//   node desktop-tauri/tools/e2e-mac.mjs [--work DIR] [--shots DIR] [--keep]
//
// GL_EXE: another debug build of gleanash-desktop. For the sandboxed bundle of packaging/mac-dev-sandbox.sh name its executable
// and a `--work` folder inside its container (~/Library/Containers/app.gleanash.dev/Data/tmp/…): it can read nothing else.
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { start } from "./mac-app.mjs";

const ROOT = path.join(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const arg = (n) => { const i = process.argv.indexOf(n); return i > 0 ? process.argv[i + 1] : ""; };
if (process.platform !== "darwin") { console.log("e2e-mac: macOS only, skipped"); process.exit(0); }
const EXE = process.env.GL_EXE || path.join(ROOT, "target", "debug", "gleanash-desktop");
if (!fs.existsSync(EXE)) { console.error(`no ${EXE} (cargo build -p gleanash-desktop, or GL_EXE)`); process.exit(2); }
const SHOTS = arg("--shots"), J = JSON.stringify;
if (arg("--work")) fs.mkdirSync(arg("--work"), { recursive: true });
const TMP = fs.mkdtempSync(path.join(arg("--work") || os.tmpdir(), "gl-mac-")), IN = path.join(TMP, "in"), PROFILE = path.join(TMP, "app"), LIB = path.join(TMP, "lib");
for (const d of [IN, PROFILE]) fs.mkdirSync(d, { recursive: true });
if (SHOTS) fs.mkdirSync(SHOTS, { recursive: true });
fs.writeFileSync(path.join(PROFILE, "config.json"), J({ lang: "ko" }));

let fails = 0;
const check = (what, ok, got) => { console.log(`${ok ? "  ok   " : "  FAIL "}${what}${ok ? "" : "  — got " + (J(got) || "undefined").slice(0, 900)}`); if (!ok) fails++; return !!ok; };
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// ---- one file of each kind
const sips = (...a) => execFileSync("sips", a, { stdio: "ignore" });
const at = (f) => path.join(IN, f);
/** `jpg` with an EXIF DateTimeOriginal of `when` ("2024:05:06 07:08:09"). */
function withExif(jpg, when) {
  const t = Buffer.alloc(64);
  t.write("II*\0", 0, "latin1"); t.writeUInt32LE(8, 4);
  t.writeUInt16LE(1, 8); t.writeUInt16LE(0x8769, 10); t.writeUInt16LE(4, 12); t.writeUInt32LE(1, 14); t.writeUInt32LE(26, 18); // IFD0: where the EXIF IFD is
  t.writeUInt16LE(1, 26); t.writeUInt16LE(0x9003, 28); t.writeUInt16LE(2, 30); t.writeUInt32LE(20, 32); t.writeUInt32LE(44, 36); // DateTimeOriginal
  t.write(when + "\0", 44, "latin1");
  const body = Buffer.concat([Buffer.from("Exif\0\0", "latin1"), t]), head = Buffer.from([0xff, 0xe1, 0, 0]);
  head.writeUInt16BE(body.length + 2, 2);
  return Buffer.concat([jpg.subarray(0, 2), head, body, jpg.subarray(2)]);
}
const PICTURE = path.join(ROOT, "web", "demo", "nga-107104.webp");
fs.copyFileSync(PICTURE, at("webp.webp"));
for (const [format, ext] of [["png", "png"], ["jpeg", "jpg"], ["tiff", "tiff"], ["gif", "gif"], ["heic", "heic"], ["avif", "avif"]]) sips("-s", "format", format, PICTURE, "--out", at(`${ext}.${ext}`));
sips("-s", "format", "ico", "-z", "64", "64", PICTURE, "--out", at("ico.ico"));
fs.writeFileSync(at("dated.jpg"), withExif(fs.readFileSync(at("jpg.jpg")), "2024:05:06 07:08:09"));
fs.writeFileSync(at("svg.svg"), '<svg xmlns="http://www.w3.org/2000/svg" width="240" height="160" viewBox="0 0 240 160"><rect width="120" height="160" fill="#c80a0a"/></svg>\n');
fs.copyFileSync(path.join(ROOT, "docs", "whitepaper", "sync.pdf"), at("pdf.pdf"));
fs.copyFileSync(path.join(ROOT, "src", "testdata", "h264_320x180.mp4"), at("mp4.mp4"));
sips("-s", "format", "png", "-Z", "120", PICTURE, "--out", at("스크린샷 1.png".normalize("NFD")));
const files = fs.readdirSync(IN).sort().map(at);

const app = start({ exe: EXE, profile: PROFILE, args: ["--library", LIB, "--password", "e2e-mac-password", "--create", "Mac", "--no-sync"] });
const run = (body, ms) => app.evaluate(`${body}; return 1;`, ms);
const shot = async (name) => {
  if (!SHOTS) return;
  const tiff = path.join(TMP, "shot.tiff");
  await app.shot(tiff);
  sips("-s", "format", "png", tiff, "--out", path.join(SHOTS, `${name}.png`));
};
const open = (ext) => run(`openViewer(S.list.findIndex((x) => x.ext === ${J(ext)}))`);
const shut = async () => { await run("closeAll()"); await app.until(`!document.querySelector(".viewer")`, 5000); };
/** What the page itself complains about from now on: errors, rejections, refused loads. */
const listen = () => run(`window.__wrong = [];
  addEventListener("error", (e) => __wrong.push("error " + e.message));
  addEventListener("unhandledrejection", (e) => __wrong.push("rejection " + String((e.reason && e.reason.message) || e.reason)));
  addEventListener("securitypolicyviolation", (e) => __wrong.push("csp " + e.violatedDirective + " " + e.blockedURI))`);
/** The rules of the window: a frame loads (also one that is not the app's address), the page stays, a new window is the browser's. */
async function windowRules(when) {
  const framed = await app.evaluate(`const f = document.createElement("iframe"); f.id = "e2e-frame"; f.srcdoc = "<p id=here>framed</p>"; document.body.append(f);
    for (const t = performance.now(); performance.now() - t < 5000; await new Promise((r) => setTimeout(r, 50))) if (f.contentDocument && f.contentDocument.getElementById("here")) break;
    const r = !!(f.contentDocument && f.contentDocument.getElementById("here")); f.remove(); return r;`);
  check(`${when}: a frame in the page loads (the window's rule is about its own page)`, framed, framed);
  await run(`location.href = "https://example.com/top"`).catch(() => {});
  await sleep(1000);
  const here = await app.evaluate(`return location.href;`).catch((e) => e.message);
  check(`${when}: the page does not leave the app`, /^tauri:\/\/localhost\//.test(here), here);
  const n = app.marks.length;
  await run(`window.open("https://example.com/new")`);
  for (let i = 0; i < 40 && !app.marks.slice(n).some((m) => m.mark === "open_url"); i++) await sleep(50);
  const opened = app.marks.slice(n).filter((m) => m.mark === "open_url").map((m) => m.x.url);
  check(`${when}: a new window goes to the browser`, J(opened) === J(["https://example.com/new"]), opened);
}
async function pdfOpens(when) {
  await open("pdf");
  const pages = await app.until(`!document.querySelector("#v-pdf").hidden && document.querySelector("#v-pdf-total").textContent`, 30000);
  check(`${when}: the PDF opens in its reader`, +pages > 1, pages);
  await run(`await S.viewerPdf.goto({ page: 5, offset: 0.2, zoom: 1.5 })`);
  const pos = await app.until(`(async () => { const p = await S.viewerPdf.get(); return p.page === 5 && Math.abs(p.zoom - 1.5) < 0.01 && p; })()`, 10000);
  check(`${when}: …and goes to a page and a zoom`, pos, pos || (await app.evaluate(`return await S.viewerPdf.get();`)));
  await shot(`pdf-${when.replace(/\W+/g, "-")}`);
  await shut();
}

try {
  check("the app shows its page", await app.until(`!!document.querySelector("#d-side")`, 60000), app.stderr.slice(-800));
  await listen();
  const about = await app.evaluate(`return { href: location.href, mac: MAC, dark: matchMedia("(prefers-color-scheme: dark)").matches, ua: navigator.userAgent };`);
  check("it is the app's own page and knows the Mac", /^tauri:\/\/localhost\//.test(about.href) && about.mac, about);

  // ---- previews
  await run(`await DS.shell("test_drop", { paths: ${J(files)} })`);
  await app.until(`S.list.length === ${files.length} && S.list.every((i) => i.has_thumb)`, 90000);
  const items = await app.evaluate(`return S.list.map((i) => ({ name: i.name, ext: i.ext, w: i.width, h: i.height, thumb: i.has_thumb, taken: i.taken || 0, why: i.has_thumb ? "" : videoPreviewWhy(i.id) }));`);
  const by = (n) => items.find((i) => i.name === n) || {};
  check(`every file is added (${files.length})`, items.length === files.length, items.map((i) => i.name));
  check("each has a preview", items.length && items.every((i) => i.thumb), items.filter((i) => !i.thumb));
  check("…at its own size", ["png", "jpg", "tiff", "gif", "heic", "avif"].every((n) => by(n).w === by("webp").w && by(n).h === by("webp").h) && by("ico").w === 64 && by("svg").w === 240 && by("mp4").w === 320, items);
  check("a photo's date taken is read, and only there", by("dated").taken === Date.UTC(2024, 4, 6, 7, 8, 9) && items.every((i) => i.name === "dated" || !i.taken), items.filter((i) => i.taken));
  const typed = await app.ask("list", { query: { view: "all", search: "스크린샷" }, limit: 5 });
  check("a name as macOS writes it is found by what a person types", typed.total === 1 && typed.items[0].name === "스크린샷 1", typed);
  const drawn = await app.until(`(() => { const im = [...document.querySelectorAll(".card img")]; return im.length >= 4 && im.every((i) => /^gl:/.test(i.src) && i.complete && i.naturalWidth > 0) && im.length; })()`, 15000);
  check("the grid draws them from gl://", drawn, await app.evaluate(`return [...document.querySelectorAll(".card img")].map((i) => [i.src.slice(0, 40), i.complete, i.naturalWidth]);`));
  await shot("grid");

  // ---- the viewer
  await open("heic");
  check("the viewer shows a HEIC original", await app.until(`(() => { const i = document.querySelector(".viewer .slide:nth-child(2) img"); return i && i.complete && i.naturalWidth > 0; })()`, 15000), "no picture");
  await shut();
  await open("mp4");
  check("…and plays a video", await app.until(`(() => { const v = document.querySelector(".viewer .slide:nth-child(2) video"); return v && !v.error && v.readyState >= 2 && v.videoWidth === 320; })()`, 20000), await app.evaluate(`const v = document.querySelector(".viewer video"); return v && [v.readyState, v.videoWidth, v.error && v.error.message];`));
  await run(`document.querySelector(".viewer .slide:nth-child(2) .vb-frame").click()`);
  const frame = await app.until(`(() => { const i = S.list.find((x) => x.ext === "png" && x.name.startsWith("mp4 ")); return i && [i.width, i.height, i.has_thumb]; })()`, 15000);
  check("…and the camera button saves its frame as a picture", J(frame) === J([320, 180, true]), frame || (await app.evaluate(`return (document.querySelector("#toast") || {}).textContent;`)));
  await shut();
  await pdfOpens("first window");

  // ---- the board
  await run(`const it = S.list.find((i) => i.name === "png"), id = await DS.boardNew("Board", null, []); await DS.boardEdit(id, { e0: { t: "img", src: it.id, x: 0, y: 0, w: 4000, ar: Math.round(10000 * it.height / it.width), z: "a0" } }, []); window.__board = id; openBoard(id)`);
  check("a board opens with its picture", await app.until(`!!BOARD && BOARD.root.dataset.state === "ready" && [...document.querySelectorAll(".mboard .bd-prev")].some((i) => i.complete && i.naturalWidth > 0)`, 20000), "no board");
  await run(`boardSelect(BOARD, ["e0"]); BOARD.root.dispatchEvent(new KeyboardEvent("keydown", { key: "Ç", code: "KeyC", metaKey: true, altKey: true, shiftKey: true, bubbles: true, cancelable: true }))`);
  if (check("⌥⇧⌘C starts the crop", await app.until(`!!BOARD.crop`, 4000), "no crop mode")) {
    await run(`boardCropApply(BOARD, { ...BOARD.crop.e, crop: [2000, 2000, 5000, 5000] }); boardCropFinish(BOARD, true)`);
    const crop = await app.until(`(async () => { await boardWrites; return (await DS.boardGet(__board)).elements.e0.crop; })()`, 8000);
    check("the crop is stored", J(crop) === J([2000, 2000, 5000, 5000]), crop);
  }
  await shot("board");
  await run(`closeLayer(BOARD.root)`);
  await app.until(`!BOARD`, 5000);

  // ---- links
  for (const u of ["https://www.youtube.com/watch?v=M7lc1UVf-VE", "https://vimeo.com/22439234"]) await run(`await DS.addAddress(${J(u)}, { name: "link" })`);
  const plays = async (site) => {
    const id = await app.until(`(S.list.find((i) => i.url.includes(${J(site)})) || {}).id`, 10000);
    await run(`openViewer(S.list.findIndex((x) => x.id === ${J(id)}))`);
    await app.until(`document.querySelector(".viewer .slide:nth-child(2) .lk-media, .viewer .slide:nth-child(2) .btn")`, 8000);
    const r = await app.evaluate(`const s = document.querySelector(".viewer .slide:nth-child(2)"); return { play: !!s.querySelector(".lk-play"), offline: !!s.querySelector(".lk-offline") };`);
    await shut();
    return r;
  };
  const yt = await plays("youtube.com"), vm = await plays("vimeo.com");
  check("a YouTube link has no ▶ (its player refuses this page), a Vimeo link has", !yt.play && !yt.offline && (vm.play || vm.offline), { yt, vm });

  // ---- the window
  check("the page had nothing to complain about", (await app.evaluate(`return __wrong;`)).length === 0, await app.evaluate(`return __wrong;`));
  await windowRules("first window");
  const before = await app.evaluate(`return S.list.length;`);
  await app.ask("test_close_window");
  check("the window closes to the menu bar", await (async () => { for (let i = 0; i < 100; i++) { if ((await app.ask("test_eval", { js: "1" })).error === "no window") return true; await sleep(50); } return false; })() && !app.exited, app.exited);
  await app.ask("test_show_window");
  const again = await app.until(`document.querySelector("#d-side") && S.list.length`, 30000);
  check("it comes back with the same scrapbook", again === before, { again, before });
  await listen();
  await pdfOpens("second window");
  check("the page had nothing to complain about", (await app.evaluate(`return __wrong;`)).length === 0, await app.evaluate(`return __wrong;`));
  await windowRules("second window");
} catch (e) {
  check("the run went through", false, String((e && e.stack) || e));
  await shot("failed").catch(() => {});
} finally {
  const end = app.exited || (await app.quit());
  if (!check("the app quits by itself, with 0", end && end.code === 0, end)) console.log(app.stderr.slice(-3000));
  app.kill();
  if (process.argv.includes("--keep")) console.log(`kept ${TMP}`);
  else fs.rmSync(TMP, { recursive: true, force: true });
}
console.log(fails ? `e2e-mac: ${fails} failed` : "e2e-mac: all passed");
process.exit(fails ? 1 : 0);
