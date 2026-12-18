// The isolated PDF render frame (web/pdf-frame.html + web/pdf-frame.js, parent web/js/4e-pdf.js) in
// headless Edge, served with the deployed `_headers` CSP.
//
// The PDF samples are built in memory at run time and passed to the page over CDP (nothing is written
// to disk): a two-page Korean text PDF printed by Edge from a test HTML page, a small PDF that loads a
// predefined CMap, a link PDF, and a PDF with the CVE-2024-4367 FontMatrix shape (the payload is
// assembled from split strings; it only posts a marker message if a vulnerable pdf.js evaluated it).
//
// Checks: open -> ready{pages}, render and first-page thumb PNG size, the Korean page paints pixels;
// inside the frame indexedDB, localStorage and parent.document/parent globals are refused (opaque
// origin, sandbox="allow-scripts" only); the CVE-2024-4367 shape has no effect outside the frame (no
// dialogs, no marker message, no CSP violation); CMap bytes come through the parent; only http(s)
// links are handed to the parent. Run:
//   node web/tests/pdf_frame.mjs [browser.exe] [--port N] [--dist <built web dir>]
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const arg = (k, d) => { const i = argv.indexOf("--" + k); return i >= 0 ? argv[i + 1] : d; };
let fails = 0;
const check = (ok, what, got) => {
  console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 700)));
  if (!ok) fails++;
  return ok;
};
const J = JSON.stringify;

// ---------------------------------------------------------------- PDFs made in memory
/** A minimal PDF object writer: objects are 1-indexed strings or Buffers. */
function buildPdf(objs, root) {
  let out = Buffer.from("%PDF-1.4\n", "latin1");
  const offs = [];
  for (let i = 1; i <= objs.length; i++) {
    offs[i] = out.length;
    out = Buffer.concat([out, Buffer.from(`${i} 0 obj\n`, "latin1"), typeof objs[i - 1] === "string" ? Buffer.from(objs[i - 1], "latin1") : objs[i - 1], Buffer.from("\nendobj\n", "latin1")]);
  }
  const xref = out.length;
  let tail = `xref\n0 ${objs.length + 1}\n0000000000 65535 f \n`;
  for (let i = 1; i <= objs.length; i++) tail += String(offs[i]).padStart(10, "0") + " 00000 n \n";
  tail += `trailer\n<< /Size ${objs.length + 1} /Root ${root} 0 R >>\nstartxref\n${xref}\n%%EOF\n`;
  return Buffer.concat([out, Buffer.from(tail, "latin1")]);
}
const pdfString = (s) => "(" + s.replace(/([()\\])/g, "\\$1") + ")";
const streamObj = (bytes, extra = "") => {
  const b = Buffer.isBuffer(bytes) ? bytes : Buffer.from(bytes, "latin1");
  const head = Buffer.from(`<< /Length ${b.length}${extra ? " " + extra : ""} >>\nstream\n`, "latin1");
  return Buffer.concat([head, b, Buffer.from("\nendstream", "latin1")]);
};

/** A small PDF with a link on the page (https) and an unsafe one (javascript: must be ignored). */
function linkPdf() {
  const content = "BT /F1 14 Tf 20 20 Td (Link page) Tj ET\n";
  return buildPdf([
    "<< /Type /Catalog /Pages 2 0 R >>",
    "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Annots [6 0 R 7 0 R] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>",
    streamObj(content),
    `<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>`,
    `<< /Type /Annot /Subtype /Link /Rect [20 80 120 120] /Border [0 0 0] /A << /S /URI /URI ${pdfString("https://example.com/ok")} >> >>`,
    `<< /Type /Annot /Subtype /Link /Rect [20 20 220 60] /Border [0 0 0] /A << /S /URI /URI ${pdfString("javascript:parent.postMessage('evil','*')")} >> >>`,
  ], 1);
}

