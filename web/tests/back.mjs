// The phone's back button: one back = one screen, and
// an app never leaves the screen when it could close something first.
//   - the first screen: 만들기/연결 → back → the choice, not out of the app;
//   - the selection (a long press, "여러 개 선택") and the search: back ends them,
//     the same view stays;
//   - a view (a folder, the trash...): back returns to the view it was opened
//     from — also when the drawer chose it;
//   - the layers: a sheet over a sheet, the info sheet over the viewer, the
//     viewer; each back closes just the top one;
//   - three sheets (더 보기 → 기기 → 기기 추가, by their buttons): one back each, and a sheet that is not the top is not dragged;
//   - 더 보기's settings entries and 폴더 설정 open over their sheet and return to it: a
//     rename saves and the sheet below shows it, a back leaves the sheet below open, a folder delete closes all;
//   - an action that ends the selection itself (a tag applied) leaves no step
//     behind: one back from there is the view before it;
//   - a long press in a scrolled page, and the end of the selection, keep the scroll place,
//     and the pictures stay where they are on the screen: the header keeps its height;
//   - a reload (with a layer open) does not spend the first back on the old
//     depth, and a view change ends the search.
// Also: only the router changes S.view, S.selecting and S.searchOpen.
//
//   node web/tests/back.mjs [browser.exe] [--port 8851]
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

