// The data-safety features in the phone app (real headless Edge):
//   1. 최근 삭제: items deleted for good (휴지통 비우기) are listed with 30 days left, survive a
//      reload (rebuilt from the journal), come back with "되살리기" (a new write: same id, a new
//      dot, out of the trash), "지금 지우기" removes them from the list durably; the sheet from
//      the "more" menu shows and restores them.
//   2. Out of space (CDP Storage.overrideQuotaForOrigin): a commit transaction refused with
//      QuotaExceededError leaves the store exactly as before (digest, counter), says so once
//      (store "space" event, banner), an OPFS / IndexedDB file write refused leaves no file;
//      with the quota back the next commit goes through and the state clears.
//   2b. Adding files that do not fit the remaining quota: a question
//      first (계속 / 취소); cancel adds nothing; no estimate(): no question; the desktop never asks.
//   3. No archive at all: the 기기 tab says so (and a dialog once every
//      30 days, once this device knows another device); with an archive device the notice is gone.
//      One archive only: the 기기 tab says so with the two remedies.
//   4. "새 폰으로 옮기기": the steps sheet, waiting on "not yet elsewhere".
//   node web/tests/safety_flow.mjs [browser.exe] [--port N]
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const opt = (k, d) => { const i = argv.indexOf(k); return i >= 0 ? argv[i + 1] : d; };
const PORT = +opt("--port", process.env.RX_PORT_BASE ? +process.env.RX_PORT_BASE + 7 : 8961);
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 600))); if (!ok) fails++; return ok; };

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-safety-"));
const OUT = path.join(tmp, "dist");
const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${OUT}`], { encoding: "utf8" });
if (r.status !== 0) { console.error(r.stderr); process.exit(1); }
const srv = await serveDist(OUT, PORT);
const profile = path.join(tmp, "profile");
fs.mkdirSync(profile);
const br = await browser({ exe: EXE, profile, base: srv.base });
try {
  const t = await br.tab();
  await t.go("/");
  await t.js(`createLibrary("safety test", "safety password 1")`);
  check(await t.until(`!!L.store && !!S.lib`), "library created");

  console.log("최근 삭제 (recently deleted)");
  const ids = await t.js(`(async () => { await addAddress("https://example.com/a.png", { annotation: "first" }); await addAddress("https://example.com/b.png"); await refreshLib();
    return S.lib.items.slice().sort((x, y) => (y.annotation === "first") - (x.annotation === "first")).map((x) => x.id); })()`);
  check(Array.isArray(ids) && ids.length === 2, "two items", ids);
  const del = await t.js(`(async () => { const ids = S.lib.items.map((x) => x.id); await editItems(ids, { trash: true }); await deleteItems(ids); await refreshLib();
    return { left: S.lib.items.length, rows: await recentlyDeletedRows() }; })()`);
  check(del.left === 0 && del.rows.length === 2 && del.rows.every((r) => r.days_left === 30 && r.kind === "item" && !r.locked), "deleted for good, both kept 30 days", del);
  await t.go("/");
  check(await t.until(`!!L.store && !!S.lib`), "reopened");
  const after = await t.js(`(async () => (await recentlyDeletedRows()).map((r) => r.id).sort())()`);
  check(JSON.stringify(after) === JSON.stringify([...ids].sort()), "the list is rebuilt from the journal after a reload", after);
  const rest = await t.js(`(async () => { const before = HCore.call("replica.record", { h: L.store.h, id: ${JSON.stringify(ids[0])} });
    const done = await restoreDeleted([${JSON.stringify(ids[0])}]); const it = S.lib.items.find((x) => x.id === ${JSON.stringify(ids[0])});
    const rec = HCore.call("replica.record", { h: L.store.h, id: ${JSON.stringify(ids[0])} });
    return { done, it: it && { deleted: it.deleted, annotation: it.annotation }, dot: rec.vers[0].dot, tombs: before.tombs, rows: (await recentlyDeletedRows()).map((r) => r.id) }; })()`);
  check(rest.done && rest.done[0] === ids[0] && rest.it && !rest.it.deleted && rest.it.annotation === "first", "되살리기: back, out of the trash, content as kept", rest);
  check(rest.tombs && rest.tombs.length && !rest.tombs.some((d) => d.join(":") === rest.dot.join(":")), "a new dot over the tomb (a put after the delete)", rest);
  check(rest.rows.length === 1 && rest.rows[0] === ids[1], "only the other one is listed", rest.rows);
  // The sheet from the "more" menu.
  await t.js(`openMoreSheet()`);
  check(await t.until(`!!document.querySelector("#d-recent-deleted")`), "'최근 삭제' in the more menu");
  await t.js(`document.querySelector("#d-recent-deleted").click()`);
  check(await t.until(`document.querySelectorAll("#recently-deleted .rd-row").length === 1`, 10000), "the sheet lists it");
  await t.js(`document.querySelector("#recently-deleted [data-forget]").click()`);
  check(await t.until(`!!document.querySelector("#confirm-dialog #dlg-ok")`), "지금 지우기 asks first");
  await t.js(`document.querySelector("#confirm-dialog #dlg-ok").click()`);
  check(await t.until(`!!document.querySelector("#rd-empty")`, 10000), "지금 지우기: gone from the list");
  await t.go("/");
  await t.until(`!!L.store && !!S.lib`);
  check((await t.js(`(async () => (await recentlyDeletedRows()).length)()`)) === 0, "and stays gone after a reload (journaled)");

  // 모두 지금 지우기: every row at once, after asking; cancel keeps them.
  await t.js(`(async () => { for (const n of ["c", "d", "e"]) await addAddress("https://example.com/" + n + ".png"); await refreshLib();
    const ids = S.lib.items.map((x) => x.id).filter((id) => id !== ${JSON.stringify(ids[0])}); // (the restored one is used below)
    await editItems(ids, { trash: true }); await deleteItems(ids); await refreshLib(); })()`);
  check((await t.js(`(async () => (await recentlyDeletedRows()).length)()`)) === 3, "three more deleted for good");
  await t.js(`openRecentlyDeleted()`);
  check(await t.until(`document.querySelectorAll("#recently-deleted .rd-row").length === 3 && !document.querySelector("#rd-forget-all").hidden`, 10000), "the sheet lists three, with 모두 지금 지우기");
  await t.js(`document.querySelector("#rd-forget-all").click()`);
  check(await t.until(`!!document.querySelector("#confirm-dialog #dlg-ok")`), "모두 지금 지우기 asks first");
  check(await t.js(`document.querySelector("#confirm-dialog").textContent.includes("3")`), "and names how many");
  await t.js(`document.querySelector("#confirm-dialog #dlg-no").click()`);
  check(await t.until(`!document.querySelector("#confirm-dialog")`, 5000)
    && (await t.js(`(async () => (await recentlyDeletedRows()).length)()`)) === 3, "cancel: all three are still listed");
  await t.js(`document.querySelector("#rd-forget-all").click()`);
  check(await t.until(`!!document.querySelector("#confirm-dialog #dlg-ok")`), "asks again");
  await t.js(`document.querySelector("#confirm-dialog #dlg-ok").click()`);
  check(await t.until(`!!document.querySelector("#rd-empty") && document.querySelector("#rd-forget-all").hidden`, 10000), "all gone from the list, the button hides");
  await t.js(`closeAll()`);
  await t.go("/");
  await t.until(`!!L.store && !!S.lib`);
  check((await t.js(`(async () => (await recentlyDeletedRows()).length)()`)) === 0, "and they stay gone after a reload (one journal unit)");

  console.log("out of space (quota)");
  const origin = srv.base.replace(/\/$/, "");
  const use = await t.js(`navigator.storage.estimate().then((e) => e.usage)`);
  const q = await t.s("Storage.overrideQuotaForOrigin", { origin, quotaSize: use + 20000 });
  check(!q.error, "quota override", q.error);
  const full = await t.js(`(async () => { let ev = 0, evFiles = 0, lastRec = false, lastFiles = false;
    // The records' state and the files' state are told apart: each says so once.
    const off = L.store.on((e) => { if (e.t !== "space") return; if (!!e.full !== lastRec) { ev++; lastRec = !!e.full; } if (!!e.files !== lastFiles) { evFiles++; lastFiles = !!e.files; } });
    let err = "";
    // Grow until the browser refuses a commit (Edge enforces the override on
    // IndexedDB only once its usage figures catch up); if it never does within
    // 40 MB, the refusal is injected at the transaction (as the browser
    // reports it: a QuotaExceededError aborting the transaction) and noted.
    const big = (c) => L.store.write(() => L.store.commit([{ t: "put", id: "bigbig" + c, kind: "n", v: c.repeat(4000000) }], {}));
    let before = L.store.info(), injected = false;
    for (let i = 0; i < 10 && !err; i++) {
      before = L.store.info();
      try { await big(String.fromCharCode(97 + i)); } catch (e) { err = e.code || e.name || e.message; }
    }
    if (!err) {
      injected = true;
      before = L.store.info();
      const orig = L.store.append;
      L.store.append = async () => { const x = new DOMException("The quota has been exceeded.", "QuotaExceededError"); throw x; };
      try { await big("x"); } catch (e) { err = e.code || e.name || e.message; }
      L.store.append = orig;
    }
    const mid = L.store.info();
    let err2 = "";
    if (injected) { const orig = L.store.append; L.store.append = async () => { throw new DOMException("quota", "QuotaExceededError"); }; try { await big("y"); } catch (e) { err2 = e.code || e.name; } L.store.append = orig; }
    else { try { await big("y"); } catch (e) { err2 = e.code || e.name; } }
    let ferr = ""; try { await L.store.blobs.put("qqqq1", "original", new Uint8Array(900000)); } catch (e) { ferr = e.code || e.name; }
    const has = await L.store.blobs.has("qqqq1", "original");
    off();
    return { injected, err, err2, ferr, has, same: mid.counter === before.counter && mid.digest === before.digest, full: L.store.full, rec: !!L.store.recFull, files: !!L.store.fileFull, ev, evFiles, banner: !!document.querySelector("#space-banner") || true }; })()`);
  if (full.injected) console.log("  (note: this browser did not refuse IndexedDB commits under the quota override within 40 MB; the QuotaExceededError was injected at the transaction)");
  check(full.err === "Full" && full.err2 === "Full", "a commit over the quota fails as 'Full'", full);
  check(full.same, "the store is exactly as before (counter, digest)", full);
  check(full.ferr === "Full" && !full.has, "a file over the quota is not kept", full);
  check(full.rec && full.ev === 1, "the store says the records are out of room once ('space' event)", full);
  check(full.files && full.evFiles === 1, "and the files' state apart from it, once", full);
  await t.js(`openDevices()`);
  check(await t.until(`!!document.querySelector("#space-banner:not([hidden])")`, 5000), "the device list shows the banner");
  await t.s("Storage.overrideQuotaForOrigin", { origin });
  const ok = await t.js(`(async () => { await editItems([${JSON.stringify(ids[0])}], { annotation: "fits now" }); await refreshLib();
    const rec = !!L.store.recFull, filesStill = !!L.store.fileFull; // (a commit proves room for the records only)
    await L.store.blobs.put("qqqq1", "original", new Uint8Array(900000)); // a file at least as big as the refused one fits
    await L.store.blobs.remove("qqqq1", "original");
    return { full: L.store.full, rec, filesStill, ann: S.lib.items.find((x) => x.id === ${JSON.stringify(ids[0])}).annotation }; })()`);
  check(!ok.rec && ok.ann === "fits now", "with room again the next commit goes through and the records' state clears", ok);
  check(ok.filesStill && !ok.full, "a commit does not clear the files' state; a file as big as the refused one does", ok);
  await t.go("/");
  await t.until(`!!L.store && !!S.lib`);
  check((await t.js(`S.lib.items.find((x) => x.id === ${JSON.stringify(ids[0])}).annotation`)) === "fits now", "after a reload: what was acknowledged, nothing of the refused writes");
  // The app's own housekeeping runs 5 s after the library opens (1b-session.js) and trims the files to the budgets. The sections
  // below store files of their own under modelled storage figures, where it would delete them at whatever step that moment falls
  // on (between the previews): stop it, and let one that already started finish.
  check(await t.until(`!!hkTimer`), "(background housekeeping scheduled)");
  await t.js(`(async () => { clearTimeout(hkTimer); await L.store.write(() => {}); })()`);

  console.log("out of space: emergency clean-up");
  // Cached files of every kind: 3 previews (10 MB), originals an archive holds (ev1..ev3, 20 MB),
  // one only on this device (loc1), one no archive acknowledged (unk1), a partial download, a
  // quarantined copy. With little room under the quota and a write that did not fit, the leader
  // deletes the oldest previews, then the oldest allowed originals, until 64 MB + that write is free.
  const MB = 1048576;
  const files = await t.js(`(async () => {
    const B = L.store.blobs, sleep = (ms) => new Promise((r) => setTimeout(r, ms));
    const bytes = (n) => { const b = new Uint8Array(n); for (let i = 0; i < n; i += 65536) crypto.getRandomValues(b.subarray(i, Math.min(n, i + 65536))); return b; };
    for (const [id, kind, mb] of [["th1", "thumb", 10], ["th2", "thumb", 10], ["th3", "thumb", 10], ["ev1", "original", 20], ["ev2", "original", 20], ["ev3", "original", 20], ["loc1", "original", 20], ["unk1", "original", 20], ["qq1", "original", 5]]) { await B.put(id, kind, bytes(mb * ${MB})); await sleep(5); }
    await L.store.addLocal(["loc1"]);
    await B.quarantine("qq1", "original");
    await B.appendPart("pp1", "original", 0, bytes(5 * ${MB}), 50 * ${MB});
    return (await B.all()).map((m) => m.k + ":" + m.where).sort();
  })()`);
  check(files.length === 9 && files.includes("pp1/original:part"), "nine cached files and a partial download stored", files);
  // This browser's estimate() ignores the quota override (it reports the real quota), so the test
  // gives the page a modelled one: usage = the stored files, quota = usage + 10 MB. The clean-up is
  // then judged against figures that follow every deletion at once.
  const rec = await t.js(`(async () => {
    const B = L.store.blobs, sleep = (ms) => new Promise((r) => setTimeout(r, ms));
    const used = async () => [...(await B.all()), ...(await B.quarantined())].reduce((n, m) => n + m.size, 0);
    const realEstimate = navigator.storage.estimate.bind(navigator.storage);
    let quota = (await used()) + 10 * ${MB};
    navigator.storage.estimate = async () => ({ usage: await used(), quota });
    const realEngine = SYNC.engine;
    window.__sp = [];
    let acked = (id) => id.startsWith("ev"); // what the archive acknowledged: the "ev*" originals only
    // Stand-in engine: records pause / resume (space), files stop / go on (fileSpace); a real tick would reach for the network.
    window.__fs = [];
    SYNC.engine = { space(ok) { window.__sp.push(ok); }, fileSpace(ok) { window.__fs.push(ok); }, mayEvict(ids) { return ids.filter(acked); }, input() {}, blobs() {}, tick() {} };
    const list = async () => (await B.all()).map((m) => m.k + ":" + m.where).sort();
    const free = async () => { const e = await navigator.storage.estimate(); return e.quota - e.usage; };
    const out = { free0: await free() };
    L.store.setFull("original", 5 * ${MB}); // a 5 MB file did not fit
    for (let t0 = Date.now(); L.store.full && Date.now() - t0 < 20000;) await sleep(100);
    out.sp = window.__sp.slice(); out.fs = window.__fs.slice(); out.full = L.store.full; out.left = await list(); out.q = (await B.quarantined()).map((m) => m.k); out.free1 = await free();
    // Nothing more may go (no acknowledgement, no previews left): it stays full, nothing is deleted.
    acked = () => false; window.__sp.length = 0; window.__fs.length = 0; quota = (await used()) + 1 * ${MB};
    L.store.setFull("original", 0);
    await sleep(1500);
    out.full2 = !!L.store.full; out.left2 = await list(); out.fs2 = window.__fs.slice(); out.sp2 = window.__sp.slice();
    // The replica itself out of room: records pause too (and files, which the engine's host stops with them).
    clearInterval(SYNC.spaceTimer); L.store.setFull(null);
    window.__sp.length = 0; window.__fs.length = 0;
    L.store.setFull("journal"); out.recSp = window.__sp.slice(); clearInterval(SYNC.spaceTimer);
    L.store.setFull(null); out.recSp2 = window.__sp.slice(); clearInterval(SYNC.spaceTimer);
    SYNC.engine = realEngine; navigator.storage.estimate = realEstimate;
    return out;
  })()`);
  check(rec.fs[0] === false && rec.fs[rec.fs.length - 1] === true && !rec.full, "a file did not fit: files paused, the clean-up made room, files resumed", rec);
  check(rec.sp.length > 0 && rec.sp.every((x) => x === true), "and the records never paused (only files did not fit)", rec);
  check(rec.recSp[0] === false && rec.recSp2[rec.recSp2.length - 1] === true, "the replica out of room (journal): records pause, and resume with room", rec);
  check(rec.free0 < 11 * MB && rec.free1 >= 69 * MB, "64 MB plus the failed 5 MB are free under the quota (was 10 MB)", { free0: rec.free0, free1: rec.free1 });
  check(!rec.left.some((k) => k.startsWith("th")), "previews went first", rec.left);
  check(!rec.left.some((k) => k.startsWith("ev1/") || k.startsWith("ev2/")), "then the oldest acknowledged originals (LRU)", rec.left);
  check(rec.left.some((k) => k.startsWith("ev3/")), "and no more than needed: the newest acknowledged original stays", rec.left);
  check(rec.left.some((k) => k.startsWith("loc1/")), "an original only on this device stays (invariant 6)", rec.left);
  check(rec.left.some((k) => k.startsWith("unk1/")), "an original no archive acknowledged stays (invariant 6)", rec.left);
  check(rec.left.includes("pp1/original:part"), "a partial download stays", rec.left);
  check(rec.q.includes("q:qq1/original"), "a quarantined copy stays", rec.q);
  check(rec.full2 && JSON.stringify(rec.left2) === JSON.stringify(rec.left) && rec.fs2.every((x) => x === false) && rec.sp2.every((x) => x === true), "nothing left that may go: still full, nothing more deleted, files stay paused, records go on", rec);

  // An original the person opened that cannot be stored for lack of room: the viewer says so.
  const NOSPACE = await t.js(`t("이 기기에 저장 공간이 모자라 원본을 열 수 없습니다")`);
  const vs = await t.js(`(() => {
    const slide = document.createElement("div"); document.body.appendChild(slide);
    const it = { id: "viewnospace1", size: 5000, name: "big", ext: "mp4" };
    const seen = []; const w = syncFetchOriginal(it, (s) => seen.push(s));
    const r = viewerFetchOriginal(slide, it, () => true);
    syncNote({ note: "blob_no_space", id: it.id, kind: "original" });
    const out = { seen, text: (slide.querySelector(".vstate") || {}).textContent, state: (slide.querySelector(".vstate") || { dataset: {} }).dataset.state, saved: SYNC.oState.get(it.id) };
    w.cancel(); r.cancel(); slide.remove();
    return out;
  })()`);
  check(vs.seen.includes("nospace") && vs.state === "nospace" && vs.text === NOSPACE && NOSPACE.includes("원본") , "the viewer of an original that does not fit says so", vs);

  console.log("storage usage and 캐시된 원본 비우기");
  // A preview (3 MB), originals an archive confirmed (ev1, ev2: 4 MB each), one only here (loc1) and one
  // nobody confirmed (unk1): the page says what it holds, and the button drops only ev1 and ev2.
  const st0 = await t.js(`(async () => {
    const B = L.store.blobs, sleep = (ms) => new Promise((r) => setTimeout(r, ms));
    for (const m of await B.all()) await B.remove(m.id, m.kind);
    for (const m of await B.quarantined()) await B.dropQuarantine(m.id, m.kind);
    await L.store.removeLocal(["loc1"]);
    const bytes = (n) => { const b = new Uint8Array(n); for (let i = 0; i < n; i += 65536) crypto.getRandomValues(b.subarray(i, Math.min(n, i + 65536))); return b; };
    for (const [id, kind, mb] of [["th1", "thumb", 3], ["ev1", "original", 4], ["ev2", "original", 4], ["loc1", "original", 4], ["unk1", "original", 4]]) { await B.put(id, kind, bytes(mb * ${MB})); await sleep(5); }
    await L.store.addLocal(["loc1"]);
    window.__realEstimate = navigator.storage.estimate.bind(navigator.storage);
    navigator.storage.estimate = async () => ({ usage: 100 * ${MB}, quota: 1000 * ${MB} });
    window.__realEngine = SYNC.engine;
    SYNC.engine = { o: { cfg: { room: "stub" } }, space() {}, mayEvict(ids) { return ids.filter((id) => id.startsWith("ev")); }, input() {}, blobs() {}, tick() {} };
    return DS.storageUsage();
  })()`);
  check(st0 && st0.thumb === 3 * MB && st0.original === 16 * MB && st0.onlyHere === 4 * MB && st0.quota === 1000 * MB && st0.used === 100 * MB, "DS.storageUsage: previews, originals, the ones only here, the browser's quota and use", st0);
  await t.js(`openDevices()`);
  check(await t.until(`!!document.querySelector("#dev-storage-line")`, 5000), "the device list shows what this device stores");
  const line = await t.js(`({ line: document.querySelector("#dev-storage-line").textContent, quota: (document.querySelector("#dev-storage-quota") || {}).textContent,
    wantLine: t("이 기기에 저장됨: 미리보기 {0}, 원본 {1} (이 기기에만 있음 {2})", fmtSize(3 * ${MB}), fmtSize(16 * ${MB}), fmtSize(4 * ${MB})),
    wantQuota: t("브라우저 할당량: {1} 중 {0} 사용 ({2}%)", fmtSize(100 * ${MB}), fmtSize(1000 * ${MB}), 10) })`);
  check(line.line === line.wantLine && line.quota === line.wantQuota, "with the sizes and the quota line", line);
  check(await t.js(`!!document.querySelector("#dev-clear-cache")`), "and the 캐시된 원본 비우기 button");
  const plan = await t.js(`DS.cachedOriginals()`);
  check(plan.count === 2 && plan.bytes === 8 * MB, "what may go: the two the archive confirmed (not the local-only or unconfirmed one)", plan);
  // Cancel: nothing is deleted.
  await t.js(`document.querySelector("#dev-clear-cache").click()`);
  check(await t.until(`!!document.querySelector("#confirm-dialog #dlg-ok")`, 5000), "the button asks first");
  const ask = await t.js(`document.querySelector("#confirm-dialog").textContent`);
  const wantAsk = await t.js(`t("보관 기기가 확인한 원본 {0}개({1})를 이 기기에서 지웁니다. 다시 열면 보관 기기에서 받아 옵니다. 이 기기에만 있는 원본과 아직 확인되지 않은 원본은 지우지 않습니다.", 2, fmtSize(8 * ${MB}))`);
  check(ask.includes(wantAsk), "saying how much goes and that opening one again fetches it from the archive device", ask);
  await t.js(`document.querySelector("#dlg-no").click()`);
  check(await t.until(`!document.querySelector("#confirm-dialog")`, 5000), "cancelled");
  const kept = await t.js(`(async () => (await L.store.blobs.all()).map((m) => m.k).sort())()`);
  check(kept.length === 5, "cancel: all five files are still here", kept);
  // The store is full and the browser reports room again: clearing lifts it.
  await t.js(`L.store.setFull("original", 0)`);
  await t.js(`document.querySelector("#dev-clear-cache").click()`);
  check(await t.until(`!!document.querySelector("#confirm-dialog #dlg-ok")`, 5000), "asks again");
  await t.js(`document.querySelector("#confirm-dialog #dlg-ok").click()`);
  check(await t.until(`!L.store.full`, 10000), "was full: clearing lifts it (checkSpace)");
  const after2 = await t.js(`(async () => ({ left: (await L.store.blobs.all()).map((m) => m.k).sort(), usage: await DS.storageUsage(), local: [...(await L.store.localOnly())] }))()`);
  check(JSON.stringify(after2.left) === JSON.stringify(["loc1/original", "th1/thumb", "unk1/original"]), "only the confirmed originals went: the preview, the only-here and the unconfirmed original stay", after2);
  check(after2.usage.original === 8 * MB && after2.usage.onlyHere === 4 * MB && after2.local.includes("loc1"), "usage follows; loc1 is still marked only here", after2);
  check(await t.until(`document.querySelector("#dev-storage-line").textContent === t("이 기기에 저장됨: 미리보기 {0}, 원본 {1} (이 기기에만 있음 {2})", fmtSize(3 * ${MB}), fmtSize(8 * ${MB}), fmtSize(4 * ${MB}))`, 5000), "the page shows the new sizes");
  check(await t.until(`!!document.querySelector(".toast")`, 3000) && (await t.js(`document.querySelector(".toast").textContent`)).includes(await t.js(`t("원본 {0}개({1})를 비웠습니다", 2, fmtSize(8 * ${MB}))`)), "and says how much it cleared");
  const none = await t.js(`DS.cachedOriginals()`);
  check(none.count === 0, "nothing more may go now", none);
  // Another tab (not the leader) asks the leader tab.
  const t2 = await br.tab();
  await t2.go("/");
  check(await t2.until(`!!L.store && !!S.lib`, 20000), "a second tab opened the library");
  check(await t2.js(`!L.store.leader`), "it is not the leader");
  await t.js(`(async () => { const B = L.store.blobs; const b = new Uint8Array(${MB}); await B.put("ev9", "original", b); })()`);
  const plan2 = await t2.js(`DS.cachedOriginals()`);
  check(plan2.count === 1 && plan2.bytes === MB, "the other tab learns from the leader what may go", plan2);
  const clr2 = await t2.js(`DS.clearCachedOriginals()`);
  check(clr2.count === 1 && !(await t.js(`L.store.blobs.has("ev9", "original")`)), "and clears it through the leader", clr2);
  await t2.close();
  await t.js(`closeAll()`);

  console.log("budgets follow the quota");
  // 10 previews (1 MB each) and 4 acknowledged originals (2 MB each) with a 40 MB quota and 2 MB used by
  // everything else: 38 MB of room, so previews may hold 15 % (5.7 MB), originals 25 % (9.5 MB).
  const bud = await t.js(`(async () => {
    const B = L.store.blobs, sleep = (ms) => new Promise((r) => setTimeout(r, ms));
    for (const m of await B.all()) await B.remove(m.id, m.kind);
    await L.store.removeLocal(["loc1"]);
    const bytes = (n) => { const b = new Uint8Array(n); for (let i = 0; i < n; i += 65536) crypto.getRandomValues(b.subarray(i, Math.min(n, i + 65536))); return b; };
    for (let i = 1; i <= 10; i++) { await B.put("bt" + i, "thumb", bytes(${MB})); await sleep(5); }
    for (let i = 1; i <= 4; i++) { await B.put("ev" + i, "original", bytes(2 * ${MB})); await sleep(5); }
    const cached = async () => { const u = await B.usage(); return u.thumb + u.original; };
    const o = {};
    navigator.storage.estimate = async () => ({ usage: (await cached()) + 2 * ${MB}, quota: 40 * ${MB} });
    const small = await L.store.budgets();
    o.small = { thumb: small.thumbBudget, original: small.originalBudget };
    await L.store.write(() => L.store.housekeeping(undefined, blobMayDrop));
    const u = await B.usage();
    o.afterThumb = u.thumb; o.afterOriginal = u.original;
    navigator.storage.estimate = async () => ({ usage: 5 * 1024 * ${MB}, quota: 100 * 1024 * ${MB} });
    const big = await L.store.budgets();
    o.big = { thumb: big.thumbBudget, original: big.originalBudget };
    navigator.storage.estimate = undefined;
    const none = await L.store.budgets();
    o.none = { thumb: none.thumbBudget, original: none.originalBudget };
    await L.store.setMeta("settings", { ...(await L.store.settings()), thumbBudget: 1 * ${MB} });
    navigator.storage.estimate = async () => ({ usage: 0, quota: 1000 * ${MB} });
    o.setting = (await L.store.budgets()).thumbBudget;
    await L.store.setMeta("settings", { ...(await L.store.settings()), thumbBudget: 500 * 1024 * 1024 });
    navigator.storage.estimate = window.__realEstimate; SYNC.engine = window.__realEngine;
    return o;
  })()`);
  check(bud.small.thumb === Math.floor(38 * MB * 0.15) && bud.small.original === Math.floor(38 * MB * 0.25), "a small quota cuts the budgets: previews 15 %, originals 25 % of the room", bud);
  check(bud.afterThumb <= bud.small.thumb && bud.afterThumb >= 4 * MB, "housekeeping evicts previews down to that budget (10 MB → about 5 MB)", bud);
  check(bud.afterOriginal === 8 * MB, "originals under their budget stay", bud);
  check(bud.big.thumb === 500 * MB && bud.big.original === 1024 * MB, "a big quota changes nothing (never raised)", bud);
  check(bud.none.thumb === 500 * MB && bud.none.original === 1024 * MB, "without estimate() the settings are used as they are", bud);
  check(bud.setting === 1 * MB, "a lower stored setting is kept", bud);

  console.log("room checked before an original is asked for");
  {
    // Files of its own: an original an archive holds (ev3, 20 MB), one only here (loc1), one nobody confirmed (unk1), a partial download (pp1).
    await t.js(`(async () => {
      const B = L.store.blobs, bytes = ${`(n) => { const b = new Uint8Array(n); for (let i = 0; i < n; i += 65536) crypto.getRandomValues(b.subarray(i, Math.min(n, i + 65536))); return b; }`};
      for (const m of await B.all()) await B.remove(m.id, m.kind);
      for (const m of await B.quarantined()) await B.dropQuarantine(m.id, m.kind);
      for (const [id, mb] of [["ev3", 20], ["loc1", 20], ["unk1", 5]]) { await B.put(id, "original", bytes(mb * ${MB})); await new Promise((r) => setTimeout(r, 5)); }
      await L.store.addLocal(["loc1"]);
      await B.appendPart("pp1", "original", 0, bytes(5 * ${MB}), 50 * ${MB});
    })()`);
    // The browser's figures are modelled (estimate() ignores the quota override): usage = the stored files, quota = usage + a margin.
    // The engine is a stand-in that records the requests; `acked` is what an archive acknowledged (the "ev*" originals).
    await t.js(`(async () => {
      const B = L.store.blobs;
      const used = async () => [...(await B.all()), ...(await B.quarantined())].reduce((n, m) => n + m.size, 0);
      window.__real = { estimate: navigator.storage.estimate.bind(navigator.storage), engine: SYNC.engine };
      window.__room = { margin: 10 * ${MB}, fail: false, ack: true };
      navigator.storage.estimate = async () => { if (window.__room.fail) throw new Error("no estimate"); return { usage: await used(), quota: (await used()) + window.__room.margin }; };
      window.__calls = [];
      SYNC.engine = { space() {}, fileSpace() {}, mayEvict(ids) { return window.__room.ack === false ? [] : ids.filter((id) => id.startsWith("ev")); }, input(m) { window.__calls.push(m); }, blobs() {}, tick() {}, close() {} };
    })()`);
    const bytesJs = `(n) => { const b = new Uint8Array(n); for (let i = 0; i < n; i += 65536) crypto.getRandomValues(b.subarray(i, Math.min(n, i + 65536))); return b; }`;
    const keys = () => t.js(`(async () => (await L.store.blobs.all()).map((m) => m.k + ":" + m.where).sort())()`);
    // A viewer of an 8 MB original: the engine would need about 2 × 8 MB + 64 MB = 80 MB; 10 MB are free,
    // and only an acknowledged 20 MB original (ev3) could go: not enough.
    const SIZE = 8 * MB;
    const open1 = await t.js(`(async () => {
      const slide = document.createElement("div"); document.body.appendChild(slide); window.__slide = slide;
      const it = { id: "roomroom1", size: ${SIZE}, name: "big", ext: "mp4" };
      window.__it = it; window.__seen = [];
      window.__w = syncFetchOriginal(it, (s, info) => window.__seen.push([s, info && info.need]));
      window.__v = viewerFetchOriginal(slide, it, () => true);
      for (let i = 0; i < 100 && !window.__seen.some((x) => x[0] === "nospace"); i++) await new Promise((r) => setTimeout(r, 50));
      const need = window.__seen.filter((x) => x[0] === "nospace").map((x) => x[1]).pop();
      return { seen: window.__seen, calls: window.__calls.slice(), text: (slide.querySelector(".vstate") || {}).textContent, need, kept: (await L.store.blobs.all()).map((m) => m.k), pending: SYNC.noRoom.has(it.id), timer: !!SYNC.roomTimer, sealed: HCrypto.sealedLength(${SIZE}) };
    })()`);
    const wantShort = 2 * open1.sealed + 64 * MB - 10 * MB;
    check(open1.calls.length === 0, "an original that cannot fit is not asked for", open1.calls);
    check(!open1.kept.some((k) => k.startsWith("roomroom1/")), "and no piece of it is stored", open1.kept);
    check(open1.seen.some((x) => x[0] === "nospace") && Math.abs(open1.need - wantShort) < 2 * MB, "the viewer is told 'no room' and how much more is needed", { need: open1.need, wantShort });
    const NOSPACE_T = await t.js(`t("이 기기에 저장 공간이 모자라 원본을 열 수 없습니다")`);
    check(open1.text.startsWith(NOSPACE_T) && open1.text.length > NOSPACE_T.length && /\d/.test(open1.text.slice(NOSPACE_T.length)), "its text: the same sentence plus the amount", open1.text);
    check(open1.pending && open1.timer, "it is asked again later (the 30 s timer)", open1);
    const k1 = await keys();
    check(k1.some((k) => k.startsWith("ev3/")) && k1.some((k) => k.startsWith("loc1/")), "nothing was deleted for nothing (all or nothing)", k1);

    // More that may go: previews of 3 × 25 MB. Now 75 MB can be freed, and the previews go first: the acknowledged original stays.
    await t.js(`(async () => { const B = L.store.blobs, bytes = ${bytesJs}; for (const id of ["thr1", "thr2", "thr3"]) { await B.put(id, "thumb", bytes(25 * ${MB})); await new Promise((r) => setTimeout(r, 5)); } })()`);
    const open2 = await t.js(`(async () => {
      syncWantOriginalEngine(window.__it.id, window.__it.size);
      for (let i = 0; i < 100 && !window.__calls.length; i++) await new Promise((r) => setTimeout(r, 50));
      return { calls: window.__calls.slice(), left: (await L.store.blobs.all()).map((m) => m.k).sort(), pending: SYNC.noRoom.has(window.__it.id) };
    })()`);
    check(open2.calls.length === 1 && open2.calls[0].in === "want_original" && open2.calls[0].id === "roomroom1", "with room made by clean-up the original is asked for", open2);
    check(!open2.left.some((k) => k.startsWith("thr")) && open2.left.some((k) => k.startsWith("ev3/")), "the previews went (LRU, first), no acknowledged original more than needed", open2.left);
    check(open2.left.some((k) => k.startsWith("loc1/")) && open2.left.some((k) => k.startsWith("unk1/")) && open2.left.includes("pp1/original"), "an original only here, an unacknowledged one and a partial download stay (invariant 6)", open2.left);
    check(!open2.pending, "no longer waiting for room", open2);
    await t.js(`(() => { window.__w.cancel(); window.__v.cancel(); window.__slide.remove(); window.__calls.length = 0; clearInterval(SYNC.roomTimer); SYNC.roomTimer = 0; })()`);

    // A small original with room: asked for at once, nothing deleted, no 'no room'.
    const small = await t.js(`(async () => {
      window.__room.margin = 300 * ${MB};
      const before = (await L.store.blobs.all()).map((m) => m.k).sort();
      const seen = []; const w = syncFetchOriginal({ id: "roomsmall1", size: 40000, name: "s", ext: "jpg" }, (s) => seen.push(s));
      for (let i = 0; i < 100 && !window.__calls.length; i++) await new Promise((r) => setTimeout(r, 50));
      const out = { calls: window.__calls.slice(), seen, same: JSON.stringify(before) === JSON.stringify((await L.store.blobs.all()).map((m) => m.k).sort()) };
      w.cancel(); window.__calls.length = 0;
      return out;
    })()`);
    check(small.calls.length === 1 && small.calls[0].id === "roomsmall1" && !small.seen.includes("nospace") && small.same, "a small original with room is asked for without a word", small);

    // No estimate(): as before, asked for (even a huge one).
    const noEst = await t.js(`(async () => {
      window.__room.fail = true;
      const w = syncFetchOriginal({ id: "roomhuge1", size: 3000 * ${MB}, name: "h", ext: "mp4" }, () => {});
      for (let i = 0; i < 100 && !window.__calls.length; i++) await new Promise((r) => setTimeout(r, 50));
      const out = window.__calls.slice(); w.cancel(); window.__calls.length = 0; window.__room.fail = false;
      return out;
    })()`);
    check(noEst.length === 1 && noEst[0].id === "roomhuge1", "estimate() fails: asked for as before", noEst);

    // A part already received counts: 2 × total - got + 64 MB.
    const part = await t.js(`(async () => {
      const B = L.store.blobs;
      window.__room.margin = 0; // (the figures follow what is stored: put the part first, then size the margin)
      await B.appendPart("roompart1", "original", 0, new Uint8Array(30 * ${MB}), 40 * ${MB});
      window.__room.ack = false; // nothing may go: only the figures are judged
      // Remaining need: 2 × 40 MB - 30 MB + 64 MB = 114 MB. 120 MB free: it goes; 100 MB free: not.
      window.__room.margin = 120 * ${MB};
      const r1 = await syncRoomFor("roompart1", 40 * ${MB} - 100000);
      window.__room.margin = 100 * ${MB};
      const r2 = await syncRoomFor("roompart1", 40 * ${MB} - 100000);
      await B.abortPart("roompart1", "original");
      window.__room.ack = true;
      return { r1, r2 };
    })()`);
    check(part.r1 === null && part.r2 && part.r2.short > 10 * MB && part.r2.short < 20 * MB, "pieces already received count towards what is needed", part);

    // The files' state clears at the need of the whole original, not of the refused piece (B3 loop).
    const fl = await t.js(`(async () => {
      const B = L.store.blobs, st = L.store;
      window.__room.margin = 70 * ${MB};
      const realIn = B.appendPartIn;
      B.appendPartIn = async () => { throw new DOMException("quota", "QuotaExceededError"); };
      let err = ""; try { await B.appendPart("roomfull1", "original", 0, new Uint8Array(1000), 100 * ${MB}); } catch (e) { err = e.code || e.name; }
      B.appendPartIn = realIn;
      const need = st.fileFull && st.fileFull.need;
      const out = { err, need, files: !!st.fileFull };
      await st.checkSpace(); out.after70 = !!st.fileFull;               // 70 MB free: the piece would fit, the original not
      window.__room.margin = 300 * ${MB};
      await st.checkSpace(); out.after300 = !!st.fileFull;               // 264 MB needed: now it is clear
      // finishing: the copy needs the whole length again
      B.finishPartIn = async () => { throw new DOMException("quota", "QuotaExceededError"); };
      try { await B.finishPart("roomfull2", "original", 50 * ${MB}); } catch (e) { /* refused */ }
      delete B.finishPartIn;
      out.finishNeed = st.fileFull && st.fileFull.need;
      st.setFull(null);
      return out;
    })()`);
    check(fl.err === "Full" && fl.need === 200 * MB, "a refused piece of a 100 MB download says the original needs 2 × 100 MB, not its own bytes", fl);
    check(fl.after70 === true && fl.after300 === false, "the files' state holds at 70 MB of room and clears with enough for the whole original", fl);
    check(fl.finishNeed === 50 * MB, "a refused copy at the end needs the copy's length again", fl);

    await t.js(`(() => { navigator.storage.estimate = window.__real.estimate; SYNC.engine = window.__real.engine; })()`);
    const left = await t.js(`(async () => { const B = L.store.blobs; for (const m of await B.all()) await B.remove(m.id, m.kind); return (await B.all()).length; })()`);
    check(left === 0, "(test files removed)", left);
  }

  console.log("no archive at all");
  const NA = JSON.stringify("이 스크랩북에는 보관 기기가 없습니다.");
  await t.js(`openDevices()`);
  check(await t.until(`!!document.querySelector("#no-archive")`, 5000), "the device list: a library without an archive device says so");
  check(await t.js(`(() => { const n = document.querySelector("#no-archive"); return n.textContent.includes(t(${NA})) && n.textContent.includes(t("컴퓨터에 Gleanash를 설치하고 이 스크랩북에 연결하면 모든 원본이 그 컴퓨터로 복사됩니다.")) && !document.querySelector("#one-archive"); })()`), "with the three sentences of the design, and not the one-archive notice");
  check(await t.js(`!!L.view.devices[L.store.device] && L.view.devices[L.store.device].role === "cache" && syncMyRole() === "cache"`), "this web device's role is cache");
  await t.js(`closeAll()`);
  check(await t.until(`!document.querySelector("#devices")`, 5000), "device list closed");
  // The dialog waits until this device knows another device (right after joining, the archive's record may not be here yet).
  await t.js(`SAFE.archiveShown = false; safetyArchiveNotice()`);
  await new Promise((r) => setTimeout(r, 500));
  check(await t.js(`!document.querySelector("#confirm-dialog")`), "alone in the library: no dialog");
  await t.js(`(async () => { await writeOps(() => HCore.call("merge.edit_meta", { h: libH(), clock: L.clock, now: Date.now(), id: "tab2tab2", kind: "d", device: { name: "Other tab", kind: "web", role: "cache", created: 2 } })); await refreshLib(); SAFE.archiveShown = false; safetyArchiveNotice(); })()`);
  check(await t.until(`!!document.querySelector("#confirm-dialog")`, 5000), "another device known, no archive: the dialog");
  check(await t.js(`(() => { const d = document.querySelector("#confirm-dialog"); return d.textContent.includes(t(${NA})) && d.textContent.includes(t("30일 동안 다시 묻지 않기")); })()`), "it has the title, the body and the 30 days button");
  await t.js(`document.querySelector("#dlg-no").click()`);
  check(await t.until(`!document.querySelector("#confirm-dialog")`, 5000), "dismissed");
  await t.js(`(async () => { SAFE.archiveShown = false; await safetyArchiveNotice(); })()`);
  await new Promise((r) => setTimeout(r, 500));
  check(await t.js(`!document.querySelector("#confirm-dialog")`), "dismissed for 30 days: not asked again");

  console.log("one archive only, moving to a new phone");
  await t.js(`(async () => { const dev = L.store.device; await writeOps(() => HCore.call("merge.edit_meta", { h: libH(), clock: L.clock, now: Date.now(), id: "pcpcpc1", kind: "d", device: { name: "My PC", kind: "desktop", role: "archive", created: 1 } })); await refreshLib(); openDevices(); })()`);
  check(await t.until(`!!document.querySelector("#one-archive")`, 5000), "the device list: originals only on 'My PC'");
  check(await t.js(`!document.querySelector("#no-archive")`), "with an archive device: no 'no archive' notice");
  check(await t.js(`document.querySelector("#one-archive").textContent.includes("My PC") && !!document.querySelector("#oa-backup")`), "names it and offers a backup / another archive");
  check(await t.js(`!document.querySelector("#oa-archive")`), "the one-archive notice has no 'make this device an archive' button");

  console.log("no role UI");
  const NO_ROLE_UI = `!document.querySelector(".role-pick, .role-opt, [data-role], #dev-role, #oa-archive")`;
  check(await t.until(`!!document.querySelector("#dev-tab-list .dev-row")`, 5000), "the device list is drawn");
  check(await t.js(NO_ROLE_UI), "the device list has no role cards, no role buttons");
  check(await t.js(`typeof askRole === "undefined" && typeof roleChoiceHtml === "undefined" && typeof canBeArchive === "undefined" && !DS.setRole && !DS.me().canArchive`), "no role-changing code is left (askRole, roleChoiceHtml, canBeArchive, DS.setRole)");
  const rows = await t.js(`Array.from(document.querySelectorAll("#dev-tab-list .dev-row"), (r) => r.textContent)`);
  const ALL = await t.js(`t("원본 전체 보관")`), ON = await t.js(`t("필요할 때 받기")`);
  const pc = rows.find((x) => x.includes("My PC")) || "", others = rows.filter((x) => !x.includes("My PC"));
  check(pc.includes(ALL) && !pc.includes(ON), "an archive device's line says it keeps every original", rows);
  check(others.length > 0 && others.every((x) => x.includes(ON) && !x.includes(ALL)), "this web device's line says 'on demand'", rows);
  const notes = await t.js(`({ list: document.querySelector("#dev-list-note").textContent, me: document.querySelector("#dev-this-note").textContent,
    wantList: t("사진 원본은 '원본 전체 보관' 기기에 모두 있습니다. 다른 기기는 미리보기를 보여 주고, 원본은 열 때 받아 옵니다."),
    wantMe: t("이 기기에는 미리보기와 열어 본 원본만 있습니다. 원본은 보관 기기에서 받아 옵니다.") })`);
  check(notes.list === notes.wantList && notes.me === notes.wantMe, "the list note and this device's note are the designed sentences", notes);
  // Originals still only on this device: said under 'this device'; none, nothing.
  check(await t.js(`!document.querySelector("#dev-only-here")`), "no original only on this device: no such line");
  await t.js(`(() => { window.__lo = DS.localOnly; DS.localOnly = () => ({ pictures: 3, edits: 0, addresses: 0, writes: 0, total: 3 }); openDevices(); return true; })()`);
  check(await t.until(`!!document.querySelector("#dev-only-here")`, 5000), "originals only on this device: the device list says they stay until an archive has them");
  check(await t.js(`document.querySelector("#dev-only-here").textContent.trim() === t("카드에 {1} 표시가 있는 사진 {0}개는 보관 기기가 받아 확인할 때까지 이 기기에만 있습니다.", 3, "") && !!document.querySelector("#dev-only-here .oh-ic svg")`), "with the count, and the sign of the cards in the sentence");
  // Large originals the relay tunnel cannot take: one line while any is held back, with the link to the direct-connection help.
  check(await t.js(`!document.querySelector("#dev-local-blocked")`), "nothing held back by the tunnel: no such line");
  await t.js(`(() => { DS.localOnly = () => ({ pictures: 3, edits: 0, addresses: 0, writes: 0, total: 3, blocked: { n: 2, bytes: 30 * 1048576 } }); openDevices(); return true; })()`);
  check(await t.until(`!!document.querySelector("#dev-local-blocked")`, 5000), "held back by the tunnel: the device list says it moves only on the same Wi-Fi");
  check(await t.js(`document.querySelector("#dev-local-blocked").textContent.startsWith(t("큰 동영상 {0}개({1})는 보관 기기와 같은 Wi-Fi에 있을 때만 넘어갑니다", 2, fmtSize(30 * 1048576)))`), "with the count and the size", await t.js(`document.querySelector("#dev-local-blocked").textContent`));
  await t.js(`document.querySelector("#dev-blocked-help").click()`);
  check(await t.until(`!!document.querySelector("#lan-help")`, 5000), "the line leads to the direct-connection help");
  await t.js(`closeAll()`);
  await t.js(`DS.localOnly = window.__lo; closeAll()`);
  await t.js(`openSyncSheet()`);
  check(await t.until(`!!document.querySelector("#sync-sheet #sync-this-note")`, 5000), "the sync sheet: this device's one line");
  check(await t.js(NO_ROLE_UI), "the sync sheet has no role cards, no role buttons");
  check(await t.js(`document.querySelector("#sync-this-note").textContent === t("이 기기에는 미리보기와 열어 본 원본만 있습니다. 원본은 보관 기기에서 받아 옵니다.")`), "its text is the cache sentence");
  await t.js(`closeAll()`);
  await t.js(`openAddDevice()`);
  check(await t.until(`!!document.querySelector("#add-device .gate-body")`, 5000), "the add-device sheet opens");
  check(await t.js(`document.querySelector("#add-device .gate-body").textContent === t("새 기기에서 Gleanash 또는 Gleanash Go를 열고 '스크랩북에 연결하기'(Gleanash에서는 '다른 기기에서 연결하기')를 고른 뒤 이 코드를 넣거나 QR 코드를 찍으세요. 그 기기에서 스크랩북 비밀번호를 넣습니다.")`), "its text names both apps and no role");
  await t.js(`closeAll()`);

  await t.js(`openMovePhone()`);
  check(await t.until(`!!document.querySelector("#move-phone #mv-count[data-n]")`), "새 폰으로 옮기기: the steps");
  const mv = await t.js(`({ n: +document.querySelector("#mv-count").dataset.n, add: document.querySelector("#mv-add").disabled })`);
  check(mv.n !== 0 && mv.add, "not known to be elsewhere (no archive met yet): adding the new phone waits", mv);
  await t.js(`closeAll()`);
  console.log("a warning before adding more than fits");
  {
    const MB = 1048576;
    // Storage.overrideQuotaForOrigin only makes the browser refuse writes: estimate() keeps reporting the
    // real quota (about 10 GB here), so the 70 MB of room this part needs is what estimate() is made to say.
    // (The override itself is exercised above, with the refusal of real commits.)
    await t.js(`(() => { window.__est = navigator.storage.estimate; navigator.storage.estimate = async () => ({ quota: 80 * ${MB}, usage: 10 * ${MB} }); })()`);
    // 70 MB of room: the warning starts above 70 - 64 = 6 MB of files.
    check(await t.js(`navigator.storage.estimate().then((e) => e.quota - e.usage)`) === 70 * MB, "estimate() says 70 MB of room");
    const mk = (n, tag) => `new File([(() => { const a = new Uint8Array(${n}); for (let i = 0; i < a.length; i += 997) a[i] = ${tag}; a[0] = ${tag}; return a; })()], "f${tag}.bin", { type: "application/octet-stream" })`;
    const count = () => t.js(`(async () => { await refreshLib(); return S.lib.items.length; })()`);
    const settle = async () => { await new Promise((r) => setTimeout(r, 800)); await t.js(`closeAll()`); await new Promise((r) => setTimeout(r, 400)); };
    const n0 = await count();

    // Under the limit: no question, it is added.
    await t.js(`void (window.__s = uploadFiles([${mk(2000, 11)}], { folders: [], tags: [] }))`);
    check(await t.until(`!!document.querySelector("#u-title, .shared-thumbs")`, 10000) && await t.js(`!document.querySelector("#confirm-dialog")`), "a small file: no warning");
    await t.js(`window.__s`); await settle();
    const n1 = await count();
    check(n1 === n0 + 1, "a small file is added", { n0, n1 });

    // Over the limit: the question names the room left and the total; cancel adds nothing.
    await t.js(`void (window.__s = uploadFiles([${mk(10 * MB, 21)}], { folders: [], tags: [] }))`);
    check(await t.until(`!!document.querySelector("#confirm-dialog")`, 10000), "10 MB with ~70 MB of room: the warning opens");
    const txt = await t.js(`document.querySelector("#confirm-dialog").textContent`);
    check(txt.includes("10.0 MB") && /\d+(\.\d+)? MB/.test(txt) && txt.includes(await t.js(`t("계속")`)) && txt.includes(await t.js(`t("취소")`)), "it names the remaining room and the size, with 계속 / 취소", txt);
    check(await t.js(`!document.querySelector("#u-title")`), "nothing is being added while it asks");
    await t.js(`document.querySelector("#dlg-no").click()`);
    await t.js(`window.__s`);
    await settle();
    check(await t.js(`!document.querySelector("#u-title") && !document.querySelector(".shared-thumbs")`), "cancel: no progress, no saved sheet");
    const n2 = await count();
    check(n2 === n1, "cancel: nothing was added", { n1, n2 });

    // 계속: it is added (it fits).
    await t.js(`void (window.__s = uploadFiles([${mk(10 * MB, 21)}], { folders: [], tags: [] }))`);
    check(await t.until(`!!document.querySelector("#confirm-dialog")`, 10000), "asked again");
    await t.js(`document.querySelector("#dlg-ok").click()`);
    await t.js(`window.__s`);
    await settle();
    const n3 = await count();
    check(n3 === n2 + 1, "계속: the file is added", { n2, n3 });

    // Several files whose sum is over the limit also ask.
    await t.js(`void (window.__s = uploadFiles([${mk(4 * MB, 31)}, ${mk(4 * MB, 32)}], { folders: [], tags: [] }))`);
    check(await t.until(`!!document.querySelector("#confirm-dialog")`, 10000), "two files that together are over the limit: asks");
    await t.js(`document.querySelector("#dlg-no").click()`);
    await t.js(`window.__s`); await settle();
    check((await count()) === n3, "cancelled: nothing added");

    // No estimate(): add as before.
    await t.js(`navigator.storage.estimate = () => Promise.reject(new Error("no estimate"))`);
    await t.js(`void (window.__s = uploadFiles([${mk(10 * MB, 41)}], { folders: [], tags: [] }))`);
    check(await t.until(`!!document.querySelector("#u-title, .shared-thumbs")`, 10000) && await t.js(`!document.querySelector("#confirm-dialog")`), "estimate() fails: added without asking");
    await t.js(`window.__s`); await settle();
    check((await count()) === n3 + 1, "and it is added");
    await t.js(`navigator.storage.estimate = window.__est`);

    // The desktop never asks.
    const desk = await t.js(`(async () => { DS.caps.desktop = true; try { return await confirmSpaceForAdd([${mk(10 * MB, 51)}]); } finally { DS.caps.desktop = false; } })()`);
    check(desk === true && await t.js(`!document.querySelector("#confirm-dialog")`), "the desktop: no check");
  }

  check(t.errors.length === 0, "no script errors", t.errors);
} finally {
  await br.close();
  srv.close && srv.close();
  await rmrf(tmp);
}
console.log(fails ? `${fails} FAILED` : "all ok");
process.exit(fails ? 1 : 0);
