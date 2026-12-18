// The phone drawer's row menus: a long press on a folder, a tag or the
// trash opens, as a sheet, the menu a right-click opens on the same row of the desktop sidebar.
//   - a folder: 하위 폴더 만들기, 이름 바꾸기, 옮기기…, the colours, 비밀번호 걸기…, 폴더 삭제;
//     a rename and a colour reach the library, the drawer stays open and shows them;
//   - a tag: 이름 바꾸기 (every picture that carries it), 태그 삭제;
//   - the trash: 최근 삭제…, 휴지통 비우기;
//   - the release that ends a long press does not choose the row; a short tap still does;
//   - a press that moves (a scroll, a swipe) opens nothing; a row without a menu (전체) opens nothing;
//   - a contextmenu event (a mouse's right button, Android's own long press) opens the same sheet, once.
//
//   node web/tests/drawer_menu.mjs [browser.exe] [--port 8852]   (SHOTS=<dir>: keep a picture of each menu)
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const PORT = +(argv[argv.indexOf("--port") + 1] || 0) || 0;
let fails = 0;
const check = (ok, what, got) => {
  console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 400)));
  if (!ok) fails++;
  return ok;
};

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-drawer-menu-"));
const DIST = path.join(tmp, "dist");
const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${DIST}`], { encoding: "utf8" });
if (r.status !== 0) { console.error(r.stderr || r.stdout); process.exit(1); }
const srv = await serveDist(DIST, PORT);
let br = null;

try {
  br = await browser({ exe: EXE, profile: path.join(tmp, "profile"), base: srv.base });
  const t = await br.tab();
  await t.s("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
  await t.s("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  await t.s("Page.bringToFront");
  await t.go("/");
  await t.until(`!!document.querySelector("#w-create")`, 20000);
  await t.js(`createLibrary("menu test", "menu password 1")`);
  await t.until(`!!L.store && !!S.lib`, 40000);
  await t.js(`enterLibrary()`);
  check(await t.until(`!!document.querySelector("#fab")`, 20000), "library made (the phone shell is up)");

  // Two tagged pictures and a folder.
  await t.js(`(async () => {
    const png = Uint8Array.from(atob("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="), (c) => c.charCodeAt(0));
    const png2 = Uint8Array.from(atob("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="), (c) => c.charCodeAt(0));
    await uploadFiles([new File([png], "a.png", { type: "image/png" }), new File([png2], "b.png", { type: "image/png" })], { folders: [], tags: ["cat"] });
    await DS.createFolder("Trips", null);
  })()`);
  check(await t.until(`S.lib.items.filter((i) => i.tags.includes("cat")).length === 2 && DS.folders().some((f) => f.name === "Trips")`, 20000), "two pictures tagged 'cat' and a folder 'Trips'");
  const fid = await t.js(`DS.folders().find((f) => f.name === "Trips").id`);
  await t.until(`!!document.querySelector(".sheet.open")`, 5000); // the upload's "saved" sheet comes a little later
  await t.js(`closeAll()`);
  check(await t.until(`!document.querySelector(".sheet")`, 3000), "the upload's sheet is closed");

  const openDrawer = async () => {
    await t.js(`document.querySelector("#b-drawer").click()`);
    await t.until(`!!document.querySelector("#drawer.open")`, 3000);
    await wait(320);
  };
  /** SHOTS=<dir>: keep a picture of the step (evidence for a review). */
  const shoot = async (name) => {
    if (!process.env.SHOTS) return;
    await t.until(`!document.querySelector("#toast.show")`, 6000); // a toast from the step before goes first
    await wait(400);
    const shot = await t.s("Page.captureScreenshot", { format: "png" });
    fs.writeFileSync(path.join(process.env.SHOTS, name + ".png"), Buffer.from(shot.result.data, "base64"));
  };
  const openDrawerIfClosed = async () => {
    await t.until(`!document.querySelector("#drawer") || !!document.querySelector("#drawer.open")`, 3000); // a closing drawer finishes first
    await wait(100);
    if (!(await t.js(`!!document.querySelector("#drawer.open")`))) await openDrawer(); };
  const center = (sel) => t.js(`(() => { const e = document.querySelector(${JSON.stringify(sel)}); if (!e) return null; e.scrollIntoView({ block: "center" }); const r = e.getBoundingClientRect(); return { x: Math.round(r.x + r.width * 0.6), y: Math.round(r.y + r.height / 2) }; })()`);
  /** Hold a finger on `sel` for `ms`, moving it `dx` on the way. */
  const press = async (sel, ms = 650, dx = 0) => {
    const p = await center(sel);
    if (!p) return false;
    await t.s("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [p] });
    if (dx) { await wait(60); await t.s("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x: p.x + dx, y: p.y }] }); }
    await wait(ms);
    await t.s("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    return true;
  };
  const menu = () => t.js(`(() => { const m = document.querySelectorAll(".sheet#row-menu:not([inert])"); if (!m.length) return null;
    return { n: m.length, title: m[0].querySelector("h3").textContent, labels: [...m[0].querySelectorAll("[data-i] .lbl")].map((x) => x.textContent), colors: m[0].querySelectorAll("[data-color]").length,
      danger: [...m[0].querySelectorAll(".nav.danger .lbl")].map((x) => x.textContent) }; })()`);
  // The action buttons carry data-i (their index) and the icon inside each carries data-i too (its glyph name,
  // 1-core.js ico): pick the button only, not the svg.
  const pick = (label) => t.js(`(() => { const b = [...document.querySelectorAll(".sheet#row-menu:not([inert]) button[data-i]")].find((x) => x.querySelector(".lbl").textContent === ${JSON.stringify(label)}); if (b) b.click(); return !!b; })()`);
  const answer = async (value) => {
    if (!(await t.until(`!!document.querySelector(".sheet#text-dialog:not([inert])")`, 3000))) return false;
    await t.js(`(() => { const i = document.querySelector(".sheet#text-dialog:not([inert]) #dlg-in"); i.value = ${JSON.stringify(value)}; document.querySelector(".sheet#text-dialog:not([inert]) #dlg-form").requestSubmit(); })()`);
    return true;
  };
  // Gone for good: a sheet that is closing is already inert, but its scrim (and the sheet) stay for the 260 ms fade and take a press meant for the drawer under it.
  const noSheet = () => t.until(`!document.querySelector(".sheet, .scrim:not(.drawer-scrim)")`, 3000);

  // ---------------------------------------------------------------- a folder
  await openDrawer();
  const viewBefore = await t.js(`S.view`);
  check(await press(`#drawer-in [data-folder="${fid}"]`), "the folder row is in the drawer");
  check(await t.until(`!!document.querySelector(".sheet#row-menu.open")`, 3000), "a long press on a folder opens its menu sheet");
  let m = await menu();
  check(m && m.n === 1, "one menu, not two (the timer and the browser's own context menu)", m);
  check(m && m.title === "Trips", "the sheet is titled with the folder's name", m);
  check(m && ["하위 폴더 만들기", "이름 바꾸기", "옮기기…", "비밀번호 걸기…", "폴더 삭제"].every((l) => m.labels.includes(l)), "the folder menu has the desktop's actions", m);
  check(m && m.colors === 7 && m.danger.join() === "폴더 삭제", "the colours row, and 폴더 삭제 as the danger one", m);
  await shoot("1-folder-menu");
  await wait(200);
  check((await t.js(`S.view`)) === viewBefore && !!(await t.js(`!!document.querySelector("#drawer.open")`)), "the release did not choose the folder: same view, the drawer still open");
  check(await pick("이름 바꾸기"), "이름 바꾸기 is chosen");
  check(await answer("Travel"), "it asks the new name");
  check(await t.until(`DS.folders().some((f) => f.id === ${JSON.stringify(fid)} && f.name === "Travel")`, 5000), "the folder is renamed");
  check(await t.until(`[...document.querySelectorAll("#drawer-in [data-folder] .lbl")].some((x) => x.textContent === "Travel")`, 3000), "the drawer, still open, shows the new name");
  await noSheet();

  await press(`#drawer-in [data-folder="${fid}"]`);
  await t.until(`!!document.querySelector(".sheet#row-menu.open")`, 3000);
  await t.js(`document.querySelector(".sheet#row-menu:not([inert]) [data-color='#4d7a4f']").click()`);
  check(await t.until(`(DS.folders().find((f) => f.id === ${JSON.stringify(fid)}) || {}).color === "#4d7a4f"`, 5000), "a colour from the sheet colours the folder");
  check(await t.until(`(document.querySelector('#drawer-in [data-folder="${fid}"] .fi') || {}).style?.color !== ""`, 3000), "the drawer shows the folder's colour");
  await noSheet();
  await shoot("2-drawer-after-rename-and-colour");

  // ---------------------------------------------------------------- a tag
  check(await press(`#drawer-in [data-v="tag:cat"]`), "the tag row is in the drawer");
  check(await t.until(`!!document.querySelector(".sheet#row-menu.open")`, 3000), "a long press on a tag opens its menu sheet");
  m = await menu();
  check(m && m.title === "#cat" && m.labels.join() === "이름 바꾸기,태그 삭제" && m.danger.join() === "태그 삭제", "the tag menu: 이름 바꾸기, 태그 삭제 (danger)", m);
  await shoot("3-tag-menu");
  await pick("이름 바꾸기");
  check(await answer("dog"), "it asks the tag's new name");
  check(await t.until(`S.lib.items.filter((i) => i.tags.includes("dog") && !i.tags.includes("cat")).length === 2`, 5000), "both pictures carry the new tag and not the old");
  await noSheet();

  // ---------------------------------------------------------------- the trash
  await openDrawerIfClosed();
  check(await press(`#drawer-in [data-v="trash"]`), "the trash row is in the drawer");
  check(await t.until(`!!document.querySelector(".sheet#row-menu.open")`, 3000), "a long press on the trash opens its menu sheet");
  m = await menu();
  check(m && m.labels.join() === "최근 삭제…,휴지통 비우기", "the trash menu: 최근 삭제…, 휴지통 비우기", m);
  await shoot("4-trash-menu");
  await t.js(`closeTop()`);
  await noSheet();

  // ---------------------------------------------------------------- what opens nothing
  await openDrawerIfClosed();
  await press(`#drawer-in [data-v="tag:dog"]`, 650, 40);
  await wait(200);
  check(!(await menu()), "a press that moves (a scroll or a swipe) opens no menu");
  await openDrawerIfClosed();
  await press(`#drawer-in [data-v="all"]`);
  await wait(200);
  check(!(await menu()), "전체 has no menu: a long press there opens nothing");

  // ---------------------------------------------------------------- the context menu event, and a short tap
  await openDrawerIfClosed();
  await t.js(`document.querySelector('#drawer-in [data-v="tag:dog"]').dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, button: 2 }))`);
  check(await t.until(`!!document.querySelector(".sheet#row-menu.open")`, 3000), "a contextmenu event (mouse, Android) opens the same sheet");
  m = await menu();
  check(m && m.title === "#dog" && m.n === 1, "…for that row, once", m);
  await t.js(`closeTop()`);
  await noSheet();
  await openDrawerIfClosed();
  const p = await center(`#drawer-in [data-folder="${fid}"]`);
  await t.s("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [p] });
  await wait(80);
  await t.s("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  check(await t.until(`S.view === ${JSON.stringify("folder:" + fid)}`, 3000), "a short tap on the folder still opens it");
  check(!(await menu()), "…and opens no menu");

  check(t.errors.length === 0, "no script errors", t.errors);
} finally {
  if (br) await br.close();
  srv.close();
  await rmrf(tmp);
}
console.log(fails ? `${fails} FAILED` : "all ok");
process.exit(fails ? 1 : 0);
