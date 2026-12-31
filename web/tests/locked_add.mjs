// Adding to a locked folder that is closed asks for its password instead of refusing (Gleanash Go at a phone's size):
//  1. a share the service worker parked → "저장" → the saved sheet lists the closed folder with a lock; its tap asks for the
//     password over the sheet (cancelled: not picked; wrong: said in place; right: picked), "완료" puts the picture in it
//  2. the folder picker (a selection's "폴더에 추가"): the same, and a folder inside the locked one shows once it is open
//  3. pictures, a pasted address and a drop with the closed folder on screen: asked first, cancelled adds nothing
//  4. a locked folder in a closed locked folder: both passwords, the outer first; two adds at once ask one question
//
//   node web/tests/locked_add.mjs [browser.exe] [--port 8853] [--dist <built web dir>] [--shots <dir>]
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
const J = JSON.stringify;
const PW = "folder password", PW2 = "inner password";
let fails = 0;
const check = (ok, what, got) => {
  console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + J(got).slice(0, 500)));
  if (!ok) fails++;
  return ok;
};

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-lockedadd-"));
let OUT = arg("dist", "");
if (!OUT) {
  OUT = path.join(tmp, "dist");
  const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${OUT}`], { encoding: "utf8" });
  if (r.status !== 0) { console.error(r.stderr || r.stdout); process.exit(1); }
}
const srv = await serveDist(OUT, +arg("port", 0) || 0);
let br = null;
try {
  br = await browser({ exe: EXE, profile: path.join(tmp, "profile"), base: srv.base });
  const t = await br.tab();
  await t.s("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
  await t.s("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  await t.s("Page.bringToFront");
  await t.go("/");
  await t.js(`createLibrary("locked add test", "locked add password 1")`);
  check(await t.until(`!!L.store && !!S.lib`, 40000), "library created");
  await t.js(`enterLibrary()`);
  await t.until(`!!document.querySelector("#fab")`, 20000);
  const F = await t.js(`(async () => {
    const lock = await createFolder("비공개"); await createFolder("안쪽", lock.id);
    await createFolder("보통");
    const deep = await createFolder("이중", lock.id);
    await lockFolder(lock.id, ${J(PW)}); await lockFolder(deep.id, ${J(PW2)});
    window.pic = (name, c) => new Promise((res) => { const cv = document.createElement("canvas"); cv.width = 60; cv.height = 40; const g = cv.getContext("2d"); g.fillStyle = c; g.fillRect(0, 0, 60, 40); cv.toBlob((b) => res(new File([b], name, { type: "image/png" })), "image/png"); });
    await relockAll();
    return { lock: lock.id, deep: deep.id, inner: S.lib.folders.find((f) => f.name === "안쪽").id }; })()`);
  check(await t.js(`isClosed(${J(F.lock)}) && isClosed(${J(F.deep)})`), "the locked folders are closed", F);

  const shot = async (name) => {
    if (!SHOTS) return;
    await wait(500);
    fs.mkdirSync(SHOTS, { recursive: true });
    fs.writeFileSync(path.join(SHOTS, name + ".png"), Buffer.from((await t.s("Page.captureScreenshot", { format: "png" })).result.data, "base64"));
  };
  const DLG = `document.querySelector("#text-dialog.open")`;
  const asks = (name) => t.until(`!!${DLG} && ${DLG}.querySelector("h3").textContent.includes(${J(name)}) && ${DLG}.querySelector("#dlg-in").type === "password"`, 6000);
  const gone = () => t.until(`!document.querySelector("#text-dialog")`, 8000);
  const answer = (pw) => t.js(`(() => { const d = ${DLG}; d.querySelector("#dlg-in").value = ${J(pw)}; d.querySelector("#dlg-form").requestSubmit(); return true; })()`);
  const cancel = async () => { await t.js(`${DLG}.querySelector("#dlg-no").click(); true`); await gone(); await wait(300); };
  const closeSheets = async () => { await wait(700); await t.js(`closeAll()`); await wait(700); };
  const relock = async () => { await closeSheets(); await t.js(`relockAll().then(() => true)`); };
  const item = (name) => t.js(`(() => { const i = S.lib.items.find((x) => x.name === ${J(name)}); return i ? { folders: i.folders, vault: i.vault } : null; })()`);
  const count = () => t.js(`Object.keys(L.view.hidden).length + S.lib.items.length`);

  // ---------------------------------------------------------------- 1. a share
  console.log("1: a share, then the locked folder in the saved sheet");
  await t.js(`(async () => {
    const c = await caches.open("gleanash-share"), at = "/__share/" + Date.now(), f = await pic("shared.png", "#c33");
    await c.put(at + "/meta", new Response(JSON.stringify({ title: "", text: "", url: "" })));
    await c.put(at + "/0", new Response(f, { headers: { "Content-Type": "image/png", "X-Name": "shared.png" } }));
    handleIncoming(); return true; })()`);
  check(await t.until(`!!document.querySelector("#confirm-dialog.open")`, 6000), "the share is confirmed first");
  await t.js(`document.querySelector("#dlg-ok").click(); true`);
  const chip = `document.querySelector('#s-f [data-f="${F.lock}"]')`;
  check(await t.until(`!!${chip}`, 10000), "the saved sheet lists the closed locked folder");
  check(await t.js(`!document.querySelector('#s-f [data-f="${F.inner}"]') && !document.querySelector('#s-f [data-f="${F.deep}"]')`), "…but not the folders inside it");
  await shot("saved-sheet");
  await wait(400);
  await t.js(`${chip}.click(); true`);
  check(await asks("비공개"), "a tap on it asks for its password");
  await shot("password");
  await cancel();
  check(await t.js(`${chip}.getAttribute("aria-pressed") === "false" && isClosed(${J(F.lock)})`), "cancelled: not picked, still closed, the sheet stays");
  await t.js(`${chip}.click(); true`);
  await asks("비공개");
  await answer("wrong");
  check(await t.until(`(${DLG} || document).querySelector("#dlg-err").textContent === t("폴더 비밀번호가 틀렸습니다")`, 8000), "a wrong password is said in place");
  await answer(PW);
  check(await gone() && await t.until(`${chip} && ${chip}.getAttribute("aria-pressed") === "true"`, 6000), "the right one opens it and picks it");
  await wait(400);
  await t.js(`document.querySelector("#s-ok").click(); true`);
  check(await t.until(`((S.lib.items.find((x) => x.name === "shared") || {}).folders || []).includes(${J(F.lock)})`, 8000), "완료: the shared picture is in the locked folder", await item("shared"));
  check((await item("shared")).vault === F.lock, "…sealed with that folder's key", await item("shared"));

  // ---------------------------------------------------------------- 2. the picker
  console.log("2: the folder picker");
  await relock();
  await t.js(`(async () => { await DS.addFile(await pic("picked.png", "#3c3"), { folders: [], tags: [] }); await DS.reload();
    setView("all"); beginSelecting(); S.sel.add(S.lib.items.find((x) => x.name === "picked").id); addSelectionToFolders(); return true; })()`);
  const row = `document.querySelector('#fl [data-f="${F.lock}"]')`;
  check(await t.until(`!!${row} && ${row}.textContent.includes("잠김")`, 6000), "the closed folder is marked as locked");
  await wait(400);
  await t.js(`${row}.click(); true`);
  check(await asks("비공개"), "a tap asks for its password");
  await cancel();
  check(await t.js(`${row}.getAttribute("aria-pressed") === "false" && isClosed(${J(F.lock)})`) && !(await item("picked")).folders.length, "cancelled: the box stays off, nothing is written");
  await t.js(`${row}.click(); true`);
  await asks("비공개");
  await answer(PW);
  check(await gone() && await t.until(`${row}.getAttribute("aria-pressed") === "true" && !!document.querySelector('#fl [data-f="${F.inner}"]')`, 6000), "opened: it is on, and the folders inside it are listed");
  await shot("picker-open");
  check(await t.until(`((S.lib.items.find((x) => x.name === "picked") || {}).folders || []).includes(${J(F.lock)})`, 8000), "…and the picture is written into it at once", await item("picked"));

  // ---------------------------------------------------------------- 3. the closed folder on screen
  console.log("3: adding with the closed folder on screen");
  await relock();
  await t.js(`setView("folder:${F.lock}"); true`);
  await wait(500);
  const n = await count();
  await t.js(`(async () => { uploadFiles([await pic("up.png", "#33c")], uploadDefaults()); return true; })()`);
  check(await asks("비공개"), "picked files: the password is asked");
  await cancel();
  check((await count()) === n && !(await item("up")), "cancelled: nothing is added");
  await t.js(`(async () => { uploadFiles([await pic("up.png", "#33c")], uploadDefaults()); return true; })()`);
  await asks("비공개");
  await answer(PW);
  check(await t.until(`((S.lib.items.find((x) => x.name === "up") || {}).folders || []).includes(${J(F.lock)})`, 10000), "the password given: added to the folder", await item("up"));
  check(await t.until(`!document.querySelector("#unlock-here")`, 4000), "the view shows the opened folder");
  await relock();
  await wait(300);
  await t.js(`(() => { const d = new DataTransfer(); d.setData("text/plain", "https://example.com/locked-paste"); document.dispatchEvent(new ClipboardEvent("paste", { clipboardData: d, bubbles: true, cancelable: true })); return true; })()`);
  check(await asks("비공개"), "a pasted address: asked too");
  await answer(PW);
  check(await t.until(`S.lib.items.some((x) => x.url === "https://example.com/locked-paste" && x.folders.includes(${J(F.lock)}))`, 8000), "…and saved in the folder");
  await relock();
  await wait(300);
  await t.js(`(async () => { const d = new DataTransfer(); d.items.add(await pic("dropped.png", "#cc3")); document.dispatchEvent(new DragEvent("drop", { dataTransfer: d, bubbles: true, cancelable: true })); return true; })()`);
  check(await asks("비공개"), "a dropped picture: asked too");
  await answer(PW);
  check(await t.until(`S.lib.items.some((x) => x.name === "dropped" && x.folders.includes(${J(F.lock)}))`, 10000), "…and added to the folder", await item("dropped"));

  // ---------------------------------------------------------------- 4. a lock in a lock
  console.log("4: a locked folder in a locked folder");
  await relock();
  await t.js(`window.__got = []; for (let i = 0; i < 2; i++) openLocksFor([${J(F.deep)}]).then((ok) => __got.push(ok)); true`);
  check(await asks("비공개") && (await t.js(`document.querySelectorAll("#text-dialog").length`)) === 1, "the outer one is asked first, once for two adds");
  await answer(PW);
  check(await asks("이중") && (await t.js(`document.querySelectorAll("#text-dialog.open").length`)) === 1, "then the inner one");
  await answer(PW2);
  check(await t.until(`__got.length === 2 && __got.every(Boolean) && !isClosed(${J(F.deep)})`, 8000), "both adds go on", await t.js(`__got`));

  check(!t.errors.length, "no page errors", t.errors.slice(0, 5));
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
