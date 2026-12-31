// The PDF slide in the viewer (web/js/4-viewer.js, 4e-pdf.js, pdf-frame.js), in headless Edge with
// the app as deployed (web/build.mjs, CSP, service worker) and a real Gleanash Go library.
// The PDFs are built in memory at run time (nothing is written to disk).
//
// Checks: opening a 300-page PDF from the grid; the page counter "n / 300" and the go-to-page input;
// continuous scrolling renders only the visible pages plus a little and frees far canvases, with
// placeholders keeping the scroll height; zoom re-renders at a higher resolution; buttons and keys
// (PageUp/PageDown/Home/End) scroll inside the PDF without moving to another item, while left/right
// (arrows and a horizontal swipe) still move between items; the bar's shape (the video bar's capsule) and
// how it comes and goes with the viewer's controls (a tap, a scroll to read, find keeping it; the mouse
// handed on for the desktop); reading position get/goto; the fetch
// progress when the cache does not hold the original; a broken PDF's message and save button; a
// password-protected PDF's prompt; a link inside a PDF asks first and then opens; and opening a PDF
// from a mood board. `--shots=<dir>` saves a screenshot of the viewer.
//
//   node web/tests/pdf_viewer.mjs [browser.exe] [--port N] [--dist dir] [--shots dir]
import crypto from "node:crypto";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const arg = (k, d) => { const i = argv.indexOf("--" + k); return i >= 0 ? argv[i + 1] : d; };
const SHOTS = arg("shots", "");
if (SHOTS) fs.mkdirSync(SHOTS, { recursive: true });
const PW = "pdf viewer test password";
const J = JSON.stringify;
let fails = 0;
const check = (ok, what, got) => {
  console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 700)));
  if (!ok) fails++;
  return ok;
};

// ---------------------------------------------------------------- PDFs made in memory
function buildPdf(objs, root, extra = "") {
  let out = Buffer.from("%PDF-1.4\n", "latin1");
  const offs = [];
  for (let i = 1; i <= objs.length; i++) {
    offs[i] = out.length;
    out = Buffer.concat([out, Buffer.from(`${i} 0 obj\n`, "latin1"), typeof objs[i - 1] === "string" ? Buffer.from(objs[i - 1], "latin1") : objs[i - 1], Buffer.from("\nendobj\n", "latin1")]);
  }
  const xref = out.length;
  let tail = `xref\n0 ${objs.length + 1}\n0000000000 65535 f \n`;
  for (let i = 1; i <= objs.length; i++) tail += String(offs[i]).padStart(10, "0") + " 00000 n \n";
  tail += `trailer\n<< /Size ${objs.length + 1} /Root ${root} 0 R ${extra}>>\nstartxref\n${xref}\n%%EOF\n`;
  return Buffer.concat([out, Buffer.from(tail, "latin1")]);
}
const pdfString = (s) => "(" + s.replace(/([()\\])/g, "\\$1") + ")";
const streamObj = (bytes, extra = "") => {
  const b = Buffer.isBuffer(bytes) ? bytes : Buffer.from(bytes, "latin1");
  return Buffer.concat([Buffer.from(`<< /Length ${b.length}${extra ? " " + extra : ""} >>\nstream\n`, "latin1"), b, Buffer.from("\nendstream", "latin1")]);
};

