// The public-PC session, in real headless
// Edge/Chrome, built as deployed plus a local relay: browser A has a library,
// browser B (its own profile) connects with "공용 PC".
//   1. the connect screen: the box is off, ticked it tells the browser not to
//      keep the password, and the field is gone as soon as it is submitted (and
//      back, empty, after a wrong one); a connect that fails puts the page back
//      as it was;
//   2. B sees and edits the library from a memory store; A sees the edits and B
//      marked temporary. A is first a `cache` (as every web app is): adding is off
//      and says why, the header counts the changes not sent and "끝내기" asks;
//      add device, change password and disconnect are not there. Then A plays the
//      archive: adding is on and the count goes to "모두 보냄"; folder password
//      fields ask the browser not to keep them;
//   3. IndexedDB, OPFS, localStorage, sessionStorage and Cache Storage of B's
//      profile are what they were before the connect; nothing is said on the
//      site's channels; no persist(), no install or update offer, no language row;
//   4. a second tab says the session is in another tab and cannot start one;
//   5. a reload asks once, then it is the first screen with the disk as before;
//   6. leaving for the back-forward cache forgets the keys; "back" is the first screen;
//   7. 10 minutes without input lock the screen (the library under it is not drawn
//      and takes no key); the password opens it, five wrong ones or 2 hours end
//      the session on the first screen with its three lines;
//   8. "끝내기" ends the session (asking only when something is not sent, also on
//      the lock screen) and deletes nothing of the browser.
//   node web/tests/public_pc.mjs [browser.exe] [--port 8991] [--shots dir]
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { startRelay } from "../../relay/test/dev.mjs";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const PORT = +(argv[argv.indexOf("--port") + 1] || 0) || 8991;
const SHOTS = argv.includes("--shots") ? path.resolve(argv[argv.indexOf("--shots") + 1] || "shots") : "";
const shot = async (t, name) => {
  if (!SHOTS) return;
  await t.s("Page.bringToFront");
  await wait(500);
  const r = await t.s("Page.captureScreenshot", { format: "png" });
  fs.mkdirSync(SHOTS, { recursive: true });
  fs.writeFileSync(path.join(SHOTS, name + ".png"), Buffer.from(r.result.data, "base64"));
};
const PW = "public pc password";
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 900))); if (!ok) fails++; return ok; };
const J = JSON.stringify;

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-public-"));
const OUT = path.join(tmp, "dist");
const built = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${OUT}`, `--relay=ws://127.0.0.1:${PORT}`], { encoding: "utf8" });
if (built.status !== 0) { console.error(built.stderr); process.exit(1); }
const relay = await startRelay({ port: PORT });
const srv = await serveDist(OUT);
const browsers = [];
const newBrowser = async () => { const b = await browser({ exe: EXE, profile: fs.mkdtempSync(path.join(tmp, "profile-")), base: srv.base }); browsers.push(b); return b; };

/** What the browser keeps for this site. Read from a tab that is not the session (the session's own storages are memory). */
const DISK = `(async () => {
  const idb = {};
  for (const { name } of await indexedDB.databases()) {
    const db = await new Promise((res, rej) => { const r = indexedDB.open(name); r.onsuccess = () => res(r.result); r.onerror = () => rej(r.error); });
    idb[name] = {};
    for (const s of db.objectStoreNames) idb[name][s] = await new Promise((res) => { const c = db.transaction(s).objectStore(s).count(); c.onsuccess = () => res(c.result); });
    db.close();
  }
  const opfs = [];
  const walk = async (dir, at) => { for await (const [name, h] of dir.entries()) { opfs.push(at + name); if (h.kind === "directory") await walk(h, at + name + "/"); } };
  await walk(await navigator.storage.getDirectory(), "");
  const kept = (s) => Object.fromEntries(Object.keys(s).sort().map((k) => [k, s.getItem(k)]));
  const cache = {};
  for (const name of (await caches.keys()).sort()) cache[name] = (await (await caches.open(name)).keys()).map((r) => new URL(r.url).pathname).sort();
  return { idb, opfs: opfs.sort(), local: kept(localStorage), session: kept(sessionStorage), cache };
})()`;
/** In B, before the app: counts what the session must not call. */
const SPIES = `{
  window.__persist = 0;
  if (window.StorageManager) { const p = StorageManager.prototype.persist; StorageManager.prototype.persist = function () { window.__persist++; return p.call(this); }; }
}`;
/** In the second tab: everything said on the site's channels. */
const EARS = `(() => { window.__heard = []; for (const n of ["gleanash-sync", "gleanash-cache", "gleanash-store"]) new BroadcastChannel(n).onmessage = (e) => __heard.push([n, e.data && e.data.t]); return true; })()`;

