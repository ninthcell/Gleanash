// The browser store (web/js/1a-store.js) under crashes, in real headless
// Edge/Chrome: a page commits as fast as it can (each commit = one item, one
// dot, one strict IndexedDB transaction; compaction every 300 units) and
// reports every acknowledged commit to the test at once (a DevTools
// binding); then the renderer is crashed (Page.crash) or the whole browser
// process is killed (taskkill /F), at random moments, and the library is
// reopened. Every time:
//   - it opens (snapshot + journal replay, digest checked),
//   - every acknowledged commit is there with the same dot,
//   - the commits present are exactly the first m, m = acknowledged or one
//     more (in flight when killed): state is exactly before or after,
//   - dots stay contiguous and the next commit continues the counter: no dot
//     is issued twice (checked against every dot ever acknowledged).
// Then store checks in the page: a failed journal write leaves the state as
// before; a resumable incoming file survives a reload; a download whose
// browser is killed mid-way resumes at a consistent offset (every piece and
// its offset in one transaction; parts that do not add up start over); a
// finished download that fails its check is not kept; deferred deletion
// after 30 days; LRU budgets that never evict local-only originals; the
// IndexedDB fallback for files. Every commit carries its own-edit log entries
//: after each crash an entry is there iff its commit is. A follow of a
// rekey (§13.4: fresh replica in one transaction, then base and replay) is
// killed at random points (renderer crashed, browser killed, the leader tab
// closed while another tab takes over): it resumes or restarts, and every
// item, the own-edit log and the files survive. The library's IndexedDB held by another process
// when the app starts: "cannot open" (then "try again" opens it), never the first screen. Last, a browser without Web Locks (deleted
// before the page runs): a second tab is refused ("already open in another
// tab") and writes nothing; once the first tab is gone it opens.
//   node web/tests/store_crash.mjs [browser.exe] [--rounds 16] [--seed n]
import { spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";
import { data, state, storeChecks, rekeyMe, fstate } from "./store_checks.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const opt = (k, d) => { const i = argv.indexOf(k); return i >= 0 ? argv[i + 1] : d; };
const ROUNDS = +opt("--rounds", 16);
let seed = +opt("--seed", Date.now() % 100000);
const rand = () => { seed = (seed * 1103515245 + 12345) % 2147483648; return seed / 2147483648; };
console.log(`  seed ${seed}, ${ROUNDS} rounds`);
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 600))); if (!ok) fails++; return ok; };

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-crash-"));
const OUT = path.join(tmp, "dist");
const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${OUT}`], { encoding: "utf8" });
if (r.status !== 0) { console.error(r.stderr); process.exit(1); }
const srv = await serveDist(OUT);
const profile = path.join(tmp, "profile");
fs.mkdirSync(profile);
let br = null;
const acked = new Map(); // k -> "dev:n"
let partAcked = 0; // bytes of the killed download the page saw committed
const dotsSeen = new Map(); // "dev:n" -> k
const killMs = []; // how long each killed browser took to exit (cdp.mjs kill())

async function openTab() {
  // (after a kill the profile may stay locked for a moment: try again)
  for (let i = 0; !br; i++) { try { br = await browser({ exe: EXE, profile, base: srv.base }); } catch (e) { if (i >= 4) throw e; console.log(`  (browser start ${i + 1} failed: ${e.message}; again)`); await wait(3000); } }
  const t = await br.tab();
  await t.bind("pack", (p) => { partAcked = Math.max(partAcked, +p); });
  await t.bind("ack", (p) => {
    const { k, dot } = JSON.parse(p);
    const key = dot.join(":");
    if (dotsSeen.has(key) && dotsSeen.get(key) !== k) check(false, `dot ${key} acknowledged for two commits (${dotsSeen.get(key)} and ${k})`);
    dotsSeen.set(key, k);
    acked.set(k, key);
  });
  await t.go("/");
  return t;
}

try {
  let t = await openTab();
  await t.js(`createLibrary("crash test", "crash password 1")`);
  check(await t.until(`!!L.store && !!S.lib`), "library created");
  const base = (await state(t)).info.counter; // library + device records
  let next = 0;
  for (let round = 1; round <= ROUNDS; round++) {
    const mode = round % 2 ? "renderer" : "browser";
    const before = acked.size;
    // commit as fast as possible until killed
    await t.js(`void (window.__run = (async (start) => { for (let k = start; ; k++) {
      const r = await writeOps(() => HCore.call("merge.new_item", { h: libH(), clock: L.clock, now: Date.now(), id: "c" + k, name: "c" + k, file: { added: 1 } }));
      ack(JSON.stringify({ k, dot: r.dots[0] })); } })(${next}))`);
    const ms = 80 + Math.floor(rand() * 1500);
    await wait(ms);
    if (mode === "renderer") { await Promise.race([t.s("Page.crash"), wait(3000)]); await Promise.race([t.close(), wait(3000)]); }
    else { killMs.push(await br.kill()); br = null; }
    const got = acked.size - before;
    t = await openTab();
    const fatal = await t.js(`document.querySelector("#fatal") ? document.querySelector("#fatal").textContent : ""`);
    if (!check(!fatal && (await t.until(`!!L.store && !!S.lib`, 20000)), `round ${round} (${mode} killed after ${ms} ms, ${got} commits acknowledged): reopens`, fatal)) {
      // Why it did not open: the screen, IndexedDB as the page sees it, the browser processes of this profile.
      const diag = `(() => ({ href: location.href, ready: document.readyState, boot: !!document.querySelector(".boot"), text: (document.body ? document.body.innerText : "").slice(0, 300), L: typeof L, store: typeof L !== "undefined" && !!L.store, lib: typeof S !== "undefined" && !!S.lib }))()`;
      console.log("  DIAG at 20 s", JSON.stringify(await t.js(diag)));
      console.log("  DIAG errors", JSON.stringify(t.errors.slice(-10)), "logs", JSON.stringify(t.logs.slice(-20)));
      console.log("  DIAG idb", JSON.stringify(await t.js(`(async () => {
        const out = { dbs: await indexedDB.databases().catch((e) => "ERR " + e) };
        try {
          const db = await new Promise((res, rej) => { const r = indexedDB.open("gleanash-p2p"); r.onupgradeneeded = () => { out.upgrade = r.result.version; }; r.onsuccess = () => res(r.result); r.onerror = () => rej(r.error); r.onblocked = () => rej(new Error("blocked")); });
          out.version = db.version; out.stores = [...db.objectStoreNames];
          const q = (s, f) => new Promise((res) => { try { const x = f(db.transaction(s, "readonly").objectStore(s)); x.onsuccess = () => res(x.result); x.onerror = () => res("ERR " + x.error); } catch (e) { res("ERR " + e); } });
          out.metaKeys = await q("meta", (s) => s.getAllKeys());
          out.journal = await q("journal", (s) => s.count());
          out.snapSeq = await q("snap", (s) => s.get("s")).then((x) => x && x.seq);
          db.close();
        } catch (e) { out.err = String(e); }
        try { out.exists = await HStore.exists(); } catch (e) { out.existsErr = String(e); }
        return out; })()`)));
      const ps = spawnSync("powershell", ["-NoProfile", "-Command", `Get-CimInstance Win32_Process -Filter "Name='msedge.exe'" | Where-Object { $_.CommandLine -like '*${path.basename(tmp)}*' } | ForEach-Object { '{0} parent={1} start={2} {3}' -f $_.ProcessId, $_.ParentProcessId, $_.CreationDate, ($_.CommandLine -replace '.*--type=([^ ]+).*','type=$1' -replace '^.*--remote-debugging-port=(\\d+).*$','browser port=$1') }`], { encoding: "utf8" });
      console.log("  DIAG procs (current browser pid " + (br && br.proc.pid) + ")\n" + ps.stdout + ps.stderr);
      const tg = await br.send("Target.getTargets");
      console.log("  DIAG targets", JSON.stringify(((tg.result || {}).targetInfos || []).map((x) => [x.type, x.url, x.attached])));
      // A page that answers nothing: where its main thread is (a pause interrupts running script).
      const de = await Promise.race([t.s("Debugger.enable"), wait(5000).then(() => "timeout")]);
      const dp = await Promise.race([t.s("Debugger.pause"), wait(5000).then(() => "timeout")]);
      await wait(2000);
      console.log("  DIAG debugger", JSON.stringify(de).slice(0, 80), JSON.stringify(dp).slice(0, 80), t.paused.map((p) => p.reason + ": " + p.callFrames.slice(0, 12).map((f) => `${f.functionName || "(anon)"}@${(f.url || "").split("/").pop()}:${f.location.lineNumber}`).join(" < ")).join(" | ") || "not paused");
      if (t.paused.length) await Promise.race([t.s("Debugger.resume"), wait(3000)]);
      const later = await t.until(`!!L.store && !!S.lib`, 60000);
      console.log("  DIAG opened within 60 s more:", later, JSON.stringify(await t.js(diag)));
      break;
    }
    const st = await state(t);
    const A = acked.size;
    const missing = [...acked].filter(([k, d]) => st.dots[k] !== d);
    const contiguous = st.ks.every((k, i) => k === i);
    const m = st.ks.length;
    const dotsOk = st.ks.every((k) => st.dots[k] === `${st.info.device}:${base + k + 1}`);
    // Renderer crash: the DevTools connection stays, so every acknowledgement
    // arrives and at most the one commit in flight may be beyond them. A killed
    // browser process also drops acknowledgements still in the DevTools pipe,
    // so there only "nothing acknowledged is lost, and no holes" is decidable.
    const countOk = mode === "renderer" ? m === A || m === A + 1 : m >= A;
    check(missing.length === 0 && contiguous && countOk && dotsOk && st.info.counter === base + m,
      `round ${round}: every acknowledged commit there with its dot, no holes; ${m - A ? `${m - A} more made it (in flight / acknowledgement not delivered)` : "nothing beyond"}; counter ${st.info.counter}`,
      { missing: missing.slice(0, 5), contiguous, m, A, counter: st.info.counter, base, units: st.units });
    const lk = Object.keys(st.logged).map(Number).sort((a, b) => a - b);
    check(lk.length === m && lk.every((k, i) => k === i && st.logged[k] === st.dots[k]), `round ${round}: the own-edit log has an entry for exactly the commits that are there, with their dots`, { lk: lk.slice(-5), m });
    for (let k = A; k < m; k++) { // commits beyond the acknowledged ones: their dots count as issued now
      const key = st.dots[k];
      if (dotsSeen.has(key) && dotsSeen.get(key) !== k) check(false, `round ${round}: dot ${key} of c${k} was used before`);
      dotsSeen.set(key, k); acked.set(k, key);
    }
    next = m;
  }
  // the next commit continues the counter
  const last = await state(t);
  await t.js(`writeOps(() => HCore.call("merge.new_item", { h: libH(), clock: L.clock, now: Date.now(), id: "after", name: "after", file: {} })).then((r) => r.dots[0].join(":"))`).then((d) => {
    check(d === `${last.info.device}:${last.info.counter + 1}` && !dotsSeen.has(d), "after all rounds the next dot is new", { d, counter: last.info.counter });
  });
  console.log(`  ${acked.size} commits acknowledged in total, journal units since the snapshot now ${last.units}`);

  // ---------------------------------------------------------------- store checks in the page (web/tests/store_checks.mjs)
  t = await storeChecks(t, check, {
    reopen: async (t) => {
      await t.s("Page.reload");
      await t.until(`!!L.store && !!S.lib`, 20000);
      return t;
    },
    // A download killed mid-way: it leaves "pc1" partial.
    partialDownload: async (t, TOTAL) => {
      await t.js(`void (async () => { const mk = ${data}; const all = mk(${TOTAL}, 3), B = L.store.blobs; let off = 0;
        while (off < ${TOTAL}) { const n = Math.min(65536, ${TOTAL} - off); await B.appendPart("pc1", "original", off, all.subarray(off, off + n)); off += n; pack(String(off)); } })()`);
      // Killed at a random point of the download by bytes, not by time (a fast machine finished all
      // 24 MB before a timed kill, and there was no partial download left to check).
      const killAt = Math.floor((0.05 + rand() * 0.6) * TOTAL);
      for (let end = Date.now() + 60000; partAcked < killAt && Date.now() < end; ) await wait(5);
      killMs.push(await br.kill()); br = null;
      t = await openTab();
      check(await t.until(`!!L.store && !!S.lib`, 20000), "reopens after the browser was killed mid-download");
      const pc = await t.js(`(async () => { const mk = ${data}; const want = mk(${TOTAL}, 3), B = L.store.blobs;
        const bad = await B.checkParts(); const m = await B.meta("pc1", "original");
        const parts = await new Promise((res) => { const q = L.store.db.transaction("chunks", "readonly").objectStore("chunks").getAll(B.chunkRange("pc1/original")); q.onsuccess = () => res(q.result); });
        let off = 0, same = true; for (const p of parts) { for (let i = 0; i < p.length; i++) if (p[i] !== want[off + i]) { same = false; break; } off += p.length; }
        return { bad, got: m ? m.got : -1, where: m && m.where, off, same }; })()`);
      check(pc.bad.length === 0 && pc.where === "part" && pc.got >= partAcked && pc.off === pc.got && pc.same, `killed download: resumes at ${pc.got} (≥ ${partAcked} acknowledged), the pieces on disk are exactly the first ${pc.got} bytes`, pc);
      return t;
    },
  });

  // ---------------------------------------------------------------- a follow killed at random points
  console.log("follow under crashes");
  const itemsBefore = (await fstate(t)).items;
  await t.js(`L.store.blobs.put("c0", "thumb", new Uint8Array([1, 2, 3, 4, 5]))`);
  const FR = Math.max(3, Math.round(ROUNDS / 3));
  for (let fr = 1; fr <= FR; fr++) {
    const mode = fr === FR ? "leader" : fr % 2 ? "renderer" : "browser";
    let other = null;
    if (mode === "leader") { other = await br.tab(); await other.go("/"); await other.until(`!!L.store && !!S.lib && !L.store.leader`, 20000); }
    const want = await t.js(rekeyMe);
    const ms = Math.floor(rand() * 900);
    await wait(ms);
    if (mode === "renderer") { await Promise.race([t.s("Page.crash"), wait(3000)]); await Promise.race([t.close(), wait(3000)]); t = await openTab(); }
    else if (mode === "browser") { killMs.push(await br.kill()); br = null; t = await openTab(); }
    else { await Promise.race([t.close(), wait(3000)]); t = other; }
    // A tab that did not lead the follow reads the membership state and the journal separately
    // (BroadcastChannel "member", then the store's catch-up): it may see the follow done before it
    // has caught up with the replay's commit, so wait for the items too (the check below is unchanged).
    const early = (await t.until(`!!L.store && memberDebug().epoch.n === ${want} && !memberDebug().follow`, 60000)) && (await fstate(t));
    if (early && early.items !== itemsBefore) console.log(`  (follow ${fr}: the follow read as done with ${early.items} items in this tab; waiting for its catch-up)`);
    const ok = await t.until(`!!L.store && memberDebug().epoch.n === ${want} && !memberDebug().follow && HCore.call("replica.ids", { h: L.store.h, kind: "i", live: true }).filter((i) => /^c\\d+$/.test(i)).length === ${itemsBefore}`, 60000);
    const s = await fstate(t);
    check(ok && s.items === itemsBefore && s.log >= itemsBefore && new RegExp(`0${want}_[a-km-np-z2-9]{16}$`).test(s.dev),
      `follow ${fr} (${mode === "leader" ? "leader tab closed, the other tab took over" : mode + " killed"} after ${ms} ms): in epoch ${want}, all ${itemsBefore} items there, log kept`, s);
  }
  check(await t.js(`L.store.blobs.has("c0", "thumb")`), "the files stayed through every follow");
  const nd = await t.js(`writeOps(() => HCore.call("merge.new_item", { h: libH(), clock: L.clock, now: Date.now(), id: "afterfollow", name: "x", file: {} })).then((r) => r.dots[0])`);
  check(Array.isArray(nd) && nd[0] === (await t.js(`L.store.device`)), "commits continue under the new epoch's id", nd);

  // ---------------------------------------------------------------- a store that cannot be opened for a while
  // The library's IndexedDB held by another process when the app starts (as by a killed browser
  // whose process is still going away): the app must not offer to create or join a library as if
  // there were none; after a few tries it says it cannot open the library, and "try again" opens it.
  console.log("store held by another process at start");
  killMs.push(await br.kill()); br = null;
  const lockFile = path.join(profile, "Default", "IndexedDB", `http_localhost_${srv.port}.indexeddb.leveldb`, "LOCK");
  const holder = spawn("powershell", ["-NoProfile", "-NonInteractive", "-Command", `$f = [System.IO.File]::Open('${lockFile.replace(/'/g, "''")}', 'Open', 'ReadWrite', 'None'); 'held'; Start-Sleep -Seconds 25; $f.Close()`], { stdio: ["ignore", "pipe", "inherit"], windowsHide: true });
  const holderDone = new Promise((r) => holder.on("exit", r));
  await new Promise((r) => holder.stdout.once("data", r));
  t = await openTab();
  const screens = new Set();
  for (let end = Date.now() + 40000; Date.now() < end && !screens.has("fatal"); await wait(100)) {
    screens.add(await t.js(`document.querySelector("#w-create") ? "welcome" : document.querySelector("#fatal") ? "fatal" : (typeof L !== "undefined" && L.store) ? "open" : "other"`));
  }
  await holderDone;
  check(screens.has("fatal") && !screens.has("welcome") && !screens.has("open"), "IndexedDB held by another process at start: 'cannot open the library', never the first screen (create / join)", [...screens]);
  await t.js(`document.querySelector("#retry") && document.querySelector("#retry").click()`);
  check(await t.until(`!!L.store && !!S.lib && HCore.call("replica.ids", { h: L.store.h, kind: "i", live: true }).filter((i) => /^c\\d+$/.test(i)).length === ${itemsBefore}`, 30000), "released: 'try again' opens the library with every item");

  // ---------------------------------------------------------------- no Web Locks: one tab only
  const ctx = await br.newContext();
  const noLocks = async () => {
    const x = await br.tab({ context: ctx });
    await x.s("Page.addScriptToEvaluateOnNewDocument", { source: "delete Navigator.prototype.locks; delete navigator.locks;" });
    await x.go("/");
    return x;
  };
  const a = await noLocks();
  await a.js(`createLibrary("no locks", "no locks password 1")`);
  check(await a.until(`!!L.store && !!S.lib && !navigator.locks && L.store.leader`), "without Web Locks: the first tab opens the library (and leads)");
  const before = await a.js(`L.store.info().counter`);
  const b = await noLocks();
  const refused = await b.until(`!!document.querySelector("#othertab")`, 8000);
  const bState = await b.js(`({ store: typeof L !== "undefined" && !!L.store, text: (document.querySelector("#othertab") || {}).textContent || "" })`);
  await a.js(`writeOps(() => HCore.call("merge.new_item", { h: libH(), clock: L.clock, now: Date.now(), id: "nolock1", name: "x", file: {} }))`);
  const after = await a.js(`L.store.info().counter`);
  check(refused && !bState.store && after === before + 1, `without Web Locks: a second tab is refused ("${bState.text.slice(0, 40)}…"), opens nothing, and the first tab keeps writing`, { refused, bState, before, after });
  await a.close();
  await wait(500);
  await b.s("Page.reload");
  check(await b.until(`!!L.store && !!S.lib`, 20000) && (await b.js(`!!HCore.call("replica.record", { h: L.store.h, id: "nolock1" })`)), "without Web Locks: once the first tab is closed the other one opens, with everything it wrote");
  const csp = await t.js("JSON.stringify(window.__csp || [])");
  check(csp === "[]", "no CSP violations", csp);
} catch (e) {
  console.log("  FAIL exception: " + (e.stack || e));
  fails++;
} finally {
  console.log(`  killed browsers exited after ${killMs.join(", ")} ms`);
  if (killMs.includes(-1)) { console.log("  FAIL a killed browser did not exit within 120 s"); fails++; }
  if (br) await br.close();
  srv.close();
  await rmrf(tmp);
}
console.log(fails ? `${fails} FAILED` : "all checks passed");
process.exit(fails ? 1 : 0);
