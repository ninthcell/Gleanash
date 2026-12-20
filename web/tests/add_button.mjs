// The phone's add button: a round glass button at the bottom right (like the desktop's add button in its
// narrow layout) that opens a sheet with the same three entries as the desktop's add menu: pick photos
// and videos, paste, import from a web address. Paste no longer hides in the "more" sheet.
//
//   node web/tests/add_button.mjs [browser.exe] [--port 8852] [--dist <built web dir>]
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
  console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 500)));
  if (!ok) fails++;
  return ok;
};
const J = JSON.stringify;

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-addbtn-"));
let OUT = arg("dist", "");
if (!OUT) {
  OUT = path.join(tmp, "dist");
  const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${OUT}`], { encoding: "utf8" });
  if (r.status !== 0) { console.error(r.stderr || r.stdout); process.exit(1); }
}
const srv = await serveDist(OUT, +arg("port", 0) || 0);
let br = null;

const W = 390, H = 844;
const rect = (tab, sel) => tab.js(`(() => { const e = document.querySelector(${J(sel)}); if (!e) return null; const r = e.getBoundingClientRect(); return { x: r.x, y: r.y, w: r.width, h: r.height, r: r.right, b: r.bottom }; })()`);
const present = (tab, sel) => tab.js(`!!document.querySelector(${J(sel)})`);
const count = (tab) => tab.js(`S.lib.items.length`);
// A saved address opens its "saved" sheet 300 ms later: let it come up first, then close whatever is open.
const closeAllSheets = async (tab) => { await wait(700); await tab.js("closeAll()"); await wait(700); };
const openAdd = async (tab) => {
  await tab.js(`document.querySelector("#fab").click()`);
  const ok = await tab.until(`!!document.querySelector("#a-files")`, 4000);
  await wait(400);
  return ok;
};

try {
  br = await browser({ exe: EXE, profile: path.join(tmp, "profile"), base: srv.base });
  const t = await br.tab();
  await t.s("Emulation.setDeviceMetricsOverride", { width: W, height: H, deviceScaleFactor: 2, mobile: true });
  await t.s("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  await t.s("Page.bringToFront");
  await t.go("/");
  await t.js(`createLibrary("add button test", "add button password 1")`);
  check(await t.until(`!!L.store && !!S.lib`, 40000), "library created");
  await t.js(`enterLibrary()`);
  check(await t.until(`!!document.querySelector("#fab") && !document.querySelector("#fab").hidden`, 20000), "the phone shell is up with the add button");

  // ---------------------------------------------------------------- where it is
  console.log("1: the button");
  const f = await rect(t, "#fab");
  check(f && f.w === 52 && f.h === 52, "it is a 52px round button", f);
  check(f && W - f.r >= 10 && W - f.r <= 24 && H - f.b >= 10 && H - f.b <= 40, "at the bottom right corner", f);
  check(await t.js(`!document.querySelector("#stage").contains(document.querySelector("#fab"))`), "outside the stage (a transform there would move it)");
  check(!(await present(t, "#bar #fab")), "no longer in the top bar");
  check(await t.js(`getComputedStyle(document.querySelector("#fab")).borderRadius === "50%" || parseFloat(getComputedStyle(document.querySelector("#fab")).borderRadius) >= 26`), "round");
  check(await t.js(`document.querySelector("#fab").getAttribute("aria-label") === t("추가")`), "labelled");

  // ---------------------------------------------------------------- paste is not in "more" any more
  console.log("2: the more sheet");
  await t.js(`document.querySelector("#b-more").click()`);
  check(await t.until(`!!document.querySelector("#more-sheet")`, 4000), "the more sheet opens");
  check(!(await present(t, "#d-paste")), "it has no paste entry (it is in the add sheet)");
  check(!(await present(t, "#d-folderimp")) && !(await t.js(`[...document.querySelectorAll("#more-sheet .lbl")].some((l) => l.textContent.includes(t("폴더 가져오기…")))`)), "nor the folder import (it is in the add sheet)");
  await closeAllSheets(t);

  // ---------------------------------------------------------------- the sheet
  console.log("3: the add sheet");
  check(await openAdd(t), "the button opens a sheet");
  const labels = await t.js(`[...document.querySelectorAll("#a-files, #a-paste, #a-url")].map((b) => b.textContent.trim())`);
  check(J(labels) === J(["사진·동영상 선택…", "붙여넣기", "웹 주소에서 가져오기…"]), "three entries: files, paste, web address", labels);
  check((await rect(t, "#a-files")).h >= 44, "each is a full touch target");
  const folder = await t.js(`(() => { const b = document.querySelector("#a-folder"), last = [...document.querySelectorAll(".sheet .nav")].pop(); return b && { label: b.textContent.trim(), last: last === b, own: b.closest(".list") !== document.querySelector("#a-files").closest(".list") }; })()`);
  check(folder && folder.label === "폴더 가져오기…" && folder.last && folder.own, "the folder import last, in a group of its own (as the desktop's imports below a line)", folder);
  await closeAllSheets(t);

  // The folder entry opens the folder picker inside the tap itself.
  await t.js(`window.__dirPicked = 0; document.querySelector("#dir-picker").click = () => { window.__dirPicked++; };`);
  check(await openAdd(t), "it opens for the folder");
  await t.js(`document.querySelector("#a-folder").click()`);
  check((await t.js(`window.__dirPicked`)) === 1, "folder import: the folder picker opens");
  check(await t.until(`!document.querySelector("#a-folder")`, 4000), "and the sheet closes");
  await wait(600);

  // The file entry opens the picker inside the tap itself.
  await t.js(`window.__picked = 0; document.querySelector("#picker").click = () => { window.__picked++; };`);
  check(await openAdd(t), "it opens again");
  await t.js(`document.querySelector("#a-files").click()`);
  check((await t.js(`window.__picked`)) === 1, "photos and videos: the file picker opens");
  check(await t.until(`!document.querySelector("#a-files")`, 4000), "and the sheet closes");
  await wait(600);

  // Paste reads the clipboard (stubbed with one web address).
  const n0 = await count(t);
  await t.js(`Object.defineProperty(navigator, "clipboard", { configurable: true, value: { read: async () => [{ types: ["text/plain"], getType: async () => new Blob(["https://example.com/pasted-1"], { type: "text/plain" }) }] } })`);
  check(await openAdd(t), "it opens for paste");
  await t.js(`document.querySelector("#a-paste").click()`);
  check(await t.until(`S.lib.items.length === ${n0 + 1}`, 8000), "paste: the clipboard's address is saved", await count(t));
  await closeAllSheets(t);

  // Import from a web address: asks, rejects a non-address, saves a good one.
  const n1 = await count(t);
  check(await openAdd(t), "it opens for the address");
  await t.js(`document.querySelector("#a-url").click()`);
  check(await t.until(`!!document.querySelector("#dlg-in")`, 6000), "the address question opens");
  await t.js(`(() => { const i = document.querySelector("#dlg-in"); i.value = "not an address"; document.querySelector("#dlg-form").requestSubmit(); })()`);
  check(await t.until(`document.querySelector("#dlg-err") && document.querySelector("#dlg-err").textContent.length > 0`, 4000), "a non-address is refused in place");
  await t.js(`(() => { const i = document.querySelector("#dlg-in"); i.value = "https://example.com/imported-1.png"; document.querySelector("#dlg-form").requestSubmit(); })()`);
  check(await t.until(`S.lib.items.length === ${n1 + 1}`, 8000), "a web address is saved", await count(t));
  await closeAllSheets(t);

  // ---------------------------------------------------------------- when it hides
  console.log("4: when it hides");
  await t.js(`setView("trash")`);
  check(await t.until(`document.querySelector("#fab").hidden`, 4000), "hidden in the trash");
  await t.js(`setView("all")`);
  check(await t.until(`!document.querySelector("#fab").hidden`, 4000), "back in the library");
  await t.js(`setSelecting(true)`);
  check(await t.until(`document.querySelector("#fab").hidden`, 4000), "hidden while selecting");
  await t.js(`setSelecting(false)`);
  check(await t.until(`!document.querySelector("#fab").hidden`, 4000), "back after selecting");

  // The last row scrolls clear of it.
  const pad = await t.js(`parseFloat(getComputedStyle(document.querySelector("main")).paddingBottom)`);
  check(pad >= 72, "the grid's bottom padding clears the button", pad);

  console.log(t.errors.length ? "page errors:\n  " + t.errors.slice(0, 5).join("\n  ") : "no page errors");
  if (t.errors.length) fails++;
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
