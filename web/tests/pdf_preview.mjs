// PDF first-page previews (web/js/5h-video.js queue with the isolated PDF frame, web/js/4e-pdf.js),
// in real headless Edge with the app as deployed (web/build.mjs, CSP, service worker) and a local relay
// for the second peer. The PDFs are built in memory here (nothing is written to disk):
//  1. a PDF added without a preview (as the desktop adds one) gets its first page drawn where its card
//     is shown: a 640-px PNG in the page's shape, sealed under the item's file key, the card shows it
//     and the PDF badge; before that the card is the plain PDF placeholder with the badge
//  2. the PDF can be put on a mood board from the library drawer: the drawer cell and the board
//     element carry the PDF badge, the board element shows the first-page preview (not an original)
//  3. a second browser joins the library through the relay: the record and its preview reach the other
//     device, whose card shows the preview
//  4. a broken PDF and a password-protected PDF: one attempt each, remembered with the reason, no
//     retry, and the card keeps its PDF badge and placeholder; one whose reader never answers is given
//     up after a while, and the next PDF gets its preview
// Screenshots: `--shots=<dir>`.
//
//   node web/tests/pdf_preview.mjs [browser.exe] [--port 20945] [--shots=dir]
// Needs `npm install` in relay/ once (the local relay).
import crypto from "node:crypto";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { startRelay } from "../../relay/test/dev.mjs";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const SHOTS = (argv.find((a) => a.startsWith("--shots=")) || "").slice(8);
if (SHOTS) fs.mkdirSync(SHOTS, { recursive: true });
const PORT = +(argv.indexOf("--port") >= 0 ? argv[argv.indexOf("--port") + 1] : 20945);
const PW = "pdf preview password";
const J = JSON.stringify;
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 700))); if (!ok) fails++; return ok; };

// ---------------------------------------------------------------- PDFs made in memory
/** A minimal PDF writer: objects are 1-indexed strings or Buffers; `extra` goes into the trailer. */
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
const streamObj = (bytes, extra = "") => {
  const b = Buffer.isBuffer(bytes) ? bytes : Buffer.from(bytes, "latin1");
  return Buffer.concat([Buffer.from(`<< /Length ${b.length}${extra ? " " + extra : ""} >>\nstream\n`, "latin1"), b, Buffer.from("\nendstream", "latin1")]);
};

