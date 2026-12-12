// Timeline of a video playback on a real phone's PWA. Nothing is deployed:
// hooks go into the running page over Chrome's remote debugging (tools/phone-trace-page.js) and are removed after.
// No file name, title, screenshot or frame is read or written; videos are called by their size ("m297.3").
//
// Setup (Android, USB or wireless debugging on):
//   adb devices
//   adb forward tcp:9222 localabstract:chrome_devtools_remote
//   open the PWA on the phone and leave it in front (a background page is frozen and does not answer)
//
//   node tools/phone-trace.mjs state                  library, connection, partial downloads, versions
//   node tools/phone-trace.mjs videos                 videos readable now (open a locked folder on the phone first)
//   node tools/phone-trace.mjs peek m297.3 m296.4      box order of videos not held (first 64 KiB over a range, memory only)
//   node tools/phone-trace.mjs open m297.3 [--seconds 180] [--tail 5] [--reconnect] [--no-wait] [--out run.json]
//       Opens that video in the viewer and records, in ms from the open: connection and path, wants, blob_start, bytes
//       and IndexedDB writes per second, other transfers, what <video> asked the service worker and when it was answered,
//       ranges, video events, main-thread and process CPU. Ends when the file is stored (--no-wait: `tail` s after the
//       first frame). --reconnect drops and remakes the connection just before opening (relay first, then direct).
//       --direct-after 5 turns the direct path off before the open and on again 5 s later (what the person sees when the
//       direct path comes while the viewer waits). --after m296.4 opens that one first and moves to the asked video the
//       moment its bytes are all in (while the engine checks and copies it).
//       --try-fix puts this checkout's status functions (web/js/1d-syncapp.js) into the running page first (§18).
//   node tools/phone-trace.mjs connect [--times 3]     relay → direct set-up time
//   node tools/phone-trace.mjs start                   restart the app: library, engine, relay, direct path (closes locked folders)
//   node tools/phone-trace.mjs bench                  link (ranges, memory only), IndexedDB writes (own scratch database,
//                                                    deleted after), AES-GCM, reading every piece of the partial downloads
//   node tools/phone-trace.mjs verify m725.1           time to check a held file (what the engine does when one finishes)
//   node tools/phone-trace.mjs moov m297.3             top-level boxes of a held video (moov before or after mdat)
//   node tools/phone-trace.mjs close                  close the viewer, remove the hooks
// A downloaded video stays in the phone's cache, as when the person opens it. --port (default 9222).
import fs from "node:fs";
import { spawn } from "node:child_process";
import { attach } from "./phone-cdp.mjs";

const argv = process.argv.slice(2);
const opt = (name, def) => { const i = argv.indexOf("--" + name); return i < 0 ? def : argv[i + 1]; };
const flag = (name) => argv.includes("--" + name);
const cmd = argv[0], arg = argv[1] && !argv[1].startsWith("--") ? argv[1] : null;
const PORT = Number(opt("port", 9222));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
// --try-fix: this checkout's functions of web/js/1d-syncapp.js, put over the deployed ones in the running page (nothing
// is deployed; undone after the run). For checking a fix of these on the phone before it ships.
const FIXED = ["syncPublish", "syncWantOriginalEngine", "syncOriginalsUpdate"];
function branchFunctions() {
  const src = fs.readFileSync(new URL("../web/js/1d-syncapp.js", import.meta.url), "utf8").split("\r").join("");
  // A top-level function of that file: from its first line to the "}" at the margin.
  const take = (name) => {
    const at = src.search(new RegExp("^(async )?function " + name + "\\b", "m"));
    if (at < 0) throw new Error(`no ${name} in 1d-syncapp.js`);
    return src.slice(at, src.indexOf("\n}\n", at) + 2);
  };
  return `(() => { const keep = {}; ${FIXED.map((n) => `keep.${n} = window.${n}; window.${n} = ${take(n)};`).join("\n")} window.__ptRestore = () => { Object.assign(window, keep); delete window.__ptRestore; }; })()`;
}
const HOOKS = fs.readFileSync(new URL("./phone-trace-page.js", import.meta.url), "utf8");

