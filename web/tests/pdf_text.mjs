// PDF text selection/copy, find and outline (web/pdf-frame.js, web/js/4e-pdf.js, web/js/4-viewer.js),
// Gleanash Go in headless Edge with the deployed build (CSP, service worker) and a real library.
// The PDFs are made in memory at run time (nothing is written to disk): a Korean/English two-page PDF
// printed by Edge with headings (generateDocumentOutline makes a real outline), a hand-built PDF with
// malicious outline/title and page text and no outline on another, and a 300-page PDF.
//
// Checks: rendered pages get a text layer whose Korean text is selected and copied through the parent
// (the clipboard equals the selected text), find is case-insensitive and normalises whitespace, shows
// "k / N", moves to the match's page with next/previous and highlights it, Ctrl+F opens it; the outline
// panel lists the headings as text, a click goes to the page, a PDF with no outline hides the button,
// malicious strings in the outline and find never run in the parent, scrolling a 300-page PDF keeps the
// live text layers bounded (numbers printed), and there is no CSP violation.
//
//   node web/tests/pdf_text.mjs [browser.exe] [--port N] [--dist dir] [--shots dir]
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
const PW = "pdf text test password";
const J = JSON.stringify;
let fails = 0;
const check = (ok, what, got) => {
  console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 700)));
  if (!ok) fails++;
  return ok;
};

// ---------------------------------------------------------------- PDFs made in memory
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
  return Buffer.concat([Buffer.from(`<< /Length ${b.length}${extra ? " " + extra : ""} >>\nstream\n`, "latin1"), b, Buffer.from("\nendstream", "latin1")]);
};

/** A two-page PDF with no outline, text with HTML-looking strings, and an https + a javascript outline entry. */
function maliciousPdf() {
  const evil = '<img src=x onerror="window.__pwned=1">';
  const content1 = `BT /F1 14 Tf 30 700 Td ${pdfString(evil)} Tj ET\nBT /F1 14 Tf 30 660 Td (plain search word one) Tj ET\n`;
  const content2 = `BT /F1 14 Tf 30 700 Td (plain search word two) Tj ET\n`;
  return buildPdf([
    "<< /Type /Catalog /Pages 2 0 R /Outlines 7 0 R >>",
    "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>",
    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 5 0 R /Resources << /Font << /F1 6 0 R >> >> >>",
    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 8 0 R /Resources << /Font << /F1 6 0 R >> >> >>",
    streamObj(content1),
    "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    "<< /Type /Outlines /First 9 0 R /Last 11 0 R /Count 3 >>",
    streamObj(content2),
    `<< /Title ${pdfString(evil)} /Parent 7 0 R /Dest [3 0 R /Fit] /Next 10 0 R >>`,
    `<< /Title (External https) /Parent 7 0 R /A << /S /URI /URI ${pdfString("https://example.com/outline")} >> /Next 11 0 R >>`,
    `<< /Title (Bad javascript) /Parent 7 0 R /A << /S /URI /URI ${pdfString("javascript:window.__pwned=3")} >> >>`,
  ], 1);
}

/** A PDF with no outline at all. */
function noOutlinePdf() {
  const content = "BT /F1 18 Tf 72 700 Td (No outline here) Tj ET\n";
  return buildPdf([
    "<< /Type /Catalog /Pages 2 0 R >>",
    "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>",
    streamObj(content),
    "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
  ], 1);
}

