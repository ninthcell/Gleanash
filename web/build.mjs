// Builds the web app (PWA) as a static site for Cloudflare Pages:
// translations put in front of the scripts, core.wasm (crate wasm/, built
// here with cargo), a build fingerprint, an install manifest per language,
// icons from packaging/icon, plus the Pages `_headers` file.
//   node web/build.mjs [--relay=wss://relay.example.com] [--out=web/dist] [--wasm=prebuilt.wasm] [--dev-create] [--locked]
// `--locked` builds core.wasm with `cargo --locked` (packaging/build-release.ps1).
// `--dev-create` makes a test build: its first screen can also start a new library
//A build without it can only connect.
// The relay origin can also come from the GLEANASH_RELAY environment
// variable; it goes into the app as GLEANASH_RELAY (the default relay). It is no
// longer in the Content-Security-Policy: `connect-src` allows any `wss:` so a
// user's own relay works. Plain Node, no dependencies.
import crypto from "node:crypto";
import zlib from "node:zlib";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { buildWasm } from "./wasm.mjs";

const WEB = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.join(WEB, "..");
const arg = (name) => (process.argv.find((a) => a.startsWith(`--${name}=`)) || "").slice(name.length + 3);
const OUT = path.resolve(arg("out") || path.join(WEB, "dist"));
const DEV_CREATE = process.argv.includes("--dev-create");
const read = (p) => fs.readFileSync(path.join(ROOT, p), "utf8");
const bytes = (p) => fs.readFileSync(path.join(ROOT, p));
const sha = (...parts) => { const h = crypto.createHash("sha256"); for (const p of parts) { h.update(p); h.update("\0"); } return h.digest("hex"); };
/** `s.replace(a, b)` that fails the build when `a` is not there (the sources changed). */
const must = (s, a, b, what) => {
  if (!(typeof a === "string" ? s.includes(a) : a.test(s))) throw new Error(`build.mjs: ${what}: pattern not found: ${a}`);
  return s.replace(a, b);
};

// ---------------------------------------------------------------- relay origin
const relay = (arg("relay") || process.env.GLEANASH_RELAY || "").trim().replace(/\/+$/, "");
// ws:// is accepted only for a relay on this machine (local tests, relay/test/dev.mjs).
if (relay && !/^wss:\/\/[a-z0-9.-]+(:\d+)?$/i.test(relay) && !/^ws:\/\/(127\.0\.0\.1|localhost)(:\d+)?$/i.test(relay)) {
  console.error(`relay must be an origin like wss://relay.example.com (got "${relay}")`);
  process.exit(2);
}

// ---------------------------------------------------------------- core.wasm
// The shared Rust core (wasm/ → gleanash-core), built with cargo (web/wasm.mjs),
// or a prebuilt file (--wasm=… / GLEANASH_WASM_FILE) where there is no Rust.
function wasmBytes() {
  const pre = arg("wasm") || process.env.GLEANASH_WASM_FILE;
  if (pre) return fs.readFileSync(path.resolve(pre));
  try { return buildWasm({ locked: process.argv.includes("--locked") }); } catch (e) { console.error(e.message); process.exit(3); }
}
const WASM = wasmBytes();

