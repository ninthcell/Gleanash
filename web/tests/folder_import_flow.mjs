// The web app's folder import (decision 1b), in
// headless Edge: the files of a picked folder (as `<input webkitdirectory>`
// gives them: each with its path in the folder) become a top folder with the
// same tree below it, items named after the files and dated by their file
// time; dot-files, Thumbs.db, *.part and empty files stay out; other files
// only on request; importing the same folder again adds nothing (equal
// content merged, no new item). The "more" sheet has the entry.
//   node web/tests/folder_import_flow.mjs [browser.exe] [--port N]
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const opt = (k, d) => { const i = argv.indexOf(k); return i >= 0 ? argv[i + 1] : d; };
const PORT = +opt("--port", process.env.RX_PORT_BASE ? +process.env.RX_PORT_BASE + 9 : 8971);
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 600))); if (!ok) fails++; return ok; };

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-folderimp-"));
const OUT = path.join(tmp, "dist");
const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${OUT}`], { encoding: "utf8" });
if (r.status !== 0) { console.error(r.stderr); process.exit(1); }
const srv = await serveDist(OUT, PORT);
const profile = path.join(tmp, "profile");
fs.mkdirSync(profile);
const br = await browser({ exe: EXE, profile, base: srv.base });

// The folder, as the page receives it: [path in the folder, bytes (a seed: a distinct small PNG), file time].
const T0 = 1_600_000_000_000;
const FILES = [
  ["Pictures/a.png", 1, T0],
  ["Pictures/sub/b.png", 2, T0 + 1000],
  ["Pictures/sub/deeper/c.png", 3, T0 + 2000],
  ["Pictures/sub/a-copy.png", 1, T0 + 3000], // the same content as a.png
  ["Pictures/sub/report.pdf", 9, T0 + 5000],
  ["Pictures/.hidden.png", 4, T0],
  ["Pictures/.git/x.png", 5, T0],
  ["Pictures/Thumbs.db", 6, T0],
  ["Pictures/left.png.part", 7, T0],
  ["Pictures/empty.png", 0, T0],
  ["Pictures/notes.txt", 8, T0 + 4000],
];
// Files made in the page (a PNG drawn on a canvas per seed) with their folder path set as the browser sets it.
const makeFiles = `(async () => {
  const png = async (seed) => { const c = document.createElement("canvas"); c.width = 8 + seed; c.height = 8; const x = c.getContext("2d"); x.fillStyle = "rgb(" + (seed * 40) + ",20,90)"; x.fillRect(0, 0, c.width, 8); return new Uint8Array(await (await new Promise((r) => c.toBlob(r, "image/png"))).arrayBuffer()); };
  const out = [];
  for (const [rel, seed, time] of ${JSON.stringify(FILES)}) {
    const name = rel.split("/").pop();
    const pdf = name.endsWith(".pdf");
    const bytes = seed === 0 ? new Uint8Array(0) : name.endsWith(".png") ? await png(seed) : new TextEncoder().encode(pdf ? "%PDF-1.4\\n% " + seed + "\\n" : "text " + seed);
    const f = new File([bytes], name, { type: name.endsWith(".png") ? "image/png" : pdf ? "application/pdf" : "", lastModified: time });
    Object.defineProperty(f, "webkitRelativePath", { value: rel });
    out.push(f);
  }
  return out;
})()`;

try {
  const t = await br.tab();
  await t.go("/");
  await t.js(`createLibrary("folder import test", "folder password 1")`);
  check(await t.until(`!!L.store && !!S.lib`), "library created");
  await t.js(`localStore.set("temporaryAddOk", "1")`);

  // The entry in the "more" sheet opens the folder picker.
  await t.js(`openMoreSheet()`);
  check(await t.until(`!!document.querySelector("#d-folderimp")`), "the more sheet has 폴더 가져오기");
  check(await t.js(`document.querySelector("#dir-picker").webkitdirectory === true`), "the picker takes a folder");
  check(await t.js(`document.querySelector("#picker").accept.includes("application/pdf")`), "the file picker takes PDFs");
  await t.js(`closeTop()`);
  await t.until(`!document.querySelector(".sheet")`);

  const run = async (all) => {
    // The screen settled (no sheet, no history step of a closing one still to come).
    await t.until(`!document.querySelector(".sheet")`);
    await new Promise((r) => setTimeout(r, 800));
    await t.js(`${makeFiles}.then((fs) => { window.__fiDone = false; webFolderImport(fs).then(() => (window.__fiDone = true), (e) => (window.__fiDone = "error " + e.message)); return true; })`);
    check(await t.until(`!!document.querySelector("#wfi-sheet")`), "the summary sheet");
    const sum = await t.js(`document.querySelector("#wfi-files .v").textContent`);
    if (all) await t.js(`document.querySelector("#wfi-all").checked = true`);
    await t.js(`document.querySelector("#wfi-go").click()`);
    const done = await t.until(`window.__fiDone`, 30000);
    check(done && (await t.js(`window.__fiDone`)) === true, "the import ran", done ? await t.js(`window.__fiDone`) : await t.js(`[...document.querySelectorAll(".sheet")].map((x) => x.id + ": " + x.textContent.slice(0, 200))`));
    return sum;
  };
  const sum = await run(false);
  check(/^5\b/.test(sum), "five media files counted (the copy and the PDF too; dot-files, Thumbs.db, .part and the empty file out)", sum);
  const state = async () => t.js(`(() => {
    const fs = DS.folders();
    const pathOf = (id) => { const p = []; let f = fs.find((x) => x.id === id); while (f) { p.unshift(f.name); f = fs.find((x) => x.id === f.parent); } return p.join("/"); };
    return { folders: fs.map((f) => pathOf(f.id)).sort(), items: S.lib.items.filter((i) => !i.deleted).map((i) => ({ name: i.name, ext: i.ext, mime: i.mime, folders: i.folders.map(pathOf).sort(), added: i.added })).sort((a, b) => a.name.localeCompare(b.name)) };
  })()`);
  const s1 = await state();
  check(JSON.stringify(s1.folders) === JSON.stringify(["Pictures", "Pictures/sub", "Pictures/sub/deeper"]), "the tree under a top folder named like the folder", s1.folders);
  check(JSON.stringify(s1.items.map((i) => i.name)) === JSON.stringify(["a", "b", "c", "report"]), "items named after their files; the copy merged into a; the PDF taken", s1.items);
  const a = s1.items.find((i) => i.name === "a"), c = s1.items.find((i) => i.name === "c"), pdf = s1.items.find((i) => i.name === "report");
  check(a && JSON.stringify(a.folders) === JSON.stringify(["Pictures", "Pictures/sub"]), "the copy's folder added to a", a);
  check(c && c.added === T0 + 2000 && JSON.stringify(c.folders) === JSON.stringify(["Pictures/sub/deeper"]), "dated by the file time, in its folder", c);
  check(pdf && pdf.ext === "pdf" && pdf.mime === "application/pdf" && JSON.stringify(pdf.folders) === JSON.stringify(["Pictures/sub"]), "the PDF saved as application/pdf in its folder", pdf);
  // Again, with the other files: only notes.txt is new; the folders are the same ones.
  const n = await t.js(`S.lib.items.length`);
  await run(true);
  const s2 = await state();
  check(JSON.stringify(s2.folders) === JSON.stringify(s1.folders), "no new folders", s2.folders);
  check(s2.items.length === 5 && s2.items.some((i) => i.name === "notes"), "only the other file is new", s2.items.map((i) => i.name));
  check((await t.js(`S.lib.items.length`)) === n + 1, "one new record");
  check(t.errors.length === 0, "no exceptions on the page", t.errors);
} finally {
  await br.close();
  srv.close();
  rmrf(tmp);
}
console.log(fails ? `${fails} FAILED` : "all ok");
process.exit(fails ? 1 : 0);
