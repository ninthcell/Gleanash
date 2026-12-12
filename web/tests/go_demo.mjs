// The Go demo session, in real headless Edge/Chrome, built as deployed plus a local relay
// (so that a socket to it would be possible: the spies count every one):
//   1. `/?demo` on a browser with nothing: the demo scrapbook opens with the first entry of `web/demo/demo.json` on screen and
//      fills from it (`demoFill`), the query is gone from the address, it is a memory store (`L.demo`, no relay, no engine);
//   2. it is a demo and nothing leaves it: no WebSocket, no RTCPeerConnection, nothing posted on a BroadcastChannel and no
//      channel left open, no IndexedDB open or OPFS call by the page, no `persist()`; IndexedDB, OPFS, localStorage,
//      sessionStorage and Cache Storage of the profile (read from another tab) are what they were before, also after the
//      demo's own writes (a picture added, an edit, a setting in localStorage, a folder), and the demo's localStorage
//      does not reach the real one;
//   3. no way out to a relay or onto the disk: "add device" and "repair" refuse, "log out" ends the demo and wipes nothing;
//   4. a reload is the first screen (the demo is gone); "end the demo" is the first screen too;
//   5. a profile with a connected scrapbook: `/?demo` opens the demo, not that scrapbook (its store is not opened: no
//      IndexedDB call by the page, the entries are the demo's, none of the scrapbook's), and `/` afterwards opens the
//      original scrapbook as it was.
//   6. the content: what `demo.json` says is what the demo holds (entries, trash, folder tree, tags, stars, addresses, notes,
//      boards and their elements), the progress pill shows "n/N" and goes, the previews are made, the files are in `dist/demo/` and
//      not in the service worker's shell, and how long it took is printed ("demo fill: first … ms, all … ms").
//   7. the demo's screen: the first screen's button, the pill where the sync line would be, the
//      band (app link, "what works" link), the start dialog at every start of the demo (by `/?demo` and by the button) that
//      closes by its button, Esc, back and the outside and opens again from the band, with its first focus on its button; no
//      sync line, no device list, no install offer, no password row, "end the demo" for "log out"; one question before the
//      tab goes once a picture was added (not for the filled entries), and none for a page that ends the demo itself.
//   node web/tests/go_demo.mjs [browser.exe] [--port 8995] [--shots <dir>]   (--shots: screenshots of the dialog and the band)
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { startRelay } from "../../relay/test/dev.mjs";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const PORT = +(argv[argv.indexOf("--port") + 1] || 0) || 8995;
const PW = "real library password";
const DEMO = JSON.parse(fs.readFileSync(path.join(ROOT, "web", "demo", "demo.json"), "utf8"));
const N_ENTRIES = DEMO.entries.length, N_TRASH = DEMO.entries.filter((e) => e.trash).length, N_BOARDS = (DEMO.boards || []).length;
const N_LIVE = N_ENTRIES - N_TRASH + N_BOARDS; // what the grid shows (the boards are cards too)
const N_ALL = N_ENTRIES + N_BOARDS; // the records, the trash too
/** A TEXT of demo.json (a string or {ko, en, ja, zh}) in `lang`, as the page picks it. */
const txt = (v, lang) => (typeof v === "string" ? v : v[lang] || v.en || v.ko);
/** The folders of demo.json in `lang`: key -> path of names ("A/B"). */
const folderPaths = (lang) => { const out = new Map(); const walk = (list, pre) => { for (const f of list || []) { const p = pre + txt(f.name, lang); out.set(f.key || f.name, p); walk(f.folders, p + "/"); } }; walk(DEMO.folders, ""); return out; };
const tagIn = (g, lang) => (DEMO.tags && DEMO.tags[g] != null ? txt(DEMO.tags[g], lang) : g);
const stem = (f) => f.replace(/\.[^.]+$/, "");
const SHOTS = argv.includes("--shots") ? path.resolve(argv[argv.indexOf("--shots") + 1]) : "";
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 900))); if (!ok) fails++; return ok; };
const J = JSON.stringify;

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-demo-"));
const OUT = path.join(tmp, "dist");
const built = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${OUT}`, `--relay=ws://127.0.0.1:${PORT}`], { encoding: "utf8" });
if (built.status !== 0) { console.error(built.stderr); process.exit(1); }
const relay = await startRelay({ port: PORT });
const srv = await serveDist(OUT);
const browsers = [];
const newBrowser = async () => { const b = await browser({ exe: EXE, profile: fs.mkdtempSync(path.join(tmp, "profile-")), base: srv.base }); browsers.push(b); return b; };

/** What the browser keeps for this site. Read from a tab that is not the demo (the demo's own storages are memory). */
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
/**
 * In the page before the app: counts everything that would reach out of it or onto the disk. `__spy` is read at the end.
 */
