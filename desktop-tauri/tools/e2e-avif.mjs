// Pictures the desktop's `image` crate does not read (AVIF, ICO, TIFF, SVG) in the real desktop app (test mode, temporary
// profile): `src/backend.rs` `make_preview` falls back to Windows WIC (`src/wic.rs`), which decodes the bytes as the file
// is added, so AVIF, ICO and TIFF dropped in have a preview at once and the page never stores one. An SVG has no codec
// there: the page rasterizes it in an `<img>` and stores its preview with `set_preview` (web/js/5h-video.js). Makes an
// AVIF with ffmpeg (libaom), an ICO, a TIFF and an SVG; more files can be named. Driven through CDP only (no input); the
// window opens unfocused in a corner.
//
//   node desktop-tauri/tools/e2e-avif.mjs [file.avif ...]      (GL_EXE: another gleanash-desktop.exe)
import fs from "node:fs"; import os from "node:os"; import path from "node:path";
import { spawn, execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { connect } from "./cdp.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const exe = process.env.GL_EXE || path.join(HERE, "..", "..", "target", "release", "gleanash-desktop.exe");
const extra = process.argv.slice(2);
const TMP = fs.mkdtempSync(path.join(os.tmpdir(), "gl-avif-"));
const IN = path.join(TMP, "in"), PROFILE = path.join(TMP, "app"), LIB = path.join(TMP, "lib");
const PORT = 9660 + (process.pid % 90), J = JSON.stringify, sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let fails = 0;
const check = (ok, what, got) => { console.log(`${ok ? "ok  " : "FAIL"} ${what}  ${J(got)}`); if (!ok) fails++; };
fs.mkdirSync(IN, { recursive: true }); fs.mkdirSync(PROFILE, { recursive: true });
fs.writeFileSync(path.join(PROFILE, "desktop-beta.json"), J({ tray_hint_shown: true }));

const ff = (name, size, args) => {
  const f = path.join(IN, name);
  try { execFileSync("ffmpeg", ["-v", "error", "-y", "-f", "lavfi", "-i", `testsrc2=size=${size}`, "-frames:v", "1", ...args, f]); return f; } catch (_) { console.log(`(ffmpeg could not make ${name})`); return null; }
};
// A TIFF: WebView2 cannot decode it and the page never tries (web/js/5h-video.js WEBVIEW_UNREADABLE), so only WIC can
// (RGB, not ffmpeg's default subsampled YCbCr TIFF, which the Windows TIFF codec does not read).
const tiff = ff("made.tiff", "320x200", ["-pix_fmt", "rgb24"]);
// An SVG: WebView2 draws it, but the shell's decoders do not read it, so the page makes its preview.
const svg = path.join(IN, "made.svg");
fs.writeFileSync(svg, '<svg xmlns="http://www.w3.org/2000/svg" width="240" height="160" viewBox="0 0 240 160"><rect width="120" height="160" fill="#c80a0a"/></svg>\n');
const files = [...extra];
for (const f of [ff("made.avif", "1200x800", ["-c:v", "libaom-av1", "-still-picture", "1"]), ff("made.ico", "64x48", ["-c:v", "png", "-pix_fmt", "rgba"]), svg]) if (f) files.unshift(f);
if (!files.length && !tiff) { console.log("nothing to drop: skipped"); process.exit(0); }

const screen = () => { try { const [r, b] = execFileSync("powershell", ["-NoProfile", "-Command", 'Add-Type -AssemblyName System.Windows.Forms; $a=[System.Windows.Forms.Screen]::PrimaryScreen.WorkingArea; "$($a.Right),$($a.Bottom)"'], { encoding: "utf8" }).trim().split(",").map(Number); return `${r - 1000},${b - 660},980,640`; } catch { return "40,40,980,640"; } };
// A window Windows thinks is covered never requests its media (as in e2e-mvhevc.mjs).
const BROWSER_ARGS = `--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,CalculateNativeWinOcclusion --disable-backgrounding-occluded-windows --disable-renderer-backgrounding --remote-debugging-port=${PORT}`;
const p = spawn(exe, ["--library", LIB, "--cdp", String(PORT), "--pos", screen(), "--no-sync"], { env: { ...process.env, GLEANASH_APPDATA: PROFILE, GLEANASH_TEST_CONTROL: "1", WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: BROWSER_ARGS }, stdio: "ignore" });
try {
  let c;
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
    HMUI.DK.pick = ${J(LIB)}; q("#dir").textContent = ${J(LIB)}; type("#lib-name", "avif"); type("#pw", "avif-e2e-password"); type("#pw2", "avif-e2e-password"); q("#lf").requestSubmit();
    await until("#d-toolbar"); return true; })()`);
  // Record the page's set_preview calls: the shell makes AVIF/ICO/TIFF itself (WIC); only the SVG comes to the page.
  await c.evaluate(`(() => { window.__csp = []; addEventListener("securitypolicyviolation", (e) => __csp.push(e.violatedDirective + " " + e.blockedURI)); window.__sp = []; const sp = DS.setPreview; DS.setPreview = async (it, p) => { window.__sp.push({ name: it.name, mime: it.mime, type: p.thumb.type, w: p.width, h: p.height }); return sp.call(DS, it, p); }; return 1; })()`);
  const all = tiff ? [...files, tiff] : files;
  await c.evaluate(`DS.shell("test_drop", ${J({ paths: all })})`);
  const r = await c.evaluate(`(async () => {
    const t = performance.now();
    while ((HMUI.S.list || []).length < ${all.length} && performance.now() - t < 60000) await new Promise(r => setTimeout(r, 50));
    // What the items looked like as soon as they were in the list: the shell's previews are there already; the SVG waits for the page.
    const atAdd = HMUI.S.list.map((i) => ({ name: i.name, mime: i.mime, has_thumb: i.has_thumb, w: i.width, h: i.height }));
    while (HMUI.S.list.some((i) => !i.has_thumb) && performance.now() - t < 60000) await new Promise(r => setTimeout(r, 300));
    await new Promise(r => setTimeout(r, 1500));
    const cards = [...document.querySelectorAll(".card img")].filter((i) => /gl\\.localhost\\/p\\//.test(i.src) && i.complete && i.naturalWidth > 0).length;
    return { set: window.__sp, csp: window.__csp, cards, atAdd, items: HMUI.S.list.map((i) => ({ name: i.name, mime: i.mime, has_thumb: i.has_thumb, w: i.width, h: i.height })) }; })()`);
  check(r.atAdd.length === all.length, "added", r.atAdd.length);
  const atAddSvg = r.atAdd.find((i) => i.mime === "image/svg+xml");
  check(r.atAdd.filter((i) => i.mime !== "image/svg+xml").every((i) => i.has_thumb), "every picture but the SVG has a preview as it is added (WIC, before the page shows a card)", r.atAdd);
  check(atAddSvg && !atAddSvg.has_thumb, "the SVG is added without one (the shell has no decoder for it)", atAddSvg);
  check(r.items.every((i) => i.has_thumb), "every picture keeps its preview", r.items);
  check(r.set.length === 1 && r.set[0].name === "made" && r.set[0].mime === "image/svg+xml" && r.set[0].type === "image/png" && r.set[0].w === 240 && r.set[0].h === 160, "only the SVG was made by the page (one set_preview, PNG with its own size)", r.set);
  check(r.cards === all.length, "the grid shows them from gl://p/", r.cards);
  check(r.csp.length === 0, "no CSP violation (img-src allows blob: and gl.localhost)", r.csp);
  if (tiff) check(r.items.some((i) => i.mime === "image/tiff" && i.has_thumb && i.w === 320 && i.h === 200), "the TIFF gets a preview too (the page never tries it)", r.items.find((i) => i.mime === "image/tiff"));
  const made = r.items.find((i) => i.name === "made" && i.mime === "image/avif");
  if (made) check(made.has_thumb && made.w === 1200 && made.h === 800, "the AVIF gets a preview and its own size is recorded", made);
  const madeSvg = r.items.find((i) => i.name === "made" && i.mime === "image/svg+xml");
  if (madeSvg) check(madeSvg.has_thumb && madeSvg.w === 240 && madeSvg.h === 160, "the SVG gets a preview and its own size is recorded", madeSvg);
  c.close();
} finally {
  try { execFileSync("taskkill", ["/T", "/F", "/PID", String(p.pid)], { stdio: "ignore" }); } catch {}
  for (let i = 0; i < 30; i++) { await sleep(500); try { fs.rmSync(TMP, { recursive: true, force: true }); break; } catch {} }
  console.log(fs.existsSync(TMP) ? "left behind: " + TMP : "temporary files removed");
}
console.log(fails ? `${fails} failed` : "e2e-avif: all passed");
process.exit(fails ? 1 : 0);