// Labels: a video by its size; two of the same size get a suffix. Partial downloads whose record is closed: "part…".
const LABELS = `(async () => {
  const out = [], used = {};
  const label = (base) => { used[base] = (used[base] || 0) + 1; return used[base] > 1 ? base + "-" + used[base] : base; };
  for (const it of S.lib.items.filter((x) => (x.mime || "").startsWith("video/") && x.size > 0 && !x.deleted && !x.clip).sort((a, b) => a.size - b.size || (a.id < b.id ? -1 : 1))) {
    const m = await L.store.blobs.meta(it.id, "original");
    out.push({ id: it.id, label: label("m" + (it.size / 1e6).toFixed(1)), size: it.size, ext: it.ext, vault: !!it.vault, here: !m ? "no" : m.where === "part" ? "part " + Math.round(m.got / 1e6) + " MB" : "yes" });
  }
  for (const m of await L.store.blobs.all()) if (m.kind === "original" && m.where === "part" && !out.some((x) => x.id === m.id))
    out.push({ id: m.id, label: label("part" + (m.total / 1e6).toFixed(1)), size: m.total, closed: true, here: "part " + Math.round(m.got / 1e6) + " MB" });
  return out;
})()`;

const page = await attach(PORT);
const videos = await page.eval(LABELS);
const names = new Map(videos.map((v) => [v.id, v.label]));
const name = (id) => { if (!id) return id; if (!names.has(id)) names.set(id, "x" + (names.size + 1)); return names.get(id); };
const find = (label) => { const v = videos.find((x) => x.label === label); if (!v) throw new Error(`no video "${label}": see \`videos\``); return v; };

async function state() {
  return page.eval(`(async () => {
    const sw = navigator.serviceWorker.controller;
    const version = sw ? await new Promise((res) => { const ch = new MessageChannel(); ch.port1.onmessage = (e) => res(e.data); sw.postMessage({ type: "version" }, [ch.port2]); setTimeout(() => res(null), 2000); }) : null;
    const all = await L.store.blobs.all();
    const orig = all.filter((m) => m.kind === "original");
    const flat = [], walk = (l) => { for (const x of l || []) { flat.push(x); walk(x.children); } }; walk(S.lib.folders);
    return { version, ua: navigator.userAgent.replace(/^.*(Chrome\\/[\\d.]+).*$/, "$1"), visible: document.visibilityState, uptimeS: Math.round(performance.now() / 1000),
      leader: !!L.store.leader, engine: !!SYNC.engine, relayUp: SYNC.relayUp, peers: (SYNC.engine ? SYNC.engine.status().peers : []).map((p) => ({ kind: p.kind, path: p.path, sync: p.sync, transfers: p.transfers.length })),
      items: S.lib.items.length, lockedFolders: flat.filter((f) => f.lock).length, openedVaults: K.vaults.size,
      originalsHeld: orig.filter((m) => m.where !== "part").length, partials: orig.filter((m) => m.where === "part").map((m) => Math.round(m.got / 1e6) + "/" + Math.round(m.total / 1e6) + " MB"),
      storage: await navigator.storage.estimate().then((e) => ({ quotaGB: +(e.quota / 1e9).toFixed(1), usedGB: +(e.usage / 1e9).toFixed(2) })), battery: navigator.getBattery ? await navigator.getBattery().then((b) => Math.round(b.level * 100)) : null };
  })()`);
}

/** Per-second CPU of the phone's Chrome processes (percent of one core). */
function topSampler() {
  const rows = [];
  const p = spawn("adb", ["shell", "top -b -d 1 -o PID,%CPU,ARGS"], { stdio: ["ignore", "pipe", "ignore"] });
  let cur = null, rest = "";
  p.stdout.on("data", (d) => {
    const lines = (rest + d).split("\n");
    rest = lines.pop();
    for (const l of lines) {
      if (/PID\s+%CPU/.test(l)) { if (cur) rows.push(cur); cur = { at: Date.now(), browser: 0, renderer: 0, gpu: 0, other: 0 }; continue; }
      const m = /^\s*\d+\s+([\d.]+)\s+(com\.android\.chrome\S*)/.exec(l);
      if (!m || !cur) continue;
      // Chrome on Android: the browser process (IndexedDB runs there), the sandboxed renderer(s), the privileged one (GPU).
      const who = m[2] === "com.android.chrome" ? "browser" : /:sandboxed_process/.test(m[2]) ? "renderer" : /:privileged_process/.test(m[2]) ? "gpu" : "other";
      cur[who] += Number(m[1]);
    }
  });
  return { rows, stop: () => p.kill() };
}