/** A letter-size PDF with `n` pages, one shared content stream (each page has a frame and text). */
function manyPagesPdf(n) {
  const content = "0.15 0.35 0.75 rg 72 72 468 560 re S\n0 0 0 rg\nBT /F1 24 Tf 72 700 Td (Gleanash PDF page) Tj ET\n";
  const kids = [];
  for (let i = 0; i < n; i++) kids.push(`${i + 3} 0 R`);
  const objs = [
    "<< /Type /Catalog /Pages 2 0 R >>",
    `<< /Type /Pages /Kids [${kids.join(" ")}] /Count ${n} >>`,
  ];
  const contentNo = n + 3, fontNo = n + 4;
  for (let i = 0; i < n; i++) objs.push(`<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents ${contentNo} 0 R /Resources << /Font << /F1 ${fontNo} 0 R >> >> >>`);
  objs.push(streamObj(content));
  objs.push("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
  return buildPdf(objs, 1);
}

/** A one-page PDF with an https link annotation and a javascript: one (must be ignored). */
function linkPdf() {
  const content = "BT /F1 14 Tf 20 20 Td (Link page) Tj ET\n";
  return buildPdf([
    "<< /Type /Catalog /Pages 2 0 R >>",
    "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Annots [6 0 R 7 0 R] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>",
    streamObj(content),
    "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    `<< /Type /Annot /Subtype /Link /Rect [20 80 120 120] /Border [0 0 0] /A << /S /URI /URI ${pdfString("https://example.com/ok")} >> >>`,
    `<< /Type /Annot /Subtype /Link /Rect [20 20 220 60] /Border [0 0 0] /A << /S /URI /URI ${pdfString("javascript:parent.postMessage('evil','*')")} >> >>`,
  ], 1);
}

const PDF_PAD = Buffer.from([0x28, 0xbf, 0x4e, 0x5e, 0x4e, 0x75, 0x8a, 0x41, 0x64, 0x00, 0x4e, 0x56, 0xff, 0xfa, 0x01, 0x08,
  0x2e, 0x2e, 0x00, 0xb6, 0xd0, 0x68, 0x3e, 0x80, 0x2f, 0x0c, 0xa9, 0xfe, 0x64, 0x53, 0x69, 0x7a]);
const rc4 = (key, data) => {
  const S = Array.from({ length: 256 }, (_, i) => i);
  let j = 0;
  for (let i = 0; i < 256; i++) { j = (j + S[i] + key[i % key.length]) & 255; [S[i], S[j]] = [S[j], S[i]]; }
  const out = Buffer.alloc(data.length);
  let x = 0; j = 0;
  for (let n = 0; n < data.length; n++) {
    x = (x + 1) & 255; j = (j + S[x]) & 255; [S[x], S[j]] = [S[j], S[x]];
    out[n] = data[n] ^ S[(S[x] + S[j]) & 255];
  }
  return out;
};
const md5 = (b) => crypto.createHash("md5").update(b).digest();
const padPw = (pw) => Buffer.concat([Buffer.from(pw, "latin1"), PDF_PAD]).subarray(0, 32);
/** A PDF with the standard security handler R2 (RC4, 40-bit) and user password "secret". */
function passwordPdf(user = "secret", owner = "owner") {
  const O = rc4(md5(padPw(owner)), padPw(user));
  const P = Buffer.alloc(4); P.writeInt32LE(-4);
  const ID = Buffer.alloc(16, 0x2a);
  const key = md5(Buffer.concat([padPw(user), O, P, ID])).subarray(0, 5);
  const U = rc4(key, PDF_PAD);
  const hex = (b) => "<" + b.toString("hex") + ">";
  return buildPdf([
    "<< /Type /Catalog /Pages 2 0 R >>",
    "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << >> >>",
    streamObj(""),
    `<< /Filter /Standard /V 1 /R 2 /O ${hex(O)} /U ${hex(U)} /P -4 >>`,
  ], 1, `/Encrypt 5 0 R /ID [${hex(ID)} ${hex(ID)}] `);
}
const brokenPdf = () => Buffer.from("%PDF-1.4\nthis file is not a readable PDF\n", "latin1");

// ---------------------------------------------------------------- build and serve
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-pdfviewer-"));
let OUT = arg("dist", "");
if (!OUT) {
  OUT = path.join(tmp, "dist");
  const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${OUT}`], { encoding: "utf8" });
  if (r.status !== 0) { console.error(r.stderr || r.stdout); process.exit(1); }
}
const srv = await serveDist(OUT, +arg("port", 0) || 0);
let br = null;
try {
  const pdfBytes = manyPagesPdf(300);
  check(pdfBytes.length > 1000 && pdfBytes.slice(0, 5).toString() === "%PDF-", "a 300-page PDF is made in memory", pdfBytes.length);
  const B64 = {
    big: pdfBytes.toString("base64"),
    link: linkPdf().toString("base64"),
    password: passwordPdf().toString("base64"),
    broken: brokenPdf().toString("base64"),
  };
  br = await browser({ exe: EXE, profile: path.join(tmp, "profile"), base: srv.base });
  const t = await br.tab();
  await t.s("Emulation.setDeviceMetricsOverride", { width: 430, height: 860, deviceScaleFactor: 1, mobile: false });
  await t.go("/");
  check(await t.until(`!!document.querySelector("#w-create")`, 20000), "first screen");
  await t.js(`document.querySelector("#w-create").click()`);
  await t.js(`document.querySelector("#lib-name").value = "PDF 보기"; document.querySelector("#pw").value = ${J(PW)}; document.querySelector("#pw2").value = ${J(PW)}; document.querySelector("#lb").click()`);
  check(await t.until(`!!document.querySelector("#fab")`, 60000), "library created");
  check(await t.until(`!!navigator.serviceWorker.controller`, 30000), "the service worker controls the page");

  const addPdf = async (name, b64) => t.js(`(async () => {
    const bytes = Uint8Array.from(atob(${J(b64)}), (c) => c.charCodeAt(0));
    const file = new File([bytes], ${J(name)}, { type: "application/pdf" });
    const id = await addLocalFile(file, {}, null);
    await refreshLib();
    S.view = "all"; S.sort = "added"; refresh();
    return id;
  })()`);
  const addPicture = async (name) => t.js(`(async () => {
    const cv = document.createElement("canvas"); cv.width = 320; cv.height = 240;
    const g = cv.getContext("2d"); g.fillStyle = "hsl(40 65% 50%)"; g.fillRect(0, 0, 320, 240); g.fillStyle = "#fff"; g.font = "bold 40px sans-serif"; g.fillText("next", 40, 140);
    const blob = await new Promise((r) => cv.toBlob(r, "image/png"));
    const id = await DS.addFile(new File([blob], ${J(name)}, { type: "image/png" }), {});
    await refreshLib();
    S.view = "all"; S.sort = "added"; refresh();
    return id;
  })()`);

  const bigId = await addPdf("big.pdf", B64.big);
  const picId = await addPicture("neighbour.png");
  check(!!bigId && !!picId, "the 300-page PDF and a neighbouring picture are in the library", [bigId, picId]);
  // (the first-page preview queue may open its own offscreen frame for the visible card: let it finish)
  await wait(1200);

  const shot = async (name) => {
    if (!SHOTS) return;
    await t.js(`(() => { const x = document.querySelector("#toast"); if (x) x.classList.remove("show"); return true; })()`);
    await wait(450);
    const r = await t.s("Page.captureScreenshot", { format: "png" });
    fs.writeFileSync(path.join(SHOTS, name + ".png"), Buffer.from(r.result.data, "base64"));
  };

  // ---- attaching to the viewer's PDF frame -----------------------------------
  const frames = async () => (((await br.send("Target.getTargets")).result || {}).targetInfos || []).filter((x) => x.type === "iframe" && (x.url === "about:srcdoc" || /\/pdf-frame\.html/.test(x.url || "")));
  const fev = async (sid, expression) => {
    const r = await br.send("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true }, sid);
    const x = r.result || {};
    if (x.exceptionDetails) throw new Error(x.exceptionDetails.exception?.description || x.exceptionDetails.text);
    return x.result && x.result.value;
  };
  let frameSid = null;
  const attachViewerFrame = async (ms = 15000) => {
    const end = Date.now() + ms;
    while (Date.now() < end) {
      for (const f of await frames()) {
        let sid;
        try {
          sid = (await br.send("Target.attachToTarget", { targetId: f.targetId, flatten: true })).result.sessionId;
          await br.send("Runtime.enable", {}, sid);
          if (await fev(sid, `!!document.getElementById("scroll")`)) { frameSid = sid; return sid; }
        } catch (_) { /* gone */ }
      }
      await wait(100);
    }
    throw new Error("no viewer pdf frame");
  };
  const funtil = async (sid, expr, ms = 15000) => {
    const end = Date.now() + ms;
    while (Date.now() < end) {
      try { if (await fev(sid, expr)) return true; } catch (_) { /* reloading */ }
      await wait(100);
    }
    return false;
  };
  const closeViewer = async () => { await t.js(`closeAll(); true`); await t.until(`!document.querySelector(".viewer")`, 5000); await wait(120); frameSid = null; };
  const openOn = async (id) => {
    await t.js(`openViewer(S.list.findIndex((x) => x.id === ${J(id)})); true`);
    check(await t.until(`!!document.querySelector(".viewer") && document.querySelector(".viewer").dataset.id === ${J(id)}`, 8000), "the viewer opens on the item");
  };

  // ---------------------------------------------------------------- 1. open, counter, continuous pages, controls
  console.log("1: opening the 300-page PDF in the viewer");
  await openOn(bigId);
  check(await t.until(`!document.querySelector("#v-pdf").hidden && document.querySelector("#v-pdf-total").textContent === "300"`, 30000), "the PDF bar shows the page count 300");
  const sid = await attachViewerFrame();
  check(await t.until(`(async () => (await S.viewerPdf.get()) !== null)()`, 5000), "S.viewerPdf.get() answers");
  let pos = await t.js(`S.viewerPdf.get()`);
  check(pos && pos.page === 1 && Math.abs(pos.zoom - 1) < 0.001 && pos.offset >= 0 && pos.offset <= 1, "reading position starts at page 1, zoom 1", pos);
  check(await t.js(`document.querySelector("#v-pdf-page").value === "1"`), "the page input shows 1");
  check(await funtil(sid, `document.querySelectorAll("#pages .pg").length === 300`), "the frame has 300 page-sized slots");
  check(await funtil(sid, `document.querySelectorAll("#pages .pg canvas").length > 0`), "visible pages render canvases");
  await funtil(sid, `document.querySelectorAll("#pages .pg.loaded canvas").length > 0 && [...document.querySelectorAll("#pages .pg canvas")].some((c) => { const d = c.getContext("2d").getImageData(0, 0, c.width, c.height).data; for (let i = 0; i < d.length; i += 4) if (d[i] < 200 || d[i + 1] < 200) return true; return false; })`, 15000);
  const layout = await fev(sid, `(() => { const s = document.getElementById("scroll"); const p = document.querySelector("#pages .pg"); const r = p.getBoundingClientRect(); return { vw: s.clientWidth, vh: s.clientHeight, pw: r.width, ph: r.height, ar: r.height / r.width, h: s.scrollHeight, w: s.scrollWidth }; })()`);
  check(layout && Math.abs(layout.ar - 792 / 612) < 0.03 && layout.ph <= layout.vh - 176 + 1 && layout.pw <= layout.vw + 1 && layout.h > layout.vh * 20, "the page fits the height on this narrow screen and the pages scroll as one tall column", layout);
  // A wide window: 100 % is the height fit, narrower than the frame and centred.
  await t.s("Emulation.setDeviceMetricsOverride", { width: 1100, height: 860, deviceScaleFactor: 1, mobile: false });
  const wideExpr = `(() => { const s = document.getElementById("scroll"); const r = document.querySelector("#pages .pg").getBoundingClientRect(); const sr = s.getBoundingClientRect(); return { vw: s.clientWidth, vh: s.clientHeight, pw: r.width, ph: r.height, left: r.left - sr.left }; })()`;
  check(await funtil(sid, `(() => { const s = document.getElementById("scroll"); const r = document.querySelector("#pages .pg").getBoundingClientRect(); return Math.abs(r.height - Math.floor((s.clientHeight - 176) / (792 / 612)) * (792 / 612)) <= 2; })()`, 8000), "in a wide window 100% fits the page height");
  const wide = await fev(sid, wideExpr);
  check(wide && wide.ph <= wide.vh - 176 + 1 && wide.ph >= wide.vh - 176 - 2 && wide.pw < wide.vw && Math.abs(wide.left - (wide.vw - wide.pw) / 2) <= 2, "…narrower than the frame and centred", wide);
  // A desktop window resized shorter only: the height fit follows the new height.
  await t.s("Emulation.setDeviceMetricsOverride", { width: 1100, height: 760, deviceScaleFactor: 1, mobile: false });
  check(await funtil(sid, `(() => { const s = document.getElementById("scroll"); const r = document.querySelector("#pages .pg").getBoundingClientRect(); return Math.abs(r.height - Math.floor((s.clientHeight - 176) / (792 / 612)) * (792 / 612)) <= 2; })()`, 8000), "a height-only desktop resize refits the page height");
  await t.s("Emulation.setDeviceMetricsOverride", { width: 1100, height: 860, deviceScaleFactor: 1, mobile: false });
  check(await funtil(sid, `(() => { const s = document.getElementById("scroll"); const r = document.querySelector("#pages .pg").getBoundingClientRect(); return Math.abs(r.height - Math.floor((s.clientHeight - 176) / (792 / 612)) * (792 / 612)) <= 2; })()`, 8000), "…and back to the taller window again");
  await t.s("Emulation.setDeviceMetricsOverride", { width: 430, height: 860, deviceScaleFactor: 1, mobile: false });
  check(await funtil(sid, `(() => { const s = document.getElementById("scroll"); const r = document.querySelector("#pages .pg").getBoundingClientRect(); return Math.abs(r.width - s.clientWidth) <= 1; })()`, 8000), "a narrow portrait window fits the width instead");
  await wait(300);
  const canvases0 = await fev(sid, `document.querySelectorAll("#pages .pg canvas").length`);
  check(typeof canvases0 === "number" && canvases0 > 0 && canvases0 <= 16, "at the top the live canvases are bounded", canvases0);
  await shot("viewer-pdf");

  // ---------------------------------------------------------------- 2. go to page, zoom, position API
  console.log("2: go to page, zoom, reading position");
  await t.js(`(() => { const i = document.querySelector("#v-pdf-page"); i.value = "150"; i.dispatchEvent(new Event("change", { bubbles: true })); return true; })()`);
  check(await t.until(`(async () => { const p = await S.viewerPdf.get(); return !!p && p.page === 150; })()`, 8000), "the go-to-page input moves to page 150");
  check(await t.until(`document.querySelector("#v-pdf-page").value === "150"`, 4000), "the page input shows 150");
  await funtil(sid, `document.querySelectorAll("#pages .pg canvas").length > 0 && document.querySelectorAll("#pages .pg")[149].classList.contains("loaded")`, 15000);
  const at150 = await fev(sid, `(() => { const pgs = document.querySelectorAll("#pages .pg"); return { loaded: pgs[149].classList.contains("loaded"), farCanvas: !!pgs[0].querySelector("canvas"), farH: pgs[0].getBoundingClientRect().height, canvases: document.querySelectorAll("#pages canvas").length }; })()`);
  check(at150.loaded && !at150.farCanvas && at150.farH > 100 && at150.canvases <= 16, "page 150 renders while page 1's canvas is freed (its placeholder keeps its size)", at150);
  const back = await t.js(`S.viewerPdf.goto({ page: 5, offset: 0.5, zoom: 2 })`);
  const pos2 = await t.js(`S.viewerPdf.get()`);
  check(back && pos2 && pos2.page === 5 && Math.abs(pos2.offset - 0.5) < 0.02 && Math.abs(pos2.zoom - 2) < 0.001, "goto({page:5, offset:0.5, zoom:2}) and get() agree", pos2);
  check(await funtil(sid, `(() => { const c = [...document.querySelectorAll("#pages .pg canvas")].find((x) => x.closest(".pg").dataset.page === "5"); return !!c && c.width >= ${Math.round(layout.vw * 1.8)}; })()`, 15000), "zooming in re-renders the visible page at a higher resolution (canvas pixels)");
  const zoomUi = await t.js(`({ pct: document.querySelector("#v-pdf-pct").textContent, out: document.querySelector("#v-pdf-out").disabled })`);
  check(zoomUi.pct === "200%" && zoomUi.out === false, "the zoom control shows 200%", zoomUi);
  await t.js(`document.querySelector("#v-pdf-out").click(); true`);
  check(await t.until(`(async () => Math.abs((await S.viewerPdf.get()).zoom - 1.6) < 0.001)()`, 8000), "the zoom out button steps below 200%");
  await t.js(`S.viewerPdf.goto({ page: 1, offset: 0, zoom: 0.5 })`);
  check(await t.until(`(async () => Math.abs((await S.viewerPdf.get()).zoom - 0.5) < 0.001)()`, 8000), "goto accepts a zoom below 100%");
  check(await funtil(sid, `(() => { const c = [...document.querySelectorAll("#pages .pg canvas")].find((x) => x.closest(".pg").dataset.page === "1"); return !!c && c.width <= ${Math.round(layout.vw * 0.55)}; })()`, 15000), "a zoomed-out page renders smaller (canvas pixels)");
  await t.js(`S.viewerPdf.goto({ page: 1, offset: 0, zoom: 0.12 })`);
  check(await t.until(`(async () => Math.abs((await S.viewerPdf.get()).zoom - 0.12) < 0.001)()`, 8000), "goto reaches just above 10%");
  await t.js(`document.querySelector("#v-pdf-out").click(); true`);
  check(await t.until(`(async () => Math.abs((await S.viewerPdf.get()).zoom - 0.1) < 0.001 && document.querySelector("#v-pdf-out").disabled)()`, 8000), "the zoom out button stops at 10% and disables");
  check(await t.js(`S.viewerPdf.goto({ page: 1, offset: 0, zoom: 0.05 }).then(() => "ok", (e) => e.name)`) === "RangeError", "a zoom below 10% is refused");
  await t.js(`S.viewerPdf.goto({ page: 1, offset: 0, zoom: 0.5 })`);
  await fev(sid, `(() => {
    const s = document.getElementById("scroll"), r = s.getBoundingClientRect();
    s.dispatchEvent(new MouseEvent("dblclick", { button: 0, clientX: r.left + 200, clientY: r.top + 420, bubbles: true, cancelable: true }));
    return true;
  })()`);
  check(await t.until(`(async () => Math.abs((await S.viewerPdf.get()).zoom - 1) < 0.001)()`, 8000), "a double click on a zoomed-out PDF resets to fit width");
  await t.js(`document.querySelector("#v-pdf-pct").click(); true`);
  check(await t.until(`(async () => { const p = await S.viewerPdf.get(); return Math.abs(p.zoom - 1) < 0.001; })()`, 8000), "the zoom button resets to 100% (the height fit)");
  await t.js(`S.viewerPdf.goto({ page: 1, offset: 0, zoom: 1 })`);
  await wait(200);
  await fev(sid, `(() => {
    const s = document.getElementById("scroll");
    s.dispatchEvent(new WheelEvent("wheel", { deltaY: -400, ctrlKey: true, clientX: 200, clientY: 420, bubbles: true, cancelable: true }));
    return true;
  })()`);
  check(await t.until(`(async () => (await S.viewerPdf.get()).zoom > 1.05)()`, 8000), "ctrl+wheel zooms inside the PDF");
  await fev(sid, `(() => {
    const s = document.getElementById("scroll"), r = s.getBoundingClientRect();
    s.dispatchEvent(new MouseEvent("dblclick", { button: 0, clientX: r.left + 200, clientY: r.top + 420, bubbles: true, cancelable: true }));
    return true;
  })()`);
  check(await t.until(`(async () => Math.abs((await S.viewerPdf.get()).zoom - 1) < 0.001)()`, 8000), "a double click resets the zoom");
  await fev(sid, `(() => {
    const s = document.getElementById("scroll");
    const mk = (type, id, x, y) => new PointerEvent(type, { bubbles: true, cancelable: true, pointerId: id, pointerType: "touch", isPrimary: id === 11, clientX: x, clientY: y });
    s.dispatchEvent(mk("pointerdown", 11, 150, 420));
    s.dispatchEvent(mk("pointerdown", 12, 250, 420));
    s.dispatchEvent(mk("pointermove", 12, 300, 420));
    s.dispatchEvent(mk("pointerup", 11, 150, 420));
    s.dispatchEvent(mk("pointerup", 12, 300, 420));
    return true;
  })()`);
  check(await t.until(`(async () => (await S.viewerPdf.get()).zoom > 1.2)()`, 8000), "two fingers apart zoom the PDF");
  await fev(sid, `(() => {
    const s = document.getElementById("scroll"), r = s.getBoundingClientRect();
    s.dispatchEvent(new MouseEvent("dblclick", { button: 0, clientX: r.left + 200, clientY: r.top + 420, bubbles: true, cancelable: true }));
    return true;
  })()`);
  check(await t.until(`(async () => Math.abs((await S.viewerPdf.get()).zoom - 1) < 0.001)()`, 8000), "a double click resets the pinch zoom");

  // Zoomed in, touch scrolling is the browser's own pan on both axes (touch-action: pan-x pan-y):
  // a diagonal drag moves the page both ways and does not move to another item. At 100 % the
  // frame keeps horizontal swipes for moving between items (touch-action: pan-y).
  console.log("2b: zoomed touch panning on both axes");
  await t.js(`S.viewerPdf.goto({ page: 1, offset: 0, zoom: 1 })`);
  await wait(200);
  const fitCss = await fev(sid, `(() => { const s = document.getElementById("scroll"); return { ta: getComputedStyle(s).touchAction, zo: s.classList.contains("zoomed") }; })()`);
  check(fitCss.ta === "pan-y" && !fitCss.zo, "at 100% the frame allows only the vertical browser pan (horizontal swipes stay the frame's)", fitCss);
  await t.js(`S.viewerPdf.goto({ page: 1, offset: 0, zoom: 2 })`);
  await wait(300);
  const zoomCss = await fev(sid, `(() => { const s = document.getElementById("scroll"); const c = getComputedStyle(s); return { ta: c.touchAction, ox: c.overflowX, zo: s.classList.contains("zoomed"), sw: s.scrollWidth, cw: s.clientWidth }; })()`);
  check(zoomCss.ta === "pan-x pan-y" && zoomCss.zo && zoomCss.sw > zoomCss.cw && (zoomCss.ox === "auto" || zoomCss.ox === "scroll"), "zoomed in, the browser pans both axes (touch-action: pan-x pan-y, horizontal overflow)", zoomCss);
  await t.s("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  await fev(sid, `(() => { const s = document.getElementById("scroll"); s.scrollTop = 0; s.scrollLeft = 0; return true; })()`);
  const touch = (type, x, y) => t.s("Input.dispatchTouchEvent", { type, touchPoints: type === "touchEnd" ? [] : [{ x, y, id: 1 }] });
  const drag = async (x0, y0, dx, dy) => {
    await fev(sid, `(() => { const s = document.getElementById("scroll"); s.scrollTop = 0; s.scrollLeft = 0; return true; })()`);
    await touch("touchStart", x0, y0);
    for (let i = 1; i <= 12; i++) { await touch("touchMove", x0 + (dx * i) / 12, y0 + (dy * i) / 12); await wait(16); }
    await touch("touchEnd");
    await wait(700);
    return await fev(sid, `(() => { const s = document.getElementById("scroll"); return { sl: Math.round(s.scrollLeft), st: Math.round(s.scrollTop) }; })()`);
  };
  const panH = await drag(380, 400, -180, 0);
  check(panH.sl > 60 && panH.st === 0, "a horizontal touch drag pans the zoomed page (native horizontal scrolling)", panH);
  const pan = await drag(360, 560, -120, -120);
  check(pan.sl > 40 && pan.st > 40, "a diagonal touch drag pans the zoomed page horizontally and vertically", pan);
  check(await t.js(`document.querySelector(".viewer").dataset.id === ${J(bigId)}`), "…without moving to another item");
  await t.s("Emulation.setTouchEmulationEnabled", { enabled: false });
  await t.js(`S.viewerPdf.goto({ page: 1, offset: 0, zoom: 1 })`);
  await wait(200);

  // ---------------------------------------------------------------- 3. keys and scrolling inside the PDF
  console.log("3: keyboard scrolling and placeholders");
  const key = (k, o = {}) => t.js(`document.dispatchEvent(new KeyboardEvent("keydown", { key: ${J(k)}, bubbles: true, cancelable: true, shiftKey: ${!!o.shift} })); true`);
  const scrollTop = () => fev(sid, `document.getElementById("scroll").scrollTop`);
  const top0 = await scrollTop();
  await key("PageDown");
  check(await wait(400).then(async () => (await scrollTop()) > top0 + 100), "PageDown scrolls inside the PDF");
  check(await t.js(`document.querySelector(".viewer").dataset.id === ${J(bigId)}`), "…and does not move to another item");
  await key("End");
  check(await t.until(`(async () => { const p = await S.viewerPdf.get(); return p.page === 300; })()`, 8000), "End goes to the last page (300 / 300)");
  check(await funtil(sid, `(() => { const s = document.getElementById("scroll"); return s.scrollTop >= s.scrollHeight - s.clientHeight - 2; })()`), "…at the bottom of the scroll");
  await key("Home");
  check(await t.until(`(async () => { const p = await S.viewerPdf.get(); return p.page === 1; })()`, 8000), "Home goes back to page 1");
  // scroll through the document and record the canvas count as numbers
  let maxCanvases = 0, endCanvases = 0, minCanvases = 99;
  const heapBefore = (await br.send("Runtime.getHeapUsage", {}, sid)).result?.usedSize ?? null;
  for (let step = 1; step <= 15; step++) {
    const frac = step / 15;
    await fev(sid, `(() => { const s = document.getElementById("scroll"); s.scrollTop = Math.round((s.scrollHeight - s.clientHeight) * ${frac}); return true; })()`);
    await wait(160);
    const n = await fev(sid, `document.querySelectorAll("#pages .pg canvas").length`);
    if (n > maxCanvases) maxCanvases = n;
    if (n < minCanvases) minCanvases = n;
    endCanvases = n;
  }
  await wait(600);
  endCanvases = await fev(sid, `document.querySelectorAll("#pages .pg canvas").length`);
  const heapAfter = (await br.send("Runtime.getHeapUsage", {}, sid)).result?.usedSize ?? null;
  const placeholders = await fev(sid, `(() => { const pgs = document.querySelectorAll("#pages .pg"); const p = pgs[0]; return { total: pgs.length, farCanvas: !!p.querySelector("canvas"), farH: p.getBoundingClientRect().height }; })()`);
  console.log("  numbers " + JSON.stringify({ maxCanvases, minCanvases, endCanvases, heapBefore, heapAfter }));
  check(maxCanvases <= 16 && minCanvases >= 1 && endCanvases <= 16, "scrolling to the end keeps live canvases bounded", { maxCanvases, minCanvases, endCanvases });
  check(placeholders.total === 300 && !placeholders.farCanvas && placeholders.farH > 100, "far pages keep page-sized placeholders without canvases", placeholders);
  check(await t.until(`(async () => { const p = await S.viewerPdf.get(); return p.page === 300; })()`, 8000), "the counter follows the scroll to the last page");

  // ---------------------------------------------------------------- 4. left / right moves between items
  console.log("4: left and right between items");
  await t.js(`S.viewerPdf.goto({ page: 1, offset: 0, zoom: 1 })`);
  await wait(200);
  const order = await t.js(`S.list.map((x) => x.id)`);
  const at = order.indexOf(bigId);
  const dirRight = at + 1 < order.length;
  const stepKey = dirRight ? "ArrowRight" : "ArrowLeft";
  const backKey = dirRight ? "ArrowLeft" : "ArrowRight";
  await key(stepKey);
  check(await t.until(`document.querySelector(".viewer") && document.querySelector(".viewer").dataset.id !== ${J(bigId)}`, 8000), "ArrowRight/Left moves to the neighbouring item");
  check(await t.js(`document.querySelectorAll(".viewer iframe").length === 0`), "the PDF frame is closed when leaving the slide");
  await key(backKey);
  check(await t.until(`document.querySelector(".viewer").dataset.id === ${J(bigId)} && !document.querySelector("#v-pdf").hidden`, 15000), "back on the PDF slide the viewer is there again");
  frameSid = await attachViewerFrame();
  check(await t.until(`document.querySelector("#v-pdf-total").textContent === "300"`, 10000), "…with the PDF loaded again");
  // horizontal swipe inside the frame (touch pointer) asks the parent to move to the next item
  await funtil(frameSid, `document.querySelectorAll("#pages .pg canvas").length > 0`);
  await fev(frameSid, `(() => {
    const s = document.getElementById("scroll");
    const [from, to] = ${dirRight ? "[340, 120]" : "[80, 300]"};
    const mk = (type, x) => new PointerEvent(type, { bubbles: true, cancelable: true, pointerId: 7, pointerType: "touch", isPrimary: true, clientX: x, clientY: 300 });
    s.dispatchEvent(mk("pointerdown", from));
    s.dispatchEvent(mk("pointermove", (from + to) / 2));
    s.dispatchEvent(mk("pointermove", to));
    s.dispatchEvent(mk("pointerup", to));
    return true;
  })()`);
  check(await t.until(`document.querySelector(".viewer").dataset.id !== ${J(bigId)}`, 8000), "a horizontal swipe inside the PDF moves to the neighbouring item");
  await key(backKey);
  await t.until(`document.querySelector(".viewer").dataset.id === ${J(bigId)}`, 15000);

  // ---------------------------------------------------------------- 4b. the bars come and go with the viewer's controls
  console.log("4b: the PDF bar shows and hides with the viewer's controls (phone)");
  await closeViewer();
  await openOn(bigId);
  frameSid = await attachViewerFrame();
  await t.until(`document.querySelector("#v-pdf-total").textContent === "300"`, 10000);
  await funtil(frameSid, `document.querySelectorAll("#pages .pg canvas").length > 0`);
  const chromeOff = `document.querySelector(".viewer").classList.contains("chrome-off")`;
  const barSeen = async () => t.js(`(() => { const b = getComputedStyle(document.querySelector("#v-pdf")); return b.opacity === "1" && b.pointerEvents !== "none"; })()`);
  const tapAt = (x, y, id = 21) => fev(frameSid, `(() => {
    const s = document.getElementById("scroll");
    const mk = (type) => new PointerEvent(type, { bubbles: true, cancelable: true, pointerId: ${id}, pointerType: "touch", isPrimary: true, clientX: ${x}, clientY: ${y} });
    s.dispatchEvent(mk("pointerdown")); s.dispatchEvent(mk("pointerup"));
    return true;
  })()`);
  const style = await t.js(`(() => { const b = document.querySelector("#v-pdf"), i = document.querySelector("#v-pdf-page"), f = document.querySelector("#v-pdf-find"), p = document.querySelector("#v-pdf-pct"), cs = (e) => getComputedStyle(e);
    return { h: b.getBoundingClientRect().height, br: cs(b).borderTopLeftRadius, ir: cs(i).borderTopLeftRadius, ih: i.getBoundingClientRect().height, iborder: cs(i).borderTopWidth, fw: f.getBoundingClientRect().width, fbg: cs(f).backgroundColor, fborder: cs(f).borderTopWidth, pr: cs(p).borderTopLeftRadius, ph: p.getBoundingClientRect().height }; })()`);
  check(style.h === 50 && style.ih === 36 && style.ir === "18px" && style.iborder === "0px" && style.fw === 44 && style.fbg === "rgba(0, 0, 0, 0)" && style.fborder === "0px" && style.pr === "22px" && style.ph === 44,
    "the bar is the video bar's capsule: 44 px flat buttons, the page field and the percentage are capsules", style);
  check(!(await t.js(chromeOff)) && await barSeen(), "at the opening the bar is shown");
  await tapAt(200, 400);
  check(await t.until(chromeOff, 3000), "one tap on the page hides the viewer's controls");
  await wait(250);
  check(!(await barSeen()) && (await t.js(`getComputedStyle(document.querySelector(".viewer .vtop")).opacity`)) === "0", "…the PDF bar with the top bar");
  await tapAt(200, 400);
  check(await t.until(`!${chromeOff}`, 3000), "another tap shows them again");
  await tapAt(200, 400); await wait(80); await tapAt(200, 400, 22);
  check(await t.until(`(async () => (await S.viewerPdf.get()).zoom > 1.5)()`, 4000), "a double tap zooms");
  await wait(500);
  check(!(await t.js(chromeOff)), "…and does not hide the controls");
  await t.js(`S.viewerPdf.goto({ page: 1, offset: 0, zoom: 1 })`);
  await wait(500);
  check(!(await t.js(chromeOff)), "a scroll the app makes (goto) does not hide them");
  await fev(frameSid, `(() => { const s = document.getElementById("scroll"); s.dispatchEvent(new WheelEvent("wheel", { deltaY: 300, bubbles: true, cancelable: true })); s.scrollTop += 300; return true; })()`);
  check(await t.until(chromeOff, 3000), "scrolling to read hides them");
  // The scroll bar is the app's thumb, not the browser's.
  const sb = await fev(frameSid, `(() => { const s = document.getElementById("scroll"); return { gutter: s.offsetWidth - s.clientWidth, sw: getComputedStyle(s).scrollbarWidth }; })()`);
  check(sb.gutter === 0 && sb.sw === "none", "the PDF has no native scroll bar", sb);
  check(await funtil(frameSid, `(() => { const m = document.querySelector(".meter.v"); if (!m || !m.classList.contains("on")) return false; const r = m.getBoundingClientRect(); return r.width === 4 && r.height >= 20 && getComputedStyle(m).borderTopLeftRadius !== "0px"; })()`, 2000), "scrolling shows the app's 4 px thumb");
  check(await funtil(frameSid, `!document.querySelector(".meter.v").classList.contains("on")`, 3000), "…which fades after the scroll");
  await t.js(`S.viewerPdf.goto({ page: 1, offset: 0.1, zoom: 3 })`);
  await fev(frameSid, `(() => { const s = document.getElementById("scroll"); s.scrollLeft += 40; return true; })()`);
  check(await funtil(frameSid, `document.querySelector(".meter.h").classList.contains("on") && document.getElementById("scroll").offsetHeight === document.getElementById("scroll").clientHeight`, 2000), "a zoomed page gets the thumb along the bottom too, no native one");
  await t.js(`S.viewerPdf.goto({ page: 1, offset: 0, zoom: 1 })`);
  await wait(300);
  await t.js(`document.querySelector("#v-pdf-find").click(); true`);
  check(await t.until(`!${chromeOff} && !document.querySelector("#v-pdf-findbar").hidden`, 3000), "opening find shows them with the find bar");
  await fev(frameSid, `(() => { const s = document.getElementById("scroll"); s.dispatchEvent(new WheelEvent("wheel", { deltaY: 300, bubbles: true, cancelable: true })); s.scrollTop += 300; return true; })()`);
  await tapAt(200, 400);
  await wait(600);
  check(!(await t.js(chromeOff)), "while the find bar is open scrolling and tapping keep them");
  await t.js(`document.querySelector("#v-pdf-fclose").click(); true`);
  await t.js(`S.viewerPdf.goto({ page: 1, offset: 0, zoom: 1 })`);
  // The desktop's rule (the pointer at an edge) needs the mouse over the frame: pdfOpen hands it on in page coordinates.
  await closeViewer();
  await t.js(`(() => {
    const box = document.createElement("div"); box.id = "ptr-box";
    box.style.cssText = "position:fixed;left:30px;top:40px;width:300px;height:400px;z-index:99";
    document.body.appendChild(box);
    window.__ptr = null; window.__taps = 0;
    const bytes = Uint8Array.from(atob(${J(B64.big)}), (c) => c.charCodeAt(0));
    window.__ph = pdfOpen(bytes, { viewer: true, parent: box, onPointer: (x, y) => { window.__ptr = [x, y]; }, onTap: () => { window.__taps++; } });
    return true;
  })()`);
  const psid = await attachViewerFrame();
  await fev(psid, `(() => { window.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, pointerType: "mouse", clientX: 100, clientY: 120 })); return true; })()`);
  check(await t.until(`JSON.stringify(window.__ptr) === "[130,160]"`, 3000), "the mouse over the frame reaches the page in its coordinates (frame + offset)", await t.js(`window.__ptr`));
  await fev(psid, `(() => { const s = document.getElementById("scroll"); const mk = (type) => new PointerEvent(type, { bubbles: true, cancelable: true, pointerId: 31, pointerType: "mouse", button: 0, clientX: 100, clientY: 120 }); s.dispatchEvent(mk("pointerdown")); s.dispatchEvent(mk("pointerup")); return true; })()`);
  await wait(500);
  check(await t.js(`window.__taps`) === 0, "a mouse click is no tap (the desktop's controls follow the pointer)");
  await t.js(`window.__ph.close(); document.getElementById("ptr-box").remove(); true`);
  frameSid = null;

  // ---------------------------------------------------------------- 5. fetch progress when the cache has no original
  console.log("5: original not on this device (progress)");
  await closeViewer();
  await t.js(`(() => {
    window.__pf = { calls: 0, release: null };
    const realOrig = DS.original, realFetch = DS.fetchOriginal, realPeer = DS.anyPeer, realHeld = DS.heldPicture;
    window.__pf.restore = () => { DS.original = realOrig; DS.fetchOriginal = realFetch; DS.anyPeer = realPeer; DS.heldPicture = realHeld; };
    DS.anyPeer = () => true;
    DS.heldPicture = (it) => it.id === ${J(bigId)} ? Promise.resolve(null) : realHeld(it);
    DS.original = (it) => it.id === ${J(bigId)} ? Promise.reject(Object.assign(new Error("away"), { code: "NotHere" })) : realOrig(it);
    DS.fetchOriginal = (it, on) => {
      if (it.id !== ${J(bigId)}) return realFetch(it, on);
      __pf.calls++;
      on("fetching", { done: 1024, total: 4096 });
      const p = new Promise((r) => { __pf.release = () => { DS.original = realOrig; DS.heldPicture = realHeld; r(); }; });
      p.cancel = () => {};
      return p;
    };
    return true;
  })()`);
  await openOn(bigId);
  check(await t.until(`!!document.querySelector(".viewer .vstate[data-state='fetching'] .bar")`, 8000), "a fetching pill with a progress bar is shown");
  const prog = await t.js(`(() => { const v = document.querySelector(".viewer .vstate"); return v ? v.textContent : ""; })()`);
  check(/MB/.test(prog), "the progress pill has the size", prog);
  check(await t.js(`window.__pf.calls === 1`), "the original was asked from a peer once");
  await t.js(`window.__pf.release(); true`);
  check(await t.until(`!document.querySelector("#v-pdf").hidden && document.querySelector("#v-pdf-total").textContent === "300"`, 20000), "when the original arrives the PDF opens in the viewer");
  await t.js(`window.__pf.restore(); true`);
  await closeViewer();

  // ---------------------------------------------------------------- 6. broken and password-protected PDFs
  console.log("6: broken and password-protected PDFs");
  const brokenId = await addPdf("broken.pdf", B64.broken);
  await openOn(brokenId);
  check(await t.until(`!!document.querySelector(".viewer .pdf-err")`, 15000), "a broken PDF shows the error card");
  const err = await t.js(`(() => { const e = document.querySelector(".viewer .pdf-err"); return e ? { text: e.textContent, btn: e.querySelector("button") ? e.querySelector("button").textContent : "" } : null; })()`);
  check(err && /PDF를 열 수 없습니다/.test(err.text) && err.btn === "저장", "…with the error message and the save button", err);
  await closeViewer();

  const pwId = await addPdf("secret.pdf", B64.password);
  await openOn(pwId);
  check(await t.until(`!!document.querySelector("#text-dialog #dlg-in")`, 15000), "a password-protected PDF asks for its password");
  const pwType = await t.js(`document.querySelector("#text-dialog #dlg-in").type`);
  check(pwType === "password", "the prompt is a password field", pwType);
  await t.js(`(() => { document.querySelector("#text-dialog #dlg-in").value = "wrong"; document.querySelector("#text-dialog #dlg-ok").click(); return true; })()`);
  check(await t.until(`!!document.querySelector("#text-dialog #dlg-in") && /틀렸습니다/.test(document.querySelector("#text-dialog").textContent)`, 8000), "a wrong password asks again with the wrong-password message");
  await t.js(`(() => { document.querySelector("#text-dialog #dlg-in").value = "secret"; document.querySelector("#text-dialog #dlg-ok").click(); return true; })()`);
  check(await t.until(`!document.querySelector("#text-dialog") && !document.querySelector("#v-pdf").hidden && document.querySelector("#v-pdf-total").textContent === "1"`, 15000), "the right password opens the PDF");
  await closeViewer();

  // ---------------------------------------------------------------- 7. links inside a PDF
  console.log("7: links inside a PDF");
  const linkId = await addPdf("links.pdf", B64.link);
  await t.js(`window.__opened = null; window.__realOpen = window.open; window.open = (...a) => { window.__opened = a[0]; return {}; }; true`);
  await openOn(linkId);
  const lsid = await attachViewerFrame();
  check(await funtil(lsid, `!!document.querySelector("#pages .pg .links .link")`, 15000), "the https link overlay is there (javascript: is dropped)");
  await fev(lsid, `(() => { document.querySelector("#pages .pg .links .link").click(); return true; })()`);
  check(await t.until(`!!document.querySelector("#confirm-dialog")`, 5000), "a link asks before opening");
  const dialog = await t.js(`document.querySelector("#confirm-dialog") ? document.querySelector("#confirm-dialog").textContent : ""`);
  check(dialog.includes("https://example.com/ok") && !dialog.includes("javascript"), "the confirmation shows the http(s) address", dialog);
  check((await t.js(`window.__opened`)) === null, "nothing is opened before the answer");
  await t.js(`document.querySelector("#confirm-dialog #dlg-ok").click(); true`);
  check(await t.until(`window.__opened === "https://example.com/ok"`, 5000), "confirming opens the link in the external browser");
  await t.js(`window.open = window.__realOpen; true`);
  await closeViewer();

  // ---------------------------------------------------------------- 8. opening a PDF from a mood board
  console.log("8: opening a PDF from a mood board");
  const boardId = await t.js(`(async () => {
    const id = await DS.boardNew("PDF board", null, [${J(bigId)}]);
    await refreshLib();
    return id;
  })()`);
  check(!!boardId, "a board with the PDF is made");
  await t.js(`openBoard(${J(boardId)}); true`);
  check(await t.until(`!!BOARD && BOARD.root.dataset.state === "ready"`, 15000), "the board opens");
  check(await t.until(`document.querySelectorAll(".mboard .bd-el").length === 1`, 8000), "the board has the PDF element");
  await t.js(`(() => {
    const el = document.querySelector(".mboard .bd-el"); const r = el.getBoundingClientRect();
    document.querySelector(".mboard .bd-stage").dispatchEvent(new MouseEvent("dblclick", { bubbles: true, cancelable: true, button: 0, clientX: r.left + r.width / 2, clientY: r.top + r.height / 2 }));
    return true;
  })()`);
  check(await t.until(`!!document.querySelector(".viewer") && document.querySelector(".viewer").dataset.id === ${J(bigId)}`, 10000), "double clicking the PDF on the board opens it in the viewer");
  check(await t.until(`!document.querySelector("#v-pdf").hidden && document.querySelector("#v-pdf-total").textContent === "300"`, 20000), "…with the PDF viewer (300 pages)");
  await closeViewer();
  await t.js(`closeAll(); true`);
  await t.until(`!BOARD`, 5000);

  // ---------------------------------------------------------------- 9. a touch browser: the browser bar coming back
  console.log("9: a touch browser (bars come and go with the scroll)");
  await closeViewer();
  await t.s("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  check(await t.until(`matchMedia("(pointer: coarse)").matches`, 5000), "the page is touch-first while the next viewer opens");
  await openOn(bigId);
  const tsid = await attachViewerFrame();
  check(await t.until(`!document.querySelector("#v-pdf").hidden && document.querySelector("#v-pdf-total").textContent === "300"`, 30000), "the PDF opens in the viewer again");
  await t.js(`S.viewerPdf.goto({ page: 1, offset: 0, zoom: 1 })`);
  await t.s("Emulation.setDeviceMetricsOverride", { width: 1100, height: 860, deviceScaleFactor: 1, mobile: false });
  const shotPage = `(() => { const s = document.getElementById("scroll"); const r = document.querySelector("#pages .pg").getBoundingClientRect(); return { pw: r.width, ph: r.height, vh: s.clientHeight, vw: s.clientWidth }; })()`;
  check(await funtil(tsid, `(() => { const s = document.getElementById("scroll"); const r = document.querySelector("#pages .pg").getBoundingClientRect(); return Math.abs(r.height - Math.floor((s.clientHeight - 176) / (792 / 612)) * (792 / 612)) <= 2; })()`, 8000), "in a wide touch window 100% fits the page height");
  const touchFit = await fev(tsid, shotPage);
  // The browser's own bar returns while reading (on iOS, the bounce past the last page counts as scrolling
  // up): the frame is 100 px shorter at the same width. The pages must keep their size.
  await t.s("Emulation.setDeviceMetricsOverride", { width: 1100, height: 760, deviceScaleFactor: 1, mobile: false });
  await wait(600);
  const afterBar = await fev(tsid, shotPage);
  check(afterBar.vh <= 761 && Math.abs(afterBar.pw - touchFit.pw) <= 1 && Math.abs(afterBar.ph - touchFit.ph) <= 2, "a height-only shrink (the bar returning) leaves the pages the size they were", { before: touchFit, after: afterBar });
  // A turn of the device changes the width: the height fit follows the new window.
  await t.s("Emulation.setDeviceMetricsOverride", { width: 700, height: 760, deviceScaleFactor: 1, mobile: false });
  check(await funtil(tsid, `(() => { const s = document.getElementById("scroll"); const r = document.querySelector("#pages .pg").getBoundingClientRect(); const want = Math.min(s.clientWidth, Math.floor((s.clientHeight - 176) / (792 / 612))); return Math.abs(r.width - want) <= 1; })()`, 8000), "a width change (a turn) refits the height fit");
  await t.s("Emulation.setDeviceMetricsOverride", { width: 430, height: 860, deviceScaleFactor: 1, mobile: false });
  check(await funtil(tsid, `(() => { const s = document.getElementById("scroll"); const r = document.querySelector("#pages .pg").getBoundingClientRect(); return Math.abs(r.width - s.clientWidth) <= 1; })()`, 8000), "a narrow portrait touch window fits the width instead");
  // A phone with a status bar and a home bar: the frame leaves the room the bars take there before the first page and after the
  // last, and a page gone to begins under them. On its side there is less to leave, and the beginning stays the beginning.
  const bars = async (top, bottom, width, height) => {
    await t.s("Emulation.setSafeAreaInsetsOverride", { insets: { top, right: 0, bottom, left: 0 } });
    await t.s("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 1, mobile: false });
  };
  const ends = `(() => { const s = document.getElementById("scroll"), p = [...document.querySelectorAll("#pages .pg")].map((x) => x.getBoundingClientRect()); return { first: Math.round(p[0].top), fifth: Math.round(p[4].top), under: Math.round(s.clientHeight - p[p.length - 1].bottom), w: Math.round(p[0].width), at: Math.round(s.scrollTop) }; })()`;
  const covered = () => t.js(`({ top: Math.round(document.querySelector(".viewer .vtop").getBoundingClientRect().bottom), bottom: Math.round(innerHeight - document.querySelector("#v-pdf").getBoundingClientRect().top) })`);
  await t.js(`S.viewerPdf.goto({ page: 1, offset: 0, zoom: 1 })`);
  await bars(62, 34, 402, 874);
  check(await funtil(tsid, `(({ first, w }) => first === 125 && w === 402)(${ends})`, 8000), "a status bar: the first page begins under the bar of buttons", [await fev(tsid, ends), await covered()]);
  const up = await covered();
  check(up.top <= 125 - 8 && up.top > 88 && up.bottom <= 106 - 8 && up.bottom > 88, "…which ends 8 px before it, as the PDF's bar does under the last page", up);
  await t.js(`S.viewerPdf.goto({ page: 5, offset: 0 })`);
  const fifth = await fev(tsid, ends), told = await t.js(`S.viewerPdf.get()`);
  check(Math.abs(fifth.fifth - 125) <= 1 && told.page === 5 && told.offset < 0.01, "a page gone to begins there too, and is the page the bar names", [fifth, told]);
  const cut = await fev(tsid, `(() => { const s = document.getElementById("scroll"), at = s.scrollTop + document.querySelectorAll("#pages .pg")[4].getBoundingClientRect().top - 125; s.scrollTop = Math.floor(at); return at - Math.floor(at); })()`);
  check(cut > 0.6 && (await t.js(`S.viewerPdf.get()`)).page === 5, "…also where the scroll position is cut to whole pixels (Safari)", [cut, await t.js(`S.viewerPdf.get()`)]);
  await fev(tsid, `(() => { const s = document.getElementById("scroll"); s.scrollTop = s.scrollHeight; return true; })()`);
  check((await fev(tsid, ends)).under === 106, "the last page ends over the PDF's bar", await fev(tsid, ends));
  await t.js(`S.viewerPdf.goto({ page: 5, offset: 0.5 })`);
  const still = await fev(tsid, ends);
  await bars(62, 0, 402, 874);
  check(await funtil(tsid, `document.getElementById("pages").style.paddingBottom === "88px"`, 8000), "a browser's bar comes in at the bottom");
  const same = await fev(tsid, ends);
  check(same.at === still.at && same.w === still.w, "…and nothing on the screen moves", [still, same]);
  await t.js(`S.viewerPdf.goto({ page: 1, offset: 0 })`);
  await bars(0, 20, 874, 402);
  check(await funtil(tsid, `(({ first, at, w }) => first === 88 && at === 0 && w < 402)(${ends})`, 8000), "turned at the beginning: still the beginning, under bars that take less", await fev(tsid, ends));
  await t.s("Emulation.setSafeAreaInsetsOverride", { insets: {} });
  await closeViewer();
  await t.s("Emulation.setTouchEmulationEnabled", { enabled: false });

  const violations = await t.js(`JSON.stringify(__csp)`);
  check(violations === "[]", "no CSP violation in the page", violations);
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