// ---------------------------------------------------------------- the sources
// The modes and the views move only through the router (2-main.js; 1-core.js
// initialises them): a direct assignment here would leave a back step behind.
{
  const dir = path.join(ROOT, "web", "js");
  const allowed = ["1-core.js", "2-main.js"];
  const rules = [/\bS\.selecting\s*=(?!=)/, /\bS\.searchOpen\s*=(?!=)/, /\bS\.view\s*=(?!=)/];
  const bad = [];
  for (const f of fs.readdirSync(dir).filter((x) => x.endsWith(".js"))) {
    if (allowed.includes(f)) continue;
    const src = fs.readFileSync(path.join(dir, f), "utf8");
    for (const re of rules) if (re.test(src)) bad.push(f + ": " + re.source);
  }
  check(bad.length === 0, "the views and the modes change only through the router", bad);
}

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-back-"));
const DIST = path.join(tmp, "dist");
const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${DIST}`], { encoding: "utf8" });
if (r.status !== 0) { console.error(r.stderr || r.stdout); process.exit(1); }
const srv = await serveDist(DIST, PORT);
let br = null;

const waitUi = 450;
const back = async (t) => { await t.js("history.back()"); await wait(waitUi); };
const alive = (t) => t.js(`location.pathname === "/" && !!document.querySelector("#app") && !document.querySelector(".boot")`);
const present = (t, sel) => t.js(`!!document.querySelector(${JSON.stringify(sel)})`);
const view = (t) => t.js("S.view");
const depth = (t) => t.js("history.state && history.state.n");
const collect = async (t) => {
  await t.js(`(async () => {
    await DS.addAddress("https://example.com/a", { name: "A" });
    await DS.addAddress("https://example.com/b", { name: "B" });
    window.__foldA = (await DS.createFolder("Trip", null)).id;
    window.__foldB = (await DS.createFolder("Sea", null)).id;
    await DS.reload();
    refresh();
  })()`);
  return t.until(`!!document.querySelector("#grid .card")`, 20000);
};
const openDrawer = async (t) => {
  await t.js(`document.querySelector("#b-drawer").click()`);
  return t.until(`!!document.querySelector("#drawer-in")`, 5000);
};
const drawerView = async (t, v) => {
  await openDrawer(t);
  await t.js(`document.querySelector(${JSON.stringify(`#drawer-in [data-v="${v}"]`)}).click()`);
  await wait(700); // the drawer's slide out
};
const longPress = async (t) => {
  const p = await t.js(`(() => { const c = document.querySelector("#grid .card"); if (!c) return null; const r = c.getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + r.height / 2 }; })()`);
  if (!p) return false;
  await t.s("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: p.x, y: p.y }] });
  await wait(620);
  await t.s("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  return t.until(`!!document.querySelector("#b-cancel")`, 3000);
};

try {
  br = await browser({ exe: EXE, profile: path.join(tmp, "profile"), base: srv.base });
  const t = await br.tab();
  await t.s("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
  await t.s("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  await t.s("Page.bringToFront");

  // ---------------------------------------------------------------- the first screen
  await t.go("/");
  check(await t.until(`!!document.querySelector("#w-create")`, 20000), "the first screen is up");
  await t.js(`document.querySelector("#w-create").click()`);
  check(await t.until(`!!document.querySelector("#lib-name")`, 5000), "만들기 opens its form");
  await back(t);
  check(await t.until(`!!document.querySelector("#w-create") && !!document.querySelector("#w-join")`, 5000), "back returns to the choice");
  check(await alive(t), "and does not leave the app");
  // The deploy build's only way on is 연결 (the test build above also has 만들기): one back step each.
  await t.js(`document.querySelector("#w-join").click()`);
  check(await t.until(`!!document.querySelector("#join-note") && document.querySelector("#lf").dataset.mode === "join"`, 5000), "연결 opens its screen (with the note on where originals are)");
  await back(t);
  check(await t.until(`!!document.querySelector("#w-join") && document.querySelector("#lf").dataset.mode === "choose"`, 5000), "back returns to the choice from 연결 too");
  check(await alive(t), "and does not leave the app");

  // ---------------------------------------------------------------- a library
  await t.js(`createLibrary("back test", "back password 1")`);
  check(await t.until(`!!L.store && !!S.lib`, 40000), "the library is made");
  await t.js("enterLibrary()");
  check(await t.until(`!!document.querySelector("#fab")`, 20000), "the phone shell is up");
  check(await collect(t), "two pictures and two folders are there");

  // ---------------------------------------------------------------- the selection
  check(await longPress(t), "a long press opens the selection");
  await back(t);
  check(!(await present(t, "#b-cancel")), "back ends the selection");
  check((await t.js("S.selecting")) === false, "S.selecting is off");
  check(await alive(t), "and does not leave the app");

  await t.js(`document.querySelector("#b-more").click()`);
  check(await t.until(`!!document.querySelector("#v-select")`, 3000), "더 보기 is up");
  await t.js(`document.querySelector("#v-select").click()`);
  check(await t.until(`!!document.querySelector("#b-cancel")`, 3000), "여러 개 선택 opens the selection");
  await back(t);
  check(!(await present(t, "#b-cancel")), "back ends it too");
  check(await alive(t), "still in the app");

  // ---------------------------------------------------------------- a long press and its end keep the scroll place
  // The grid is drawn again when the selection begins and ends: the page must stay where it was, not jump to the top.
  await t.js(`(async () => {
    for (let i = 0; i < 40; i++) await DS.addAddress("https://example.com/scroll" + i, { name: "Scroll " + i });
    await DS.reload();
    refresh();
  })()`);
  check(await t.until(`document.documentElement.scrollHeight > innerHeight * 2`, 20000), "forty more pictures make the page scroll");
  await t.js(`window.scrollTo(0, 500)`);
  await wait(300);
  const y0 = await t.js(`window.scrollY`);
  check(y0 > 100, "the page is scrolled down", y0);
  const mid = await t.js(`(() => { for (const c of document.querySelectorAll("#grid .card")) { const r = c.getBoundingClientRect(); if (r.top > 250 && r.bottom < 700) return { x: r.left + r.width / 2, y: r.top + r.height / 2 }; } return null; })()`);
  // The grid's place on the page, to see that it does not move when the selection bar replaces the toolbar.
  const cardTop = () => t.js(`(() => { const g = document.querySelector("#grid"); return g ? Math.round(g.getBoundingClientRect().top + window.scrollY) : null; })()`);
  const top0 = await cardTop();
  await t.s("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: mid.x, y: mid.y }] });
  await wait(620);
  await t.s("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  check(await t.until(`!!document.querySelector("#b-cancel")`, 3000), "a long press in the scrolled page opens the selection");
  await wait(300);
  check(Math.abs((await t.js(`window.scrollY`)) - y0) < 40, "the page stays where it was while the selection opens", await t.js(`window.scrollY`));
  check(Math.abs((await cardTop()) - top0) <= 1, "the pictures do not move up when the selection bar comes (the header keeps its height)", [top0, await cardTop()]);
  await back(t);
  check(!(await present(t, "#b-cancel")), "back ends the selection");
  check(Math.abs((await cardTop()) - top0) <= 1, "and they do not move when the selection ends", [top0, await cardTop()]);
  check(Math.abs((await t.js(`window.scrollY`)) - y0) < 40, "and the page stays where it was when it ends", await t.js(`window.scrollY`));
  await t.js(`(async () => { await DS.deleteForever(S.list.filter((x) => x.name.startsWith("Scroll ")).map((x) => x.id)); await DS.reload(); refresh(); window.scrollTo(0, 0); })()`);
  await wait(300);

  // ---------------------------------------------------------------- the search
  await t.js(`document.querySelector("#b-search").click()`);
  check(await t.until(`!document.querySelector("#searchrow").hidden`, 3000), "the search opens");
  await back(t);
  check(await t.until(`document.querySelector("#searchrow").hidden`, 3000), "back closes the search");
  check((await t.js("S.searchOpen")) === false, "S.searchOpen is off");
  check(await alive(t), "still in the app");

  // ---------------------------------------------------------------- the views
  await drawerView(t, "folder:" + (await t.js("window.__foldA")));
  check((await view(t)) === "folder:" + (await t.js("window.__foldA")), "the drawer opens a folder");
  await back(t);
  check((await view(t)) === "all", "back returns to the view it was opened from");
  check(await alive(t), "still in the app");

  await drawerView(t, "folder:" + (await t.js("window.__foldA")));
  await drawerView(t, "folder:" + (await t.js("window.__foldB")));
  check((await view(t)) === "folder:" + (await t.js("window.__foldB")), "a second folder from the drawer");
  await back(t);
  check((await view(t)) === "folder:" + (await t.js("window.__foldA")), "back goes to the first folder, not to 전체");
  await back(t);
  check((await view(t)) === "all", "and once more to 전체");

  await drawerView(t, "trash");
  check((await view(t)) === "trash", "the trash opens from the drawer");
  await back(t);
  check((await view(t)) === "all", "back leaves the trash");

  // ---------------------------------------------------------------- the layers
  await t.js(`document.querySelector("#grid .card").click()`);
  check(await t.until(`!!document.querySelector(".viewer")`, 5000), "a card opens the viewer");
  await back(t);
  check(await t.until(`!document.querySelector(".viewer")`, 3000), "back closes the viewer");
  check(await alive(t), "still in the app");

  await t.js(`document.querySelector("#grid .card").click()`);
  await t.until(`!!document.querySelector("#v-more")`, 5000);
  await t.js(`document.querySelector("#v-more").click()`);
  await t.until(`!!document.querySelector("#v-info")`, 3000);
  await t.js(`document.querySelector("#v-info").click()`);
  check(await t.until(`!!document.querySelector("#info-sheet")`, 5000), "the info sheet opens over the viewer");
  // A sheet over a sheet: the folder picker from the info sheet.
  await t.js(`document.querySelector("#i-fadd").click()`);
  check(await t.until(`document.querySelectorAll(".sheet").length === 2`, 3000), "폴더 고르기 opens over the info sheet");
  await back(t);
  check((await t.js(`document.querySelectorAll(".sheet").length`)) === 1, "back closes just the picker");
  check(await present(t, "#info-sheet"), "the info sheet stays");
  await back(t);
  check(!(await present(t, "#info-sheet")), "back closes the info sheet");
  check(await present(t, ".viewer"), "the viewer stays");
  await back(t);
  check(await t.until(`!document.querySelector(".viewer")`, 3000), "a third back closes the viewer");

  // ---------------------------------------------------------------- three sheets: 더 보기 → 기기 → 기기 추가
  //
  const sheetIds = (tt) => tt.js(`layers.map((l) => l.el && l.el.id)`);
  const rectOf = (sel) => t.js(`(() => { const r = document.querySelector(${JSON.stringify(sel)}).getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; })()`);
  const click = (sel) => t.js(`document.querySelector(${JSON.stringify(sel)}).click()`);
  const ids = async () => (await sheetIds(t)).join();
  await click("#b-more");
  check(await t.until(`!!document.querySelector("#more-sheet")`, 3000), "더 보기 opens");
  await wait(450);
  await click("#d-devices");
  check(await t.until(`!!document.querySelector("#devices")`, 3000), "기기 opens over 더 보기");
  check((await ids()) === "more-sheet,devices" && (await depth(t)) === 2, "더 보기 stays under 기기 (no close and reopen)", await ids());
  await wait(450);
  const devCount = await t.js(`DS.devices().length`);
  // A drag in progress on the sheet that stops being the top (a sheet opens under the finger) ends where it began.
  const gr = await rectOf("#devices .grab");
  await t.s("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: gr.x, y: gr.y }] });
  for (let i = 1; i <= 3; i++) { await t.s("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x: gr.x, y: gr.y + i * 14 }] }); await wait(16); }
  check(await t.js(`document.querySelector("#devices").classList.contains("dragging")`), "기기 follows the finger while it is the top");
  await click("#dev-add");
  check(await t.until(`!!document.querySelector("#add-device")`, 3000), "기기 추가 opens over 기기 (its button)");
  await wait(450);
  check(await t.js(`!document.querySelector("#devices").classList.contains("dragging") && document.querySelector("#devices").style.transform === ""`), "the drag of the sheet that is no longer the top stops (no .dragging, no offset)");
  await t.s("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  await wait(300);
  check((await sheetIds(t)).join() === "more-sheet,devices,add-device", "three layers: 더 보기, 기기, 기기 추가", await sheetIds(t));
  // A swipe that starts on a lower sheet moves no lower sheet (the scrim of the top takes it; the top is the one that follows).
  const low = await rectOf("#more-sheet .grab");
  await t.s("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: low.x, y: low.y }] });
  for (let i = 1; i <= 3; i++) { await t.s("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x: low.x, y: low.y + i * 12 }] }); await wait(16); }
  check(await t.js(`["#more-sheet", "#devices"].every((s) => { const e = document.querySelector(s); return e.style.transform === "" && !e.classList.contains("dragging"); })`), "a swipe over a lower sheet does not drag it");
  await t.s("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  await wait(450);
  check((await sheetIds(t)).join() === "more-sheet,devices,add-device", "and a short swipe closes none of the three", await sheetIds(t));
  await back(t);
  check((await sheetIds(t)).join() === "more-sheet,devices" && (await t.js(`history.state.n`)) === 2, "the first back closes 기기 추가 only", await sheetIds(t));
  // A change made while 기기 is the top shows in 더 보기 when it is the top again.
  await t.js(`window.__devs = DS.devices; DS.devices = () => [...window.__devs(), window.__devs()[0]]`);
  await back(t);
  await t.js(`DS.devices = window.__devs`);
  check((await sheetIds(t)).join() === "more-sheet" && (await t.js(`history.state.n`)) === 1, "the second closes 기기 only", await sheetIds(t));
  check((await t.js(`document.querySelector("#d-devices .cnt").textContent`)) === String(devCount + 1), "더 보기 draws the device count again", await t.js(`document.querySelector("#d-devices .cnt").textContent`));
  await back(t);
  check((await sheetIds(t)).length === 0 && (await depth(t)) === 0, "the third closes 더 보기");
  check(await t.js(`[...document.querySelectorAll("#app > *")].every((e) => !e.inert)`), "and the app is alive again");
  check(await alive(t), "still in the app");

  // ---------------------------------------------------------------- the other settings entries open over 더 보기 too
  await click("#b-more");
  await t.until(`!!document.querySelector("#more-sheet")`, 3000);
  await wait(450);
  for (const [btn, id] of [["#d-pass", "change-password"], ["#d-lang", null], ["#d-recent-deleted", "recently-deleted"], ["#d-move-phone", null]]) {
    const before = await t.js(`layers.length`);
    await click(btn);
    check(await t.until(`layers.length === ${before + 1}`, 3000), `${btn} opens over 더 보기`);
    check((await sheetIds(t))[0] === "more-sheet" && (await depth(t)) === 2, `${btn}: 더 보기 stays under it`, await ids());
    if (id) check(await t.js(`!!document.querySelector("#${id}")`), `${btn}: it is the ${id} sheet`);
    await wait(450);
    await back(t);
    check((await ids()) === "more-sheet" && (await depth(t)) === 1, `${btn}: back returns to 더 보기 and leaves it open`, await ids());
    await wait(100);
  }
  // 스크랩북 이름 바꾸기: saving closes the question only; 더 보기 stays and shows the new name.
  await click("#d-rename");
  check(await t.until(`!!document.querySelector("#text-dialog")`, 3000), "이름 바꾸기 opens over 더 보기");
  check((await ids()) === "more-sheet,text-dialog", "two layers", await ids());
  await wait(450);
  await t.js(`(() => { document.querySelector("#dlg-in").value = "renamed lib"; document.querySelector("#dlg-form").requestSubmit(); })()`);
  check(await t.until(`layers.length === 1 && DS.name() === "renamed lib"`, 5000), "saving closes the question only and the name is stored", await ids());
  check(await t.until(`document.querySelector("#more-sheet h3").textContent === "renamed lib"`, 3000), "더 보기 shows the new name", await t.js(`document.querySelector("#more-sheet h3").textContent`));
  check((await depth(t)) === 1, "one history step is left (더 보기)", await depth(t));
  // And a cancel leaves the sheet as it was.
  await wait(450);
  await click("#d-rename");
  await t.until(`!!document.querySelector("#text-dialog")`, 3000);
  await wait(450);
  await click("#dlg-no");
  check(await t.until(`layers.length === 1`, 3000), "cancel returns to 더 보기");
  await wait(450);
  await back(t);
  check((await sheetIds(t)).length === 0 && (await depth(t)) === 0, "back closes 더 보기");

  // ---------------------------------------------------------------- 폴더 설정 from 더 보기: names and passwords go over it, a delete closes all
  const fA = await t.js("window.__foldA"), fB = await t.js("window.__foldB");
  await drawerView(t, "folder:" + fA);
  await click("#b-more");
  await t.until(`!!document.querySelector("#v-folder")`, 3000);
  await wait(450);
  await click("#v-folder");
  check(await t.until(`!!document.querySelector("#folder-settings #fs-rename")`, 3000), "폴더 설정 opens over 더 보기");
  check((await ids()) === "more-sheet,folder-settings", "더 보기 stays under it", await ids());
  await wait(450);
  await click("#fs-rename");
  check(await t.until(`!!document.querySelector("#text-dialog")`, 3000), "폴더 이름 opens over 폴더 설정");
  check((await ids()) === "more-sheet,folder-settings,text-dialog", "three layers", await ids());
  await wait(450);
  await t.js(`(() => { document.querySelector("#dlg-in").value = "Trip 2"; document.querySelector("#dlg-form").requestSubmit(); })()`);
  check(await t.until(`layers.length === 2 && folderOf(${JSON.stringify(fA)}).name === "Trip 2"`, 5000), "saving closes the question only: back in 폴더 설정", await ids());
  check(await t.until(`document.querySelector("#folder-settings h3").textContent === "Trip 2"`, 3000), "폴더 설정 shows the new name", await t.js(`document.querySelector("#folder-settings h3").textContent`));
  await wait(450);
  await click("#fs-lock");
  check(await t.until(`!!document.querySelector("#lock-folder")`, 3000), "비밀번호 걸기 opens over 폴더 설정");
  check((await ids()) === "more-sheet,folder-settings,lock-folder", "three layers", await ids());
  await wait(450);
  await back(t);
  check((await ids()) === "more-sheet,folder-settings", "back returns to 폴더 설정", await ids());
  await wait(450);
  await back(t);
  check((await ids()) === "more-sheet", "then to 더 보기", await ids());
  check(await t.js(`document.querySelector("#v-folder .lbl").textContent.includes("Trip 2")`), "더 보기 shows the new folder name once it is the top", await t.js(`document.querySelector("#v-folder .lbl").textContent`));
  await back(t);
  check((await sheetIds(t)).length === 0, "then the library");
  await back(t);
  check((await view(t)) === "all" && (await depth(t)) === 0, "and the folder view's step", await depth(t));
  // A folder delete closes every layer: the view being shown is gone.
  await drawerView(t, "folder:" + fB);
  await click("#b-more");
  await t.until(`!!document.querySelector("#v-folder")`, 3000);
  await wait(450);
  await click("#v-folder");
  await t.until(`!!document.querySelector("#fs-delete")`, 3000);
  await wait(450);
  await click("#fs-delete");
  check(await t.until(`!!document.querySelector("#confirm-dialog")`, 3000), "the delete asks over 폴더 설정");
  check((await ids()) === "more-sheet,folder-settings,confirm-dialog", "three layers", await ids());
  await wait(450);
  await click("#dlg-ok");
  check(await t.until(`layers.length === 0 && !folderOf(${JSON.stringify(fB)})`, 5000), "deleting the folder closes every layer", await ids());
  await wait(500);
  check((await depth(t)) === 1, "only the folder view's step is left", await depth(t));
  await back(t);
  check((await view(t)) === "all" && (await depth(t)) === 0, "back leaves the deleted folder's view");
  check(await alive(t), "still in the app");

  // ---------------------------------------------------------------- an action ends the selection itself
  check(await longPress(t), "the selection opens again");
  await t.js(`document.querySelector("#b-tag").click()`);
  await t.until(`!!document.querySelector("#t-ok")`, 3000);
  await t.js(`(() => { const i = document.querySelector('#ti [data-r="in"]'); i.value = "t1"; i.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })); })()`);
  await t.js(`document.querySelector("#t-ok").click()`);
  check(await t.until(`!S.selecting`, 5000), "the tag sheet applies and ends the selection");
  await wait(400);
  check((await depth(t)) === 0, "no step is left behind (the next back is the view's)", await depth(t));
  check(await alive(t), "still in the app");

  // ---------------------------------------------------------------- a short add shows no progress sheet
  {
    const seen = await t.latch(`!!document.querySelector("#u-title")`);
    await t.js(`(async () => {
      const png = Uint8Array.from(atob("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="), (c) => c.charCodeAt(0));
      await uploadFiles([new File([png, new Uint8Array([9, 9])], "quick.png", { type: "image/png" })], { folders: [], tags: [] });
    })()`);
    check(await t.until(`!!document.querySelector("#s-ok")`, 5000), "a short add: the saved sheet opens");
    check(!(await t.js(seen)), "and no progress sheet showed before it");
    await t.js("closeAll()");
    await wait(400);
  }

  // ---------------------------------------------------------------- an upload in progress swallows back
  await t.js(`(() => {
    const orig = DS.addFile.bind(DS);
    DS.addFile = async (...a) => { await new Promise((r) => { window.__releaseUpload = r; }); return orig(...a); }; // held until the test lets go (a timer would run out on a slow machine)
    const png = Uint8Array.from(atob("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="), (c) => c.charCodeAt(0));
    window.__upload = uploadFiles([new File([png], "up.png", { type: "image/png" })], { folders: [], tags: [] }).catch(() => {});
  })()`);
  check(!(await present(t, "#u-title")), "the progress sheet waits a moment (a short add shows none)");
  check(await t.until(`!!document.querySelector("#u-title")`, 5000), "the progress sheet opens when the add runs on");
  await t.js("history.back()");
  await wait(400);
  check(await present(t, "#u-title"), "back does not close it while the upload runs");
  await t.js(`window.__releaseUpload()`);
  check(await t.until(`!document.querySelector("#u-title")`, 8000), "and it closes when the upload ends");
  check(await t.until(`!!document.querySelector("#s-ok")`, 5000), "the saved sheet opens afterwards");
  await t.js("closeAll()");
  await wait(400);
  check((await depth(t)) === 0, "the upload leaves no step behind", await depth(t));
  check(await alive(t), "still in the app");

  // ---------------------------------------------------------------- a view change ends the search
  await t.js(`document.querySelector("#b-search").click()`);
  await t.until(`!document.querySelector("#searchrow").hidden`, 3000);
  await drawerView(t, "folder:" + (await t.js("window.__foldA")));
  check((await view(t)) === "folder:" + (await t.js("window.__foldA")), "the drawer view opens with the search on");
  check((await t.js("S.searchOpen")) === false, "and the view change closes the search");
  await back(t);

  // ---------------------------------------------------------------- a reload with a layer open
  await t.js(`document.querySelector("#grid .card").click()`);
  await t.until(`!!document.querySelector(".viewer")`, 5000);
  await t.s("Page.reload");
  check(await t.until(`!!document.querySelector("#fab") && !!S.lib`, 40000), "the library reopens after a reload");
  await t.js(`document.querySelector("#b-more").click()`);
  await t.until(`!!document.querySelector("#more-sheet")`, 3000);
  await back(t);
  check(await t.until(`!document.querySelector("#more-sheet")`, 3000), "the first back after a reload closes it (no spent step)");

  check(t.errors.length === 0, "no script errors", t.errors);
} finally {
  if (br) await br.close();
  srv.close();
  await rmrf(tmp);
}
console.log(fails ? `${fails} FAILED` : "all ok");
process.exit(fails ? 1 : 0);