/** Open a video in the viewer as a tap on its card does; `before` runs in the same turn. */
function openOnPage(v, before) {
  return page.eval(`(async () => {
    if (document.querySelector(".viewer")) throw new Error("a viewer is open already: run close");
    const it = S.lib.items.find((x) => x.id === ${JSON.stringify(v.id)});
    ${before}
    let i = S.list.findIndex((x) => x.id === it.id);
    if (i < 0) { S.list = [it]; i = 0; }
    const at = performance.now();
    openViewer(i);
    return { at: Math.round(at), wall: Date.now(), inList: i };
  })()`);
}

async function open(label) {
  const v = find(label);
  if (v.closed) throw new Error("its folder is closed: open it on the phone first");
  const maxS = Number(opt("seconds", 180)), tailS = Number(opt("tail", 5));
  if (flag("try-fix")) await page.eval(branchFunctions());
  await page.eval(HOOKS);
  await page.send("Performance.enable");
  const metric = async () => Object.fromEntries((await page.send("Performance.getMetrics")).metrics.map((m) => [m.name, m.value]));
  const top = topSampler();
  await sleep(2500); // a quiet second or two before: what was going on already
  const prior = opt("after", null);
  if (prior) {
    const p0 = find(prior);
    await openOnPage(p0, "");
    for (let n = 0; ; n++) {
      await sleep(200);
      const d = await page.eval(`(async () => { const m = await L.store.blobs.meta(${JSON.stringify(p0.id)}, "original"); return m ? [m.where, m.got, m.total] : null; })()`);
      if (d && d[0] === "part" && d[2] && d[1] === d[2]) break;
      if (d && d[0] !== "part") throw new Error("the first one was stored before it could be left");
      if (n > 900) throw new Error("the first one did not finish");
    }
    await page.eval(`document.querySelector(".viewer #v-back")?.click()`);
    await sleep(300);
    await page.eval("window.__pt.drain()");
  }
  const before = await state();
  const directAfter = opt("direct-after", null);
  if (directAfter !== null) { await page.eval("SYNC.net.setDirect(false)"); await sleep(3000); await page.eval("window.__pt.drain()"); }
  const t = await openOnPage(v, flag("reconnect") ? "syncConnect(L.store.device);" : "");
  if (directAfter !== null) setTimeout(() => page.eval(`window.__pt.log("direct_allowed", {}); SYNC.net.setDirect(true)`).catch(() => {}), Number(directAfter) * 1000);
  const events = [], busy = [];
  let frameAt = 0, storedAt = 0, prev = await metric();
  for (;;) {
    await sleep(500);
    const batch = await page.eval("window.__pt ? window.__pt.drain() : null");
    if (!batch) throw new Error("the page was reloaded: hooks gone");
    events.push(...batch);
    const m = await metric(), dt = m.Timestamp - prev.Timestamp;
    if (dt > 0.9) { busy.push({ t: Date.now() - t.wall, main: Math.round(100 * (m.TaskDuration - prev.TaskDuration) / dt), script: Math.round(100 * (m.ScriptDuration - prev.ScriptDuration) / dt) }); prev = m; }
    for (const e of batch) {
      if (e.k === "first_frame" && !frameAt) { frameAt = Date.now(); console.error(`first frame +${e.t - t.at} ms`); }
      if (e.k === "note" && e.note === "blob_ready" && e.id === v.id && e.kind === "original") { storedAt = Date.now(); console.error(`stored +${e.t - t.at} ms`); }
    }
    const over = Date.now() - t.wall > maxS * 1000;
    const done = flag("no-wait") ? frameAt && Date.now() - frameAt > tailS * 1000 : (storedAt && Date.now() - storedAt > tailS * 1000);
    if (done || over) break;
  }
  top.stop();
  await page.eval(`document.querySelector(".viewer #v-back")?.click(); window.__pt.remove(); window.__ptRestore?.();`);
  const run = {
    video: v.label, sizeMB: +(v.size / 1e6).toFixed(1), heldBefore: v.here, reconnect: flag("reconnect"), fixTried: flag("try-fix"), after: opt("after", null), directAfter, when: new Date(t.wall).toISOString(), before,
    events: events.map((e) => rename({ ...e, t: e.t - t.at })),
    cpu: top.rows.map((r) => ({ ...r, at: r.at - t.wall })).filter((r) => r.at > -2000), main: busy,
  };
  run.moov = storedAt || v.here === "yes" ? await boxes(v) : null;
  const out = opt("out", null);
  if (out) fs.writeFileSync(out, JSON.stringify(run));
  print(run);
}

