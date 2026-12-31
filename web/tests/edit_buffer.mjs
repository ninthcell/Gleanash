// E5(b) on the web app (verify/notes/user-props.md): what an incoming update
// does to the item sheet the user is editing. Two tabs of one headless
// browser share the library; tab 2 is the "other device" (its commits reach
// tab 1 as store events, which run refreshLib, the same path as a sync).
//
// Checked (should hold, and does today):
//   - text typed in the name / memo field, not yet committed, survives an
//     incoming rename / memo change of the same item (focus and text kept),
//     and is committed on blur over the remote value;
//   - leaving a field without typing writes nothing (no stale write-back).
// Checked (were bugs, fixed on the dedupe branch: the sheet saved a snapshot
// taken when it opened instead of the user's change):
//   - tags: adding a tag in the sheet keeps a tag another device added
//     meanwhile (the sheet sends element adds / removes, not the whole list);
//   - folders: the same for the folder picker (only what the user toggled; each tap is written at once, no button);
//   - stars: tapping a star toggles against the rating stored now;
//   - the address of a link (or address-only) item takes only a web address.
//   node web/tests/edit_buffer.mjs [browser.exe]
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 400))); if (!ok) fails++; return ok; };


const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-editbuf-"));
const OUT = path.join(tmp, "dist");
const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${OUT}`], { encoding: "utf8" });
if (r.status !== 0) { console.error(r.stderr); process.exit(1); }
const srv = await serveDist(OUT);
const profile = path.join(tmp, "profile");
fs.mkdirSync(profile);
let br = null;
const J = JSON.stringify;

try {
  br = await browser({ exe: EXE, profile, base: srv.base });
  const a = await br.tab();
  await a.go("/");
  await a.js(`createLibrary("edit test", "edit password 1")`);
  check(await a.until(`!!L.store && !!S.lib`, 40000), "library created");
  await a.js(`enterLibrary()`);
  const ID = await a.js(`(async () => { const id = await addAddress("https://example.com/p.png"); await patchItem(id, { name: "start", annotation: "memo0", tags: ["a"], star: 3 }); return id; })()`);
  const F1 = await a.js(`(async () => (await createFolder("F1")).id)()`);
  const F2 = await a.js(`(async () => (await createFolder("F2")).id)()`);
  await a.js(`editItems([${J(ID)}], { add_folder: ${J(F1)} })`);
  const b = await br.tab();
  await b.go("/");
  check(await b.until(`!!S.lib && !!itemById(${J(ID)})`, 20000), "second tab (the other device) sees the item");
  const remote = async (patch, cond) => {
    await b.js(`editItems([${J(ID)}], ${J(patch)})`);
    return a.until(cond, 15000);
  };
  const item = () => a.js(`(() => { const x = itemById(${J(ID)}); return { name: x.name, annotation: x.annotation, tags: x.tags, folders: x.folders, star: x.star }; })()`);

  // ---------------------------------------------------------- 1. typing
  console.log("1: typing in the name field while the other device renames");
  await a.js(`openInfo(itemById(${J(ID)}))`);
  await a.js(`(() => { const e = document.querySelector("#i-name"); e.focus(); e.select(); })()`);
  await a.s("Input.insertText", { text: "typed here" });
  check(await remote({ name: "remote name" }, `itemById(${J(ID)}).name === "remote name"`), "remote rename arrived");
  await wait(300);
  const st1 = await a.js(`({ focus: document.activeElement && document.activeElement.id, value: document.querySelector("#i-name").value })`);
  check(st1.focus === "i-name" && st1.value === "typed here", "focused field keeps the typed text", st1);
  await a.js(`document.querySelector("#i-name").blur()`);
  check(await a.until(`itemById(${J(ID)}).name === "typed here"`, 10000), "blur commits the typed text over the remote rename (the later edit)", await item());

  console.log("2: typing in the memo while the other device edits the memo");
  await a.js(`(() => { const e = document.querySelector("#i-note"); e.focus(); e.select(); })()`);
  await a.s("Input.insertText", { text: "my memo" });
  check(await remote({ annotation: "remote memo" }, `itemById(${J(ID)}).annotation === "remote memo"`), "remote memo arrived");
  await wait(300);
  const st2 = await a.js(`({ focus: document.activeElement && document.activeElement.id, value: document.querySelector("#i-note").value })`);
  check(st2.focus === "i-note" && st2.value === "my memo", "focused memo keeps the typed text", st2);
  await a.js(`document.querySelector("#i-note").blur()`);
  check(await a.until(`itemById(${J(ID)}).annotation === "my memo"`, 10000), "blur commits the memo", await item());

  console.log("3: focusing and leaving a field showing a stale value");
  check(await remote({ name: "renamed elsewhere" }, `itemById(${J(ID)}).name === "renamed elsewhere"`), "remote rename arrived (sheet shows the old name)");
  const shown = await a.js(`document.querySelector("#i-name").value`);
  await a.js(`(() => { const e = document.querySelector("#i-name"); e.focus(); e.blur(); })()`);
  await wait(800);
  check((await item()).name === "renamed elsewhere", "no stale write-back on focus + blur without typing", { shown, now: await item() });
  await a.js(`closeAll()`);

  // ---------------------------------------------------------- remote changes under an open sheet
  console.log("4: tags edited in an open sheet while the other device adds a tag");
  await a.js(`openInfo(itemById(${J(ID)}))`);
  check(await remote({ add_tags: ["remote"] }, `itemById(${J(ID)}).tags.includes("remote")`), "remote tag arrived");
  await a.js(`(() => { const i = document.querySelector('#i-tags [data-r="in"]'); i.focus(); i.value = "mine"; i.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })); })()`);
  await a.until(`itemById(${J(ID)}).tags.includes("mine")`, 10000);
  const t4 = await item();
  check(t4.tags.includes("remote") && t4.tags.includes("mine"), "adding a tag in the sheet keeps the tag the other device added", t4.tags);
  await a.js(`closeAll()`);

  console.log("5: folders picked in an open sheet while the other device adds a folder");
  await a.js(`openInfo(itemById(${J(ID)}))`);
  check(await remote({ add_folder: F2 }, `itemById(${J(ID)}).folders.includes(${J(F2)})`), "remote folder membership arrived");
  await a.js(`document.querySelector("#i-fadd").click()`);
  await a.until(`!!document.querySelector('#fl [data-f="${F1}"]')`, 5000);
  // The user removes F1 only; F2 was added remotely and is not touched.
  await a.js(`document.querySelector('#fl [data-f="${F1}"]').click()`);
  await a.until(`!itemById(${J(ID)}).folders.includes(${J(F1)})`, 10000);
  const t5 = await item();
  check(t5.folders.includes(F2) && !t5.folders.includes(F1), "removing one folder in the picker keeps the folder the other device added", t5.folders);
  check(await a.js(`!!document.querySelector("#fl") && !document.querySelector("#f-ok")`), "the tap is written while the picker is open, and there is no 확인 button");
  const line = () => a.js(`document.querySelector("#i-folders").textContent`);
  check(await a.until(`document.querySelector("#i-folders").textContent === "F2"`, 5000), "the info sheet's folder line follows", await line());
  // Quick taps are written in their order: on, off, on.
  await a.js(`(() => { const b = document.querySelector('#fl [data-f="${F1}"]'); b.click(); b.click(); b.click(); })()`);
  check(await a.until(`document.querySelector("#i-folders").textContent.includes("F1")`, 10000) && (await wait(500), (await item()).folders.includes(F1)), "three quick taps end on", await item());
  // A write that fails puts the box back.
  await a.js(`(() => { window.__edit = DS.edit; DS.edit = async () => { throw new Error("no"); }; document.querySelector('#fl [data-f="${F1}"]').click(); })()`);
  check(await a.until(`document.querySelector('#fl [data-f="${F1}"]').getAttribute("aria-pressed") === "true"`, 5000) && (await item()).folders.includes(F1), "a failed write puts the box back");
  await a.js(`DS.edit = window.__edit`);
  // A new folder takes the picture in at once.
  await a.js(`document.querySelector("#f-new").click()`);
  await a.until(`!!document.querySelector("#dlg-in")`, 5000);
  await a.js(`(() => { document.querySelector("#dlg-in").value = "F3"; document.querySelector("#dlg-ok").click(); })()`);
  check(await a.until(`S.lib.folders.some((f) => f.name === "F3" && itemById(${J(ID)}).folders.includes(f.id))`, 10000), "a new folder takes the picture in at once", await item());
  check(await a.until(`[...document.querySelectorAll('#fl [aria-pressed="true"]')].some((b) => b.textContent.includes("F3"))`, 5000), "and is listed, on");
  await a.js(`editItems([${J(ID)}], { remove_folders: [${J(F1)}] })`);
  await a.js(`closeAll()`);

  console.log("6: rating tapped in an open sheet after the other device changed it");
  await a.js(`openInfo(itemById(${J(ID)}))`);
  check(await remote({ star: 0 }, `itemById(${J(ID)}).star === 0`), "remote rating 0 arrived (sheet still shows 3)");
  await a.js(`document.querySelector('#i-stars [data-s="3"]').click()`);
  await wait(800);
  const t6 = await item();
  check(t6.star === 3, "tapping 3 stars after the other device set 0 gives 3 (toggled against the stored rating)", t6.star);
  await a.js(`closeAll()`);

  await a.until(`!document.querySelector(".sheet")`, 5000); // the closed sheets are gone (they have the same ids)
  console.log("7: folders of a selection: on for all, half for some; off takes the pictures out");
  const ID2 = await a.js(`(async () => { const id = await addAddress("https://example.com/q.png"); await editItems([id], { add_folder: ${J(F1)} }); await editItems([id], { add_folder: ${J(F2)} }); return id; })()`);
  await a.until(`itemById(${J(ID2)}).folders.includes(${J(F1)}) && itemById(${J(ID2)}).folders.includes(${J(F2)})`, 10000);
  // ID is in F2 only, ID2 in F1 and F2: F2 is on, F1 is half.
  await a.js(`(() => { S.sel = new Set([${J(ID)}, ${J(ID2)}]); addSelectionToFolders(); })()`);
  await a.until(`!!document.querySelector('#fl [data-f="${F1}"]')`, 5000);
  const state = (f) => a.js(`document.querySelector('#fl [data-f="${f}"]').getAttribute("aria-pressed")`);
  check((await state(F2)) === "true" && (await state(F1)) === "mixed", "a folder both pictures are in is on, one only one is in is half", [await state(F2), await state(F1)]);
  await a.js(`document.querySelector('#fl [data-f="${F2}"]').click()`); // off: takes both out of F2
  await a.js(`document.querySelector('#fl [data-f="${F1}"]').click()`); // half → on: puts both in F1
  await a.until(`itemById(${J(ID)}).folders.includes(${J(F1)})`, 10000);
  await a.js(`document.querySelector('#fl [data-f="${F1}"]').click()`); // off
  await a.js(`document.querySelector('#fl [data-f="${F1}"]').click()`); // half again: only the one that was in it
  check((await state(F1)) === "mixed" && await a.until(`!itemById(${J(ID)}).folders.includes(${J(F1)}) && itemById(${J(ID2)}).folders.includes(${J(F1)})`, 10000), "off, then half again: only the picture that was in it is back");
  await a.js(`document.querySelector('#fl [data-f="${F1}"]').click()`); // on
  await a.until(`itemById(${J(ID)}).folders.includes(${J(F1)})`, 10000);
  check((await state(F2)) === "false" && (await state(F1)) === "true", "a tap turns half into on and on into off", [await state(F2), await state(F1)]);
  await a.until(`!itemById(${J(ID2)}).folders.includes(${J(F2)})`, 10000);
  const t7 = await Promise.all([ID, ID2].map((id) => a.js(`itemById(${J(id)}).folders`)));
  check(t7.every((f) => f.includes(F1) && !f.includes(F2)), "both pictures are in F1 and out of F2", t7);
  await a.js(`closeAll()`);
  // The phone's selection ends when the picker closes after a change, and stays when nothing changed.
  await a.until(`!document.querySelector(".sheet")`, 5000);
  await a.js(`(() => { setSelecting(true); S.sel = new Set([${J(ID)}, ${J(ID2)}]); addSelectionToFolders(); })()`);
  await a.until(`layers.length === 1 && !!document.querySelector('.sheet.open #fl')`, 5000);
  await a.js(`closeTop()`);
  await a.until(`!layers.length`, 5000);
  await wait(300);
  check(await a.js(`S.selecting && S.sel.size === 2`), "closing the picker without a change keeps the selection");
  await a.js(`addSelectionToFolders()`);
  await a.until(`layers.length === 1`, 5000);
  await a.js(`[...document.querySelectorAll('#fl [data-f="${F2}"]')].pop().click()`);
  await a.until(`itemById(${J(ID)}).folders.includes(${J(F2)})`, 10000);
  await a.js(`closeTop()`);
  check(await a.until(`!S.selecting && !S.sel.size && !entries.length`, 5000), "closing it after a change ends the selection");
  await a.js(`closeAll()`);

  console.log("8: a link takes only a web address; a media item's source takes anything");
  const address = () => a.js(`(() => { const x = itemById(${J(ID)}); return { url: x.url, star: x.star }; })()`);
  const before = await address();
  for (const bad of ["", "file:///c:/x.exe", "javascript:alert(1)"]) {
    const said = await a.js(`editItems([${J(ID)}], { url: ${J(bad)}, star: 1 }).then(() => "", (e) => e.message)`);
    check(said.includes("http://"), `refused for an address-only item: ${J(bad)}`, said);
  }
  check(J(await address()) === J(before), "nothing of a refused edit is written", await address());
  await a.js(`openInfo(itemById(${J(ID)}))`);
  const type = (v) => a.js(`(() => { const e = document.querySelector("#i-url"); e.value = ${J(v)}; e.dispatchEvent(new Event("change")); })()`);
  const field = (v) => a.until(`document.querySelector("#i-url").value === ${J(v)}`, 10000);
  await type("not an address");
  check(await field(before.url), "in the sheet the refused address goes back to the one before");
  await type(" HTTPS://example.com/new ");
  check(await field("https://example.com/new") && (await address()).url === "https://example.com/new", "a web address is taken, its scheme in lower case", await address());
  await a.js(`closeAll()`);
  const media = await a.js(`(async () => { const c = new OffscreenCanvas(8, 8); c.getContext("2d").fillRect(0, 0, 4, 4); const id = await addLocalFile(new File([await c.convertToBlob()], "m.png", { type: "image/png" }), {}); await refreshLib(); await editItems([id], { url: "a book, page 3" }); return itemById(id).url; })()`);
  check(media === "a book, page 3", "a media item's source is free text", media);
} catch (e) {
  console.error(e);
  fails++;
} finally {
  if (br) await br.close().catch(() => {});
  srv.close();
  await wait(300);
  rmrf(tmp);
}
console.log(fails ? `${fails} failed` : "all passed");
process.exit(fails ? 1 : 0);
