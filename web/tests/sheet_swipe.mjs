// The phone's bottom sheets share one swipe model:
// a drag follows the finger and settles on its stops; the thresholds are fixed
// pixels or a flick speed, never a share of the viewport, so the same finger
// travel works on a phone and a tablet. The more/settings sheet (one stop) and
// the info sheet (half and full) behave alike; a dialog closes from the handle
// only; the body scrolls first, and a downward pull at its top is the sheet's.
//
//   node web/tests/sheet_swipe.mjs [browser.exe] [--port 8851] [--dist <built web dir>]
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

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-swipe-"));
let OUT = arg("dist", "");
if (!OUT) {
  OUT = path.join(tmp, "dist");
  const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${OUT}`], { encoding: "utf8" });
  if (r.status !== 0) { console.error(r.stderr || r.stdout); process.exit(1); }
}
const srv = await serveDist(OUT, +arg("port", 0) || 0);
let br = null;

const phone = async (tab, w, h) => {
  await tab.s("Emulation.setDeviceMetricsOverride", { width: w, height: h, deviceScaleFactor: 2, mobile: true });
  await tab.s("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  await tab.s("Page.bringToFront");
};
const present = (tab, sel) => tab.js(`!!document.querySelector(${J(sel)})`);
const rect = (tab, sel) => tab.js(`(() => { const r = document.querySelector(${J(sel)}).getBoundingClientRect(); return { x: r.x, y: r.y, w: r.width, h: r.height }; })()`);
const state = (tab) => tab.js(`(() => {
  const s = document.querySelector("#info-sheet");
  return s ? { half: s.classList.contains("half"), full: s.classList.contains("full"), scroll: s.scrollTop } : null;
})()`);
/** A touch drag; `delay` between moves sets the flick speed (~1.5 px/ms when 12, ~0.15 when 25). */
const swipe = async (tab, x, y, dx, dy, steps = 4, delay = 12) => {
  await tab.s("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x, y }] });
  for (let i = 1; i <= steps; i++) {
    await tab.s("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x: x + (dx * i) / steps, y: y + (dy * i) / steps }] });
    if (delay) await wait(delay);
  }
  await tab.s("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
};
const openMore = async (tab) => {
  await tab.js(`document.querySelector("#b-more").click()`);
  const ok = await tab.until(`!!document.querySelector("#more-sheet")`, 4000);
  await wait(400); // the open animation (the sheet must be in place before it is measured)
  return ok;
};
const closeAllSheets = async (tab) => { await tab.js("closeAll()"); await wait(600); };
const openInfo = async (tab, id) => {
  const r = await tab.js(`(() => { try { const it = itemById(${J(id)}); if (!it) return "no item"; openInfo(it); return "ok"; } catch (e) { return "ERR " + (e && (e.stack || e)); } })()`);
  const ok = await tab.until(`!!document.querySelector("#info-sheet")`, 4000);
  await wait(400);
  if (!ok) console.log("    openInfo:", r);
  return ok;
};

try {
  br = await browser({ exe: EXE, profile: path.join(tmp, "profile"), base: srv.base });
  const t = await br.tab();
  await phone(t, 390, 844);
  await t.go("/");
  await t.js(`createLibrary("swipe test", "swipe password 1")`);
  check(await t.until(`!!L.store && !!S.lib`, 40000), "library created");
  await t.js(`enterLibrary()`);
  check(await t.until(`!!document.querySelector("#b-more")`, 20000), "the phone shell is up");

  // ---------------------------------------------------------------- one-stop sheet (더 보기/설정)
  console.log("1: the settings sheet (one stop)");
  check(await openMore(t), "the more sheet opens");
  let g = await rect(t, "#more-sheet .grab");
  await swipe(t, g.x + g.w / 2, g.y + g.h / 2, 0, 130, 4, 12); // fast, past 110px
  check(await t.until(`!document.querySelector("#more-sheet")`, 4000), "a fast drag of 130px closes it");
  await wait(600);

  check(await openMore(t), "it opens again");
  g = await rect(t, "#more-sheet .grab");
  await swipe(t, g.x + g.w / 2, g.y + g.h / 2, 0, 40, 10, 25); // slow, under 110px
  await wait(450);
  check(await present(t, "#more-sheet"), "a slow 40px drag snaps back");
  check((await t.js(`document.querySelector("#more-sheet").style.transform`)) === "", "and leaves no inline transform");
  await closeAllSheets(t);

  check(await openMore(t), "it opens for a body drag");
  const body = await t.js(`(() => { const r = document.querySelector("#more-sheet").getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + Math.min(200, r.height - 40) }; })()`);
  await swipe(t, body.x, body.y, 0, 130, 4, 12);
  check(await t.until(`!document.querySelector("#more-sheet")`, 4000), "a downward body drag at the top closes it too");
  await wait(600);

  check(await openMore(t), "it opens for the scrolled case");
  await t.js(`(() => { const s = document.querySelector("#more-sheet"); const d = document.createElement("div"); d.style.height = "600px"; s.appendChild(d); s.scrollTop = 140; })()`);
  const scrolled = await t.js(`document.querySelector("#more-sheet").scrollTop`);
  check(scrolled > 0, "the body is scrolled", scrolled);
  const low = await t.js(`(() => { const r = document.querySelector("#more-sheet").getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + 250 }; })()`);
  await swipe(t, low.x, low.y, 0, 130, 4, 12);
  await wait(450);
  check(await present(t, "#more-sheet"), "a downward drag while the body is scrolled does not close it");
  await closeAllSheets(t);

  // ---------------------------------------------------------------- the info sheet (half and full)
  console.log("2: the info sheet (half/full)");
  const made = await t.js(`(async () => { try { const id = await addAddress("https://example.com/a.png"); await refreshLib(); return { id, there: !!itemById(id) }; } catch (e) { return { err: String(e && (e.stack || e)) }; } })()`);
  const ID = made && made.id;
  check(!!ID && made.there, "an item is made", made);
  check(await openInfo(t, ID), "the info sheet opens");
  let st = await state(t);
  check(st && st.half && !st.full, "it starts at half", st);

  g = await rect(t, "#info-sheet .grab");
  await swipe(t, g.x + g.w / 2, g.y + g.h / 2, 0, -80, 4, 12);
  await wait(450);
  st = await state(t);
  check(st && st.full, "an 80px upward drag opens it fully", st);

  g = await rect(t, "#info-sheet .grab");
  await swipe(t, g.x + g.w / 2, g.y + g.h / 2, 0, 60, 10, 25); // slow, under gap/2
  await wait(450);
  st = await state(t);
  check(st && st.full, "a slow 60px downward drag stays full", st);

  g = await rect(t, "#info-sheet .grab");
  await swipe(t, g.x + g.w / 2, g.y + g.h / 2, 0, 200, 4, 12);
  await wait(450);
  st = await state(t);
  check(st && st.half, "a downward drag of 200px collapses to half", st);

  g = await rect(t, "#info-sheet .grab");
  await swipe(t, g.x + g.w / 2, g.y + g.h / 2, 0, -40, 10, 25); // slow, under 72px
  await wait(450);
  st = await state(t);
  check(st && st.half, "a slow 40px upward drag stays half", st);

  g = await rect(t, "#info-sheet .grab");
  await swipe(t, g.x + g.w / 2, g.y + g.h / 2, 0, -80, 4, 12);
  await wait(450);
  st = await state(t);
  check(st && st.full, "80px upward opens it fully again", st);

  g = await rect(t, "#info-sheet .grab");
  await swipe(t, g.x + g.w / 2, g.y + g.h / 2, 0, 200, 4, 12);
  await wait(450);
  g = await rect(t, "#info-sheet .grab");
  await swipe(t, g.x + g.w / 2, g.y + g.h / 2, 0, 130, 4, 12);
  check(await t.until(`!document.querySelector("#info-sheet")`, 4000), "from half a 130px drag closes it");
  await wait(600);

  check(await openInfo(t, ID), "it opens for the photo/scrim drag");
  // The scrim above the half sheet belongs to the same sheet.
  await swipe(t, 195, 220, 0, 130, 4, 12);
  check(await t.until(`!document.querySelector("#info-sheet")`, 4000), "a drag on the scrim closes it");
  await wait(600);

  check(await openInfo(t, ID), "it opens for the typing case");
  await t.js(`document.querySelector("#i-name").focus()`);
  await wait(450);
  st = await state(t);
  check(st && st.full, "focusing a field opens it fully", st);
  const nameBox = await rect(t, "#i-name");
  await swipe(t, nameBox.x + 20, nameBox.y + nameBox.h / 2, 0, 160, 4, 12);
  await wait(450);
  check(await present(t, "#info-sheet"), "a drag started on a text field does not close it");

  // A phone's keyboard over the memo. The page shrinks under it (interactive-widget=resizes-content), as the
  // emulated height does here.
  const KB = 340;
  const keyboard = async (up) => { await t.s("Emulation.setDeviceMetricsOverride", { width: 390, height: up ? 844 - KB : 844, deviceScaleFactor: 2, mobile: true }); await wait(600); };
  const memo = () => t.js(`(() => { const r = document.querySelector("#i-note").getBoundingClientRect(); return { top: Math.round(r.top), bottom: Math.round(r.bottom), h: innerHeight, focus: document.activeElement && document.activeElement.id, ok: r.top >= 0 && r.bottom <= innerHeight }; })()`);
  await t.js(`document.querySelector("#info-sheet").scrollTop = 0; document.querySelector("#i-note").focus()`);
  await keyboard(true);
  let m = await memo();
  st = await state(t);
  check(st.full && m.ok && m.focus === "i-note", "the keyboard up: the memo above it", { st, m });
  await keyboard(false); // put down (the field keeps the focus)
  g = await rect(t, "#info-sheet .grab");
  await swipe(t, g.x + g.w / 2, g.y + g.h / 2, 0, 200, 4, 12);
  await wait(450);
  st = await state(t);
  m = await memo();
  check(st.half && m.focus !== "i-note", "folded to half while typing: the memo lets go", { st, m });
  // Tapped again: the whole sheet, the memo above the keyboard.
  const nb = await t.js(`(() => { const r = document.querySelector("#i-note").getBoundingClientRect(); return { x: r.x + 20, y: Math.min(r.y + 8, innerHeight - 4) }; })()`);
  await t.s("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: nb.x, y: nb.y }] });
  await t.s("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  await t.js(`document.querySelector("#i-note").focus()`); // (a tap low on the half sheet may land under its fold)
  await keyboard(true);
  m = await memo();
  st = await state(t);
  check(st.full && m.ok && m.focus === "i-note", "typed in again: the whole sheet, the memo above the keyboard", { st, m });
  // The keyboard put down and brought up again by a tap on the field that kept the focus (no focusin): still in sight.
  await keyboard(false);
  await t.js(`document.querySelector("#info-sheet").scrollTop = 0`);
  await keyboard(true);
  m = await memo();
  check(m.ok, "the keyboard up again over the focused memo: still in sight", m);
  await keyboard(false);
  await t.js(`document.activeElement.blur()`);
  await closeAllSheets(t);

  // ---------------------------------------------------------------- a dialog: the handle only
  console.log("3: a dialog closes from the handle only");
  await t.js(`askConfirm({ title: "swipe dialog" })`);
  check(await t.until(`!!document.querySelector("#confirm-dialog")`, 4000), "the dialog opens");
  const h3 = await rect(t, "#confirm-dialog h3");
  await swipe(t, h3.x + 20, h3.y + h3.h / 2, 0, 130, 4, 12);
  await wait(450);
  check(await present(t, "#confirm-dialog"), "a body drag does not close a dialog");
  g = await rect(t, "#confirm-dialog .grab");
  await swipe(t, g.x + g.w / 2, g.y + g.h / 2, 0, 130, 4, 12);
  check(await t.until(`!document.querySelector("#confirm-dialog")`, 4000), "a handle drag closes it");
  await wait(600);

  // ---------------------------------------------------------------- the same finger travel on a tablet
  console.log("4: the same travel on a tablet");
  await closeAllSheets(t);
  await phone(t, 820, 1180);
  await wait(500);
  check(await openInfo(t, ID), "the info sheet opens on the tablet");
  const halfVar = await t.js(`getComputedStyle(document.querySelector("#info-sheet")).getPropertyValue("--half-h").trim()`);
  check(halfVar === "621px", "the half height follows the tablet's viewport", halfVar);
  g = await rect(t, "#info-sheet .grab");
  await swipe(t, g.x + g.w / 2, g.y + g.h / 2, 0, -80, 4, 12);
  await wait(450);
  st = await state(t);
  check(st && st.full, "80px upward opens it fully on the tablet too (not 263px)", st);

  // ---------------------------------------------------------------- rotation: the half position follows
  console.log("5: rotation re-lays the half sheet out");
  await phone(t, 820, 820);
  await wait(600);
  let after = await t.js(`(() => {
    const s = document.querySelector("#info-sheet");
    return { half: s.classList.contains("half"), full: s.classList.contains("full"), halfVar: getComputedStyle(s).getPropertyValue("--half-h").trim() };
  })()`);
  check(after.halfVar === "431px", "the half height is recomputed on resize", after.halfVar);
  check(after.full, "the full state survives the resize", after);
  g = await rect(t, "#info-sheet .grab");
  await swipe(t, g.x + g.w / 2, g.y + g.h / 2, 0, 200, 4, 12); // full -> half
  await wait(450);
  after = await t.js(`(() => {
    const s = document.querySelector("#info-sheet");
    const r = s.getBoundingClientRect();
    return { half: s.classList.contains("half"), top: r.top, vh: innerHeight };
  })()`);
  check(after.half, "it collapses to half after the resize", after);
  check(Math.abs(after.top - (after.vh - 431)) <= 4, "the resting half position matches the new height", after);
  await closeAllSheets(t);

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