function rename(e) {
  if (e.id) e.id = name(e.id);
  if (e.k === "sec") {
    e.wr = Object.values(e.wr).map((w) => ({ ...w, id: name(w.id) }));
    e.peers = e.peers.map((p) => ({ ...p, transfers: p.transfers.map((x) => ({ ...x, id: name(x.id) })) }));
  }
  return e;
}

function print(run) {
  console.log(`\n== ${run.video} (${run.sizeMB} MB, held before: ${run.heldBefore}${run.reconnect ? ", reconnect" : ""}${run.fixTried ? ", with this checkout's status functions" : ""}${run.after ? ", after " + run.after : ""}${run.directAfter !== null && run.directAfter !== undefined ? `, direct off, on after ${run.directAfter} s` : ""}) ${run.when}`);
  console.log(`   web ${run.before.version}, peers ${JSON.stringify(run.before.peers)}, partials on the phone ${run.before.partials.length}`);
  if (run.moov) console.log(`   boxes: ${run.moov.order} (moov ${run.moov.moov}, ${run.moov.moovKiB} KiB)`);
  const MB = (n) => (n / 1e6).toFixed(1);
  console.log("-- events (ms from the open)");
  for (const e of run.events) {
    if (e.k === "sec" || e.k === "want_previews") continue;
    const { t, k, ...rest } = e;
    console.log(String(t).padStart(7), k, Object.entries(rest).filter(([, x]) => x !== undefined && x !== "").map(([a, x]) => `${a}=${x}`).join(" "));
  }
  console.log("-- seconds: rx = bytes from the wire; wr = chunk writes n × avg (max) ms; q = bytes queued before the engine; feed/long/lag = ms in the second");
  for (const e of run.events.filter((x) => x.k === "sec")) {
    const rx = Object.entries(e.rx).map(([s, a]) => `${Number(s) >= 2 ** 31 ? "range " : ""}${MB(a.bytes)}`).join("+") || "0";
    const wr = e.wr.map((w) => `${w.id}${w.kind === "thumb" ? "(thumb)" : ""} ${w.n}×${(w.ms / w.n).toFixed(1)} (${Math.round(w.max)}) ${MB(w.got)}/${MB(w.total)}`).join(", ");
    const tr = e.peers.flatMap((p) => p.transfers.filter((x) => x.kind === "original" || x.out).map((x) => `${x.out ? "out " : ""}${x.id}:${MB(x.done)}`)).join(" ");
    const cpu = run.cpu.reduce((best, r) => (Math.abs(r.at - e.t) < Math.abs((best?.at ?? 1e12) - e.t) ? r : best), null);
    const mb = run.main.reduce((best, r) => (Math.abs(r.t - e.t) < Math.abs((best?.t ?? 1e12) - e.t) ? r : best), null);
    console.log(String(e.t).padStart(7), `rx ${rx} | wr ${wr || "-"} | q ${MB(e.queued)} eq ${e.engineQ} | feed ${e.feedMs} long ${e.long} lag ${e.lag}` +
      (mb ? ` | main ${mb.main}%` : "") + (cpu ? ` | cpu br ${Math.round(cpu.browser)} rd ${Math.round(cpu.renderer)} gpu ${Math.round(cpu.gpu)} oth ${Math.round(cpu.other)}` : "") + (tr ? ` | ${tr}` : "") + (e.visible !== "visible" ? " | HIDDEN" : ""));
  }
}