/** A Type0 PDF with a predefined Korean CMap: the frame must ask the parent for the CMap bytes. */
function cmapPdf() {
  const content = "BT /F1 24 Tf 20 100 Td <D55C> Tj ET\n";
  return buildPdf([
    "<< /Type /Catalog /Pages 2 0 R >>",
    "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>",
    streamObj(content),
    "<< /Type /Font /Subtype /Type0 /BaseFont /TestCJK /Encoding /UniKS-UCS2-H /DescendantFonts [6 0 R] >>",
    "<< /Type /Font /Subtype /CIDFontType0 /BaseFont /TestCJK /CIDSystemInfo << /Registry (Adobe) /Ordering (Korea1) /Supplement 2 >> /FontDescriptor 7 0 R /DW 1000 >>",
    "<< /Type /FontDescriptor /FontName /TestCJK /Flags 4 /FontBBox [0 0 500 700] /ItalicAngle 0 /Ascent 700 /Descent -200 /CapHeight 700 /StemV 80 >>",
  ], 1);
}

// A tiny Type1 font program (PFA): a square glyph; no FontMatrix in its header, so the font
// dictionary's FontMatrix is what the renderer uses (the CVE-2024-4367 condition).
function encNum(v) {
  if (v >= -107 && v <= 107) return [v + 139];
  if (v >= 108 && v <= 1131) { const x = v - 108; return [247 + (x >> 8), x & 255]; }
  if (v <= -108 && v >= -1131) { const x = -v - 108; return [251 + (x >> 8), x & 255]; }
  return [255, (v >> 24) & 255, (v >> 16) & 255, (v >> 8) & 255, v & 255];
}
function type1Encrypt(data, key) {
  const C1 = 52845, C2 = 22719;
  let r = key, out = [];
  for (let i = 0; i < 4; i++) { out.push(0); r = ((0 + r) * C1 + C2) & 0xffff; }
  for (const p of data) { const c = (p ^ (r >> 8)) & 0xff; out.push(c); r = ((c + r) * C1 + C2) & 0xffff; }
  return out;
}
function type1Pfa() {
  // 100 0 hsbw 0 0 rmoveto 100 0 rlineto 0 100 rlineto -100 0 rlineto closepath endchar
  const glyph = [...encNum(100), ...encNum(0), 13, ...encNum(0), ...encNum(0), 21, ...encNum(100), ...encNum(0), 5, ...encNum(0), ...encNum(100), 5, ...encNum(-100), ...encNum(0), 5, 9, 14];
  const eNot = type1Encrypt(glyph, 4330), eA = type1Encrypt(glyph, 4330);
  const header = [
    "%!PS-AdobeFont-1.0: TestFont 1.0", "11 dict begin", "/FontName /TestFont def", "/FontType 1 def",
    "/FontBBox {0 0 500 700} readonly def", "currentdict end", "currentfile eexec", "",
  ].join("\n");
  const body = [
    "dup /Private 8 dict dup begin", "/lenIV 4 def", "/CharStrings 2 dict dup begin",
    `/.notdef ${eNot.length} RD ${String.fromCharCode(...eNot)} ND`,
    `/A ${eA.length} RD ${String.fromCharCode(...eA)} ND`,
    "end end", "readonly put", "noaccess put", "dup /FontName get exch definefont pop", "mark currentfile closefile", "",
  ].join("\n");
  const enc = type1Encrypt(Array.from(Buffer.from(body, "latin1")), 55665);
  const hex = enc.map((b) => b.toString(16).padStart(2, "0")).join("");
  const bytes = Buffer.concat([Buffer.from(header, "latin1"), Buffer.from(hex + "\n0000000000000000\ncleartomark\n", "latin1")]);
  return { bytes, length1: Buffer.byteLength(header, "latin1") };
}

/**
 * A PDF with the CVE-2024-4367 FontMatrix shape: a Type1 font whose dictionary FontMatrix has a string
 * element, painted through a pattern so an old pdf.js compiled the glyph path with new Function. The
 * string is assembled here from pieces; it only posts "cve-4367" to the parent if something evaluates it.
 */