const welcome = (t) => t.until(`!!document.querySelector("#w-join") && !L.store`, 20000);
const offer = async (a) => {
  await a.js(`(async () => { window.__code = ""; window.__offer && __offer.cancel(); window.__offer = await DS.pairOffer({ onCode: (o) => { window.__code = o.code; }, onDone: () => {}, onFail: () => {} }); })()`);
  await a.until(`!!window.__code`, 30000);
  return a.js(`window.__code`);
};
/** Connect screen → code → "found" (the password is asked). */
const find = async (t, code) => {
  await t.js(`document.querySelector("#w-join").click()`);
  await t.until(`!!document.querySelector("#code")`, 10000);
  await t.js(`document.querySelector("#code").value = ${J(code)}; document.querySelector("#lb").click()`);
  return t.until(`!!document.querySelector("#pw") && !document.querySelector("#pw").hidden`, 60000);
};
const submit = (t, pw) => t.js(`document.querySelector("#pw").value = ${J(pw)}; document.querySelector("#lb").click()`);
const inLibrary = (t) => t.until(`!!document.querySelector("#fab") && !!L.store && !!S.lib`, 60000);
const connect = async (a, t, what) => {
  const ok = await find(t, await offer(a));
  await t.js(`document.querySelector("#public-pc").click()`);
  await submit(t, PW);
  return check(ok && (await inLibrary(t)) && (await t.js(`L.store.mode`)) === "memory", what, await t.js(`(document.querySelector("#err") || {}).textContent`));
};
const picture = (name, color) => `(async () => { const cv = document.createElement("canvas"); cv.width = 320; cv.height = 240; const g = cv.getContext("2d"); g.fillStyle = ${J(color)}; g.fillRect(0, 0, 320, 240);
  await uploadFiles([new File([await new Promise((r) => cv.toBlob(r, "image/jpeg", 0.9))], ${J(name + ".jpg")}, { type: "image/jpeg" })], { folders: [], tags: [] }); closeAll(); })()`;
const shown = (n) => `[...document.querySelectorAll(".card img")].filter((i) => i.src.startsWith("blob:") && i.naturalWidth > 0).length === ${n}`;
/** A is a web app (a `cache`); an archive is its engine saying so, as the desktop's does. */
const roleOfA = (a, role) => a.js(`(async () => { syncMyRole = () => ${J(role)}; SYNC.engine.o.cfg.role = ${J(role)}; SYNC.engine.o.cfg.backfill_previews = ${role === "archive"}; await SYNC.engine.restart(); return true; })()`);
const peerRole = (role) => `((SYNC.st && SYNC.st.peers) || []).some((p) => p.role === ${J(role)} && p.sync === "in_sync")`;
const unsent = `(document.querySelector("#pub-unsent") || { dataset: {} }).dataset.n`;
/** No "보관 기기가 하나뿐입니다" dialog in the middle of a step (it comes 15 s after the library opens). */
const calm = (t) => t.js(`SAFE.archiveShown = true`);
const sheetText = `(document.querySelector("#confirm-dialog") || {}).innerText || ""`;
/** Move the lock's clock `min` minutes past now. */
const later = (t, min) => t.js(`LOCK.now = () => Date.now() + ${min} * 60000; lockCheck()`);
const lockedOut = (t) => t.until(`!!document.querySelector("#pub-lock")`, 10000);
const unlockWith = (t, pw) => t.js(`document.querySelector("#pub-lock-pw").value = ${J(pw)}; document.querySelector("#pub-lock-form").requestSubmit()`);
/** The page loaded anew on the first screen with the three lines of an ended session. */
const ended = (t) => t.until(`!window.__old && !!document.querySelector("#pub-ended") && !!document.querySelector("#w-join") && !L.store`, 20000);
const mark = (t) => t.js(`window.__old = true`);