const SPIES = `{
  const spy = window.__spy = { ws: [], rtc: 0, channels: [], posted: 0, idb: 0, opfs: 0, persist: 0, live: new Set() };
  const NativeWS = window.WebSocket;
  window.WebSocket = function (url, ...rest) { spy.ws.push(String(url)); return new NativeWS(url, ...rest); };
  window.WebSocket.prototype = NativeWS.prototype;
  Object.assign(window.WebSocket, { CONNECTING: 0, OPEN: 1, CLOSING: 2, CLOSED: 3 });
  if (window.RTCPeerConnection) {
    const R = window.RTCPeerConnection;
    window.RTCPeerConnection = function (...a) { spy.rtc++; return new R(...a); };
    window.RTCPeerConnection.prototype = R.prototype;
  }
  const BC = window.BroadcastChannel;
  window.BroadcastChannel = class extends BC {
    constructor(name) { super(name); spy.channels.push(name); spy.live.add(this); }
    postMessage(m) { spy.posted++; return super.postMessage(m); }
    close() { spy.live.delete(this); return super.close(); }
  };
  // The "n/N" pill of the demo's fill (web/js/5j-demo.js): every text it showed.
  window.__pill = [];
  new MutationObserver(() => { const e = document.querySelector("#demo-fill > span"); if (e && e.textContent && window.__pill[window.__pill.length - 1] !== e.textContent) window.__pill.push(e.textContent); }).observe(document, { subtree: true, childList: true, characterData: true });
  const open = IDBFactory.prototype.open;
  IDBFactory.prototype.open = function (...a) { if (!window.__spyOff) spy.idb++; return open.apply(this, a); };
  const dir = StorageManager.prototype.getDirectory;
  StorageManager.prototype.getDirectory = function () { if (!window.__spyOff) spy.opfs++; return dir.call(this); };
  const persist = StorageManager.prototype.persist;
  StorageManager.prototype.persist = function () { spy.persist++; return persist.call(this); };
}`;
const spyNow = (t) => t.js(`({ ws: __spy.ws, rtc: __spy.rtc, posted: __spy.posted, live: [...__spy.live].length, idb: __spy.idb, opfs: __spy.opfs, persist: __spy.persist })`);
/** The demo is open and filled: every entry and board of demo.json is in, and each one is a card on screen. */
const demoShown = (t) => t.until(`!!L.store && L.demo === true && !!S.lib && !!DEMO.fill && DEMO.fill.done && S.lib.items.length === ${N_ALL} && S.list.length === ${N_LIVE} && document.querySelectorAll(".card").length > 0`, 90000);
const welcome = (t) => t.until(`!!document.querySelector("#w-join") && !L.store`, 20000);
const picture = (name, color) => `(async () => { const cv = document.createElement("canvas"); cv.width = 320; cv.height = 240; const g = cv.getContext("2d"); g.fillStyle = ${J(color)}; g.fillRect(0, 0, 320, 240);
  await uploadFiles([new File([await new Promise((r) => cv.toBlob(r, "image/jpeg", 0.9))], ${J(name + ".jpg")}, { type: "image/jpeg" })], { folders: [], tags: [] }); closeAll(); })()`;