function cveShapePdf() {
  const payload = "6); parent.post" + "Message(" + "'cve-" + "4367','*'"; // old template appends ");"
  const matrix = "[1 2 3 4 5 " + pdfString(payload) + "]";
  const font = type1Pfa();
  const content = "/Pattern cs /P1 scn\nBT /F1 24 Tf 20 100 Td (A) Tj ET\n";
  const pattern = "0 0 1 rg 0 0 5 5 re f\n";
  const fontFile = streamObj(font.bytes, `/Length1 ${font.length1}`);
  return buildPdf([
    "<< /Type /Catalog /Pages 2 0 R >>",
    "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Resources << /Font << /F1 6 0 R >> /Pattern << /P1 5 0 R >> >> >>",
    streamObj(content),
    `<< /Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << >> /Length ${pattern.length} >>\nstream\n${pattern}\nendstream`,
    `<< /Type /Font /Subtype /Type1 /BaseFont /TestFont /FirstChar 65 /LastChar 65 /Widths [500] /FontDescriptor 7 0 R /FontMatrix ${matrix} >>`,
    "<< /Type /FontDescriptor /FontName /TestFont /Flags 32 /FontBBox [0 0 500 700] /ItalicAngle 0 /Ascent 700 /Descent -200 /CapHeight 700 /StemV 80 /FontFile 8 0 R >>",
    fontFile,
  ], 1);
}