/** Top-level boxes of a held video, read through the app's own ranged reader (box headers only). */
async function boxes(v) {
  return page.eval(`(async () => {
    const it = S.lib.items.find((x) => x.id === ${JSON.stringify(v.id)});
    const src = await L.store.blobs.source(it.id, "original");
    if (!src) return null;
    const r = await HCrypto.openFileReader(it.fk, it.id, "original", src);
    const order = [];
    let moov = null, moovKiB = null, mdat = false;
    for (let at = 0; at + 8 <= r.len && order.length < 24;) {
      const h = await r.readRange(at, Math.min(16, r.len - at));
      const d = new DataView(h.buffer, h.byteOffset, h.byteLength);
      let size = d.getUint32(0);
      const type = String.fromCharCode(h[4], h[5], h[6], h[7]);
      if (size === 1) size = Number(d.getBigUint64(8)); else if (size === 0) size = r.len - at;
      if (size < 8) break;
      order.push(type);
      if (type === "mdat") mdat = true;
      if (type === "moov") { moov = mdat ? "back" : "front"; moovKiB = Math.round(size / 1024); }
      at += size;
    }
    return { order: order.join(" "), moov, moovKiB };
  })()`);
}

/** Box order of videos not held: their first segment as a range (memory only), decrypted by the app's own reader. */
async function peek(labels) {
  for (const label of labels) {
    const v = find(label);
    console.log(v.label, await page.eval(`(async () => {
      const it = S.lib.items.find((x) => x.id === ${JSON.stringify(v.id)});
      const total = HCrypto.sealedLength(it.size), len = 33 + 65552, got = new Uint8Array(len);
      const data = RANGE.data, failed = RANGE.failed;
      let n = 0;
      const why = await new Promise((resolve) => {
        const end = (w) => { RANGE.data = data; RANGE.failed = failed; resolve(w); };
        RANGE.data = (a) => { if (a.id !== it.id || a.offset >= len) return data.call(RANGE, a); got.set(a.data.subarray(0, len - a.offset), a.offset); n += a.data.length; if (n >= len) end(""); };
        RANGE.failed = (a) => { if (a.id !== it.id) return failed.call(RANGE, a); end(a.reason); };
        SYNC.engine.input({ in: "want_range", id: it.id, kind: "original", offset: 0, length: len });
        setTimeout(() => end("timeout"), 10000);
      });
      if (why) return why;
      const r = await HCrypto.openFileReader(it.fk, it.id, "original", { size: total, read: async (o, l) => got.slice(o, o + l) });
      const h = await r.readRange(0, 4096), d = new DataView(h.buffer), order = [];
      for (let at = 0; at + 8 <= h.length;) {
        let size = d.getUint32(at);
        const type = String.fromCharCode(h[at + 4], h[at + 5], h[at + 6], h[at + 7]);
        order.push(type);
        if (type === "moov") return "moov front (" + order.join(" ") + ")";
        if (type === "mdat") return "moov back (" + order.join(" ") + ")";
        if (size === 1) size = Number(d.getBigUint64(at + 8));
        if (size < 8) break;
        at += size;
      }
      return order.join(" ");
    })()`));
  }
}

/** Restart the app and time what comes first: the library, the sync engine, the relay, the direct path. Closes opened locked folders. */
async function start() {
  const t0 = Date.now(), marks = {};
  // In the new page, before its scripts: the reads of `chunks` before the engine is there (the check of partial downloads).
  await page.send("Page.enable");
  await page.send("Page.addScriptToEvaluateOnNewDocument", { source: `{
    const w = window.__ptScan = { from: 0, to: 0, requests: 0 };
    for (const name of ["openCursor", "getAllKeys", "get"]) {
      const f = IDBObjectStore.prototype[name];
      IDBObjectStore.prototype[name] = function (...a) {
        const r = f.apply(this, a);
        if (this.name === "chunks" && !(typeof SYNC !== "undefined" && SYNC.engine)) {
          if (!w.from) w.from = Math.round(performance.now());
          r.addEventListener("success", () => { w.requests++; w.to = Math.round(performance.now()); });
        }
        return r;
      };
    }
  }` });
  await page.send("Page.reload", {});
  while (Date.now() - t0 < 90000 && marks.direct === undefined) {
    await sleep(100);
    let s = null;
    try { s = await page.eval(`typeof SYNC === "undefined" || typeof S === "undefined" ? null : ({ library: !!S.lib, engine: !!SYNC.engine, relay: !!SYNC.relayUp, direct: !!SYNC.engine && SYNC.engine.status().peers.some((p) => p.path === "direct"), at: Math.round(performance.now()) })`); } catch (_) { continue; }
    if (!s || s.at > Date.now() - t0 + 1000) continue; // still the old page
    for (const k of ["library", "engine", "relay", "direct"]) if (s[k] && marks[k] === undefined) marks[k] = s.at;
  }
  console.log("ms from the start of the page:", JSON.stringify(marks), "| reads of the partial downloads before the engine:", await page.eval("JSON.stringify(window.__ptScan)"));
}