/** What the demo holds is what demo.json says: entries, the trash, the folder tree, tags, stars, addresses, notes, boards. */
async function contentChecks(d) {
  const lang = await d.js(`LANG`);
  const FP = folderPaths(lang);
  console.log(`A: the content is demo.json's (language ${lang})`);
  const got = await d.js(`(async () => {
    const boards = {};
    for (const i of S.lib.items.filter((x) => x.board && !x.deleted)) {
      const c = await DS.boardGet(i.id);
      boards[i.name] = Object.entries(c.elements).map(([eid, e]) => ({ t: e.t, x: e.x || 0, y: e.y || 0, w: e.w || 0, text: e.text || "", size: e.size || 0, name: e.t === "img" ? (S.lib.items.find((x) => x.id === c.refs[eid]) || {}).name : "" }));
    }
    return {
      items: S.lib.items.map((i) => ({ name: i.name, ext: i.ext, tags: [...i.tags].sort(), folders: i.folders, star: i.star || 0, url: i.url || "", note: i.annotation || "", deleted: !!i.deleted, board: !!i.board, thumb: !!i.has_thumb, w: i.width, h: i.height })),
      folders: DS.folders().map((f) => ({ id: f.id, name: f.name, parent: f.parent })),
      boards, fill: { total: DEMO.fill.total, n: DEMO.fill.n, failed: DEMO.fill.failed, first: DEMO.fill.first, ms: DEMO.fill.ms, done: DEMO.fill.done },
      pill: window.__pill, pillNow: !!document.querySelector("#demo-fill"), cards: document.querySelectorAll(".card").length, list: S.list.length,
    };
  })()`);
  const pathOf = (id) => { const f = got.folders.find((x) => x.id === id); return !f ? "?" : f.parent ? pathOf(f.parent) + "/" + f.name : f.name; };
  const treePaths = [...FP.values()];
  check(J(got.folders.map((f) => pathOf(f.id)).sort()) === J(treePaths.sort()), "the folder tree is demo.json's, parents included", { got: got.folders.map((f) => pathOf(f.id)), want: treePaths });
  check((await d.js(`S.lib.name`)) === txt(DEMO.library, lang), "the scrapbook's name is demo.json's, in the page's language", await d.js(`S.lib.name`));
  check(got.fill.done && got.fill.failed === 0 && got.fill.n === N_ENTRIES, "every entry was added, none failed", got.fill);
  check(got.items.filter((i) => !i.board).length === N_ENTRIES && got.items.filter((i) => i.board).length === N_BOARDS, "the number of entries and boards is demo.json's", { n: got.items.length });
  check(got.items.filter((i) => i.deleted).length === N_TRASH && got.items.filter((i) => i.deleted).every((i) => DEMO.entries.find((e) => e.trash && (e.name != null ? txt(e.name, lang) : stem(e.file)) === i.name)), "the trashed entries are in the trash, and only they", got.items.filter((i) => i.deleted).map((i) => i.name));
  let wrong = [];
  for (const e of DEMO.entries) {
    const it = got.items.find((i) => !i.board && i.name === (e.name != null ? txt(e.name, lang) : stem(e.file)));
    const want = { ext: e.file.split(".").pop(), tags: (e.tags || []).map((g) => tagIn(g, lang)).sort(), folders: (e.folders || []).map((k) => FP.get(k)).sort(), star: e.star || 0, url: e.url || "", note: e.note != null ? txt(e.note, lang) : "", deleted: !!e.trash };
    const have = it && { ext: it.ext, tags: it.tags, folders: it.folders.map(pathOf).sort(), star: it.star, url: it.url, note: it.note, deleted: it.deleted };
    if (!it || J(have) !== J(want)) wrong.push({ file: e.file, want, have });
  }
  check(!wrong.length, "each entry has demo.json's name, folders, tags, star, address, note and trash state", wrong);
  const imgs = DEMO.entries.filter((e) => !e.trash && /\.(jpe?g|png|webp|gif)$/i.test(e.file));
  check(imgs.every((e) => { const it = got.items.find((i) => i.name === (e.name != null ? txt(e.name, lang) : stem(e.file))); return it && it.thumb && it.w > 0 && it.h > 0; }), "the pictures have a preview and a size (made by the browser, as for an added picture)", got.items.map((i) => [i.name, i.thumb, i.w, i.h]));
  check(got.list === N_LIVE && got.cards > 0 && got.cards <= N_LIVE, "the grid lists the live entries and the boards (it draws the cards near the screen)", [got.list, got.cards]);
  const bad = [];
  for (const b of DEMO.boards || []) {
    const bname = txt(b.name, lang);
    const els = got.boards[bname];
    const items = b.items.map((i) => (typeof i === "string" ? { file: i } : i));
    const pics = (els || []).filter((e) => e.t === "img"), notes = (els || []).filter((e) => e.t === "txt");
    const rec = got.items.find((i) => i.board && i.name === bname);
    if (!els || pics.length !== items.length || notes.length !== (b.notes || []).length) { bad.push({ b: bname, why: "element count", els }); continue; }
    for (const it of items) {
      const en = DEMO.entries.find((e) => e.file === it.file), name = en.name != null ? txt(en.name, lang) : stem(en.file);
      const el = pics.find((e) => e.name === name);
      if (!el || (it.x != null && (el.x !== it.x * 10 || el.y !== it.y * 10 || (it.w && el.w !== it.w * 10)))) bad.push({ b: bname, it, el });
    }
    for (const n of b.notes || []) if (!notes.some((e) => e.text === txt(n.text, lang) && e.x === n.x * 10 && e.y === n.y * 10 && e.w === n.w * 10 && e.size === (n.size || 28) * 10)) bad.push({ b: bname, note: n, notes });
    if (J([...rec.tags].sort()) !== J((b.tags || []).map((g) => tagIn(g, lang)).sort()) || J(rec.folders.map(pathOf).sort()) !== J((b.folders || []).map((k) => FP.get(k)).sort())) bad.push({ b: bname, why: "tags or folders", rec });
  }
  check(!bad.length, "each board has demo.json's pictures (where it puts them), notes, tags and folder", bad);
  const nums = got.pill.map((x) => (/(\d+)\/(\d+)$/.exec(x) || [])[1]);
  check(got.pill.length >= 2 && got.pill.every((x) => /\d+\/\d+$/.test(x)) && nums[0] === "0" && nums.at(-1) === String(N_ENTRIES) && got.pill.at(-1).endsWith("/" + N_ENTRIES), "the progress pill counted n/N up to the end", got.pill);
  check(await d.until(`!document.querySelector("#demo-fill")`, 5000), "and went away");
  console.log(`  demo fill: ${N_ENTRIES} entries + ${N_BOARDS} boards: first entry on screen after ${got.fill.first} ms, all done after ${got.fill.ms} ms (headless browser, this machine)`);
  check(got.fill.ms < 30000, "the fill takes well under 30 s here", got.fill.ms);
  // The build: demo/ is in the site and not in the service worker's shell.
  const inDist = fs.readdirSync(path.join(OUT, "demo")).sort(), inSrc = fs.readdirSync(path.join(ROOT, "web", "demo")).filter((f) => !f.endsWith(".md") && !f.startsWith(".")).sort();
  check(J(inDist) === J(inSrc) && inSrc.every((f) => fs.readFileSync(path.join(OUT, "demo", f)).equals(fs.readFileSync(path.join(ROOT, "web", "demo", f)))), "dist/demo/ is web/demo/, byte for byte", { inDist, inSrc });
  const sw = fs.readFileSync(path.join(OUT, "sw.js"), "utf8");
  check(!/\/demo/.test(sw.match(/^const ASSETS = .*$/m)[0]), "the service worker's shell list does not name /demo");
}