try {
  console.log("A: a library with a picture");
  const bA = await newBrowser();
  const a = await bA.tab();
  await a.go("/");
  await a.until(`!!document.querySelector("#w-create")`, 20000);
  await a.js(`(async () => { await DS.create({ name: "public pc test", password: ${J(PW)} }); enterLibrary(); })()`);
  await a.until(`!!document.querySelector("#fab")`, 40000);
  await a.js(picture("from-a", "#ff7a00"));
  check(await a.until(`S.lib.items.length === 1`), "library with one picture");

  console.log("B: before the connect");
  const bB = await newBrowser();
  const b = await bB.tab();
  await b.s("Page.addScriptToEvaluateOnNewDocument", { source: SPIES });
  await b.go("/");
  await welcome(b);
  // What a browser used before may hold: settings, and a share a normal library has not taken yet.
  await b.js(`(async () => {
    await navigator.serviceWorker.ready;
    localStorage.setItem("theme", "light"); localStorage.setItem("sort", "name");
    const c = await caches.open("gleanash-share");
    await c.put("/__share/1/0", new Response("parked", { headers: { "Content-Type": "image/png" } }));
  })()`);
  check(await b.until(`(async () => (await caches.keys()).some((k) => k.startsWith("gleanash-shell-")))()`, 30000), "the app shell is cached");
  await wait(1000); // the worker's install has written all it will
  const before = await b.js(DISK);
  const same = async (t, what) => { const now = await t.js(DISK); return check(J(now) === J(before), what, { before, now }); };

  console.log("B: the connect screen");
  const code = await offer(a);
  await b.js(`document.querySelector("#w-join").click()`);
  await b.until(`!!document.querySelector("#public-pc")`, 10000);
  const form = `({ box: document.querySelector("#public-pc").checked, auto: document.querySelector("#pw").getAttribute("autocomplete"), text: document.querySelector(".join-public").innerText })`;
  const f0 = await b.js(form);
  check(f0.box === false && f0.auto === "current-password" && f0.text.includes("공용 PC · 이 기기를 기억하지 않음") && f0.text.includes("이 브라우저에 스크랩북이 남지 않습니다"), "the box is there with its line, off", f0);
  check(await b.js(`document.querySelector("#pw").nextElementSibling.classList.contains("join-public")`), "the box is under the password field");
  const joinNote = `document.querySelector("#join-note").innerText`;
  const note0 = await b.js(joinNote);
  await b.js(`document.querySelector("#public-pc").click()`);
  check((await b.js(form)).auto === "off", "ticked: autocomplete=off");
  const note1 = await b.js(joinNote);
  check(note0.includes("이 기기에 둡니다") && !note1.includes("이 기기에 둡니다") && note1.includes("사진 추가는 보관 기기가 켜져 있을 때만"), "ticked: the note says pictures are added only while the archive is on", { note0, note1 });
  await b.js(`document.querySelector("#public-pc").click()`);
  check((await b.js(form)).auto === "current-password" && (await b.js(joinNote)) === note0, "unticked: current-password and the note again");
  await b.js(`document.querySelector("#public-pc").click(); document.querySelector("#code").value = ${J(code)}; document.querySelector("#lb").click()`);
  check(await b.until(`!document.querySelector("#pw").hidden`, 60000), "found A, asks for the password");
  const gone = await b.latch(`!!document.querySelector("#lf") && !document.querySelector("#pw")`);
  await submit(b, "not the password");
  check(await b.until(`document.querySelector("#err").textContent === "비밀번호가 틀렸습니다"`, 60000), "a wrong password is refused");
  const w = await b.js(`({ gone: ${gone}, value: document.querySelector("#pw") && document.querySelector("#pw").value, box: document.querySelector("#public-pc").checked, pub: publicPc() })`);
  check(w.gone === true && w.value === "" && w.box === true && w.pub === false, "the field left the page on submit and is back, empty", w);
  await b.js(`window.__create = HStore.create; HStore.create = () => Promise.reject(new Error("made to fail"))`);
  await submit(b, PW);
  check(await b.until(`document.querySelector("#err").textContent === "made to fail"`, 60000), "a connect that fails after the session began says why");
  const undone = await b.js(`(async () => { HStore.create = __create; return { pub: publicPc(), local: localStorage instanceof Storage, session: sessionStorage instanceof Storage, locks: (await navigator.locks.query()).held.map((l) => l.name), pw: !!document.querySelector("#pw"), box: document.querySelector("#public-pc").checked, off: document.querySelector("#public-pc").disabled }; })()`);
  check(!undone.pub && undone.local && undone.session && !undone.locks.includes("gleanash-public") && undone.pw, "and the page is as before: the browser's storages, no tab lock, the field", undone);
  check(undone.box && !undone.off, "the box stays ticked: the next try is a public-PC connect again", undone);
  await shot(b, "join-public");
  await submit(b, PW);
  check(await inLibrary(b), "connected", await b.js(`(document.querySelector("#err") || {}).textContent`));
  const st = await b.js(`(async () => ({ mode: L.store.mode, leader: L.store.leader, budgets: await L.store.budgets(), pub: publicPc(), pw: !!document.querySelector("#pw"), channel: !!SYNC.bc }))()`);
  check(st.mode === "memory" && st.leader && st.pub && !st.pw && !st.channel && st.budgets.thumbBudget === 150 * 1048576 && st.budgets.originalBudget === 300 * 1048576, "a memory store with 150 / 300 MB, no sync channel", st);

  console.log("B2: a second tab");
  const b2 = await bB.tab();
  await b2.go("/");
  await welcome(b2);
  check(await b2.until(`!document.querySelector("#public-elsewhere").hidden`, 10000) && (await b2.js(`document.querySelector("#public-elsewhere").innerText.includes("공용 PC 세션이 다른 탭에서 열려 있습니다")`)), "the first screen says the session is in another tab");
  await b2.js(`document.querySelector("#w-join").click()`);
  check(await b2.until(`document.querySelector("#public-pc") && document.querySelector("#public-pc").disabled && !document.querySelector("#public-elsewhere").hidden`, 10000), "and this tab cannot start a second one");
  await shot(b2, "second-tab");
  check((await b2.js(`beginPublicPc().then(() => "started", (e) => e.message)`)).includes("다른 탭"), "nor by a connect that raced it");
  const raced = await b2.js(`(async () => { const box = document.querySelector("#public-pc"); box.disabled = false; box.checked = true; await paintPublicElsewhere(); return { checked: box.checked, off: box.disabled }; })()`);
  check(raced.checked && !raced.off, "a box ticked before is not unticked behind the person's back", raced);
  await b2.js(EARS);

  console.log("B: see and edit");
  await calm(b);
  check(await b.until(`S.lib.items.length === 1`, 60000) && (await b.until(shown(1), 60000)), "A's picture and its preview arrive");

  console.log("B: no archive connected");
  check(await b.until(peerRole("cache"), 30000) && (await b.js(unsent)) === "0" && (await b.js(`document.querySelector("#pub-unsent").textContent`)) === "모두 보냄", "the header: nothing of the person's to send", await b.js(unsent));
  check(await b.js(`!!document.querySelector("#pub-hidden-note") && document.querySelector("#pub-hidden-note").innerText.includes("이 탭이 오래 숨어 있으면")`), "the line about a hidden tab");
  await b.js(`document.querySelector("#pub-hidden-close").click(); refresh()`);
  check(await b.js(`!document.querySelector("#pub-hidden-note")`), "closed, it does not come back");
  const off = await b.js(`(async () => {
    const fab = document.querySelector("#fab");
    const aria = fab.getAttribute("aria-disabled");
    fab.click();
    const why = document.querySelector("#toast").textContent, sheet = !!document.querySelector(".sheet");
    await addFromClipboard({ text: "https://example.com/picture.jpg" });
    return { aria, why, sheet };
  })()`);
  check(off.aria === "true" && !off.sheet && off.why.includes("보관 기기(Gleanash를 설치한 컴퓨터)가 켜져 있을 때만"), "the add button is off and says why", off);
  await b.js(picture("refused", "#00aa55"));
  check((await b.js(`S.lib.items.length`)) === 1, "neither a file nor a pasted address is added");

  console.log("B: what the session does not offer");
  await b.js(`openMoreSheet()`);
  await b.until(`!!document.querySelector("#more-sheet")`);
  const menu = await b.js(`({ pass: !!document.querySelector("#d-pass"), move: !!document.querySelector("#d-move-phone"), end: document.querySelector("#d-logout").innerText.trim(), imp: document.querySelector("#d-folderimp").getAttribute("aria-disabled") })`);
  check(!menu.pass && !menu.move && menu.end === "끝내기" && menu.imp === "true", "more sheet: no password change, no moving to a new phone, 끝내기, folder import off", menu);
  await b.js(`openDevices()`);
  await b.until(`!!document.querySelector("#devices #dev-tab-list .dev-row")`);
  const devs = await b.js(`({ add: !!document.querySelector("#dev-add"), disc: document.querySelectorAll("[data-disc]").length, could: DS.devices().filter((d) => d.canDisconnect).length, rows: document.querySelectorAll("#dev-tab-list .dev-row").length, temps: tempNoticeHtml(2) })`);
  check(!devs.add && devs.disc === 0 && devs.could > 0 && devs.rows > 1 && devs.temps === "", "device list: no add device, no disconnect (single or all temporary)", devs);
  await shot(b, "devices-public");
  await b.js(`openAddDevice(); openChangePassword()`);
  check(await b.js(`!document.querySelector("#add-device") && !document.querySelector("#change-password")`), "and their screens do not open");
  await b.js(`closeAll()`);
  await a.js(`openDevices()`);
  check(await a.until(`!!document.querySelector("#dev-add") && !!document.querySelector("[data-disc]")`, 30000), "A (a normal device) still has add device and disconnect");
  await a.js(`closeAll()`);

  console.log("B: changes not sent");
  await b.js(`createFolder("not sent yet")`);
  check(await b.until(`+${unsent} >= 1`, 20000) && (await b.js(`document.querySelector("#pub-unsent").textContent.startsWith("보내지 못한 변경 ")`)), "a change with no archive: the header counts it", await b.js(unsent));
  await shot(b, "unsent");
  await b.js(`openMoreSheet()`);
  await b.until(`!!document.querySelector("#d-logout")`);
  await b.js(`document.querySelector("#d-logout").click()`);
  check(await b.until(`!!document.querySelector("#confirm-dialog")`, 10000) && /보내지 못한 변경 \d+개가 있습니다/.test(await b.js(sheetText)), "끝내기 asks, with the count", await b.js(sheetText));
  await shot(b, "end-ask");
  await b.js(`document.querySelector("#dlg-no").click()`);
  check(await b.until(`!document.querySelector("#confirm-dialog")`) && (await b.js(`!!L.store && publicPc()`)), "cancelled: the session goes on");

  console.log("B: an archive connects");
  await roleOfA(a, "archive");
  check(await b.until(peerRole("archive"), 60000) && (await b.until(`!document.querySelector("#fab").hasAttribute("aria-disabled")`, 10000)), "adding is on");
  check(await b.until(`${unsent} === "0"`, 60000), "the archive has the change: 모두 보냄", await b.js(unsent));
  const edited = await b.js(`(async () => {
    const x = S.lib.items[0].id;
    await patchItem(x, { name: "edited on a public pc", star: 3 });
    const f = await createFolder("public folder");
    await editItems([x], { add_folder: f.id });
    S.openFolders.add(f.id); setView("folder:" + f.id);
    setTheme("dark");
    localStorage.setItem("sort", "added"); sessionStorage.setItem("temporaryOk", "1");
    await cacheUsage(); await clearCachedOriginals();
    return { name: itemById(x).name, theme: localStorage.getItem("theme") };
  })()`);
  check(edited.name === "edited on a public pc" && edited.theme === "dark", "edits, a folder, view settings", edited);
  await b.js(`setView("all")`);
  await b.js(picture("from-b", "#0088ff"));
  check(await b.until(`S.lib.items.length === 2`) && (await b.until(shown(2), 30000)), "a picture added here");
  check(await a.until(`S.lib.items.some((i) => i.name === "edited on a public pc" && i.star === 3) && S.lib.items.length === 2 && S.lib.folders.some((f) => f.name === "public folder")`, 60000), "A has the edits and the picture", await a.js(`S.lib.items.map((i) => i.name)`));
  check(await a.until(`DS.devices().some((d) => d.temp > Date.now() - 600000)`, 60000), "A's device list has B as temporary", await a.js(`DS.devices().map((d) => ({ name: d.name, temp: d.temp }))`));
  check(await b.until(`${unsent} === "0"`, 60000), "all of it reached the archive: 모두 보냄", await b.js(`({ n: ${unsent}, lo: DS.localOnly() })`));
  await b.js(`openMoreSheet()`);
  await b.until(`!!document.querySelector("#more-sheet")`);
  const more = await b.js(`({ lang: !!document.querySelector("#d-lang"), install: !!document.querySelector("#d-install, #d-addhome, #d-update"), logout: !!document.querySelector("#d-logout") })`);
  check(!more.lang && !more.install && more.logout, "more sheet: 끝내기, no language row (it reloads), no install or update offer", more);
  await b.js(`closeAll()`);
  check((await b.js(`window.__persist`)) === 0, "navigator.storage.persist() was never asked", await b.js(`window.__persist`));
  check((await b2.js(`__heard.length`)) === 0, "nothing on the site's channels reached the other tab", await b2.js(`__heard`));
  await same(b2, "IndexedDB, OPFS, localStorage, sessionStorage and Cache Storage are as before the connect");
  console.log("B: folder passwords");
  const fid = await b.js(`DS.folders().find((f) => f.name === "public folder").id`);
  await b.js(`openLockFolder(${J(fid)})`);
  const lk = await b.js(`[...document.querySelectorAll("#lock-folder input[type=password]")].map((i) => i.getAttribute("autocomplete"))`);
  check(J(lk) === J(["off", "off"]), "set a folder password: autocomplete=off", lk);
  await b.js(`document.querySelector("#lk-pw").value = "folder pw"; document.querySelector("#lk-pw2").value = "folder pw"; window.__lk = [...document.querySelectorAll("#lock-folder input")]; document.querySelector("#lk-ok").click()`);
  check(await b.js(`__lk.every((i) => i.value === "")`), "emptied once read");
  check(await b.until(`!document.querySelector("#lock-folder") && !!folderOf(${J(fid)}).locked`, 60000), "the folder is locked");
  await b.js(`(async () => { await DS.relockFolder(${J(fid)}); refresh(); unlockFolder(${J(fid)}); })()`);
  await b.until(`!!document.querySelector("#dlg-in")`, 10000);
  check((await b.js(`document.querySelector("#dlg-in").getAttribute("autocomplete")`)) === "off", "open a locked folder: autocomplete=off");
  await b.js(`document.querySelector("#dlg-in").value = "wrong"; document.querySelector("#dlg-form").requestSubmit()`);
  check(await b.until(`document.querySelector("#dlg-err").textContent === "폴더 비밀번호가 틀렸습니다" && document.querySelector("#dlg-in").value === ""`, 60000), "a wrong one: said, and the field is empty");
  await b.js(`closeAll()`);
  const csp = await b.js("JSON.stringify(window.__csp || [])");
  check(csp === "[]" && !b.errors.length, "B: no script errors or CSP violations", { csp, errors: b.errors });

  console.log("B: a reload ends it");
  await b.s("Page.bringToFront");
  for (const type of ["mousePressed", "mouseReleased"]) await b.s("Input.dispatchMouseEvent", { type, x: 5, y: 5, button: "left", clickCount: 1 }); // the browser asks only after a touch
  const reload = b.s("Page.reload");
  for (let i = 0; i < 100 && !b.dialogs.length; i++) await wait(100);
  check(b.dialogs.length === 1 && b.dialogs[0].type === "beforeunload", "the browser asks before leaving", b.dialogs);
  await b.s("Page.handleJavaScriptDialog", { accept: true });
  await reload;
  check(await welcome(b), "then it is the first screen, with no library");
  await b2.go("/");
  check(await b2.until(`!!document.querySelector("#w-join") && document.querySelector("#public-elsewhere").hidden`, 20000), "the other tab no longer speaks of a session");
  await same(b2, "the disk is still as before");
  await b2.close();

  console.log("B: into the back-forward cache and back");
  await connect(a, b, "connected again");
  const left = await b.js(`(() => { dispatchEvent(new PageTransitionEvent("pagehide", { persisted: true })); return { store: !!L.store, dk: !!K.dk, keys: !!L.keys, lib: !!S.lib, member: !!MB.m, previews: thumbCache.size, page: document.body.children.length }; })()`);
  check(left && !left.store && !left.dk && !left.keys && !left.lib && !left.member && left.previews === 0 && left.page === 0, "pagehide: keys, identity, library, previews and the page are gone", left);
  await b.js(`dispatchEvent(new PageTransitionEvent("pageshow", { persisted: true }))`);
  check(await welcome(b), "pageshow from that cache: the first screen");

  console.log("B: the idle lock");
  await connect(a, b, "connected again");
  await calm(b);
  // One picture is in the folder locked above; the other is on screen.
  check(await b.until(shown(1), 60000), "a picture is on screen");
  await later(b, 9);
  const lockState = `({ locked: !!document.querySelector("#pub-lock"), since: LOCK.since, idle: LOCK.now() - LOCK.last, timer: !!LOCK.timer, store: !!L.store, pub: publicPc() })`;
  const nine = await b.js(lockState);
  check(!nine.locked && nine.idle < 600000 && nine.timer, "9 minutes: not locked", nine);
  await b.js(`dispatchEvent(new PointerEvent("pointerdown")); LOCK.now = () => Date.now() + 15 * 60000; lockCheck()`);
  const again = await b.js(lockState);
  check(!again.locked && again.idle < 600000, "an input starts the 10 minutes again", again);
  await b.js(`openMoreSheet()`);
  await b.until(`!!document.querySelector("#more-sheet")`);
  await later(b, 20);
  check(await lockedOut(b), "10 minutes without input: locked");
  const seen = `(el) => !!el && el.checkVisibility({ visibilityProperty: true })`;
  const locked = await b.js(`(() => {
    const seen = ${seen};
    toast("under the lock");
    return { app: seen(document.querySelector("#app")), card: seen(document.querySelector(".card img")), sheet: seen(document.querySelector("#more-sheet .nav")),
      toast: seen(document.querySelector("#toast")), inert: document.body.inert, cover: seen(document.querySelector("#pub-lock-pw")),
      auto: document.querySelector("#pub-lock-pw").getAttribute("autocomplete"), focus: document.activeElement.id, end: !!document.querySelector("#pub-lock-end") };
  })()`);
  check(!locked.app && !locked.card && !locked.sheet && !locked.toast && locked.inert && locked.cover && locked.auto === "off" && locked.focus === "pub-lock-pw" && locked.end, "nothing of the library is drawn or can be picked; the password field (off) and 끝내기", locked);
  // Real keys: Escape must not close the sheet under the cover, Ctrl+V adds nothing.
  for (const type of ["keyDown", "keyUp"]) await b.s("Input.dispatchKeyEvent", { type, key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 });
  await wait(500);
  check(await b.js(`!!document.querySelector("#more-sheet") && !!document.querySelector("#pub-lock")`), "Escape does nothing under the cover");
  const pasted = await b.js(`(() => { const e = new ClipboardEvent("copy", { bubbles: true, cancelable: true }); document.body.dispatchEvent(e); return e.defaultPrevented; })()`);
  check(pasted, "copy is stopped");
  await a.js(`createFolder("while B is locked")`);
  check(await b.until(`S.lib.folders.some((f) => f.name === "while B is locked")`, 60000), "sync goes on while locked");
  await shot(b, "locked");
  await unlockWith(b, "not the password");
  check(await b.until(`document.querySelector("#pub-lock-err").textContent.includes("4번 더") && document.querySelector("#pub-lock-pw").value === ""`, 60000), "a wrong password: four more, the field emptied", await b.js(`document.querySelector("#pub-lock-err").textContent`));
  await unlockWith(b, PW);
  const open = await b.until(`!document.querySelector("#pub-lock")`, 60000);
  check(open && (await b.js(`!document.body.inert && (${seen})(document.querySelector("#app")) && !!L.store && LOCK.since === 0`)), "the password opens it");
  await b.js(`closeAll()`);

  console.log("B: five wrong passwords");
  await later(b, 40);
  await lockedOut(b);
  await mark(b);
  for (let left = 4; left >= 1; left--) {
    await unlockWith(b, "wrong " + left);
    if (!(await b.until(`document.querySelector("#pub-lock-err").textContent.includes("${left}번 더")`, 60000))) break;
  }
  check(await b.js(`!!L.store && document.querySelector("#pub-lock-err").textContent.includes("1번 더")`), "four wrong ones (counted anew after an unlock)");
  await unlockWith(b, "the fifth");
  check(await ended(b), "the fifth ends the session: the first screen");
  const lines = await b.js(`({ items: [...document.querySelectorAll("#pub-ended li")].map((l) => l.textContent), url: location.pathname + location.search })`);
  check(lines.items.length === 3 && lines.items[0].includes("'임시' 기기를 연결 끊기") && lines.items[1].includes("클립보드 기록") && lines.items[2].includes("'안 함'") && lines.url === "/", "with the three lines, the mark taken off the address", lines);
  await shot(b, "ended");
  await same(b, "and the disk is as before");

  console.log("B: two hours locked");
  await connect(a, b, "connected again");
  await calm(b);
  await later(b, 11);
  await lockedOut(b);
  await later(b, 11 + 118);
  check(await b.js(`!!L.store && !!document.querySelector("#pub-lock")`), "locked for just under 2 hours: still there");
  await mark(b);
  await b.js(`LOCK.now = () => Date.now() + (11 + 121) * 60000`); // the lock's own tick notices
  check(await ended(b), "2 hours: ended");

  console.log("B: 끝내기 on the lock screen with a change not sent");
  await connect(a, b, "connected again");
  await calm(b);
  await roleOfA(a, "cache");
  check(await b.until(peerRole("cache"), 60000), "A is a cache again");
  // A mood board has its own ways in (its drop, paste and file picker, all through boardAddSnapshot).
  const onBoard = await b.js(`(async () => {
    const pictures = () => S.lib.items.filter((i) => !i.board).length;
    const before = pictures();
    const id = await DS.boardNew("no pictures here", null, []);
    await DS.reload();
    openBoard(id);
    while (!BOARD) await new Promise((r) => setTimeout(r, 100));
    await boardAddSnapshot(BOARD, { text: "https://example.com/on-a-board.jpg" }, null);
    await boardAddSnapshot(BOARD, { files: [new File([new Uint8Array([1, 2, 3])], "on-a-board.jpg", { type: "image/jpeg" })] }, null);
    const why = document.querySelector("#toast").textContent;
    closeAll();
    return { before, after: pictures(), why };
  })()`);
  check(onBoard.after === onBoard.before && onBoard.why.includes("보관 기기(Gleanash를 설치한 컴퓨터)가 켜져 있을 때만"), "nor from a mood board: neither a file nor a pasted address", onBoard);
  await b.js(`createFolder("lost with the session")`);
  await later(b, 11);
  await lockedOut(b);
  check(await b.until(`+(document.querySelector("#pub-lock-unsent").dataset.n || 0) >= 1`, 20000), "the lock screen says what is not sent");
  await b.js(`document.querySelector("#pub-lock-end").click()`);
  check(await b.until(`!document.querySelector("#pub-lock-ask").hidden`, 10000) && (await b.js(`document.querySelector("#pub-lock-ask").innerText.includes("보내지 못한 변경")`)), "끝내기 asks on the cover");
  await shot(b, "locked-end-ask");
  await mark(b);
  await b.js(`document.querySelector("#pub-lock-yes").click()`);
  check(await ended(b), "yes: ended");

  console.log("B: 끝내기 with all sent");
  await roleOfA(a, "archive");
  await connect(a, b, "connected again");
  await calm(b);
  check(await b.until(peerRole("archive"), 60000) && (await b.until(`${unsent} === "0"`, 60000)), "모두 보냄", await b.js(unsent));
  await mark(b);
  await b.js(`logout()`);
  check(await ended(b), "끝내기 asks nothing (nor does the browser) and ends on the first screen");
  await same(b, "and deleted nothing: the settings and the parked share are still there");
} catch (e) {
  console.log("  FAIL exception: " + (e.stack || e));
  fails++;
} finally {
  for (const br of browsers) await br.close();
  await relay.stop();
  srv.close();
  await rmrf(tmp);
}
console.log(fails ? `${fails} FAILED` : "all checks passed");
process.exit(fails ? 1 : 0);