/** One letter-size page with a red field and black text: easy to recognise in the preview. */
function samplePdf(text = "PDF preview") {
  const content = `0.92 0.18 0.18 rg 36 36 540 720 re f\n0 0 0 rg\nBT /F1 36 Tf 72 700 Td (${text}) Tj ET\n`;
  return buildPdf([
    "<< /Type /Catalog /Pages 2 0 R >>",
    "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>",
    streamObj(content),
    "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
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

// ---------------------------------------------------------------- build, relay, browsers
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-pdfpreview-"));
const OUT = path.join(tmp, "dist");
const relayUrl = `ws://127.0.0.1:${PORT}`;
const built = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${OUT}`, `--relay=${relayUrl}`], { encoding: "utf8" });
if (built.status !== 0) { console.error(built.stderr || built.stdout); process.exit(1); }
const relay = await startRelay({ port: PORT });
const srv = await serveDist(OUT);
const profiles = [];
const newBrowser = async () => { const br = await browser({ exe: EXE, profile: fs.mkdtempSync(path.join(tmp, "profile-")), base: srv.base }); profiles.push(br); return br; };
const B64 = {
  sample: samplePdf().toString("base64"),
  silent: samplePdf("No answer").toString("base64"),
  next: samplePdf("The next one").toString("base64"),
  password: passwordPdf().toString("base64"),
  broken: brokenPdf().toString("base64"),
};
const shot = async (tab, name) => {
  if (!SHOTS) return;
  await tab.js(`(() => { const t = document.querySelector("#toast"); if (t) t.classList.remove("show"); return true; })()`);
  await wait(450);
  const r = await tab.s("Page.captureScreenshot", { format: "png" });
  fs.writeFileSync(path.join(SHOTS, name + ".png"), Buffer.from(r.result.data, "base64"));
};

const brA = await newBrowser();
let brB = null;
try {
  const a = await brA.tab();
  await a.s("Emulation.setDeviceMetricsOverride", { width: 700, height: 844, deviceScaleFactor: 1, mobile: false });
  await a.go("/");
  check(await a.until(`!!document.querySelector("#w-create")`, 20000), "first screen");
  await a.js(`document.querySelector("#w-create").click()`);
  await a.js(`document.querySelector("#lib-name").value = "PDF 미리보기"; document.querySelector("#pw").value = ${J(PW)}; document.querySelector("#pw2").value = ${J(PW)}; document.querySelector("#lb").click()`);
  check(await a.until(`!!document.querySelector("#fab")`, 60000), "library created");
  check(await a.until(`!!navigator.serviceWorker.controller`, 30000), "the service worker controls the page");

  const addPdf = async (name, b64) => a.js(`(async () => {
    const bytes = Uint8Array.from(atob(${J(b64)}), (c) => c.charCodeAt(0));
    const file = new File([bytes], ${J(name)}, { type: "application/pdf" });
    const id = await addLocalFile(file, {}, null);
    await refreshLib();
    S.view = "all"; S.sort = "added"; refresh();
    return id;
  })()`);

  // ---------------------------------------------------------------- 1. first-page preview where the card is shown
  console.log("1: a PDF added without a preview gets its first page on the visible card");
  await a.js(`window.__pdfCalls = 0; const __realPdfOpen = window.pdfOpen; window.pdfOpen = (...args) => { window.__pdfCalls++; return __realPdfOpen(...args); };
    window.__pdfPrev = null; const __realSetPreview = DS.setPreview;
    DS.setPreview = async (it, p) => { if (isPdf(it)) window.__pdfPrev = { type: p.thumb.type, size: p.thumb.size, width: p.width, height: p.height }; return __realSetPreview.call(DS, it, p); }; true`);
  const pdfId = await addPdf("report.pdf", B64.sample);
  const before = await a.js(`(() => {
    const it = itemById(${J(pdfId)}), c = document.querySelector('#grid .card[data-id="' + ${J(pdfId)} + '"]');
    return { has_thumb: it.has_thumb, ext: it.ext, mime: it.mime, ph: !!c && !!c.querySelector(".ph"), phText: c && c.querySelector(".ph > div") ? c.querySelector(".ph > div").firstChild.textContent : "", badge: c && c.querySelector(".badge") ? c.querySelector(".badge").textContent : "" };
  })()`);
  check(before && before.has_thumb === false && before.ext === "pdf" && before.mime === "application/pdf", "added without a preview (as the desktop adds a PDF)", before);
  check(before && before.ph && before.badge === "PDF" && before.phText.toLowerCase() === "pdf", "before the preview: the plain card with PDF and the PDF badge", before);
  check(await a.until(`itemById(${J(pdfId)}).has_thumb === true`, 60000), "the queue drew the first page for the visible card");
  const made = await a.js(`(async () => {
    const it = itemById(${J(pdfId)});
    const u = await thumbURL(it);
    const img = await new Promise((res) => { const i = new Image(); i.onload = () => res(i); i.onerror = () => res(null); i.src = u; });
    if (!img) return { error: "no preview image" };
    const c = document.createElement("canvas"); c.width = img.naturalWidth; c.height = img.naturalHeight;
    const x = c.getContext("2d"); x.drawImage(img, 0, 0);
    const centre = [...x.getImageData(Math.round(c.width / 2), Math.round(c.height / 2), 1, 1).data];
    const card = document.querySelector('#grid .card[data-id="' + ${J(pdfId)} + '"]');
    const imgEl = card.querySelector("img");
    let r = card.getBoundingClientRect();
    for (let i = 0; i < 50 && Math.abs(r.height / r.width - 792 / 612) >= 0.03; i++) { await new Promise((res) => setTimeout(res, 100)); r = card.getBoundingClientRect(); }
    return {
      w: it.width, h: it.height, palette: it.palette.length, shares: it.palette_w.length, sealed: await L.store.blobs.has(${J(pdfId)}, "thumb"),
      thumb: [img.naturalWidth, img.naturalHeight], centre, type: window.__pdfPrev && window.__pdfPrev.type, handed: window.__pdfPrev,
      card: { badge: card.querySelector(".badge") ? card.querySelector(".badge").textContent : "", ph: !!card.querySelector(".ph"), img: imgEl ? [imgEl.naturalWidth, imgEl.naturalHeight] : null, ar: r.height / r.width },
      calls: window.__pdfCalls, failed: [...VP.failed], why: videoPreviewWhy(${J(pdfId)}),
    };
  })()`);
  check(made && made.w === 640 && Math.abs(made.h - Math.round(640 * 792 / 612)) <= 1, "the page's shape is recorded (640 x 828 for a letter page)", made);
  check(made && made.thumb && made.thumb[0] === 640 && made.thumb[1] === made.h, "the preview PNG has the same shape (640 px wide)", made && made.thumb);
  check(made && made.centre[0] > 200 && made.centre[1] < 90 && made.centre[2] < 90 && made.type === "image/png", "the first page is painted (the red field), as a PNG", made && { centre: made.centre, type: made.type });
  check(made && made.palette > 0 && made.shares === made.palette && made.sealed, "a palette with shares, sealed in the store under the item's file key", made && { palette: made.palette, shares: made.shares, sealed: made.sealed });
  check(made && made.card.badge === "PDF" && !made.card.ph && made.card.img && made.card.img[0] === 640, "the card shows the preview with the PDF badge", made && made.card);
  check(made && Math.abs(made.card.ar - 792 / 612) < 0.03, "the card has the first page's shape", made && made.card.ar);
  check(made && made.calls === 1 && made.failed.length === 0 && made.why === "", "one open of the PDF frame, no failure", made && { calls: made.calls, failed: made.failed, why: made.why });
  await wait(400);
  await shot(a, "grid-pdf");

  // ---------------------------------------------------------------- 2. a mood board takes the PDF
  console.log("2: the PDF on a mood board");
  const boardId = await a.js(`(async () => { const id = await DS.boardNew("PDF board", null, []); await refreshLib(); openBoard(id); return id; })()`);
  check(await a.until(`!!BOARD && BOARD.root.dataset.state === "ready"`, 15000), "the board opens");
  await a.js(`boardDrawer(BOARD); true`);
  check(await a.until(`!!document.querySelector('.bd-drawer .bd-item[data-id="${pdfId}"]')`, 15000), "the library drawer shows the PDF");
  const cell = await a.js(`(() => {
    const n = document.querySelector('.bd-drawer .bd-item[data-id="${pdfId}"]');
    const m = n.querySelector(".bd-mark");
    return { no: n.classList.contains("no"), mark: m ? m.textContent : "", locked: !!n.querySelector(".bd-no"), img: !!n.querySelector("img") };
  })()`);
  check(cell && !cell.no && !cell.locked && cell.mark === "PDF" && cell.img, "the drawer cell is addable, has the PDF badge and its preview", cell);
  await a.js(`document.querySelector('.bd-drawer .bd-item[data-id="${pdfId}"]').click(); true`);
  check(await a.until(`BOARD.els.length === 1 && !!document.querySelector(".mboard .bd-el .bd-prev")`, 15000), "a tap puts the PDF on the board");
  check(await a.until(`(() => { const i = document.querySelector(".mboard .bd-el .bd-prev"); return !!i && i.getAttribute("src") && i.complete && i.naturalWidth === 640; })()`, 15000), "the board element shows the first-page preview");
  const first = await a.js(`(async () => {
    closeLayer(BOARD.drawer.el); boardFit(BOARD, null); await new Promise((r) => setTimeout(r, 600));
    const entry = BOARD.els[0], node = BOARD.nodes.get(entry.id), item = node && node.el.item;
    const img = node && node.img;
    return { kind: node && node.dom.querySelector(".bd-kind") ? node.dom.querySelector(".bd-kind").textContent : "", hasImg: !!img, thumb: img ? [img.naturalWidth, img.naturalHeight] : null,
      orig: !!(node && node.orig), hasOriginal: boardHasOriginal(item), ar: entry.g.h / entry.g.w, px: item && [item.width, item.height] };
  })()`);
  check(first && first.kind === "PDF" && first.hasImg && first.thumb && first.thumb[0] === 640, "the board side shows the preview and the PDF badge", first);
  check(first && !first.orig && !first.hasOriginal && Math.abs(first.ar - 792 / 612) < 0.03, "a PDF keeps to its preview (no original is opened), in the first page's shape", first);
  await a.js(`boardSelect(BOARD, []); true`);
  await wait(500);
  await shot(a, "board-pdf");
  await a.js(`closeLayer(BOARD.root); true`);
  check(await a.until(`!BOARD`, 8000), "the board closes");

  // ---------------------------------------------------------------- 3. the preview reaches a second device
  console.log("3: a second browser joins through the relay and shows the preview");
  await a.js(`openAddDevice(); true`);
  check(await a.until(`!!document.querySelector("#pair-code")`, 30000), "the first browser shows a pairing code");
  const code = await a.js(`document.querySelector("#pair-code").textContent.replace(/-/g, "")`);
  brB = await newBrowser();
  const b = await brB.tab();
  await b.s("Emulation.setDeviceMetricsOverride", { width: 700, height: 844, deviceScaleFactor: 1, mobile: false });
  await b.go("/#j=" + code);
  check(await b.until(`!!document.querySelector("#lf")`, 20000), "the second browser found the first");
  await b.js(`document.querySelector("#lb").click(); true`);
  check(await b.until(`!document.querySelector("#pw").hidden`, 60000), "the second browser asks for the library password");
  await b.js(`document.querySelector("#pw").value = ${J(PW)}; document.querySelector("#lb").click(); true`);
  check(await b.until(`!!document.querySelector("#fab")`, 60000), "the second browser joined");
  await b.js(`SAFE.archiveShown = true; localStorage.setItem("onlyHereSheetAt", String(Date.now()))`);
  await a.js(`SAFE.archiveShown = true; localStorage.setItem("onlyHereSheetAt", String(Date.now())); closeAll(); true`);
  const digest = (tab) => tab.js(`JSON.stringify([L.store.info().v, L.store.info().digest])`);
  const converged = async (ms = 90000) => { const end = Date.now() + ms; while (Date.now() < end) { if ((await digest(a)) === (await digest(b))) return true; await wait(200); } return false; };
  check(await converged(), "the second device has the library (equal vectors and checksums)");
  check(await b.until(`!!itemById(${J(pdfId)}) && itemById(${J(pdfId)}).has_thumb === true`, 20000), "the PDF record arrived with its preview's fields");
  check(await b.until(`(() => { const c = document.querySelector('#grid .card[data-id="${pdfId}"] img'); return !!c && c.complete && c.naturalWidth === 640 && c.naturalHeight === ${made.h}; })()`, 60000), "the second device's card shows the preview");
  check(await b.js(`(async () => await L.store.blobs.has(${J(pdfId)}, "thumb"))()`), "the preview was fetched and sealed on the second device");
  check(await b.js(`!!document.querySelector('#grid .card[data-id="${pdfId}"] .badge') && document.querySelector('#grid .card[data-id="${pdfId}"] .badge').textContent === "PDF"`), "the second device's card has the PDF badge");
  await brB.close();
  brB = null;

  // ---------------------------------------------------------------- 4. failures: one attempt, remembered, no retry
  console.log("4: a broken PDF and a locked PDF keep their badge, tried once");
  const brokenId = await addPdf("broken.pdf", B64.broken);
  check(await a.until(`VP.failed.has(${J(brokenId)})`, 30000), "a broken PDF: one attempt, remembered");
  const broken = await a.js(`(async () => {
    const it = itemById(${J(brokenId)}), c = document.querySelector('#grid .card[data-id="' + ${J(brokenId)} + '"]');
    const calls = window.__pdfCalls;
    videoPreviewWant([${J(brokenId)}]); videoPreviewWant([${J(brokenId)}]);
    await new Promise((r) => setTimeout(r, 800));
    return { has_thumb: it.has_thumb, why: videoPreviewWhy(${J(brokenId)}), calls, after: window.__pdfCalls,
      ph: !!c.querySelector(".ph"), badge: c.querySelector(".badge") ? c.querySelector(".badge").textContent : "", text: c.querySelector(".ph > div") ? c.querySelector(".ph > div").firstChild.textContent : "" };
  })()`);
  check(broken && broken.has_thumb === false && /^pdf: /.test(broken.why), "the broken PDF keeps its placeholder, with the reason", broken);
  check(broken && broken.calls === 2 && broken.after === 2, "asking again does not try the broken PDF again", broken && { calls: broken.calls, after: broken.after });
  check(broken && broken.ph && broken.badge === "PDF" && broken.text.toLowerCase() === "pdf", "its card stays the PDF placeholder with the PDF badge", broken);

  const lockedId = await addPdf("locked.pdf", B64.password);
  check(await a.until(`VP.failed.has(${J(lockedId)})`, 30000), "a password-protected PDF: one attempt, remembered (not left waiting)");
  const locked = await a.js(`(async () => {
    const it = itemById(${J(lockedId)}), c = document.querySelector('#grid .card[data-id="' + ${J(lockedId)} + '"]');
    const calls = window.__pdfCalls;
    const was = VP.tried.size;
    videoPreviewWant([${J(lockedId)}]);
    await new Promise((r) => setTimeout(r, 800));
    return { has_thumb: it.has_thumb, why: videoPreviewWhy(${J(lockedId)}), calls, after: window.__pdfCalls,
      ph: !!c.querySelector(".ph"), badge: c.querySelector(".badge") ? c.querySelector(".badge").textContent : "", open: document.querySelectorAll("iframe").length };
  })()`);
  check(locked && locked.has_thumb === false && /password/.test(locked.why), "the locked PDF says it needs a password, no preview", locked);
  check(locked && locked.calls === 3 && locked.after === 3, "asking again does not try the locked PDF again", locked && { calls: locked.calls, after: locked.after });
  check(locked && locked.ph && locked.badge === "PDF" && locked.open === 0, "its card stays the PDF placeholder with the badge; its frame is closed", locked);

  // (a reader that never says it is ready, for this one PDF)
  await a.js(`VP.pdfMs = 1500; window.__closed = 0; const __counted = window.pdfOpen;
    window.pdfOpen = () => { window.pdfOpen = __counted; return { ready: new Promise(() => {}), thumbSize: () => new Promise(() => {}), close: () => { window.__closed++; } }; }; true`);
  const silentId = await addPdf("silent.pdf", B64.silent);
  check(await a.until(`VP.busy`, 10000), "a PDF whose reader never answers is tried");
  const nextId = await addPdf("next.pdf", B64.next);
  check(await a.until(`VP.failed.has(${J(silentId)})`, 15000), "…and given up after its time");
  const silent = await a.js(`({ why: videoPreviewWhy(${J(silentId)}), closed: window.__closed })`);
  check(silent && silent.why === "pdf: timeout" && silent.closed === 1, "with the reason; its frame is closed", silent);
  await a.js(`VP.pdfMs = 60000; true`);
  check(await a.until(`itemById(${J(nextId)}).has_thumb === true`, 60000), "the PDF behind it gets its preview");
  check(await a.until(`!VP.busy && VP.queue.length === 0`, 10000), "the queue is idle");
  const cspA = await a.js(`JSON.stringify(window.__csp || [])`);
  check(cspA === "[]" && !a.errors.length, "no CSP violations or page errors", { csp: cspA, errors: a.errors });
} catch (e) {
  console.log("  FAIL", e && e.stack);
  fails++;
} finally {
  if (brB) await brB.close().catch(() => {});
  await brA.close().catch(() => {});
  srv.close();
  await relay.stop().catch(() => {});
  await rmrf(tmp);
}
console.log(fails ? `${fails} failed` : "pdf_preview: all passed");
process.exit(fails ? 1 : 0);
