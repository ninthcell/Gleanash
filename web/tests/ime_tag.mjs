// Enter while the last Hangul syllable of a tag is still being composed must
// add one tag ("태그"), not the tag and then the leftover syllable ("태그",
// "그"). Headless Edge has no input method, so the composition is driven
// through the DevTools protocol:
//   1. Input.insertText("태")                      committed text
//   2. Input.imeSetComposition("그")               "그" is being composed (the
//      page sees compositionstart / input with isComposing)
//   3. Input.dispatchKeyEvent Enter, keyCode 229   the Enter that a Korean IME
//      sends while composing: keydown with key "Enter", keyCode 229 and
//      isComposing = true (Blink sets it from the open composition)
//   4. Input.insertText("그")                      the IME commits the syllable
//      (ends the composition: compositionend)
//   5. Input.dispatchKeyEvent Enter, keyCode 13    the Enter after it
// What this exercises: the page's keydown handler receiving an Enter during a
// real (Blink-side) composition, and the commit afterwards. What it does not:
// an actual OS input method's own event order (which differs by platform and
// browser; the handler ignores every keydown with isComposing or keyCode 229,
// which covers the orders documented for Chrome, Safari and Firefox).
// The same sequence is run in the tag field of the info sheet, the tag sheet
// of a selection, and the one-line text dialog (folder name), whose Enter
// must not submit while composing.
//   node web/tests/ime_tag.mjs [browser.exe] [--dist <built web dir>]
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
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 600))); if (!ok) fails++; return ok; };

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-ime-"));
let OUT = arg("dist", "");
if (!OUT) {
  OUT = path.join(tmp, "dist");
  const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${OUT}`], { encoding: "utf8" });
  if (r.status !== 0) { console.error(r.stderr); process.exit(1); }
}
const srv = await serveDist(OUT);
let br = null;
const J = JSON.stringify;

try {
  br = await browser({ exe: EXE, profile: path.join(tmp, "profile"), base: srv.base });
  const a = await br.tab();
  await a.go("/");
  await a.js(`createLibrary("ime test", "ime password 1")`);
  check(await a.until(`!!L.store && !!S.lib`, 40000), "library created");
  await a.js(`enterLibrary()`);
  const ID = await a.js(`(async () => { const id = await addAddress("https://example.com/p.png"); await refreshLib(); return id; })()`);
  // Every keydown / composition event the page sees, to report what was exercised.
  await a.js(`window.__ev = []; for (const k of ["keydown", "compositionstart", "compositionend"]) document.addEventListener(k, (e) => __ev.push(k + (e.key ? ":" + e.key : "") + (e.keyCode !== undefined ? "/" + e.keyCode : "") + (e.isComposing ? "/composing" : "") + (e.data !== undefined ? "/" + e.data : "")), true)`);
  const key = (keyCode) => a.s("Input.dispatchKeyEvent", { type: "rawKeyDown", key: "Enter", code: "Enter", windowsVirtualKeyCode: keyCode, nativeVirtualKeyCode: keyCode });
  const keyUp = () => a.s("Input.dispatchKeyEvent", { type: "keyUp", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, nativeVirtualKeyCode: 13 });
  const typeTag = async () => {
    await a.s("Input.insertText", { text: "태" });
    await a.s("Input.imeSetComposition", { text: "그", selectionStart: 1, selectionEnd: 1 });
    await key(229); await keyUp();
    await a.s("Input.insertText", { text: "그" });
    await key(13); await a.s("Input.dispatchKeyEvent", { type: "char", key: "Enter", text: "\r", windowsVirtualKeyCode: 13 }); await keyUp();
    await wait(600);
  };

  console.log("1: the info sheet's tag field");
  await a.js(`openInfo(itemById(${J(ID)}))`);
  await a.until(`!!document.querySelector("#info-sheet")`);
  await a.js(`(() => { const b = document.querySelector('#i-tags [data-r="add"]'); if (b) b.click(); document.querySelector('#i-tags [data-r="in"]').focus(); })()`);
  check(await a.js(`document.activeElement === document.querySelector('#i-tags [data-r="in"]')`), "the tag field has the focus");
  await typeTag();
  const ev1 = await a.js(`__ev.splice(0)`);
  check(ev1.some((e) => e === "keydown:Enter/229/composing"), "the page saw an Enter keydown during the composition (keyCode 229, isComposing)", ev1);
  check(ev1.includes("compositionend") || ev1.some((e) => e.startsWith("compositionend")), "…and the composition ending", ev1);
  await a.until(`itemById(${J(ID)}).tags.length > 0`, 5000);
  await wait(400);
  const tags1 = await a.js(`itemById(${J(ID)}).tags`);
  check(J(tags1) === J(["태그"]), "exactly one tag, \"태그\" (not \"태그\" and \"그\")", tags1);
  check(await a.js(`document.querySelector('#i-tags [data-r="in"]').value`) === "", "the field is empty afterwards");
  await a.js(`closeAll()`); await wait(500);

  console.log("2: the tag sheet of a selection");
  await a.js(`S.sel = new Set([${J(ID)}]); openTagSheet([${J(ID)}])`);
  await a.until(`!!document.querySelector('#ti [data-r="in"]')`);
  await a.js(`document.querySelector('#ti [data-r="in"]').focus()`);
  await typeTag();
  const chips2 = await a.js(`[...document.querySelectorAll('#ti [data-r="chips"] .chip')].map((c) => c.textContent.trim())`);
  check(J(chips2) === J(["태그"]), "one chip, \"태그\"", chips2);
  await a.js(`closeAll()`); await wait(500);

  console.log("3: the text dialog (folder name)");
  await a.js(`void (window.__name = typeof askText === "function" ? askText({ title: "새 폴더 이름" }) : Promise.resolve("no dialog"))`);
  if (await a.js(`!!document.querySelector("#dlg-in")`)) {
    await a.js(`document.querySelector("#dlg-in").focus()`);
    await a.s("Input.insertText", { text: "태" });
    await a.s("Input.imeSetComposition", { text: "그", selectionStart: 1, selectionEnd: 1 });
    await key(229); await keyUp();
    await wait(300);
    check(await a.js(`!!document.querySelector("#dlg-in") && document.querySelector("#text-dialog").classList.contains("open")`), "Enter during the composition does not submit");
    await a.s("Input.insertText", { text: "그" });
    await key(13); await a.s("Input.dispatchKeyEvent", { type: "char", key: "Enter", text: "\r", windowsVirtualKeyCode: 13 }); await keyUp();
    check(await a.js(`window.__name`) === "태그", "the Enter after it submits the whole name", await a.js(`window.__name`));
  } else check(false, "the text dialog opens");
  const errs = a.errors;
  check(!errs.length, "no page errors", errs);
} catch (e) {
  console.error(e);
  fails++;
} finally {
  if (br) await br.close().catch(() => {});
  srv.close();
  await wait(300);
  await rmrf(tmp);
}
console.log(fails ? `${fails} failed` : "all passed");
process.exit(fails ? 1 : 0);