/** A letter-size PDF with `n` pages, each with text. */
function manyPagesPdf(n) {
  const content = "0.15 0.35 0.75 rg 72 72 468 560 re S\n0 0 0 rg\nBT /F1 20 Tf 72 700 Td (Gleanash text layer page apple) Tj ET\n";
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

// ---------------------------------------------------------------- build and serve
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-pdftext-"));
let OUT = arg("dist", "");
if (!OUT) {
  OUT = path.join(tmp, "dist");
  const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${OUT}`], { encoding: "utf8" });
  if (r.status !== 0) { console.error(r.stderr || r.stdout); process.exit(1); }
}
const srv = await serveDist(OUT, +arg("port", 0) || 0);
let br = null;
try {
  br = await browser({ exe: EXE, profile: path.join(tmp, "profile"), base: srv.base });
  const t = await br.tab();
  await t.s("Emulation.setDeviceMetricsOverride", { width: 430, height: 860, deviceScaleFactor: 1, mobile: false });

  // A Korean/English PDF printed by Edge, with headings so generateDocumentOutline makes an outline.
  const t2 = await br.tab();
  const html = `<!doctype html><html><head><meta charset="utf-8"><style>body{font-family:sans-serif} h1{font-size:34px} .p2{page-break-before:always}</style></head><body><h1>첫째 장</h1><p>한국어 PDF 시험입니다. 사과 하나와 Apple 하나가 있습니다.</p><div class="p2"><h1>둘째 장</h1><p>두 번째 쪽에는 사과 둘과 APPLE 둘이 있습니다.</p></div></body></html>`;
  const f2 = (await t2.s("Page.getFrameTree")).result.frameTree.frame.id;
  await t2.s("Page.setDocumentContent", { frameId: f2, html });
  await wait(400);
  const printed = await t2.s("Page.printToPDF", { printBackground: false, generateDocumentOutline: true, paperWidth: 8.5, paperHeight: 11, marginTop: 0.5, marginBottom: 0.5, marginLeft: 0.5, marginRight: 0.5 });
  const koreanPdf = Buffer.from(printed.result.data, "base64");
  check(koreanPdf.length > 5000 && koreanPdf.slice(0, 5).toString() === "%PDF-" && koreanPdf.includes(Buffer.from("/Outlines")), "a Korean two-page PDF with an outline is made in memory", koreanPdf.length);
  await t2.close();
  const B64 = {
    korean: koreanPdf.toString("base64"),
    evil: maliciousPdf().toString("base64"),
    plain: noOutlinePdf().toString("base64"),
    big: manyPagesPdf(300).toString("base64"),
  };

  await t.go("/");
  // Put a sentinel on the clipboard, then drop the test's clipboard permission so the parent's copy
  // has to work without a grant (as it does for a person).
  const grantClip = (on) => on
    ? br.send("Browser.grantPermissions", { origin: srv.base, permissions: ["clipboardReadWrite", "clipboardSanitizedWrite"] })
    : br.send("Browser.resetPermissions");
  await grantClip(true);
  await t.js(`navigator.clipboard.writeText("__clipboard_before__").catch(() => {})`);
  await grantClip(false);
  check(await t.until(`!!document.querySelector("#w-create")`, 20000), "first screen");
  await t.js(`document.querySelector("#w-create").click()`);
  await t.js(`document.querySelector("#lib-name").value = "PDF 글자"; document.querySelector("#pw").value = ${J(PW)}; document.querySelector("#pw2").value = ${J(PW)}; document.querySelector("#lb").click()`);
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
  const koreanId = await addPdf("korean.pdf", B64.korean);
  const evilId = await addPdf("evil.pdf", B64.evil);
  const plainId = await addPdf("plain.pdf", B64.plain);
  const bigId = await addPdf("big.pdf", B64.big);
  check([koreanId, evilId, plainId, bigId].every(Boolean) && new Set([koreanId, evilId, plainId, bigId]).size === 4, "four PDFs are in the library");
  await wait(1200);

  const shot = async (name) => {
    if (!SHOTS) return;
    await t.js(`(() => { const x = document.querySelector("#toast"); if (x) x.classList.remove("show"); return true; })()`);
    await wait(400);
    const r = await t.s("Page.captureScreenshot", { format: "png" });
    fs.writeFileSync(path.join(SHOTS, name + ".png"), Buffer.from(r.result.data, "base64"));
  };

  // ---- attaching to the viewer's PDF frame -----------------------------------
  const frames = async () => ((((await br.send("Target.getTargets")).result || {}).targetInfos || [])).filter((x) => x.type === "iframe" && (x.url === "about:srcdoc" || /\/pdf-frame\.html/.test(x.url || "")));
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
  const openOn = async (id, pages) => {
    await t.js(`refresh(); openViewer(S.list.findIndex((x) => x.id === ${J(id)})); true`);
    check(await t.until(`!!document.querySelector(".viewer") && document.querySelector(".viewer").dataset.id === ${J(id)}`, 8000), "the viewer opens on the PDF");
    check(await t.until(`!document.querySelector("#v-pdf").hidden && document.querySelector("#v-pdf-total").textContent === ${J(String(pages))}`, 30000), `the PDF bar shows ${pages} pages`);
    frameSid = await attachViewerFrame();
    return frameSid;
  };

  // ---------------------------------------------------------------- 1. text selection and copy (Korean)
  console.log("1: text layer and copy (Korean)");
  let sid = await openOn(koreanId, 2);
  check(await funtil(sid, `document.querySelectorAll("#pages .pg .textLayer span").length > 0`, 15000), "rendered pages get a pdf.js text layer");
  const clipProbe = await fev(sid, `(async () => {
    const out = { secure: window.isSecureContext, has: !!(navigator.clipboard && navigator.clipboard.writeText) };
    if (out.has) {
      try { await navigator.clipboard.writeText("__probe__"); out.write = "ok"; }
      catch (e) { out.write = (e && e.name) || String(e); }
    } else out.write = "missing";
    return out;
  })()`);
  console.log("  frame clipboard " + JSON.stringify(clipProbe));
  const texts = await fev(sid, `[...document.querySelectorAll("#pages .pg .textLayer span")].map((s) => s.textContent)`);
  check(texts.some((x) => x.includes("한국어")), "the text layer holds Korean text", texts.slice(0, 8));
  const selected = await fev(sid, `(() => {
    const spans = [...document.querySelectorAll("#pages .pg .textLayer span")];
    const want = "한국어 PDF 시험입니다.";
    // Find the phrase across spans (pdf.js may split it into several spans).
    const full = spans.map((s) => s.textContent).join("");
    const at = full.indexOf(want);
    if (at < 0) return { err: "phrase not in text layer: " + full };
    // Map character offsets into the spans and make one Range across them.
    let pos = 0, startEl = null, startOff = 0, endEl = null, endOff = 0;
    for (const s of spans) {
      const len = s.textContent.length;
      if (!startEl && at < pos + len) { startEl = s.firstChild; startOff = at - pos; }
      if (!endEl && at + want.length <= pos + len) { endEl = s.firstChild; endOff = at + want.length - pos; }
      pos += len;
    }
    if (!startEl || !endEl) return { err: "range mapping failed" };
    const range = document.createRange();
    range.setStart(startEl, startOff);
    range.setEnd(endEl, endOff);
    const sel = window.getSelection();
    sel.removeAllRanges();
    sel.addRange(range);
    return { text: sel.toString(), spans: spans.length };
  })()`);
  check(selected && selected.text === "한국어 PDF 시험입니다.", "a text-layer selection selects the Korean phrase", selected);
  if (selected && selected.text) {
    // Ctrl+C inside the sandboxed frame: the copy event hands the text to the parent (copy{text}).
    await fev(sid, `window.focus(); true`);
    await br.send("Input.dispatchKeyEvent", { type: "keyDown", modifiers: 2, key: "c", code: "KeyC", windowsVirtualKeyCode: 67, nativeVirtualKeyCode: 67 }, sid);
    await br.send("Input.dispatchKeyEvent", { type: "keyUp", modifiers: 2, key: "c", code: "KeyC", windowsVirtualKeyCode: 67, nativeVirtualKeyCode: 67 }, sid);
    let clip = null;
    // Granting clipboard access now (for reading) does not affect whether the parent's write above was allowed.
    try { await grantClip(true); } catch (_) { /* read may still work */ }
    for (let i = 0; i < 20 && clip !== "한국어 PDF 시험입니다."; i++) {
      clip = await t.js(`navigator.clipboard.readText().catch((e) => "ERR:" + e.name)`);
      if (clip !== "한국어 PDF 시험입니다.") await wait(100);
    }
    if (clip !== "한국어 PDF 시험입니다.") {
      // Some headless CDP builds do not route a key to an out-of-process frame; the copy command is
      // the same browser copy event our handler listens to.
      await fev(sid, `document.execCommand("copy"); true`);
      for (let i = 0; i < 30 && clip !== "한국어 PDF 시험입니다."; i++) {
        clip = await t.js(`navigator.clipboard.readText().catch((e) => "ERR:" + e.name)`);
        if (clip !== "한국어 PDF 시험입니다.") await wait(100);
      }
    }
    check(clip === "한국어 PDF 시험입니다.", "copying the selection puts the Korean text on the parent's clipboard (copy{text})", clip);
  }
  // A real mouse drag over the text layer selects text (it does not pan or swipe).
  const dragInfo = await fev(sid, `(() => {
    const span = [...document.querySelectorAll("#pages .pg .textLayer span")].find((s) => s.textContent.includes("Apple"));
    if (!span) return null;
    const r = span.getBoundingClientRect();
    const sc = document.getElementById("scroll").getBoundingClientRect();
    return { x1: r.left, y1: r.top + r.height / 2, x2: r.right, y2: r.top + r.height / 2, vx: sc.left + sc.width / 2 };
  })()`);
  if (dragInfo) {
    const before = await fev(sid, `document.getElementById("scroll").scrollLeft`);
    await fev(sid, `window.getSelection().removeAllRanges(); true`);
    await br.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: dragInfo.x1 + 1, y: dragInfo.y1, button: "none", buttons: 0 }, sid);
    await wait(30);
    await br.send("Input.dispatchMouseEvent", { type: "mousePressed", x: dragInfo.x1 + 1, y: dragInfo.y1, button: "left", clickCount: 1 }, sid);
    await wait(30);
    await br.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: Math.round((dragInfo.x1 + dragInfo.x2) / 2), y: dragInfo.y2, button: "left", buttons: 1 }, sid);
    await wait(30);
    await br.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: dragInfo.x2 - 1, y: dragInfo.y2, button: "left", buttons: 1 }, sid);
    await wait(30);
    await br.send("Input.dispatchMouseEvent", { type: "mouseReleased", x: dragInfo.x2 - 1, y: dragInfo.y2, button: "left", clickCount: 1 }, sid);
    await wait(150);
    const after = await fev(sid, `({ sel: window.getSelection().toString(), sl: document.getElementById("scroll").scrollLeft })`);
    check(after && after.sel.includes("Apple") && after.sl === before, "a mouse drag over the text layer selects text (no pan/swipe)", after);
  }

  // ---------------------------------------------------------------- 2. find
  console.log("2: find (case, whitespace, count, next/previous, highlight)");
  check(await t.until(`document.querySelector(".viewer") && !!document.querySelector("#v-pdf-find")`, 4000), "the find button is in the PDF bar");
  // Ctrl+F opens the find bar and focuses its input (both desktop and web use the same key handler).
  const key = (k, o = {}) => t.js(`document.dispatchEvent(new KeyboardEvent("keydown", { key: ${J(k)}, ctrlKey: ${!!o.ctrl}, shiftKey: ${!!o.shift}, bubbles: true, cancelable: true })); true`);
  await key("f", { ctrl: true });
  check(await t.until(`!document.querySelector("#v-pdf-findbar").hidden && document.activeElement === document.querySelector("#v-pdf-fq")`, 4000), "Ctrl+F opens the find bar and focuses the field");
  // Search with different case and extra spaces ("사과 하나").
  await t.js(`(() => { const i = document.querySelector("#v-pdf-fq"); i.value = "  사과   하나 "; i.dispatchEvent(new Event("input", { bubbles: true })); return true; })()`);
  check(await t.until(`/^\\d+ \\/ \\d+개$/.test(document.querySelector("#v-pdf-fcount").textContent)`, 8000), "find finishes and shows k / N개", await t.js(`document.querySelector("#v-pdf-fcount").textContent`));
  const c1 = await t.js(`document.querySelector("#v-pdf-fcount").textContent`);
  check(c1 === "1 / 1개", "whitespace-normalised Korean query finds the one match (1 / 1개)", c1);
  // Case-insensitive English: Apple on page 1 and APPLE on page 2.
  await t.js(`(() => { const i = document.querySelector("#v-pdf-fq"); i.value = "apple"; i.dispatchEvent(new Event("input", { bubbles: true })); return true; })()`);
  check(await t.until(`document.querySelector("#v-pdf-fcount").textContent === "1 / 2개"`, 8000), "case-insensitive search: apple finds Apple and APPLE (1 / 2개)", await t.js(`document.querySelector("#v-pdf-fcount").textContent`));
  check(await t.until(`(async () => { const p = await S.viewerPdf.get(); return p.page === 1; })()`, 8000), "the first match is on page 1");
  check(await funtil(sid, `document.querySelectorAll("#pages .pg .find-hit").length > 0 && document.querySelectorAll("#pages .pg .find-hit.cur").length > 0`, 8000), "the match on the visible page is highlighted");
  await shot("pdf-find");
  await t.js(`document.querySelector("#v-pdf-fnext").click(); true`);
  check(await t.until(`document.querySelector("#v-pdf-fcount").textContent === "2 / 2개"`, 8000), "next moves to the second match (2 / 2개)", await t.js(`document.querySelector("#v-pdf-fcount").textContent`));
  check(await t.until(`(async () => { const p = await S.viewerPdf.get(); return p.page === 2; })()`, 8000), "next scrolls to the match's page (page 2)");
  check(await funtil(sid, `!!document.querySelectorAll("#pages .pg")[1] && document.querySelectorAll("#pages .pg")[1].querySelectorAll(".find-hit.cur").length > 0`, 10000), "the second page's match is highlighted as current");
  await t.js(`document.querySelector("#v-pdf-fprev").click(); true`);
  check(await t.until(`document.querySelector("#v-pdf-fcount").textContent === "1 / 2개"`, 8000), "previous goes back to the first match (1 / 2개)");
  check(await t.until(`(async () => { const p = await S.viewerPdf.get(); return p.page === 1; })()`, 8000), "previous scrolls back to page 1");
  // no match
  await t.js(`(() => { const i = document.querySelector("#v-pdf-fq"); i.value = "zzzz-not-there"; i.dispatchEvent(new Event("input", { bubbles: true })); return true; })()`);
  check(await t.until(`document.querySelector("#v-pdf-fcount").textContent === "0 / 0개"`, 8000), "a query with no match shows 0 / 0개");
  await t.js(`document.querySelector("#v-pdf-fclose").click(); true`);
  check(await t.js(`document.querySelector("#v-pdf-findbar").hidden === true`), "closing the find bar hides it");
  check(await funtil(sid, `document.querySelectorAll("#pages .pg .find-hit").length === 0`, 5000), "closing find clears the highlights");
  // Ctrl+F while the frame itself has the focus (after a click or selection inside it) opens the same find bar.
  await fev(sid, `window.dispatchEvent(new KeyboardEvent("keydown", { key: "f", ctrlKey: true, bubbles: true, cancelable: true })); true`);
  check(await t.until(`!document.querySelector("#v-pdf-findbar").hidden`, 4000), "Ctrl+F inside the frame also opens the find bar");
  await t.js(`document.querySelector("#v-pdf-fclose").click(); true`);

  // ---------------------------------------------------------------- 3. outline
  console.log("3: outline");
  check(await t.until(`document.querySelector("#v-pdf-toc") && !document.querySelector("#v-pdf-toc").hidden`, 8000), "a PDF with an outline has the contents button");
  await t.js(`document.querySelector("#v-pdf-toc").click(); true`);
  check(await t.until(`!document.querySelector("#v-pdf-tocpanel").hidden`, 4000), "the contents button opens the outline panel");
  const tocText = await t.js(`[...document.querySelectorAll("#v-pdf-tocpanel .v-pdf-toc-item")].map((b) => b.textContent)`);
  check(Array.isArray(tocText) && tocText.some((x) => x.includes("첫째 장")) && tocText.some((x) => x.includes("둘째 장")), "the outline lists the headings as text", tocText);
  await shot("pdf-toc");
  await t.js(`[...document.querySelectorAll("#v-pdf-tocpanel .v-pdf-toc-item")].find((b) => b.textContent.includes("둘째 장")).click(); true`);
  check(await t.until(`document.querySelector("#v-pdf-tocpanel").hidden === true`, 3000), "clicking an outline item closes the panel");
  check(await t.until(`(async () => { const p = await S.viewerPdf.get(); return p.page === 2; })()`, 8000), "clicking an outline item goes to its page (page 2)");
  await closeViewer();

  // ---------------------------------------------------------------- 4. a PDF with no outline hides the button
  console.log("4: no outline");
  sid = await openOn(plainId, 1);
  check(await t.until(`!document.querySelector("#v-pdf").hidden`, 10000), "the plain PDF opens");
  await wait(400);
  check(await t.js(`document.querySelector("#v-pdf-toc").hidden === true`), "a PDF with no outline hides the contents button");

  // ---------------------------------------------------------------- 5. malicious strings in outline and find
  console.log("5: malicious strings");
  await closeViewer();
  await t.js(`window.__pwned = 0; true`);
  sid = await openOn(evilId, 2);
  check(await t.until(`!document.querySelector("#v-pdf-toc").hidden`, 8000), "the malicious-outline PDF has its contents button");
  await t.js(`document.querySelector("#v-pdf-toc").click(); true`);
  check(await t.until(`!document.querySelector("#v-pdf-tocpanel").hidden`, 4000), "its outline panel opens");
  const evilItems = await t.js(`(() => {
    const bs = [...document.querySelectorAll("#v-pdf-tocpanel .v-pdf-toc-item")];
    return bs.map((b) => ({ text: b.textContent, disabled: b.disabled }));
  })()`);
  check(evilItems.some((x) => x.text.includes("<img")), "the HTML-looking outline title is shown as literal text", evilItems);
  check(await t.js(`document.querySelector("#v-pdf-tocpanel img") === null && document.querySelector("#v-pdf-tocpanel script") === null`), "no element was made from the outline title");
  check((await t.js(`window.__pwned`)) === 0, "the outline payload did not run in the parent");
  const bad = evilItems.find((x) => x.text.includes("Bad javascript"));
  check(!bad || bad.disabled === true, "a javascript: outline link is dropped or disabled (not a target)", bad);
  check(evilItems.every((x) => !/javascript/i.test(x.text) || x.disabled), "no javascript: outline entry is clickable", evilItems);
  await t.js(`document.querySelector("#v-pdf-toc-close").click(); true`);
  await t.js(`document.querySelector("#v-pdf-find").click(); true`);
  await t.until(`!document.querySelector("#v-pdf-findbar").hidden`, 3000);
  await t.js(`(() => { const i = document.querySelector("#v-pdf-fq"); i.value = "onerror"; i.dispatchEvent(new Event("input", { bubbles: true })); return true; })()`);
  check(await t.until(`document.querySelector("#v-pdf-fcount").textContent === "1 / 1개"`, 8000), "find matches the HTML-looking page text", await t.js(`document.querySelector("#v-pdf-fcount").textContent`));
  await wait(500);
  check((await t.js(`window.__pwned`)) === 0 && (await t.js(`document.querySelectorAll(".viewer img").length === 0`) ), "the find result is not inserted as HTML");
  // https external outline asks before opening, like a link
  await t.js(`window.__opened = null; window.__realOpen = window.open; window.open = (...a) => { window.__opened = a[0]; return {}; }; true`);
  await t.js(`document.querySelector("#v-pdf-fclose").click(); true`);
  await t.js(`document.querySelector("#v-pdf-toc").click(); true`);
  await t.until(`!document.querySelector("#v-pdf-tocpanel").hidden`, 4000);
  await t.js(`[...document.querySelectorAll("#v-pdf-tocpanel .v-pdf-toc-item")].find((b) => b.textContent === "External https").click(); true`);
  check(await t.until(`!!document.querySelector("#confirm-dialog")`, 5000), "an https outline link asks before opening");
  const dlg = await t.js(`document.querySelector("#confirm-dialog").textContent`);
  check(dlg.includes("https://example.com/outline") && !dlg.includes("javascript"), "the confirmation shows the https address only", dlg);
  check((await t.js(`window.__opened`)) === null, "nothing opens before confirming");
  await t.js(`document.querySelector("#confirm-dialog #dlg-ok").click(); true`);
  check(await t.until(`window.__opened === "https://example.com/outline"`, 5000), "confirming opens the https outline link");
  await t.js(`window.open = window.__realOpen; true`);
  await closeViewer();

  // ---------------------------------------------------------------- 6. 300 pages: bounded text layers while scrolling
  console.log("6: 300 pages, bounded text layers");
  sid = await openOn(bigId, 300);
  check(await funtil(sid, `document.querySelectorAll("#pages .pg .textLayer").length > 0 && document.querySelectorAll("#pages .pg canvas").length > 0`, 15000), "the 300-page PDF renders text layers");
  let maxText = 0, minText = 99, endText = 0, maxCanvas = 0;
  for (let step = 1; step <= 15; step++) {
    const frac = step / 15;
    await fev(sid, `(() => { const s = document.getElementById("scroll"); s.scrollTop = Math.round((s.scrollHeight - s.clientHeight) * ${frac}); return true; })()`);
    await wait(180);
    const n = await fev(sid, `({ t: document.querySelectorAll("#pages .pg .textLayer").length, c: document.querySelectorAll("#pages .pg canvas").length })`);
    if (n.t > maxText) maxText = n.t;
    if (n.t < minText) minText = n.t;
    if (n.c > maxCanvas) maxCanvas = n.c;
    endText = n.t;
  }
  await wait(500);
  endText = await fev(sid, `document.querySelectorAll("#pages .pg .textLayer").length`);
  console.log("  numbers " + JSON.stringify({ maxTextLayers: maxText, minTextLayers: minText, endTextLayers: endText, maxCanvases: maxCanvas }));
  check(maxText <= 16 && minText >= 1 && endText <= 16, "scrolling to the end keeps live text layers bounded", { maxText, minText, endText });
  check(maxText === maxCanvas || maxText <= maxCanvas, "each live canvas has its text layer and no more", { maxText, maxCanvas });
  const far = await fev(sid, `(() => { const p = document.querySelectorAll("#pages .pg")[0]; return { text: !!p.querySelector(".textLayer"), canvas: !!p.querySelector("canvas") }; })()`);
  check(!far.text && !far.canvas, "far pages drop both their canvas and their text layer", far);
  // find in the big document still works after scrolling back to the top
  await fev(sid, `(() => { document.getElementById("scroll").scrollTop = 0; return true; })()`);
  await wait(300);
  await t.js(`document.querySelector("#v-pdf-find").click(); true`);
  await t.until(`!document.querySelector("#v-pdf-findbar").hidden`, 3000);
  await t.js(`(() => { const i = document.querySelector("#v-pdf-fq"); i.value = "apple"; i.dispatchEvent(new Event("input", { bubbles: true })); return true; })()`);
  check(await t.until(`document.querySelector("#v-pdf-fcount").textContent === "1 / 300개"`, 15000), "find over 300 pages finds all 300 matches (1 / 300개)", await t.js(`document.querySelector("#v-pdf-fcount").textContent`));
  await closeViewer();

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