async function connect() {
  const times = Number(opt("times", 3));
  await page.eval(HOOKS);
  try {
    for (let i = 0; i < times; i++) {
      await page.eval("window.__pt.drain()");
      const at = await page.eval("(() => { const t = performance.now(); syncConnect(L.store.device); return Math.round(t); })()");
      const events = [];
      for (let n = 0; n < 60; n++) {
        await sleep(500);
        events.push(...await page.eval("window.__pt.drain()"));
        if (events.some((e) => e.k === "path" && e.path === "direct")) break;
      }
      console.log(`reconnect ${i + 1}:`, events.filter((e) => ["relay", "peer_up", "peer_down", "ice_start", "ice", "path", "drop_direct"].includes(e.k)).map((e) => `${e.k}${e.state ? " " + e.state : ""}${e.path ? " " + e.path : ""}${e.up === undefined ? "" : e.up ? " up" : " down"} +${e.t - at}`).join(", "));
      await sleep(4000);
    }
  } finally { await page.eval("window.__pt.remove()"); }
}

async function bench() {
  console.log("link (2 MiB ranges, 4 at a time, memory only):", await page.eval(`(async () => {
    const parts = (await L.store.blobs.all()).filter((m) => m.kind === "original" && m.where === "part" && m.total > 40e6);
    const items = S.lib.items.filter((x) => (x.mime || "").startsWith("video/") && x.size > 12e6);
    let target = parts[0] && { id: parts[0].id, total: parts[0].total };
    for (const it of items) if (!target && !(await L.store.blobs.meta(it.id, "original"))) target = { id: it.id, total: HCrypto.sealedLength(it.size) };
    if (!target) return "no original that is not here";
    const T = 65552, LEN = 31 * T, n = Math.min(16, Math.floor((target.total - 33) / LEN));
    if (!n) return "too small";
    const data = RANGE.data, failed = RANGE.failed, got = new Map(), first = [], fails = [];
    let bytes = 0, next = 0, done = 0;
    return await new Promise((resolve) => {
      const t0 = performance.now(), sent = new Map();
      const end = (why) => { RANGE.data = data; RANGE.failed = failed; const s = (performance.now() - t0) / 1000;
        resolve({ ranges: done, MB: +(bytes / 1e6).toFixed(1), seconds: +s.toFixed(2), MBps: +(bytes / 1e6 / s).toFixed(1), firstByteMs: first.sort((a, b) => a - b), fails, why }); };
      const ask = () => { if (next >= n) return; const a = 33 + next++ * LEN; sent.set(a, performance.now()); got.set(a, 0); SYNC.engine.input({ in: "want_range", id: target.id, kind: "original", offset: a, length: LEN }); };
      RANGE.data = (x) => { if (x.id !== target.id) return data.call(RANGE, x); const a = 33 + Math.floor((x.offset - 33) / LEN) * LEN;
        if (!got.get(a)) first.push(Math.round(performance.now() - sent.get(a)));
        got.set(a, got.get(a) + x.data.length); bytes += x.data.length;
        if (got.get(a) >= LEN) { done++; ask(); if (done === n) end("done"); } };
      RANGE.failed = (x) => { if (x.id !== target.id) return failed.call(RANGE, x); fails.push(x.reason); done++; ask(); if (done === n) end("done"); };
      for (let i = 0; i < 4; i++) ask();
      setTimeout(() => end("timeout"), 30000);
    });
  })()`));
  console.log("IndexedDB (64 KiB chunks into a scratch database):", await page.eval(`(async () => {
    const done = (tx) => new Promise((res, rej) => { tx.oncomplete = () => res(); tx.onabort = tx.onerror = () => rej(tx.error); });
    await new Promise((res) => { const r = indexedDB.deleteDatabase("gl205-bench"); r.onsuccess = r.onerror = r.onblocked = res; });
    const db = await new Promise((res, rej) => { const r = indexedDB.open("gl205-bench", 1); r.onupgradeneeded = () => { r.result.createObjectStore("blobs", { keyPath: "k" }); r.result.createObjectStore("chunks"); }; r.onsuccess = () => res(r.result); r.onerror = () => rej(r.error); });
    const chunk = new Uint8Array(65536); crypto.getRandomValues(chunk);
    const out = [];
    let off = 0;
    for (const [durability, per, n] of [["strict", 1, 256], ["relaxed", 1, 256], ["strict", 4, 256], ["strict", 16, 512], ["strict", 64, 512], ["strict", 1, 256]]) {
      const times = [], t0 = performance.now();
      for (let i = 0; i < n; i += per) {
        const a = performance.now(), tx = db.transaction(["blobs", "chunks"], "readwrite", { durability });
        for (let j = 0; j < per; j++, off += chunk.length) tx.objectStore("chunks").put(chunk, ["bench", off]);
        tx.objectStore("blobs").put({ k: "bench", got: off });
        await done(tx);
        times.push(performance.now() - a);
      }
      const s = (performance.now() - t0) / 1000; times.sort((a, b) => a - b);
      out.push(durability + " " + per + "/tx: " + (n * chunk.length / 1e6 / s).toFixed(1) + " MB/s, tx ms median " + times[times.length >> 1].toFixed(1) + " p95 " + times[Math.floor(times.length * 0.95)].toFixed(1) + " max " + times[times.length - 1].toFixed(0));
    }
    db.close();
    await new Promise((res) => { const r = indexedDB.deleteDatabase("gl205-bench"); r.onsuccess = r.onerror = r.onblocked = res; });
    return out;
  })()`));
  console.log("AES-GCM decrypt, 64 KiB pieces:", await page.eval(`(async () => {
    const key = await crypto.subtle.generateKey({ name: "AES-GCM", length: 256 }, false, ["encrypt", "decrypt"]);
    const iv = new Uint8Array(12), sealed = await crypto.subtle.encrypt({ name: "AES-GCM", iv }, key, new Uint8Array(65536));
    const t0 = performance.now();
    for (let i = 0; i < 400; i++) await crypto.subtle.decrypt({ name: "AES-GCM", iv }, key, sealed);
    return +(400 * 65536 / 1e6 / ((performance.now() - t0) / 1000)).toFixed(0) + " MB/s";
  })()`));
  console.log("reading every piece of the partial downloads (what a start did before §18's fix of checkParts):", await page.eval(`(async () => {
    const b = L.store.blobs, parts = (await b.all()).filter((m) => m.where === "part");
    const t0 = performance.now();
    let n = 0, bytes = 0;
    for (const m of parts) await new Promise((res, rej) => {
      const r = b.db.transaction("chunks", "readonly").objectStore("chunks").openCursor(b.chunkRange(m.k));
      r.onsuccess = () => { const c = r.result; if (!c) return res(); n++; bytes += c.value.length; c.continue(); };
      r.onerror = () => rej(r.error);
    });
    return { files: parts.length, chunks: n, MB: Math.round(bytes / 1e6), seconds: +((performance.now() - t0) / 1000).toFixed(1) };
  })()`));
}