// ---------------------------------------------------------------- build and serve
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-pdf-frame-"));
let OUT = arg("dist", "");
if (!OUT) {
  OUT = path.join(tmp, "dist");
  const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${OUT}`], { encoding: "utf8" });
  if (r.status !== 0) { console.error(r.stderr || r.stdout); process.exit(1); }
}
console.log("the policies");
const headers = fs.readFileSync(path.join(OUT, "_headers"), "utf8");
const csp = (headers.match(/Content-Security-Policy: (.*)/) || [])[1] || "";
check(/script-src [^;]*\bblob:/.test(csp) && /worker-src [^;]*\bblob:/.test(csp), "_headers: PDF frame needs blob: scripts and workers", csp.slice(0, 200));
check(/(^|; )frame-src 'self' /.test(csp), "_headers: frame-src allows this site's PDF frame", csp.slice(0, 400));
check(/frame-ancestors 'self'/.test(csp), "_headers: frame-ancestors allows this site only", csp.slice(-120));
const tauri = JSON.parse(fs.readFileSync(path.join(ROOT, "desktop-tauri", "tauri.conf.json"), "utf8")).app.security.csp;
check(/\bblob:/.test(tauri["script-src"]) && /\bblob:/.test(tauri["worker-src"]) && /'self'/.test(tauri["frame-src"]) && /'self'/.test(tauri["connect-src"]), "tauri.conf.json: the desktop CSP allows the PDF frame too", tauri);

const srv = await serveDist(OUT, +arg("port", 0) || 0);
let br = null;
try {
  br = await browser({ exe: EXE, profile: path.join(tmp, "profile"), base: srv.base });
  const t = await br.tab();
  await t.go("/");
  check(await t.until(`typeof pdfOpen === "function" && typeof pdfThumb === "function" && !!document.querySelector("#app")`, 20000), "the app (parent page) is up");
  await t.js(`(() => {
    const box = document.createElement("div");
    box.id = "pdf-box";
    box.style.cssText = "position:fixed;left:0;top:0;width:420px;height:460px;z-index:99999;background:#fff";
    document.body.appendChild(box);
    window.__msgSpy = [];
    addEventListener("message", (e) => { if (typeof e.data === "string") __msgSpy.push(e.data); });
    window.__fetchlog = [];
    const of = window.fetch;
    window.fetch = (...a) => { __fetchlog.push(String(a[0])); return of.apply(window, a); };
    return true;
  })()`);

  // ---- helpers -------------------------------------------------------------
  const putBytes = async (buf) => {
    await t.js(`window.__bytes = Uint8Array.from(atob(${J(buf.toString("base64"))}), (c) => c.charCodeAt(0)).buffer; true`);
  };
  const openInPage = async (opts = {}) => {
    await t.js(`(() => {
      window.__state = {}; window.__links = []; window.__pw = []; window.__errors = [];
      window.__h = pdfOpen(window.__bytes, {
        parent: document.getElementById("pdf-box"),
        onLink: (u) => __links.push(u),
        onPassword: (w) => __pw.push(w),
        onError: (c) => __errors.push(c),
        ...${J(opts)},
      });
      window.__h.ready.then((r) => { __state.ready = r; }, (e) => { __state.err = String((e && e.message) || e); });
      return true;
    })()`);
    await t.until(`!!window.__state.ready || !!window.__state.err`, 20000);
    return JSON.parse(await t.js(`JSON.stringify(window.__state)`));
  };
  const iframeTargetIds = async () => new Set((((await br.send("Target.getTargets")).result || {}).targetInfos || []).filter((x) => x.type === "iframe").map((x) => x.targetId));
  const attachIframe = async (known) => {
    let target = null;
    for (let i = 0; i < 80 && !target; i++) {
      const infos = ((await br.send("Target.getTargets")).result || {}).targetInfos || [];
      const found = infos.filter((x) => x.type === "iframe" && (x.url === "about:srcdoc" || /\/pdf-frame\.html/.test(x.url || "")) && !(known && known.has(x.targetId)));
      target = found[found.length - 1] || null;
      if (!target) await wait(100);
    }
    if (!target) throw new Error("no pdf-frame target");
    const sid = (await br.send("Target.attachToTarget", { targetId: target.targetId, flatten: true })).result.sessionId;
    await br.send("Runtime.enable", {}, sid);
    return sid;
  };
  const ev = async (sid, expression) => {
    const r = await br.send("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true }, sid);
    const x = r.result || {};
    if (x.exceptionDetails) throw new Error(x.exceptionDetails.exception?.description || x.exceptionDetails.text);
    return x.result && x.result.value;
  };
  const closeHandle = async () => {
    await t.js(`(() => { if (window.__h) window.__h.close(); window.__h = null; return true; })()`);
    await wait(150);
  };

  // ---- (a) a Korean text PDF printed by Edge, open/ready/thumb/render, isolation ----
  console.log("Korean PDF (printed by Edge from a test page, in memory)");
  const t2 = await br.tab();
  const html = `<!doctype html><html><head><meta charset="utf-8"><style>body{font-family:sans-serif} h1{font-size:36px} .p2{page-break-before:always}</style></head><body><h1>한국어 PDF 시험</h1><p>이 페이지는 한글 텍스트가 들어 있는 시험용 PDF입니다. Gleanash PDF 격리 렌더 프레임을 확인합니다.</p><p>English text alongside 한국어.</p><div class="p2"><h1>둘째 쪽</h1><p>두 번째 페이지의 내용입니다.</p></div></body></html>`;
  const f2 = (await t2.s("Page.getFrameTree")).result.frameTree.frame.id;
  await t2.s("Page.setDocumentContent", { frameId: f2, html });
  await wait(400);
  const printed = await t2.s("Page.printToPDF", { printBackground: false, paperWidth: 8.5, paperHeight: 11, marginTop: 0.5, marginBottom: 0.5, marginLeft: 0.5, marginRight: 0.5 });
  const koreanPdf = Buffer.from(printed.result.data, "base64");
  check(koreanPdf.length > 5000 && koreanPdf.slice(0, 5).toString() === "%PDF-", "a Korean PDF is made in memory", koreanPdf.length);
  await putBytes(koreanPdf);
  const beforeKoreanTargets = await iframeTargetIds();
  const st = await openInPage({ title: "korean" });
  check(st.ready && st.ready.pages === 2, "ready {pages: 2}", st);
  const iframeAttrs = await t.js(`(() => { const f = document.querySelector("#pdf-box iframe"); if (!f) return null; const s = f.getAttribute("srcdoc") || ""; return { sandbox: f.getAttribute("sandbox"), src: f.getAttribute("src"), title: s.includes("Gleanash PDF"), script: (s.match(/pdf-frame-[0-9a-f]+\\.js/) || [""])[0], ref: f.getAttribute("referrerpolicy") }; })()`);
  check(!!iframeAttrs && iframeAttrs.sandbox === "allow-scripts" && iframeAttrs.src === null && iframeAttrs.title && /^pdf-frame-[0-9a-f]+\.js$/.test(iframeAttrs.script), "the frame is sandbox=\"allow-scripts\" only (web/pdf-frame.html through srcdoc)", iframeAttrs);
  const sid = await attachIframe(beforeKoreanTargets);
  await ev(sid, `(() => { window.__csp = []; addEventListener("securitypolicyviolation", (e) => __csp.push(e.violatedDirective + " " + e.blockedURI)); return true; })()`);

  const iso = JSON.parse(await ev(sid, `JSON.stringify((() => {
    const out = { origin: window.origin, parentIsOther: window !== window.parent };
    try { indexedDB.open("probe"); out.indexedDB = "opened"; } catch (e) { out.indexedDB = e.name; }
    try { localStorage.setItem("probe", "1"); out.localStorage = "set"; } catch (e) { out.localStorage = e.name; }
    try { sessionStorage.setItem("probe", "1"); out.sessionStorage = "set"; } catch (e) { out.sessionStorage = e.name; }
    try { out.parentDocument = String(parent.document.title); } catch (e) { out.parentDocument = e.name; }
    try { out.parentStorage = String(parent.localStorage.getItem("probe")); } catch (e) { out.parentStorage = e.name; }
    try { out.parentGlobal = typeof parent.pdfOpen; } catch (e) { out.parentGlobal = e.name; }
    try { out.topGlobal = typeof top.HCore; } catch (e) { out.topGlobal = e.name; }
    return out;
  })())`));
  check(iso.origin === "null" && iso.parentIsOther, "opaque origin (window.origin \"null\") inside the frame", iso);
  check(iso.indexedDB === "SecurityError" && iso.localStorage === "SecurityError" && iso.sessionStorage === "SecurityError", "indexedDB, localStorage and sessionStorage are blocked in the frame", iso);
  check(iso.parentDocument === "SecurityError" && iso.parentStorage === "SecurityError" && iso.parentGlobal === "SecurityError" && iso.topGlobal === "SecurityError", "parent/top DOM, storage and globals are blocked in the frame", iso);

  await t.js(`window.__thumb = null; window.__h.thumb(160).then(async (b) => { const dv = new DataView(await b.arrayBuffer()); window.__thumb = { size: b.size, type: b.type, w: dv.getUint32(16), h: dv.getUint32(20) }; }, (e) => { window.__thumb = { err: String((e && e.message) || e) }; }); true`);
  check(await t.until(`!!window.__thumb`, 15000), "thumb answers");
  const thumb = JSON.parse(await t.js(`JSON.stringify(window.__thumb)`));
  check(thumb.type === "image/png" && thumb.size > 500 && thumb.w === 160 && Math.abs(thumb.h - Math.round(160 * 792 / 612)) <= 2, "first-page thumb is a PNG 160 × 207 (letter page at 160 px)", thumb);

  await t.js(`window.__rend = null; window.__h.render(1, 300).then((r) => { window.__rend = r; }, (e) => { window.__rend = { err: String((e && e.message) || e) }; }); true`);
  check(await t.until(`!!window.__rend`, 15000), "render answers");
  const rend = JSON.parse(await t.js(`JSON.stringify(window.__rend)`));
  check(rend.page === 1 && rend.width === 300 && Math.abs(rend.height - 300 * 792 / 612) < 0.5 && rend.pixelWidth >= 300 && rend.pixelHeight >= Math.round(rend.height), "rendered{page:1} at 300 px (letter ratio)", rend);
  const dark = await ev(sid, `(() => { const c = document.getElementById("page"); const d = c.getContext("2d").getImageData(0, 0, c.width, c.height).data; let n = 0; for (let i = 0; i < d.length; i += 4) if (d[i] < 128) n++; return n; })()`);
  check(dark > 100, "the Korean page painted text pixels into the frame's canvas", dark);
  check(await ev(sid, `JSON.stringify(window.__csp)`) === "[]", "no CSP violation inside the frame after thumb/render");
  check(await t.js(`JSON.stringify(__csp)`) === "[]", "no CSP violation in the page after thumb/render");

  await t.js(`window.__one = null; pdfThumb(window.__bytes, 120).then(async (b) => { const dv = new DataView(await b.arrayBuffer()); window.__one = { size: b.size, type: b.type, w: dv.getUint32(16), h: dv.getUint32(20) }; }, (e) => { window.__one = { err: String((e && e.message) || e) }; }); true`);
  check(await t.until(`!!window.__one`, 15000), "pdfThumb answers");
  const one = JSON.parse(await t.js(`JSON.stringify(window.__one)`));
  check(one.type === "image/png" && one.w === 120 && Math.abs(one.h - Math.round(120 * 792 / 612)) <= 2, "pdfThumb(bytes, 120) → PNG 120 × 155", one);
  check(await t.js(`document.querySelectorAll("iframe").length === 1`), "pdfThumb closed its frame (only the open handle's frame is left)");
  await closeHandle();
  check(await t.js(`document.querySelectorAll("#pdf-box iframe").length === 0`), "closing the handle removes the frame");

  // ---- CMap bytes come through the parent ----
  console.log("CMap asset through the parent");
  await t.js(`window.__fetchlog = []; true`);
  await putBytes(cmapPdf());
  const cst = await openInPage({ title: "cmap" });
  check(!!cst.ready && cst.ready.pages === 1, "the Type0 PDF opens", cst);
  await t.js(`window.__rend = null; window.__h.render(1, 100).then((r) => { window.__rend = r; }, (e) => { window.__rend = { err: String((e && e.message) || e) }; }); true`);
  check(await t.until(`!!window.__rend`, 15000), "the Type0 PDF renders");
  const fetches = JSON.parse(await t.js(`JSON.stringify(window.__fetchlog)`));
  check(fetches.some((u) => /\/assets\/pdfjs-[0-9a-f]+\/cmaps\/UniKS-UCS2-H\.bcmap$/.test(u)), "the frame asked the parent for the Korean CMap (UniKS-UCS2-H.bcmap)", fetches.filter((u) => u.includes("cmaps")));
  await closeHandle();

  // ---- links: only http(s) is handed to the parent ----
  console.log("links");
  const beforeLinkTargets = await iframeTargetIds();
  await putBytes(linkPdf());
  const lst = await openInPage({ title: "links" });
  check(!!lst.ready && lst.ready.pages === 1, "the link PDF opens", lst);
  await t.js(`window.__rend = null; window.__h.render(1, 200).then((r) => { window.__rend = r; }, (e) => { window.__rend = { err: String((e && e.message) || e) }; }); true`);
  check(await t.until(`!!window.__rend`, 15000), "the link PDF renders");
  const sid2 = await attachIframe(beforeLinkTargets);
  const linkCount = await ev(sid2, `document.querySelectorAll("#links .link").length`);
  check(linkCount === 1, "only the https link becomes a clickable overlay (javascript: is dropped)", linkCount);
  await ev(sid2, `(() => { const a = document.querySelector("#links .link"); if (a) a.click(); return true; })()`);
  await t.until(`window.__links.length > 0`, 5000);
  const links = JSON.parse(await t.js(`JSON.stringify(window.__links)`));
  check(J(links) === J(["https://example.com/ok"]), "link{url} carries the http(s) link to the parent", links);
  check(!/evil/.test(await t.js(`JSON.stringify(__msgSpy)`)), "no javascript: URL reached the parent");
  check(await ev(sid2, `location.href`) === "about:srcdoc", "the frame did not navigate");
  await closeHandle();

  // ---- (c) CVE-2024-4367 FontMatrix shape: no effect outside the frame ----
  console.log("CVE-2024-4367 FontMatrix shape (built in memory)");
  const cvePdf = cveShapePdf();
  check(cvePdf.includes(Buffer.from("FontMatrix")) && cvePdf.includes(Buffer.from("cve-")), "the sample PDF has the FontMatrix payload shape in memory", cvePdf.length);
  await t.js(`window.__msgSpy = []; window.__sentinel = "ok"; window.__dialogsBefore = 0; true`);
  const dialogsBefore = t.dialogs.length;
  const beforeCveTargets = await iframeTargetIds();
  await putBytes(cvePdf);
  const cst2 = await openInPage({ title: "cve-shape" });
  check(!!cst2.ready && cst2.ready.pages === 1, "the FontMatrix-shape PDF opens", cst2);
  const sid3 = await attachIframe(beforeCveTargets);
  await ev(sid3, `(() => { window.__csp = []; addEventListener("securitypolicyviolation", (e) => __csp.push(e.violatedDirective + " " + e.blockedURI)); return true; })()`);
  await t.js(`window.__rend = null; window.__h.render(1, 100).then((r) => { window.__rend = r; }, (e) => { window.__rend = { err: String((e && e.message) || e) }; }); true`);
  check(await t.until(`!!window.__rend`, 15000), "the FontMatrix-shape PDF renders (or fails safely)");
  await wait(500);
  check(t.dialogs.length === dialogsBefore, "no JavaScript dialog opened", t.dialogs.length - dialogsBefore);
  check(JSON.parse(await t.js(`JSON.stringify(window.__msgSpy)`)).every((m) => m !== "cve-4367"), "the payload did not run (no cve-4367 postMessage)", await t.js(`JSON.stringify(window.__msgSpy)`));
  check((await t.js(`window.__sentinel`)) === "ok" && (await t.js(`typeof window.__pdfjs_pwn`)) === "undefined" && (await t.js(`document.title`)) === "Gleanash Go", "the parent page is unchanged");
  check((await t.js(`JSON.stringify(__csp)`)) === "[]", "no CSP violation in the parent page");
  check((await ev(sid3, `JSON.stringify(window.__csp)`)) === "[]", "no CSP violation in the frame");
  check((await ev(sid3, `location.href`)) === "about:srcdoc", "the frame is still the PDF frame");
  await closeHandle();

  // ---- offline PWA: the shell cache holds the frame and pdf.js, and the app still renders a PDF ----
  console.log("offline PWA");
  check(await t.until(`(async () => { if (!("serviceWorker" in navigator)) return false; await navigator.serviceWorker.ready; return !!navigator.serviceWorker.controller; })()`, 30000), "the service worker controls the page");
  check(await t.until(`(async () => {
    const keys = (await caches.keys()).filter((k) => k.startsWith("gleanash-shell-"));
    if (!keys.length) return false;
    const names = (await (await caches.open(keys[0])).keys()).map((r) => new URL(r.url).pathname);
    return names.includes("/pdf-frame.html") && names.some((n) => /\\/assets\\/pdfjs-[0-9a-f]+\\/pdf\\.min\\.mjs$/.test(n)) && names.some((n) => /\\/cmaps\\/UniKS-UCS2-H\\.bcmap$/.test(n));
  })()`, 30000), "the offline shell holds the PDF frame, pdf.js and the CMaps");
  await t.s("Network.enable");
  await t.s("Network.emulateNetworkConditions", { offline: true, latency: 0, downloadThroughput: 0, uploadThroughput: 0 });
  await t.s("Page.navigate", { url: srv.base + "/" });
  check(await t.until(`typeof pdfOpen === "function" && typeof pdfThumb === "function" && document.readyState === "complete"`, 20000), "the app loads offline from the shell");
  const offlinePdf = linkPdf();
  await t.js(`(() => {
    const box = document.createElement("div");
    box.id = "pdf-box";
    box.style.cssText = "position:fixed;left:0;top:0;width:300px;height:300px;z-index:99999;background:#fff";
    document.body.appendChild(box);
    window.__bytes = Uint8Array.from(atob(${J(offlinePdf.toString("base64"))}), (c) => c.charCodeAt(0)).buffer;
    window.__state = {};
    window.__h = pdfOpen(window.__bytes, { parent: box });
    window.__h.ready.then((r) => { __state.ready = r; }, (e) => { __state.err = String((e && e.message) || e); });
    return true;
  })()`);
  const offSettled = await t.until(`!!window.__state.ready || !!window.__state.err`, 20000);
  const offState = JSON.parse(await t.js(`JSON.stringify(window.__state)`));
  check(offSettled && offState.ready && offState.ready.pages === 1, "offline: the frame opens the PDF (ready {pages: 1})", offState);
  if (offState.ready) {
    await t.js(`window.__thumb = null; window.__h.thumb(80).then(async (b) => { const dv = new DataView(await b.arrayBuffer()); window.__thumb = { w: dv.getUint32(16), h: dv.getUint32(20), type: b.type }; }, (e) => { window.__thumb = { err: String((e && e.message) || e) }; }); true`);
    check(await t.until(`!!window.__thumb`, 15000), "offline: thumb answers");
    check(JSON.parse(await t.js(`JSON.stringify(window.__thumb)`)).w === 80, "offline: first-page thumb is 80 px wide");
  }
  await t.js(`window.__h.close(); window.__h = null; true`);
  await t.js(`JSON.stringify(__csp)`).then((v) => check(v === "[]", "no CSP violation after the offline reload", v));

  await t2.close();
  check((await t.js(`JSON.stringify(__csp)`)) === "[]", "no CSP violation in the page at the end");
  check(t.errors.length === 0, "no script error in the page", t.errors.slice(0, 3));
} catch (e) {
  console.error(e);
  fails++;
} finally {
  if (br) await br.close();
  srv.close();
  await rmrf(tmp);
}
console.log(fails ? `\n${fails} FAILED` : "\nall passed");
process.exit(fails ? 1 : 0);
