// PDF reading position (web/js/4-viewer.js): stored per device in localStorage (`pdfPos`), never synced,
// and never kept for an item in a locked folder. Gleanash Go in headless Edge with a real library;
// the PDFs are built in memory at run time (nothing is written to disk).
//
// Checks: going to page 40 with an offset and a zoom below 100% is written 1 s later, closing and reopening resumes
// there, a reload (new session) still resumes, a different content hash starts on page 1, page 1 at
// offset 0 removes the entry, an item in a locked folder leaves nothing and locking its folder removes
// an existing entry, emptying the trash removes the entry, and above 200 entries the oldest by `at` is
// dropped.
//
//   node web/tests/pdf_resume.mjs [browser.exe] [--port N] [--dist dir]
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const arg = (k, d) => { const i = argv.indexOf("--" + k); return i >= 0 ? argv[i + 1] : d; };
const PW = "pdf resume test password";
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
const streamObj = (bytes) => {
  const b = Buffer.isBuffer(bytes) ? bytes : Buffer.from(bytes, "latin1");
  return Buffer.concat([Buffer.from(`<< /Length ${b.length} >>\nstream\n`, "latin1"), b, Buffer.from("\nendstream", "latin1")]);
};
/** A letter-size PDF with `n` pages; `tag` makes its content distinct (so different PDFs do not dedupe). */
function manyPagesPdf(n, tag) {
  const content = `0.15 0.35 0.75 rg 72 72 468 560 re S\n0 0 0 rg\nBT /F1 20 Tf 72 700 Td (Gleanash ${tag} page) Tj ET\n`;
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
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-pdfresume-"));
let OUT = arg("dist", "");
if (!OUT) {
  OUT = path.join(tmp, "dist");
  const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${OUT}`], { encoding: "utf8" });
  if (r.status !== 0) { console.error(r.stderr || r.stdout); process.exit(1); }
}
const srv = await serveDist(OUT, +arg("port", 0) || 0);
let br = null;
try {
  const B64 = {
    main: manyPagesPdf(60, "main").toString("base64"),
    trash: manyPagesPdf(20, "trash").toString("base64"),
    trim: manyPagesPdf(30, "trim").toString("base64"),
  };
  br = await browser({ exe: EXE, profile: path.join(tmp, "profile"), base: srv.base });
  const t = await br.tab();
  await t.s("Emulation.setDeviceMetricsOverride", { width: 430, height: 860, deviceScaleFactor: 1, mobile: false });
  await t.go("/");
  check(await t.until(`!!document.querySelector("#w-create")`, 20000), "first screen");
  await t.js(`document.querySelector("#w-create").click()`);
  await t.js(`document.querySelector("#lib-name").value = "PDF 위치"; document.querySelector("#pw").value = ${J(PW)}; document.querySelector("#pw2").value = ${J(PW)}; document.querySelector("#lb").click()`);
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
  const mainId = await addPdf("main.pdf", B64.main);
  const trashId = await addPdf("trash.pdf", B64.trash);
  const trimId = await addPdf("trim.pdf", B64.trim);
  check(!!mainId && !!trashId && !!trimId && new Set([mainId, trashId, trimId]).size === 3, "three distinct PDFs are in the library", [mainId, trashId, trimId]);
  // Let the first-page preview queue finish (it commits previews, which sends library events).
  check(await t.until(`[${J(mainId)}, ${J(trashId)}, ${J(trimId)}].every((id) => (DS.get(id) || {}).has_thumb)`, 30000), "the PDF previews are made");
  await wait(500);
  const mainCh = await t.js(`DS.get(${J(mainId)}).ch`);
  check(typeof mainCh === "string" && mainCh.length > 10, "the PDF item carries its content hash (ch)", mainCh);

  const stored = (id) => t.js(`(() => { const a = JSON.parse(localStorage.getItem("pdfPos") || "{}"); return a[${J(id)}] || null; })()`);
  const hasKey = (id) => t.js(`Object.prototype.hasOwnProperty.call(JSON.parse(localStorage.getItem("pdfPos") || "{}"), ${J(id)})`);
  const openOn = async (id, pages) => {
    await t.js(`refresh(); openViewer(S.list.findIndex((x) => x.id === ${J(id)})); true`);
    check(await t.until(`!!document.querySelector(".viewer") && document.querySelector(".viewer").dataset.id === ${J(id)}`, 8000), "the viewer opens on the PDF");
    check(await t.until(`!document.querySelector("#v-pdf").hidden && document.querySelector("#v-pdf-total").textContent === ${J(String(pages))}`, 30000), `the PDF bar shows ${pages} pages`);
  };
  const closeViewer = async () => { await t.js(`closeAll(); true`); await t.until(`!document.querySelector(".viewer")`, 5000); await wait(120); };
  const atPos = (page, offset, zoom) => t.until(`(async () => {
    const p = await S.viewerPdf.get();
    return !!p && p.page === ${page} && Math.abs(p.offset - ${offset}) < 0.03 && Math.abs(p.zoom - ${zoom}) < 0.01;
  })()`, 15000);

  // ---------------------------------------------------------------- 1. write after 1 s, close/reopen resumes
  console.log("1: page 40, offset and zoom, close and reopen");
  await openOn(mainId, 60);
  await t.js(`S.viewerPdf.goto({ page: 40, offset: 0.4, zoom: 0.5 })`);
  check(await atPos(40, 0.4, 0.5), "goto page 40 with offset 0.4 and zoom 0.5");
  await wait(1300);
  const e1 = await stored(mainId);
  check(e1 && e1.page === 40 && Math.abs(e1.offset - 0.4) < 0.03 && Math.abs(e1.zoom - 0.5) < 0.01 && e1.ch === mainCh && typeof e1.at === "number",
    "1 s after the move the position is stored with the content hash", e1);
  await closeViewer();
  await openOn(mainId, 60);
  check(await atPos(40, 0.4, 0.5), "reopening resumes page 40, offset and zoom 0.5", await t.js(`S.viewerPdf.get()`));

  // ---------------------------------------------------------------- 2. reload (a new session) still resumes
  console.log("2: reload");
  await closeViewer();
  await t.go("/");
  check(await t.until(`!!document.querySelector("#fab") && !!S.lib`, 30000), "the library opens after a reload");
  check(await t.until(`!!S.list && S.list.some((x) => x.id === ${J(mainId)})`, 10000), "the PDF is in the list after reload");
  await openOn(mainId, 60);
  check(await atPos(40, 0.4, 0.5), "after a reload the PDF still resumes page 40, offset and zoom 0.5", await t.js(`S.viewerPdf.get()`));

  // page hidden / pagehide writes before the 1 s debounce: go somewhere and reload at once
  console.log("2b: pagehide writes at once");
  await t.js(`S.viewerPdf.goto({ page: 25, offset: 0.5, zoom: 1.2 })`);
  check(await atPos(25, 0.5, 1.2), "goto page 25");
  await t.go("/");
  check(await t.until(`!!document.querySelector("#fab") && !!S.lib`, 30000), "the library opens after another reload");
  check(await t.until(`!!S.list && S.list.some((x) => x.id === ${J(mainId)})`, 10000), "the PDF is in the list again");
  await openOn(mainId, 60);
  check(await atPos(25, 0.5, 1.2), "reloading immediately resumes page 25 (written on pagehide)", await t.js(`S.viewerPdf.get()`));

  // ---------------------------------------------------------------- 3. a different content hash starts on page 1
  console.log("3: a different content hash");
  await closeViewer();
  await t.js(`(() => { const a = JSON.parse(localStorage.getItem("pdfPos")); a[${J(mainId)}].ch = "different-content-hash"; localStorage.setItem("pdfPos", JSON.stringify(a)); return true; })()`);
  await openOn(mainId, 60);
  await wait(700);
  const pAfterCh = await t.js(`S.viewerPdf.get()`);
  check(pAfterCh && pAfterCh.page === 1 && pAfterCh.offset === 0 && Math.abs(pAfterCh.zoom - 1) < 0.01, "a different ch starts on page 1", pAfterCh);
  check(!(await hasKey(mainId)), "the stale entry is dropped");
  await closeViewer();

  // ---------------------------------------------------------------- 4. page 1 offset 0 removes the entry
  console.log("4: page 1 offset 0");
  await openOn(mainId, 60);
  await t.js(`S.viewerPdf.goto({ page: 30, offset: 0.2, zoom: 1.25 })`);
  check(await atPos(30, 0.2, 1.25), "goto page 30");
  await closeViewer();
  check(!!(await stored(mainId)), "closing on page 30 stores it");
  await openOn(mainId, 60);
  check(await atPos(30, 0.2, 1.25), "reopening resumes page 30");
  await t.js(`S.viewerPdf.goto({ page: 1, offset: 0, zoom: 1 })`);
  check(await t.until(`(async () => { const p = await S.viewerPdf.get(); return !!p && p.page === 1 && p.offset === 0; })()`, 8000), "back to page 1 at offset 0");
  await wait(150);
  await closeViewer();
  check(!(await hasKey(mainId)), "page 1 at offset 0 removes the entry");

  // ---------------------------------------------------------------- 5. locked folder
  console.log("5: locked folder");
  await openOn(mainId, 60);
  await t.js(`S.viewerPdf.goto({ page: 40, offset: 0.3, zoom: 1.5 })`);
  check(await atPos(40, 0.3, 1.5), "goto page 40 before locking");
  await closeViewer();
  check(!!(await stored(mainId)), "the entry exists before its folder is locked");
  const fid = await t.js(`(async () => {
    const f = await DS.createFolder("Locked", null);
    await DS.edit([${J(mainId)}], { add_folders: [f.id] });
    await refreshLib();
    refresh();
    return f.id;
  })()`);
  check(!!fid && await t.js(`(DS.get(${J(mainId)}).folders || []).includes(${J(fid)})`), "the PDF is moved into a folder");
  await t.js(`DS.lockFolder(${J(fid)}, "folder lock password")`);
  check(await t.until(`(() => { const f = DS.folders().find((x) => x.id === ${J(fid)}); return !!f && f.locked; })()`, 8000), "the folder is locked");
  check(await t.until(`!Object.prototype.hasOwnProperty.call(JSON.parse(localStorage.getItem("pdfPos") || "{}"), ${J(mainId)})`, 5000), "locking the folder removes the existing entry");
  await t.until(`S.list.some((x) => x.id === ${J(mainId)})`, 8000);
  await openOn(mainId, 60);
  await t.js(`S.viewerPdf.goto({ page: 40, offset: 0.25, zoom: 1.1 })`);
  check(await atPos(40, 0.25, 1.1), "the PDF still opens while its folder is locked");
  await wait(1300);
  check(!(await hasKey(mainId)), "nothing is stored while the item is in a locked folder");
  await closeViewer();
  check(!(await hasKey(mainId)), "closing leaves no entry for the locked item");

  // ---------------------------------------------------------------- 6. emptying the trash
  console.log("6: emptying the trash");
  await openOn(trashId, 20);
  await t.js(`S.viewerPdf.goto({ page: 12, offset: 0.5, zoom: 1 })`);
  check(await atPos(12, 0.5, 1), "goto page 12");
  await closeViewer();
  check(!!(await stored(trashId)), "the trash PDF has a saved position");
  await t.js(`DS.edit([${J(trashId)}], { trash: true })`);
  check(!!(await hasKey(trashId)), "moving to the trash alone keeps the entry");
  await t.js(`DS.emptyTrash()`);
  check(await t.until(`!Object.prototype.hasOwnProperty.call(JSON.parse(localStorage.getItem("pdfPos") || "{}"), ${J(trashId)})`, 8000), "emptying the trash removes the entry");

  // ---------------------------------------------------------------- 7. above 200 entries, the oldest is dropped
  console.log("7: 200 entries");
  const fake = {};
  for (let i = 0; i < 200; i++) fake["old_" + i] = { page: 2, offset: 0.1, zoom: 1, at: 1000 + i, ch: "x" };
  await t.js(`localStorage.setItem("pdfPos", ${J(JSON.stringify(fake))}); true`);
  await openOn(trimId, 30);
  await t.js(`S.viewerPdf.goto({ page: 10, offset: 0.2, zoom: 1.25 })`);
  check(await atPos(10, 0.2, 1.25), "goto page 10");
  await closeViewer();
  const all = await t.js(`JSON.parse(localStorage.getItem("pdfPos") || "{}")`);
  const keys = Object.keys(all);
  check(keys.length === 200, "only 200 entries are kept", keys.length);
  check(!Object.prototype.hasOwnProperty.call(all, "old_0") && Object.prototype.hasOwnProperty.call(all, "old_1"), "the oldest entry by at is dropped");
  check(all[trimId] && all[trimId].page === 10 && Math.abs(all[trimId].offset - 0.2) < 0.03, "the new entry is kept", all[trimId]);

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