async function verify(label) {
  const v = find(label);
  console.log(v.label, await page.eval(`(async () => {
    const it = S.lib.items.find((x) => x.id === ${JSON.stringify(v.id)});
    const src = await L.store.blobs.source(it.id, "original");
    if (!src) return "not held";
    const t0 = performance.now();
    const r = await syncCheckSrc(it.id, "original", src);
    const s = (performance.now() - t0) / 1000;
    return { verdict: r.verdict || r, seconds: +s.toFixed(1), MBps: +(src.size / 1e6 / s).toFixed(0) };
  })()`));
}

try {
  if (cmd === "state") console.log(await state());
  else if (cmd === "videos") console.table(videos.map(({ id, size, ...v }) => ({ ...v, MB: +(size / 1e6).toFixed(1) })));
  else if (cmd === "open") await open(arg);
  else if (cmd === "peek") await peek(argv.slice(1));
  else if (cmd === "start") await start();
  else if (cmd === "connect") await connect();
  else if (cmd === "bench") await bench();
  else if (cmd === "verify") await verify(arg);
  else if (cmd === "moov") console.log(await boxes(find(arg)));
  else if (cmd === "close") await page.eval(`document.querySelector(".viewer #v-back")?.click(); window.__pt?.remove(); window.__ptRestore?.();`);
  else console.log("state | videos | peek <label…> | open <label> | connect | start | bench | verify <label> | moov <label> | close (see the file head)");
} finally { page.close(); }