// ---------------------------------------------------------------- sources
// One script, so later files may use earlier ones.
const JS_FILES = ["0-i18n.js", "0-crypto.js", "0-core.js", "0-qr.js", "0-zoom.js", "net.js", "1-core.js", "1a-memdb.js", "1a-store.js", "1a-publicpc.js", "1b-relay.js", "1b-session.js", "1c-sync.js", "1d-syncapp.js", "1e-member.js", "1f-devices.js", "1f-source.js", "1f-appsource.js", "1g-tauri.js", "2-main.js", "3-sheets.js", "4-viewer.js", "4a-stream.js", "4b-range.js", "4c-player.js", "4d-lhvc.js", "4e-pdf.js", "5-upload.js", "5b-clipboard.js", "5c-install.js", "5d-devices.js", "5e-sync.js", "5f-tabs.js", "5g-safety.js", "5h-video.js", "5h-lanhelp.js", "5i-contest.js", "5i-publicpc.js", "5j-demo.js", "5j-demoui.js", "5k-app.js", "7-desktop.js", "7b-eagle.js", "7c-backup.js", "7c-restore.js", "7d-transfer.js", "7e-update.js", "7f-plain.js", "7g-colorpick.js", "7h-datepick.js", "8-board.js", "8a-board-edit.js", "8b-board-layout.js", "8c-board-thumb.js", "8d-board-add.js", "8e-board-text.js", "8f-board-crop.js", "6a-pair-camera.js", "6-boot.js"];
const unlisted = fs.readdirSync(path.join(WEB, "js")).filter((f) => f.endsWith(".js") && !JS_FILES.includes(f));
if (unlisted.length) throw new Error(`build.mjs: add ${unlisted.join(", ")} to JS_FILES`);
// Code between `//#dev-create begin` and `//#dev-create end` is only in a --dev-create build.
const DEV_CREATE_BLOCK = /^[ \t]*\/\/#dev-create begin\r?\n[\s\S]*?^[ \t]*\/\/#dev-create end\r?\n/gm;
const JS = JS_FILES.map((f) => {
  const src = read(`web/js/${f}`);
  return DEV_CREATE ? src : src.replace(DEV_CREATE_BLOCK, "");
});
const INDEX = read("web/index.html"), STYLE = read("web/style.css"), SW = read("web/sw.js"), MANIFEST = read("web/manifest.webmanifest");
// The vendored decoder is exactly jsQR 1.4.0's dist/jsQR.js from npm (hashed with LF line ends:
// a checkout may turn them into CRLF). Change the number only together with the file, from the package.
const JSQR_SHA256 = "bc40c8a15196236b2314db0856f72ca0b49980cd5413b8c852a7349f5fee0859";
const JSQR = read("web/vendor/jsqr/jsQR.js");
const jsqrSha = crypto.createHash("sha256").update(JSQR.replaceAll("\r\n", "\n")).digest("hex");
if (jsqrSha !== JSQR_SHA256) throw new Error(`build.mjs: web/vendor/jsqr/jsQR.js is not the pinned jsQR 1.4.0 (sha256 ${jsqrSha})`);
const QR_DECODER = `/*! jsQR 1.4.0\n${read("web/vendor/jsqr/LICENSE")}\n*/\n${JSQR}`;
// The PDF renderer is pdfjs-dist 6.5.438's legacy build (web/vendor/pdfjs/SHA256SUMS pins every shipped
// file; the manifest itself is pinned here). pdf.js's minimum supported browsers assume the legacy build
// (Chrome 125, Firefox ESR, Safari 18); our range includes older iOS Safari, so the legacy files are used.
const PDFJS_SHA256SUMS_SHA256 = "c1a293b91c1d5aa784de64c6634af8a2257a00286bdaf186e1257e01b404f546";
const PDFJS_DIR = path.join(WEB, "vendor", "pdfjs");
const PDFJS_SUMS = fs.readFileSync(path.join(PDFJS_DIR, "SHA256SUMS"), "utf8").replace(/\r\n/g, "\n");
const pdfSumsSha = crypto.createHash("sha256").update(PDFJS_SUMS).digest("hex");
if (pdfSumsSha !== PDFJS_SHA256SUMS_SHA256) throw new Error(`build.mjs: web/vendor/pdfjs/SHA256SUMS is not the pinned pdfjs-dist 6.5.438 manifest (sha256 ${pdfSumsSha})`);
const PDFJS_FILES = PDFJS_SUMS.split("\n").filter(Boolean).map((line) => {
  const m = /^([0-9a-f]{64})  ((?:cmaps|standard_fonts|wasm)\/[A-Za-z0-9_.-]+|pdf\.min\.mjs|pdf\.worker\.min\.mjs)$/.exec(line);
  if (!m) throw new Error(`build.mjs: bad web/vendor/pdfjs/SHA256SUMS line: ${line}`);
  const [, want, rel] = m;
  let body = fs.readFileSync(path.join(PDFJS_DIR, rel));
  if (rel.endsWith(".mjs")) body = Buffer.from(body.toString("utf8").replace(/\r\n/g, "\n"), "utf8");
  const got = crypto.createHash("sha256").update(body).digest("hex");
  if (got !== want) throw new Error(`build.mjs: web/vendor/pdfjs/${rel} sha256 ${got}, expected ${want}`);
  return { rel, body };
});
const PDF_BYTES = PDFJS_FILES.reduce((n, f) => n + f.body.length, 0);
const FRAME = read("web/pdf-frame.html"), FRAME_JS_SRC = read("web/pdf-frame.js");
// The open-source notice (tools/licenses.mjs writes the file; 설정 / 더 보기 → 오픈소스 라이선스 loads it as a script).
const LICENSES = `window.GLEANASH_LICENSES = ${JSON.stringify(JSON.parse(read("web/third-party-licenses.json")))};\n`;
const CATALOG_TEXT = read("i18n/strings.json");
const CATALOG = JSON.parse(CATALOG_TEXT);
const ICON_SVG = read("packaging/icon/icon.svg");
const ICONS = { "icon-256.png": bytes("packaging/icon/icon-256.png"), "icon-512.png": bytes("packaging/icon/icon-512.png"), "icon-maskable-512.png": bytes("packaging/icon/icon-maskable-512.png"), "favicon.ico": bytes("packaging/icon/icon-64.png") };
// The program version from the root Cargo.toml [package] section.
const cargoVersion = (read("Cargo.toml").match(/^\[package\][^[]*?^\s*version\s*=\s*"([^"]+)"/m) || [, "0"])[1];

// ---------------------------------------------------------------- fingerprint
// Everything that ends up in the site, so any change gives a new fingerprint:
// new asset names (caches bust), a new service worker (the update offer) and
// a new number in the menu and on the first screen to compare builds with.
const fp = sha(INDEX, STYLE, SW, MANIFEST, CATALOG_TEXT, ICON_SVG, ...Object.values(ICONS), relay, DEV_CREATE ? "dev-create" : "", WASM, QR_DECODER, LICENSES, PDFJS_SUMS, FRAME, FRAME_JS_SRC, ...JS).slice(0, 12);
const V = `${cargoVersion}-${fp}`;

// ---------------------------------------------------------------- files
const files = new Map(); // path in the site -> contents

const CORE = `/assets/core-${sha(WASM).slice(0, 10)}.wasm`;
files.set(CORE, WASM);
const QR = `/assets/jsqr-${sha(QR_DECODER).slice(0, 10)}.js`;
files.set(QR, QR_DECODER);
const PDF_BASE = `/assets/pdfjs-${pdfSumsSha.slice(0, 10)}/`;
for (const { rel, body } of PDFJS_FILES) files.set(PDF_BASE + rel, body);
const FRAME_JS = `/assets/pdf-frame-${sha(FRAME_JS_SRC).slice(0, 10)}.js`;
files.set(FRAME_JS, FRAME_JS_SRC);
files.set("/pdf-frame.html", must(FRAME, "/pdf-frame.js?v={{V}}", FRAME_JS, "pdf-frame.html script").replaceAll("{{V}}", V));
const LIC = `/assets/licenses-${sha(LICENSES).slice(0, 10)}.js`;
files.set(LIC, LICENSES);
const appJs = `"use strict";\n// Gleanash ${V}\nconst I18N = ${CATALOG_TEXT.trim()};\n/** Relay origin (wss://…) chosen at build time; empty when none was given. */\nconst GLEANASH_RELAY = ${JSON.stringify(relay)};\n/** The core (crate wasm/), fingerprinted. */\nconst GLEANASH_WASM = ${JSON.stringify(CORE)};\nconst GLEANASH_QR_DECODER = ${JSON.stringify(QR)};\n/** The vendored pdf.js files (fingerprinted directory); web/js/4e-pdf.js loads them. */\nconst GLEANASH_PDF = ${JSON.stringify(PDF_BASE)};\n/** The isolated PDF frame page (web/pdf-frame.html, sandbox="allow-scripts"). */\nconst GLEANASH_PDF_FRAME = "/pdf-frame.html";\n/** The open-source notice (web/third-party-licenses.json as a script), loaded when its screen opens. */\nconst GLEANASH_LICENSES_JS = ${JSON.stringify(LIC)};\n/** A test build (--dev-create): the first screen can start a new library. A deploy build cannot. */\nconst GLEANASH_DEV_CREATE = ${DEV_CREATE};\n${JS.join("\n")}`;
const APP = `/assets/app-${sha(appJs).slice(0, 10)}.js`;
const CSS = `/assets/style-${sha(STYLE).slice(0, 10)}.css`;
files.set(APP, appJs);
files.set(CSS, STYLE);

let index = INDEX;
index = must(index, "/app.js?v={{V}}", APP, "index.html script");
index = must(index, "/style.css?v={{V}}", CSS, "index.html stylesheet");
index = must(index, '<link rel="manifest" href="/manifest.webmanifest">', '<link rel="manifest" href="/manifest-en.webmanifest" data-per-lang>', "index.html manifest");
index = must(index, '<link rel="apple-touch-icon" href="/icon-192.png">', `<link rel="apple-touch-icon" href="/icon-256.png?v=${V}">`, "index.html touch icon");
files.set("/index.html", index.replaceAll("{{V}}", V));

const shellAssets = [APP, CSS, CORE, QR, FRAME_JS, "/pdf-frame.html", "/icon.svg", "/icon-256.png", ...PDFJS_FILES.map((f) => PDF_BASE + f.rel)];
files.set("/sw.js", must(SW, /^const ASSETS = .*$/m, `const ASSETS = ${JSON.stringify(shellAssets)};`, "sw.js ASSETS").replaceAll("{{V}}", V));

// One manifest per language: there is no server to read Accept-Language any
// more, so the page links the manifest of its own language (0-i18n.js).
const tr = (lang, ko) => {
  if (lang === "ko") return ko;
  const row = CATALOG[ko];
  const s = row && (row[lang] || row.en);
  if (!s) throw new Error(`build.mjs: no translation of "${ko}"`);
  return s;
};
for (const lang of ["ko", "en", "ja", "zh"]) {
  const m = JSON.parse(MANIFEST
    .replace('"{{NAME}}"', JSON.stringify(tr(lang, "Gleanash Go")))
    .replace('"{{DESCRIPTION}}"', JSON.stringify(tr(lang, "내 이미지 스크랩북 — 다른 앱에서 공유해서 바로 저장")))
    .replace('"{{RECENT}}"', JSON.stringify(tr(lang, "최근 추가")))
    .replace('"{{UPLOAD}}"', JSON.stringify(tr(lang, "올리기")))
    .replace("{{LANG}}", lang === "zh" ? "zh-CN" : lang));
  m.icons = [
    { src: "/icon-256.png", sizes: "256x256", type: "image/png", purpose: "any" },
    { src: "/icon-512.png", sizes: "512x512", type: "image/png", purpose: "any" },
    { src: "/icon-maskable-512.png", sizes: "512x512", type: "image/png", purpose: "maskable" },
    { src: "/icon-maskable.svg", sizes: "any", type: "image/svg+xml", purpose: "maskable" },
    { src: "/icon.svg", sizes: "any", type: "image/svg+xml", purpose: "any" },
  ];
  // The build version in each icon URL: browsers and Safari keep an installed
  // app's icon by URL, so an unchanged URL would keep the old picture.
  for (const i of m.icons) i.src += `?v=${V}`;
  for (const s of m.shortcuts || []) s.icons = [{ src: `/icon-256.png?v=${V}`, sizes: "256x256", type: "image/png" }];
  const text = JSON.stringify(m, null, 2) + "\n";
  files.set(`/manifest-${lang}.webmanifest`, text);
  if (lang === "en") files.set("/manifest.webmanifest", text);
}

// Icons: the app icon from packaging/icon; the maskable one is full-bleed (no
// rounded corners: the OS applies its own mask). A launcher mask may cut the
// bottom, so its black floor is taller (20% instead of 14.3%). The mark is
// scaled about the top edge: the slash stays flush with the top as in the
// logo, and the G's lowest point (856.615 in icon.svg) lands exactly on the
// new floor line, so the tangent where the G meets the floor keeps its shape.
const MASK_FLOOR = 800;
const MASK_SCALE = MASK_FLOOR / 856.615;
files.set("/icon.svg", ICON_SVG);
let maskable = must(ICON_SVG, '<g clip-path="url(#rounded)">', '<g>', "maskable icon");
maskable = must(maskable, '<rect y="856.615" width="1000" height="143.385" fill="#000"/>', `<rect y="${MASK_FLOOR}" width="1000" height="${1000 - MASK_FLOOR}" fill="#000"/>`, "maskable icon floor");
maskable = must(maskable, '<rect width="1000" height="856.615" fill="#fabb55"/>', `<rect width="1000" height="${MASK_FLOOR}" fill="#fabb55"/>`, "maskable icon field");
maskable = must(maskable, '<path d="', `<g transform="translate(500 0) scale(${MASK_SCALE}) translate(-500 0)"><path d="`, "maskable icon safe zone");
maskable = must(maskable, 'Z" fill="#000"/>', 'Z" fill="#000"/></g>', "maskable icon end");
files.set("/icon-maskable.svg", maskable);
for (const [name, b] of Object.entries(ICONS)) files.set("/" + name, b);
// The Go demo's content: `web/demo/` as `/demo/`. Not in the service worker's shell (`shellAssets`
// above): only a person who opens the demo downloads it. The desktop app does not embed it (desktop-tauri/build.rs).
const DEMO_DIR = path.join(WEB, "demo");
for (const name of fs.existsSync(DEMO_DIR) ? fs.readdirSync(DEMO_DIR).sort() : []) {
  const f = path.join(DEMO_DIR, name);
  if (fs.statSync(f).isFile() && !name.startsWith(".") && !name.endsWith(".md")) files.set("/demo/" + name, fs.readFileSync(f));
}
files.set("/robots.txt", "User-agent: *\nDisallow: /\n");
files.set("/version.json", JSON.stringify({ version: V }) + "\n");

// ---------------------------------------------------------------- Cloudflare Pages headers
// Scripts only from this site ('wasm-unsafe-eval' lets core.wasm compile; it
// does not allow eval of JavaScript). Inline style attributes are
// used throughout the UI, so styles allow 'unsafe-inline'. Pictures are shown
// from decrypted blob: URLs. Network: this site, any secure WebSocket (`wss:`),
// so a user can use their own relay (the build's relay is only the app default;
// a local-test `ws://127.0.0.1` relay is added: plain ws is not `wss:`), and any
// `https:` address, so a picture dragged in from a web page can be fetched from
// its site.
// What blocks exfiltration is no script injection (`script-src`); plain http:
// and ws: stay closed. WebRTC data channels are not governed by CSP.
// `blob:` in script-src and worker-src is for the sandboxed PDF frame (web/pdf-frame.html): in its opaque
// origin pdf.js is imported from a blob: URL and its worker is a blob worker; the parent page never needs it.
// `frame-src 'self'` allows that frame page (and the embedded players of link items, made only when ▶ is pressed).
const csp = [
  "default-src 'none'",
  "script-src 'self' 'wasm-unsafe-eval' blob:",
  "style-src 'self' 'unsafe-inline'",
  "img-src 'self' blob: data:",
  "media-src 'self' blob:",
  "frame-src 'self' https://www.youtube-nocookie.com https://player.bilibili.com https://player.vimeo.com https://platform.twitter.com",
  // A `ws://127.0.0.1` relay (local tests, never a deploy) is plain ws, which `wss:` does not cover.
  `connect-src 'self' wss:${relay.startsWith("ws://") ? " " + relay : ""} https:`,
  "worker-src 'self' blob:",
  "manifest-src 'self'",
  "base-uri 'none'",
  "form-action 'self'",
  // 'self' (not 'none'): the app frames its own sandboxed PDF page (/pdf-frame.html); nothing else may frame it.
  "frame-ancestors 'self'",
  "object-src 'none'",
].join("; ");
const noCache = "no-cache";
const rule = (paths, cache) => paths.map((p) => `${p}
  Cache-Control: ${cache}
`).join("");
files.set("/_headers", `# Generated by web/build.mjs (${V}). Cloudflare Pages joins repeated headers
# with commas, so Cache-Control is set by exactly one rule per path.
/*
  Content-Security-Policy: ${csp}
  X-Content-Type-Options: nosniff
  Referrer-Policy: no-referrer
  Cross-Origin-Opener-Policy: same-origin
  Permissions-Policy: camera=(self), microphone=(), geolocation=(), payment=(), usb=()
  X-Robots-Tag: noindex

/assets/*
  Cache-Control: public, max-age=31536000, immutable

${rule([...files.keys()].filter((p) => p === "/index.html" || p === "/pdf-frame.html" || p === "/sw.js" || p === "/version.json" || p.endsWith(".webmanifest")).concat(["/"]), noCache)}
${rule([...files.keys()].filter((p) => p.startsWith("/icon") || p === "/favicon.ico"), "public, max-age=86400")}`);

// ---------------------------------------------------------------- write
// Only files whose bytes changed are written, and files no longer built are removed:
// desktop-tauri/build.rs has rerun-if-changed=../web/dist, so rewriting an unchanged
// dist would rebuild gleanash-desktop (tools/sweep.mjs builds it before every gui run).
const want = new Set([...files.keys()].map((p) => path.join(OUT, p)));
const prune = (d) => {
  for (const e of fs.existsSync(d) ? fs.readdirSync(d, { withFileTypes: true }) : []) {
    const f = path.join(d, e.name);
    if (e.isDirectory()) { prune(f); if (!fs.readdirSync(f).length) fs.rmdirSync(f); }
    else if (!want.has(f)) fs.rmSync(f, { force: true });
  }
};
prune(OUT);
for (const [p, body] of files) {
  const f = path.join(OUT, p);
  const buf = Buffer.isBuffer(body) ? body : Buffer.from(body);
  if (fs.existsSync(f) && fs.statSync(f).isFile() && fs.readFileSync(f).equals(buf)) continue;
  fs.mkdirSync(path.dirname(f), { recursive: true });
  fs.writeFileSync(f, buf);
}
const gz = zlib.gzipSync(WASM, { level: 9 }).length;
console.log(`Gleanash web ${V} -> ${path.relative(process.cwd(), OUT) || "."} (${files.size} files${relay ? ", relay " + relay : ", no relay origin set"}${DEV_CREATE ? ", DEV-CREATE test build" : ""}; core.wasm ${WASM.length} B, ${gz} B gzipped; app.js ${Buffer.byteLength(appJs)} B; pdfjs ${PDF_BYTES} B)`);