try {
  // ------------------------------------------------------------------ 1-4: a browser with nothing
  console.log("A: /?demo on a browser with nothing");
  const bA = await newBrowser();
  const obs = await bA.tab(); // another tab: reads the profile's disk, never opens a library
  await obs.go("/");
  await welcome(obs);
  await obs.js(`(async () => { await navigator.serviceWorker.ready; localStorage.setItem("theme", "light"); localStorage.setItem("sort", "name"); })()`);
  check(await obs.until(`(async () => (await caches.keys()).some((k) => k.startsWith("gleanash-shell-")))()`, 30000), "the app shell is cached");
  await wait(1000);
  const before = await obs.js(DISK);
  const same = async (what) => { const now = await obs.js(DISK); return check(J(now) === J(before), what, { before, now }); };

  const d = await bA.tab();
  await d.s("Page.addScriptToEvaluateOnNewDocument", { source: SPIES });
  await d.go("/?demo");
  check(await demoShown(d), "the demo opens and fills from demo.json", await d.js(`({ lib: !!S.lib, n: S.lib && S.lib.items.length, demo: L.demo, search: location.search, err: (document.querySelector("#fatal") || {}).textContent })`));
  await contentChecks(d);
  const st = await d.js(`(async () => ({ mode: L.store.mode, demo: L.demo, relay: L.relay, want: L.relayWant, engine: !!SYNC.engine, bc: !!SYNC.bc, name: S.lib.name, search: location.search, href: location.pathname + location.search + location.hash,
    caps: DS.caps.demo, isDemo: DS.isDemo(), folders: DS.folders().map((f) => f.name), tags: DS.counts().tags.map((x) => x[0]), shown: S.list.length, drawn: [...document.querySelectorAll(".card")].length,
    sync: DS.sync().text, fab: !!document.querySelector("#fab"), logged: document.documentElement.classList.contains("in-lib") }))()`);
  check(st.mode === "memory" && st.demo && st.relay === "" && st.want === "" && !st.engine && !st.bc, "a memory store with no relay, no engine and no sync channel", st);
  check(st.search === "" && st.href === "/", "the query is gone from the address", st);
  check(st.caps === true && st.isDemo === true && st.name === txt(DEMO.library, await d.js(`LANG`)) && st.folders.includes(txt(DEMO.folders[0].name, await d.js(`LANG`))) && st.tags.includes(tagIn(DEMO.entries[0].tags[0], await d.js(`LANG`))) && st.shown === N_LIVE && st.logged, "caps.demo, isDemo(), the scrapbook's name, a folder and a tag of demo.json", st);
  await wait(3000); // the housekeeping, the hash back-fill and the 15 s notice's neighbours get their turn
  let spy = await spyNow(d);
  check(spy.ws.length === 0 && spy.rtc === 0, "no WebSocket and no RTCPeerConnection was opened", spy);
  check(spy.posted === 0 && spy.live === 0, "nothing posted on a BroadcastChannel, and none left open", spy);
  check(spy.idb === 0 && spy.opfs === 0 && spy.persist === 0, "no IndexedDB open, no OPFS call and no persist() by the page", spy);
  await same("IndexedDB, OPFS, localStorage, sessionStorage and Cache Storage are what they were");
  const held = await d.js(`navigator.locks.query().then((q) => q.held.map((l) => l.name))`);
  check(!held.some((n) => n === "gleanash-store" || n === "gleanash-leader" || n === "gleanash-public"), "the demo holds no store, leader or public-PC lock", held);

  console.log("A: working in the demo");
  await d.js(`localStorage.setItem("sort", "star"); localStorage.setItem("demo-only", "1"); sessionStorage.setItem("demo-only", "1")`);
  await d.js(picture("added", "#00aa66"));
  check(await d.until(`S.lib.items.length === ${N_ALL + 1}`, 30000), "a picture added in the demo is kept in it (memory)");
  const edited = await d.js(`(async () => { const it = S.lib.items.find((i) => i.name === "added"); await DS.edit([it.id], { star: 4, add_tags: ["mine"] }); await DS.reload(); const x = DS.get(it.id); return { star: x.star, tags: x.tags, local: DS.localOnly ? DS.localOnly().total : 0, mark: L.onlyHere.size }; })()`);
  check(edited.star === 4 && edited.tags.includes("mine") && edited.local === 0 && edited.mark === 0, "an edit works and nothing is \"only on this device\" in a demo", edited);
  await d.js(`(async () => { await DS.createFolder("Mine", null); })()`);
  check(await d.js(`DS.folders().some((f) => f.name === "Mine")`), "a folder can be made");
  // The viewer: the original is read back from the memory store.
  const opened = await d.js(`(async () => { const it = S.lib.items.find((i) => i.name === "added"); const b = await originalBlob(it); return b.size > 0 && b.type === "image/jpeg"; })()`);
  check(opened === true, "an original is read back");
  const mine = await d.js(`(async () => ({ pair: await DS.pairOffer({ onCode() {}, onDone() {}, onFail() {} }).then(() => "offered", (e) => e.message), repair: await DS.repair("AAAA-BBBB-CCCC").then(() => "done", (e) => e.message) }))()`);
  check(/connects to nothing/.test(mine.pair) && /connects to nothing/.test(mine.repair), "\"add device\" and \"repair\" refuse: a demo never reaches a relay", mine);
  await wait(1500);
  spy = await spyNow(d);
  check(spy.ws.length === 0 && spy.rtc === 0 && spy.posted === 0 && spy.live === 0 && spy.idb === 0 && spy.opfs === 0 && spy.persist === 0, "still nothing out and nothing on disk after the work", spy);
  await same("and the profile's disk is what it was (also the real localStorage: the demo's settings stayed in memory)");
  check(d.errors.length === 0, "no page error", d.errors);

  console.log("A: the demo ends");
  await d.js(`window.__old = true`);
  await d.js(`location.reload()`);
  check(await d.until(`!window.__old && !!document.querySelector("#w-join") && !L.store && !L.demo`, 30000), "a reload is the first screen: the demo is gone");
  check((await d.js(`location.search`)) === "" && (await d.js(`localStorage.getItem("demo-only")`)) === null, "no query, and the demo's settings are gone");
  await same("and the disk is still what it was");

  await d.go("/?demo");
  check(await demoShown(d), "/?demo again: a new demo, filled again, with nothing of the last one");
  await d.js(`window.__old = true`);
  await d.js(`DS.endDemo()`);
  check(await d.until(`!window.__old && !!document.querySelector("#w-join") && !L.store && !L.demo`, 30000), "\"end the demo\" is the first screen");
  await d.go("/?demo");
  check(await demoShown(d), "/?demo once more");
  await d.js(`window.__old = true`);
  await d.js(`DS.wipe()`);
  check(await d.until(`!window.__old && !!document.querySelector("#w-join") && !L.store && !L.demo`, 30000), "log out (wipe) in the demo ends it and wipes nothing of the browser");
  await same("the disk is untouched by all of it");
  await d.close();
  await obs.close();

  // ------------------------------------------------------------------ 5: a browser with a connected scrapbook
  console.log("B: a connected scrapbook, then /?demo, then /");
  const bB = await newBrowser();
  const r = await bB.tab();
  await r.s("Page.addScriptToEvaluateOnNewDocument", { source: SPIES });
  await r.go("/");
  await r.until(`!!document.querySelector("#w-create")`, 20000);
  await r.js(`(async () => { await DS.create({ name: "real scrapbook", password: ${J(PW)} }); enterLibrary(); })()`);
  await r.until(`!!document.querySelector("#fab")`, 40000);
  await r.js(picture("real-one", "#ff7a00"));
  await r.js(`localStorage.setItem("sort", "name")`);
  check(await r.until(`S.lib.items.length === 1 && S.lib.name === "real scrapbook"`, 30000), "the scrapbook is connected with one picture");
  const real = await r.js(`(async () => ({ id: L.store.lib, device: L.store.device, mode: L.store.mode, ids: S.lib.items.map((i) => i.id), local: localStorage.getItem("sort") }))()`);
  const key = (x) => J({ lib: x.id, device: x.device, ids: x.ids });
  await r.go("/?demo");
  check(await demoShown(r), "/?demo opens the demo, not the scrapbook", await r.js(`({ n: S.lib && S.lib.items.length, demo: L.demo, name: S.lib && S.lib.name })`));
  const dm = await r.js(`(async () => ({ mode: L.store.mode, lib: L.store.lib, name: S.lib.name, names: S.lib.items.map((i) => i.name), engine: !!SYNC.engine, local: localStorage.getItem("sort"), search: location.search }))()`);
  check(dm.mode === "memory" && dm.lib !== real.id && dm.name === txt(DEMO.library, await r.js(`LANG`)) && !dm.names.includes("real-one") && !dm.engine, "its store is the demo's memory one: another library, none of the scrapbook's entries, no engine", dm);
  check(dm.local === "name" && dm.search === "", "the page's settings read as before (a copy in memory)", dm);
  await wait(2000);
  spy = await spyNow(r);
  check(spy.ws.length === 0 && spy.rtc === 0 && spy.posted === 0 && spy.live === 0, "the scrapbook's relay was not reached: no WebSocket, no WebRTC, no BroadcastChannel traffic", spy);
  check(spy.idb === 0 && spy.opfs === 0 && spy.persist === 0, "the scrapbook's IndexedDB and OPFS were not opened (its store stays closed)", spy);
  await r.js(`localStorage.setItem("sort", "star"); (async () => { await DS.edit([S.lib.items[0].id], { star: 5 }); })()`);
  await r.js(`window.__old = true`);
  await r.go("/");
  check(await r.until(`!window.__old && !!L.store && !L.demo && L.store.mode === "persistent" && !!S.lib && S.lib.items.length === 1 && S.lib.name === "real scrapbook"`, 60000), "/ opens the original scrapbook, with its one picture", await r.js(`({ demo: L.demo, n: S.lib && S.lib.items.length, name: S.lib && S.lib.name })`));
  const back = await r.js(`(async () => ({ id: L.store.lib, device: L.store.device, ids: S.lib.items.map((i) => i.id), star: S.lib.items[0].star, local: localStorage.getItem("sort") }))()`);
  check(key(back) === key(real) && back.star === 0, "the same library, device and entries, untouched by what the demo did", { real, back });
  check(back.local === "name", "its localStorage is as it was (the demo's setting never reached it)", back);
  check(await r.until(`!!document.querySelector(".card")`, 20000) && (await r.js(`[...document.querySelectorAll(".card")].length`)) === 1, "one card on screen");
  check(r.errors.length === 0, "no page error", r.errors);
  // What the demo hides is there on a real scrapbook (the control of section C's checks).
  const HIDDEN = `(() => ({ sync: !!document.querySelector("#b-sync"), pill: !!document.querySelector("#demo-pill"), band: !!document.querySelector("#demo-band"), intro: !!document.querySelector("#demo-intro") }))()`;
  const MORE = `(() => { const q = (s) => !!document.querySelector("#more-sheet " + s); return { devices: q("#d-devices"), install: q("#d-install, #d-addhome"), pass: q("#d-pass"), move: q("#d-move-phone"), logout: (document.querySelector("#more-sheet #d-logout .lbl") || {}).textContent }; })()`;
  const realUi = await r.js(HIDDEN);
  check(realUi.sync && !realUi.pill && !realUi.band && !realUi.intro, "a real scrapbook: the sync line, and no demo pill, band or dialog", realUi);
  await r.js(`document.querySelector("#b-more").click()`);
  check(await r.until(`!!document.querySelector("#more-sheet")`, 10000), "its more sheet opens");
  const realMore = await r.js(MORE);
  check(realMore.devices && realMore.install && realMore.pass && realMore.move && realMore.logout === "로그아웃", "a real scrapbook: devices, install offer, password, move to a new phone, log out", realMore);
  await r.js(`closeAll()`);
  // Open a second time in the same profile: demo, then the scrapbook once more.
  await r.go("/?demo");
  check(await demoShown(r), "a second /?demo in the same profile");
  await r.go("/");
  check(await r.until(`!!L.store && !L.demo && S.lib && S.lib.items.length === 1`, 60000), "and / is the scrapbook again");
  {
  // ------------------------------------------------------------------ 6: the four languages
  console.log("C: the demo in each of the four languages");
  const bC = await newBrowser();
  const c = await bC.tab();
  await c.s("Page.addScriptToEvaluateOnNewDocument", { source: SPIES });
  for (const lang of ["ko", "en", "ja", "zh"]) {
    await c.go("/");
    await c.until(`!!document.querySelector("#w-join")`, 20000);
    await c.js(`localStorage.setItem("lang", ${J(lang)})`);
    await c.go("/?demo");
    check(await demoShown(c) && (await c.js(`LANG`)) === lang, `${lang}: the demo opens and fills`, await c.js(`({ lang: LANG, n: S.lib && S.lib.items.length, fill: DEMO.fill })`));
    await contentChecks(c);
  }
  check(c.errors.length === 0, "no page error in any language", c.errors);
  }
  {

  // ------------------------------------------------------------------ 7: the demo's screen
  console.log("D: the demo's screen");
  const bC = await newBrowser();
  const c = await bC.tab();
  await c.s("Page.addScriptToEvaluateOnNewDocument", { source: SPIES });
  const UI = `(() => {
    const q = (s) => document.querySelector(s), intro = q("#demo-intro");
    const lis = (s) => [...document.querySelectorAll("#demo-intro " + s + " li")].map((l) => l.textContent);
    return { sync: !!q("#b-sync"), pill: (q("#demo-pill") || {}).textContent, band: (q("#demo-band") || {}).textContent, bandApp: !!q("#demo-band #get-windows"), what: !!q("#demo-what"),
      intro: !!intro, open: !!intro && intro.classList.contains("open"), focus: (document.activeElement || {}).id, yes: lis(".demo-yes"), no: lis(".demo-no"), title: intro && intro.querySelector("h3").textContent,
      app: !!q("#demo-intro #get-windows"), get: intro && intro.querySelector(".demo-get").textContent, go: (q("#demo-go") || {}).textContent, cards: document.querySelectorAll(".card").length, list: S.list.length,
      layers: layers.length, topIsIntro: !!layers.length && layers[layers.length - 1].el === intro };
  })()`;
  const introOpen = (t) => t.until(`!!document.querySelector("#demo-intro.open") && document.activeElement && document.activeElement.id === "demo-go"`, 15000);
  const introGone = (t) => t.until(`!document.querySelector("#demo-intro") && !layers.length`, 10000);
  const press = (t, k, code) => t.s("Input.dispatchKeyEvent", { type: "keyDown", key: k, code, windowsVirtualKeyCode: code === "Escape" ? 27 : 0 }).then(() => t.s("Input.dispatchKeyEvent", { type: "keyUp", key: k, code, windowsVirtualKeyCode: code === "Escape" ? 27 : 0 }));
  const leave = `(() => { const e = new Event("beforeunload", { cancelable: true }); window.dispatchEvent(e); return e.defaultPrevented; })()`;
  const shot = async (t, name) => {
    if (!SHOTS) return;
    fs.mkdirSync(SHOTS, { recursive: true });
    await wait(700); // the sheet's slide
    const res = await t.s("Page.captureScreenshot", { format: "png" });
    fs.writeFileSync(path.join(SHOTS, name + ".png"), Buffer.from(res.result.data, "base64"));
  };
  await c.s("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
  await c.s("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  await c.go("/");
  await welcome(c);
  const first = await c.js(`({ demo: !!document.querySelector("#w-demo"), label: (document.querySelector("#w-demo") || {}).textContent, join: !!document.querySelector("#w-join") })`);
  check(first.demo && first.label === "데모 스크랩북 둘러보기" && first.join, "the first screen has the button \"데모 스크랩북 둘러보기\" beside \"스크랩북에 연결하기\"", first);
  await c.js(`document.querySelector("#w-demo").click()`);
  check(await demoShown(c), "the button opens the demo");
  check(await introOpen(c), "and its start dialog, its first focus on \"둘러보기 시작\"", await c.js(UI));
  let ui = await c.js(UI);
  check(ui.title === "데모 스크랩북" && ui.yes.length === 5 && ui.no.length === 3 && ui.go === "둘러보기 시작" && ui.app && ui.topIsIntro, "the dialog: the title, five that work, three that do not, the Windows link and the start button", ui);
  check(ui.yes[0].includes("폴더·태그·별점·색") && ui.yes[3].includes("편집") && ui.yes[4].includes("붙여넣기") && ui.no[0].includes("동기화") && ui.no[1].includes("모두 사라집니다") && ui.no[2].includes("잠금 폴더"), "and the words of the design", ui);
  check(ui.get === "내 스크랩북은 Windows용 Gleanash에서 만들고, 이 브라우저와 휴대폰을 연결합니다.", "and the one line about where a scrapbook is made", ui.get);
  check(ui.list === N_LIVE && ui.cards > 0, "the entries are drawn behind it", [ui.list, ui.cards]);
  await shot(c, "phone-dialog");
  // The ways out: Esc, the button, back, the outside; the band's link opens it again.
  await press(c, "Escape", "Escape");
  check(await introGone(c), "Esc closes the dialog (only it)", await c.js(UI));
  ui = await c.js(UI);
  check(ui.pill === "데모" && !ui.sync && ui.what && ui.bandApp && ui.band.includes("데모 스크랩북입니다. 탭을 닫으면 사라집니다.") && ui.band.includes("Windows용 Gleanash 받기") && ui.band.includes("데모에서 되는 것"), "behind it: the pill (no sync line) and the band with its text, the Windows link and \"데모에서 되는 것\"", ui);
  await shot(c, "phone-band");
  const link = await c.js(`(() => { const a = document.querySelector("#demo-band #get-windows"); return { href: a.href, same: a.href === appLink("windows"), blank: a.target, rel: a.rel }; })()`);
  check(link.same && link.blank === "_blank" && /noopener/.test(link.rel), "the band's link is the Windows link of the first screen", link);
  await c.js(`document.querySelector("#demo-what").click()`);
  check(await introOpen(c), "the band's \"데모에서 되는 것\" opens the dialog again");
  await c.js(`document.querySelector("#demo-what").click()`);
  check((await c.js(UI)).layers === 1, "and a second press adds no second dialog");
  await c.js(`document.querySelector("#demo-go").click()`);
  check(await introGone(c), "\"둘러보기 시작\" closes it");
  await c.js(`document.querySelector("#demo-what").click()`);
  check(await introOpen(c), "opened once more");
  await c.js(`history.back()`);
  check(await introGone(c), "the phone's back closes it", await c.js(UI));
  await c.js(`document.querySelector("#demo-what").click()`);
  check(await introOpen(c), "opened once more");
  await c.js(`document.querySelector(".scrim.open").click()`);
  check(await introGone(c), "the outside closes it", await c.js(UI));
  check((await c.js(`location.pathname + location.search`)) === "/", "the address stays \"/\"");

  console.log("C: what the demo hides");
  await c.js(`document.querySelector("#b-more").click()`);
  check(await c.until(`!!document.querySelector("#more-sheet")`, 10000), "the more sheet opens");
  const dm2 = await c.js(MORE);
  check(!dm2.devices && !dm2.install && !dm2.pass && !dm2.move && dm2.logout === "데모 끝내기", "it has no device list, no install offer, no password row and no move to a new phone; \"log out\" is \"데모 끝내기\"", dm2);
  await shot(c, "phone-more");
  await c.js(`closeAll()`);
  check(await introGone(c), "closed");
  const upd = await c.js(`({ band: typeof updateBand === "function" ? updateBand() : null, rows: installRowsHtml() })`);
  check(upd.band === null && upd.rows === "", "no update band and no install rows", upd);
  const drawer = await c.js(`(async () => { document.querySelector("#b-drawer").click(); await new Promise((r) => setTimeout(r, 400)); return { open: !!document.querySelector("#drawer"), dev: !!document.querySelector("#drawer #d-devices, #drawer #b-sync") }; })()`);
  check(drawer.open && !drawer.dev, "the folder drawer has no device list or sync line", drawer);
  await c.js(`history.back()`);
  await wait(500);

  console.log("C: the question before the tab goes");
  check((await c.js(leave)) === false, "nothing added: leaving the page is not asked about (the filled entries do not count)");
  await c.js(picture("mine", "#00aa66"));
  check(await c.until(`S.lib.items.length === ${N_ALL + 1}`, 30000), "a picture is added");
  check((await c.js(leave)) === true, "now \"beforeunload\" asks once");
  // "End the demo" with a picture: asks, "no" stays, "yes" ends without the browser's own question.
  await c.js(`document.querySelector("#b-more").click()`);
  await c.until(`!!document.querySelector("#more-sheet #d-logout")`, 10000);
  await c.js(`document.querySelector("#d-logout").click()`);
  check(await c.until(`!!document.querySelector("#confirm-dialog")`, 10000), "\"데모 끝내기\" asks, as a picture would be lost", await c.js(`document.body.innerText.slice(0, 300)`));
  const ask = await c.js(`({ title: document.querySelector("#confirm-dialog h3").textContent, ok: document.querySelector("#dlg-ok").textContent, body: document.querySelector("#confirm-dialog .body-text").textContent })`);
  check(ask.title === "데모 끝내기" && ask.ok === "데모 끝내기" && ask.body.includes("추가한 사진"), "with the words for it", ask);
  await c.js(`document.querySelector("#dlg-no").click()`);
  await wait(500);
  check((await c.js(`L.demo && !!L.store && S.lib.items.length === ${N_ALL + 1}`)) === true, "\"취소\" stays in the demo");
  await c.js(`window.__old = true`);
  await c.js(`document.querySelector("#b-more").click()`);
  await c.until(`!!document.querySelector("#more-sheet #d-logout")`, 10000);
  await c.js(`document.querySelector("#d-logout").click()`);
  await c.until(`!!document.querySelector("#dlg-ok")`, 10000);
  c.dialogs.length = 0;
  await c.js(`document.querySelector("#dlg-ok").click()`);
  check(await c.until(`!window.__old && !!document.querySelector("#w-join") && !L.store && !L.demo`, 30000), "\"데모 끝내기\" ends it: the first screen");
  check(c.dialogs.length === 0, "and the browser asked nothing of its own", c.dialogs);
  // Without a picture it ends at once.
  await c.js(`document.querySelector("#w-demo").click()`);
  check(await demoShown(c), "the button again: a new demo");
  check(await introOpen(c), "and its dialog opens at every start, not once");
  await c.js(`document.querySelector("#demo-go").click()`);
  await introGone(c);
  check((await c.js(leave)) === false, "a new demo has nothing added");
  await c.js(`window.__old = true`);
  await c.js(`document.querySelector("#b-more").click()`);
  await c.until(`!!document.querySelector("#more-sheet #d-logout")`, 10000);
  await c.js(`document.querySelector("#d-logout").click()`);
  check(await c.until(`!window.__old && !!document.querySelector("#w-join") && !L.store && !L.demo`, 30000), "\"데모 끝내기\" with nothing added ends at once, no question");
  // /?demo: the dialog at every open too, and a reload ends it (the dialog is not shown by a reload: there is no demo).
  await c.go("/?demo");
  check(await demoShown(c) && await introOpen(c), "/?demo opens the dialog too");
  await c.js(`window.__old = true`);
  await c.js(`location.reload()`);
  check(await c.until(`!window.__old && !!document.querySelector("#w-join") && !L.demo && !document.querySelector("#demo-intro")`, 30000), "a reload is the first screen, with no dialog");
  await c.go("/?demo");
  check(await demoShown(c) && await introOpen(c), "/?demo once more: the dialog again (every start)");
  check(c.errors.length === 0, "no page error", c.errors);
  spy = await spyNow(c);
  check(spy.ws.length === 0 && spy.rtc === 0 && spy.idb === 0 && spy.opfs === 0, "nothing out and nothing on disk through all of it", spy);

  if (SHOTS) {
    console.log("C: screenshots");
    await c.js(`document.querySelector("#demo-go").click()`);
    await introGone(c);
    await c.s("Emulation.setDeviceMetricsOverride", { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
    await c.s("Emulation.setTouchEmulationEnabled", { enabled: false });
    await shot(c, "desktop-band");
    await c.js(`document.querySelector("#demo-what").click()`);
    await introOpen(c);
    await shot(c, "desktop-dialog");
    await c.js(`closeAll()`);
    await c.s("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
    await c.js(`localStorage.setItem("theme", "dark"); setTheme("dark")`);
    await c.js(`document.querySelector("#demo-what").click()`);
    await introOpen(c);
    await shot(c, "phone-dialog-dark");
  }
  }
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
