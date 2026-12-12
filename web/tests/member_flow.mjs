// 연결 끊기 end to end: the real desktop program
// (debug build, own profile, driven through its control channel src/control.rs:
// members, disconnect, member_state, keep_branch, repair) and this app as
// built, in headless Edge profiles, through a local relay.
//
//  1. the desktop creates a library (bound id); browsers A and B join through
//     its code and get certificates (members of epoch 0)
//  2. A and the desktop add the same picture while apart: one merged entry
//  3. A edits while offline (a rename, and the merged entry), then is closed
//  4. the desktop disconnects B: B shows the removed screen (no 다시 연결) and
//     cannot sync; what B writes afterwards appears nowhere; it keeps its copy
//  5. A is opened again: it follows (lingering room 0 → rekey → fresh replica
//     → base → replay); its offline edits survive, the merged-entry edit
//     logged only as the change
//  6. a second desktop joins through A's offer (a member: the hole of R2)
//  7. A disconnects that desktop from the 기기 tab (the dialog, the cascade
//     checkbox, the three statements): the desktop follows, the other one is removed
//  8. password changed in A after the rotations (a ring bundle of the current
//     epoch): the desktop reopens with it, a new browser joins with it
//  9. A and the desktop disconnect each other while apart: a contest.
//     Each stays on its side and says so in a band ("이대로"); a third desktop,
//     off since before, is asked which side to follow and takes the desktop's
// 11. (after 9) F, kept offline in epoch 2, pairs browser J after the cut;
//     J meets the desktop lingering in room 2, is admitted, is asked and
//     follows; F, online again, is asked and follows
//     R follows one side, then switches to the other while its first engine
//     start is paused, then closes the library while another start is paused
// The desktops' windows (the desktop layout over web/js/1g-tauri.js) are
// headless Edge pages whose commands the running program answers.
// 10. browsers only: G creates (bound id), H and I join; H is closed; G
//     disconnects I with a short linger window; H comes back after the window,
//     finds nobody, re-pairs by G's code (admission) and follows, keeping its
//     offline edit
// 12. browsers only: a device paired on the branch that loses is told to
//     reconnect, and is admitted again
// 13. temporary devices: a browser is offered
//     "모두 연결 끊기" for those older than 12 hours and gone, and it is one
//     rekey; a temporary device that stays keeps its mark through the follow;
//     the desktop removes two more with one `disconnect_members`
// 14. browsers only: A's photo reaches B and D, not C; C disconnects
//     A; B (a checkpoint older than the rekey, in the meta `seen`) carries the
//     photo into the new epoch, after a NeedOpen retry; D (only recent
//     checkpoints) carries nothing; A's post-cut picture stays out
//
//   node web/tests/member_flow.mjs [browser.exe] [--port 8961] [--desktop path\to\gleanash.exe] [--only 1,10] [--trace-follow] [--shots dir]
// `--shots`: screenshots of the contest screens (and of step 13).
// In step 11 the follow trace is printed on failure, or on success with --trace-follow.
import { spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import readline from "node:readline";
import zlib from "node:zlib";
import { startRelay } from "../../relay/test/dev.mjs";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, killTree, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe") && !a.includes("gleanash")) || EDGE;
const arg = (k, d) => { const i = argv.indexOf("--" + k); return i >= 0 ? argv[i + 1] : d; };
const PORT = +arg("port", 8961);
const ONLY = arg("only", "") ? new Set(arg("only", "").split(",").map(Number)) : null;
const TRACE_FOLLOW = argv.includes("--trace-follow");
const SHOTS = arg("shots", "") && path.resolve(arg("shots", ""));
const PW = "member flow password", PW2 = "after the rotation", PWG = "browser library pw";
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 900))); if (!ok) fails++; return ok; };
const until = async (fn, ms = 30000, step = 200) => { const end = Date.now() + ms; for (;;) { let v; try { v = await fn(); } catch (_) { v = false; } if (v) return v; if (Date.now() > end) return false; await wait(step); } };
const J = JSON.stringify;

const CRC = new Int32Array(256).map((_, n) => { let c = n; for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1; return c; });
const crc32 = (b) => { let c = -1; for (const x of b) c = CRC[(c ^ x) & 255] ^ (c >>> 8); return (c ^ -1) >>> 0; };
function png(w, h, seed) {
  const raw = Buffer.alloc((w * 3 + 1) * h);
  for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) { const o = y * (w * 3 + 1) + 1 + x * 3; raw[o] = (x * 255 / w + seed * 40) & 255; raw[o + 1] = (y * 255 / h) & 255; raw[o + 2] = (seed * 90 + x + y) & 255; }
  const chunk = (t, d) => { const len = Buffer.alloc(4); len.writeUInt32BE(d.length); const td = Buffer.concat([Buffer.from(t), d]); const c = Buffer.alloc(4); c.writeUInt32BE(crc32(td)); return Buffer.concat([len, td, c]); };
  const ihdr = Buffer.alloc(13); ihdr.writeUInt32BE(w, 0); ihdr.writeUInt32BE(h, 4); ihdr[8] = 8; ihdr[9] = 2;
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk("IHDR", ihdr), chunk("IDAT", zlib.deflateSync(raw)), chunk("IEND", Buffer.alloc(0))]);
}

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-member-"));
const OUT = path.join(tmp, "dist");
const relayUrl = `ws://127.0.0.1:${PORT}`;
let DESK = arg("desktop", "");
if (!DESK) {
  const b = spawnSync("cargo", ["build", "-p", "gleanash-desktop"], { cwd: ROOT, encoding: "utf8" });
  if (b.status !== 0) { console.error(b.stderr); process.exit(1); }
  DESK = path.join(ROOT, "target", "debug", "gleanash-desktop.exe");
}
const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${OUT}`, `--relay=${relayUrl}`], { encoding: "utf8" });
if (r.status !== 0) { console.error(r.stderr); process.exit(1); }
console.log("  " + r.stdout.trim());
const PICS = { d1: png(320, 240, 1), d2: png(240, 320, 2), x: png(300, 200, 7), g1: png(200, 200, 9) };
for (const [k, b] of Object.entries(PICS)) fs.writeFileSync(path.join(tmp, k + ".png"), b);

// ---------------------------------------------------------------- desktops (as desktop_e2e.mjs)
const desktops = [];
function startDesktop(name, args) {
  const app = path.join(tmp, name + "-appdata");
  if (!fs.existsSync(app)) { fs.mkdirSync(app, { recursive: true }); fs.writeFileSync(path.join(app, "desktop-beta.json"), JSON.stringify({ tray_hint_shown: true })); }
  const p = spawn(DESK, [...args, "--relay", relayUrl, "--background"], { stdio: ["pipe", "pipe", "pipe"], windowsHide: true, env: { ...process.env, GLEANASH_APPDATA: app, GLEANASH_TEST_CONTROL: "1" } });
  const d = { name, p, app, events: [], subs: new Set(), waiting: new Map(), seq: 0, log: [], exited: false };
  p.on("exit", () => { d.exited = true; });
  readline.createInterface({ input: p.stdout }).on("line", (l) => {
    if (!l.startsWith("@")) return d.log.push(l);
    let m; try { m = JSON.parse(l.slice(1)); } catch (_) { return; }
    if (m.id != null && d.waiting.has(m.id)) { d.waiting.get(m.id)(m); d.waiting.delete(m.id); } else { if (m.ev === "pair_failed") console.log(`    [${name}] pair_failed`, m); d.events.push(m); for (const f of d.subs) f(m); }
  });
  readline.createInterface({ input: p.stderr }).on("line", (l) => { d.log.push(l); if (process.env.DESK_LOG) console.log(`    [${name}] ${l}`); });
  d.cmd = (c, ms = 60000) => new Promise((ok) => {
    const id = ++d.seq;
    const t = setTimeout(() => { d.waiting.delete(id); ok({ ok: false, error: "timeout: " + c.cmd }); }, ms);
    d.waiting.set(id, (m) => { clearTimeout(t); ok(m); });
    try { p.stdin.write(JSON.stringify({ id, ...c }) + "\n"); } catch (e) { clearTimeout(t); ok({ ok: false, error: String(e) }); }
  });
  d.run = async (c, ms) => { const m = await d.cmd(c, ms); if (!m.ok) throw new Error(`${name} ${c.cmd}: ${m.error}`); return m.result; };
  d.state = async () => (await d.cmd({ cmd: "state" }, 10000)).result;
  d.ms = async () => (await d.cmd({ cmd: "member_state" }, 10000)).result;
  d.ev = (pred, ms = 30000) => until(() => d.events.find(pred), ms, 100);
  d.quit = async () => { await d.cmd({ cmd: "quit" }, 5000); if (!(await until(() => d.exited, 20000))) killTree(p.pid); };
  desktops.push(d);
  return d;
}
const loaded = (d, ms = 60000) => until(async () => { const s = await d.state(); return s && s.loaded && s.open; }, ms, 200);
const dItem = async (d, id) => ((await d.state()).items || []).find((i) => i.id === id);
/** A desktop's "Add device" code (`pw`: asked for when a 연결 끊기 came after the password was set). */
const dCode = async (d, pw = PW) => {
  d.events.length = 0;
  const needs = await d.run({ cmd: "pair_needs" });
  await d.run({ cmd: "pair_offer", password: needs.password ? pw : undefined });
  const c = (await d.ev((e) => e.ev === "pair_code" || e.ev === "pair_failed", 30000)) || {};
  if (c.ev === "pair_failed") console.log("  desktop: pair_offer failed", c);
  return c.code || "";
};

// ---------------------------------------------------------------- browsers
const relay = await startRelay({ port: PORT });
const srv = await serveDist(OUT);
const browsers = [];
/** A browser on a profile (kept on disk when closed, so it can be opened again). `init`: globals set before the app runs. */
async function openBrowser(profile, init = "") {
  // (a profile just closed may still be locked by its exiting browser for a moment)
  let b;
  for (let i = 0; ; i++) { try { b = await browser({ exe: EXE, profile, base: srv.base }); break; } catch (e) { if (i >= 4) throw e; await wait(3000); } }
  browsers.push(b);
  const t = await b.tab({ net: true }); // (a failed request is named in the join failure's report)
  // The page's "one archive only" notice (a confirmation sheet) opens 15 s after the library opens (1d-syncapp.js
  // syncAttach). On a loaded machine a step can still be running then, and the notice takes the place of the sheet
  // the step waits for (seen: step 7's disconnect confirmation). This test is about membership: no notice.
  await t.s("Page.addScriptToEvaluateOnNewDocument", { source: `{ const st = window.setTimeout; window.setTimeout = (f, ms, ...a) => st(f, ms === 15000 && typeof f === "function" && /safetyArchiveNotice/.test(String(f)) ? 2 ** 31 - 1 : ms, ...a); }` });
  if (init) await t.s("Page.addScriptToEvaluateOnNewDocument", { source: init });
  b.t = t;
  return b;
}
const newProfile = () => fs.mkdtempSync(path.join(tmp, "profile-"));
const closeBrowser = async (b) => { await b.close(); browsers.splice(browsers.indexOf(b), 1); };
/** Open a browser's "Add device" sheet and give its code; `pw` goes into the password form when it asks. */
async function showCode(t, pw) {
  await t.js(`openAddDevice()`);
  await t.until(`!!document.querySelector("#add-device #pair-code, #add-device #pair-pw:not([hidden])")`, 30000);
  if (await t.js(`!document.querySelector("#pair-code")`)) {
    await t.js(`document.querySelector("#pair-pass").value = ${J(pw)}; document.querySelector("#pair-pass-ok").click()`);
    await t.until(`!!document.querySelector("#pair-code")`, 30000);
  }
  return t.js(`(document.querySelector("#pair-code") || {}).textContent || ""`);
}

async function joinByCode(t, code, pw) {
  await t.go("/#j=" + code.replace(/-/g, ""));
  if (!(await t.until(`document.querySelector("#lf") && document.querySelector("#lf").dataset.mode === "join"`))) {
    console.log("  join: join screen did not appear", await t.js(`({ body: document.body.innerText.slice(0, 300), mode: (document.querySelector("#lf") || {}).dataset && document.querySelector("#lf").dataset.mode })`), t.errors, t.logs.slice(-8));
    return false;
  }
  await t.js(`document.querySelector("#lb").click()`);
  await t.until(`!document.querySelector("#pw").hidden || ((document.querySelector("#err") || {}).textContent || "").length > 0`, 60000);
  if (!(await t.js(`!document.querySelector("#pw").hidden`))) {
    console.log("  join: did not find the library", await t.js(`({ err: (document.querySelector("#err") || {}).textContent, mode: (document.querySelector("#lf") || {}).dataset && document.querySelector("#lf").dataset.mode })`), t.errors, t.logs.slice(-8), t.netFail);
    return false;
  }
  await t.js(`document.querySelector("#pw").value = ${J(pw)}; document.querySelector("#lb").click()`);
  const ok = await t.until(`!!document.querySelector("#fab")`, 60000);
  if (!ok) console.log("  join: library did not open", await t.js(`({ err: (document.querySelector("#err") || {}).textContent })`), t.errors, t.logs.slice(-8));
  return ok;
}
const mdbg = (t) => t.js(`memberDebug()`);
async function shot(t, name) {
  if (!SHOTS) return;
  await wait(400); // the sheet's transition
  const r = await t.s("Page.captureScreenshot", { format: "png" });
  fs.mkdirSync(SHOTS, { recursive: true });
  fs.writeFileSync(path.join(SHOTS, name + ".png"), Buffer.from(r.result.data, "base64"));
}
// `window.__TAURI__` for a desktop window: commands go to the test (and from there to the program), events come back.
const DESK_SHIM = `(() => {
  const waiting = new Map(), listeners = {}; let n = 0;
  window.__glAnswer = (k, a) => { const r = waiting.get(k); waiting.delete(k); if (r) r(new TextEncoder().encode(JSON.stringify(a))); };
  window.__glEvent = (e) => { for (const f of listeners["gl:event"] || []) f({ payload: e }); };
  window.__TAURI__ = {
    core: { invoke: (cmd, payload) => {
      if (cmd === "shell") return Promise.resolve(payload.op === "window" ? { maximized: false, on_top: false, focused: true } : null);
      return new Promise((resolve) => { waiting.set(++n, resolve); window.glCall(JSON.stringify({ n, env: JSON.parse(new TextDecoder().decode(payload)) })); });
    } },
    event: { listen: async (name, fn) => { (listeners[name] = listeners[name] || []).push(fn); return () => {}; } },
  };
  try { localStorage.setItem("lang", "ko"); } catch (_) {}
})();`;
/** The window of the running desktop `d`. */
async function deskWindow(d) {
  const b = await openBrowser(newProfile(), DESK_SHIM);
  await b.t.bind("glCall", async (payload) => {
    const { n, env } = JSON.parse(payload);
    const { v, id, ...cmd } = env;
    const m = await d.cmd(cmd);
    await b.t.js(`__glAnswer(${n}, ${J({ v, id, ok: !!m.ok, result: m.result ?? null, code: m.code, error: m.error })})`);
  });
  const feed = (e) => { b.t.js(`window.__glEvent && __glEvent(${J(e)})`); };
  d.subs.add(feed);
  b.stop = async () => { d.subs.delete(feed); await closeBrowser(b); };
  await b.t.s("Emulation.setDeviceMetricsOverride", { width: 1200, height: 760, deviceScaleFactor: 1, mobile: false });
  await b.t.go("/");
  return b;
}
async function reportFollow(fTab, jTab, d, name = "F") {
  const [f, j, desktop, sync, membership] = await Promise.all([
    fTab.js("memberFollowDebug()"), jTab.js("memberFollowDebug()"), d.state(), d.cmd({ cmd: "sync_status" }, 10000), d.ms(),
  ]);
  const available = f?.missing?.map((row) => ({ ...row, desktop: desktop?.v?.[row.device] || 0 }));
  const peers = sync.result?.peers?.map(({ device, kind, sync, direct }) => ({ device, kind, sync, direct }));
  console.log(`  ${name} follow:`, J(f));
  console.log("  J follow:", J(j));
  console.log("  Desktop sync:", J({ epoch: membership?.epoch, missingOnFollower: available, running: sync.result?.running, peers, hasError: !!sync.result?.error }));
}

// Run in the page so the test can pause a real engine without delaying the other branch.
function holdEngineIndex(epoch) {
  const startEngine = syncStartEngine, loadIndex = syncLoadIndex;
  const hold = { engine: null, start: null, release: null };
  const gate = new Promise((resolve) => { hold.release = resolve; });
  globalThis.heldSyncIndex = hold;
  syncStartEngine = () => {
    const target = curEpoch().id;
    const p = startEngine();
    if (target === epoch) hold.start ??= p;
    return p;
  };
  syncLoadIndex = async (added, eng) => {
    if (!added && eng?.o.cfg.room.id === epoch && !hold.engine) {
      hold.engine = eng;
      await gate;
    }
    return loadIndex(added, eng);
  };
  hold.resume = async () => {
    delete globalThis.heldSyncIndex;
    syncStartEngine = startEngine;
    syncLoadIndex = loadIndex;
    hold.release();
    await hold.start;
    return !!hold.engine?.closed;
  };
  return true;
}

// The other side's rekey arrives (a contest, this device stays on its own) and the user answers with that side.
async function switchBranch(branch) {
  await memberDocsArrived([branch.doc], []);
  const c = memberContests()[0];
  if (!c || !c.on || c.on === branch.id || c.answered) throw new Error("expected an unanswered contest, on the other side");
  await memberAnswer(c.at.id || "", branch.id);
  return curEpoch().id === branch.id;
}

// Run the product's verifier and membership decision with the documents delivered in this order.
async function followBranch(branch) {
  await memberDocsArrived([branch.doc], []);
  const m = MB.m;
  const d = CM("rekey.decide", { lib: m.lib, docs: m.rekeys, admits: m.admits, ok: await docsOk(), me: myMemberId(), chain: m.chain, at: curEpoch() });
  if (d.do !== "follow" || d.to.id !== branch.id) throw new Error("unexpected follow decision");
  await memberRun(() => memberDecided(d));
  return true;
}

async function checkOverlappingStarts(t, jTab, d, first, winner) {
  const winningId = J(winner.id);
  check(await t.js(`(${holdEngineIndex})(${J(first.id)})`) === true, "R: installed the index pause");
  try {
    check(await t.js(`globalThis.GLEANASH_NOSYNC = false; (${followBranch})(${J(first)})`) === true, "R: follows the first branch");
    if (!check(await t.until("!!heldSyncIndex.engine", 10000), "R: first engine blocked while loading the file index")) return;
    check(await t.js(`(${switchBranch})(${J(winner)})`) === true, "R: switches to the desktop's side before the first start returns");
    const ready = await t.until(`(() => {
      const [done, total] = SYNC.engine?.status().base || [0, 0];
      return SYNC.engine?.o.cfg.room.id === ${winningId} && !!SYNC.net && !MB.m.follow && total > 0 && done === total;
    })()`, 30000);
    if (!check(ready, "R: the chosen side's engine starts and receives the whole base while the first start is blocked")) {
      await reportFollow(t, jTab, d, "R");
      return;
    }
    check(await t.js(`(async () => {
      const { engine, net } = SYNC;
      const closed = await heldSyncIndex.resume();
      return closed && SYNC.engine === engine && SYNC.net === net;
    })()`) === true, "R: the late start is closed and leaves the chosen engine and connection in place");
    check(await conv(t, d), "R and the desktop converge without an engine restart");
  } finally { await t.js("globalThis.heldSyncIndex?.resume()"); }

  check(await t.js(`syncEnginesStop(); (${holdEngineIndex})(${winningId}); syncStartEngine(); true`) === true, "R: starts another engine before closing the library");
  try {
    if (!check(await t.until("!!heldSyncIndex.engine", 10000), "R: engine blocked during library close")) return;
    check(await t.js(`(async () => {
      await wipeLibrary();
      const closed = await heldSyncIndex.resume();
      return closed && !L.store && !SYNC.starting && !SYNC.engine && !SYNC.net && !SYNC.lingers.length;
    })()`) === true, "R: closing the library cancels the pending engine and transport");
  } finally { await t.js("globalThis.heldSyncIndex?.resume()"); }
}
const norm = (v) => JSON.stringify(Object.fromEntries(Object.entries(v || {}).sort()));
const dconv = (a, b, ms = 90000) => until(async () => {
  const [x, y] = [await a.state(), await b.state()];
  return x && y && x.v && norm(x.v) === norm(y.v) && x.digest === y.digest;
}, ms, 300);
const conv = (t, d, ms = 60000) => until(async () => {
  const [b, s] = [await t.js(`(() => { const i = L.store.info(); return { v: i.v, digest: i.digest }; })()`), await d.state()];
  return b && s && s.v && norm(b.v) === norm(s.v) && b.digest === s.digest;
}, ms, 300);
const addPic = (t, b64, name) => t.js(`(async () => { const f = new File([Uint8Array.from(atob(${J(b64)}), (c) => c.charCodeAt(0))], ${J(name)}, { type: "image/png" });
  const before = new Set(S.lib.items.map((i) => i.id)); await uploadFiles([f], { folders: [], tags: [] }); await new Promise((r) => setTimeout(r, 800)); closeAll(); await new Promise((r) => setTimeout(r, 400));
  const n = S.lib.items.find((i) => !before.has(i.id)); return n ? n.id : null; })()`);
const noErrors = (t, what) => check(!t.errors.length, `${what}: no script errors`, t.errors);
const step = (n, title) => { if (ONLY && !ONLY.has(n)) return false; console.log(`${n}: ${title}`); return true; };

const LIB = path.join(tmp, "desk-lib");
let D, A, B, E;
const profA = newProfile(), profB = newProfile();
try {
  if (!ONLY || [...ONLY].some((n) => n < 10)) {
    // ---------------------------------------------------------------- 1
    step(1, "the desktop creates a library; browsers A and B join with certificates");
    D = startDesktop("desk", ["--library", LIB, "--password", PW, "--create", "연결 끊기 스크랩북"]);
    check(await loaded(D), "desktop: library created", D.log.slice(-5));
    const d0 = await D.ms();
    check(d0 && d0.me && d0.me.length === 64, "desktop: has a member identity", d0);
    const D1 = await D.run({ cmd: "add", path: path.join(tmp, "d1.png") });
    const D2 = await D.run({ cmd: "add", path: path.join(tmp, "d2.png") });
    A = await openBrowser(profA);
    check(await joinByCode(A.t, await dCode(D), PW), "browser A joined");
    await D.run({ cmd: "pair_cancel" });
    B = await openBrowser(profB);
    check(await joinByCode(B.t, await dCode(D), PW), "browser B joined");
    await D.run({ cmd: "pair_cancel" });
    const [ma, mb] = [await mdbg(A.t), await mdbg(B.t)];
    check(ma.chain.length === 2 && ma.chain[0].cert.by === d0.me && ma.chain[1].cert.by === d0.me, "A: certified by the desktop (chain root → A)", ma.chain);
    check(mb.chain.length === 2 && mb.me !== ma.me, "B: certified too, its own member id");
    check(await until(async () => (await D.run({ cmd: "members" })).length === 3, 30000), "desktop: three members of epoch 0 (member records of A and B arrived)", await D.run({ cmd: "members" }));
    check(await conv(A.t, D) && await conv(B.t, D), "first sync: all equal");
    check(await A.t.until(`!!MB.rows && Object.values(MB.rows.rows).filter((r) => r.in).length === 3`, 20000), "A's 기기 tab knows the three members", await A.t.js(`MB.rows`));
    // Format v4: the id is bound to the root card's ML-DSA-87 public key (chain[0]),
    // the same computation the browser uses for its own library (step 10).
    check(await A.t.js(`L.store.lib.length === 53 && L.store.lib[0] === "s" && L.store.lib === HCore.call("member.bound_lib", { sign: MB.m.chain[0].sign })`) === true, "the desktop made a bound v4 library id");

    // ---------------------------------------------------------------- 2
    step(2, "A and the desktop add the same picture while apart: one merged entry");
    await A.t.js(`syncEnginesStop()`);
    const AX = await addPic(A.t, PICS.x.toString("base64"), "same.png");
    const DX = await D.run({ cmd: "add", path: path.join(tmp, "x.png") });
    await A.t.js(`syncStartEngine()`);
    check(await conv(A.t, D), "converged after A's reconnection");
    check(await A.t.until(`(() => { const it = itemById(followId(${J(AX)})); return it && it.members.length === 2; })()`, 20000), "A shows one entry of two records", await A.t.js(`itemById(followId(${J(AX)}))`));
    const MX = await A.t.js(`followId(${J(AX)})`);

    // ---------------------------------------------------------------- 3
    step(3, "A edits while offline (a rename and the merged entry), then is closed");
    await A.t.js(`syncEnginesStop()`);
    const logBefore = await A.t.js(`L.store.log.length`);
    await A.t.js(`patchItem(${J(D1)}, { name: "renamed by A offline" })`);
    await A.t.js(`patchItem(${J(MX)}, { star: 4 })`);
    const newLog = await A.t.js(`L.store.log.slice(${logBefore})`);
    check(newLog.filter((e) => e.field === "star").length === 2 && newLog.every((e) => e.op === "set" && (e.field === "star" || e.field === "name")), "A's log holds the rename and the star of both records of the merged entry, nothing else", newLog);
    await noErrors(A.t, "A");
    await closeBrowser(A);

    // ---------------------------------------------------------------- 4
    step(4, "the desktop disconnects B");
    const rid = await D.run({ cmd: "disconnect", member: mb.me });
    check(typeof rid === "string" && rid.length === 64, "desktop: issued a rekey", rid);
    check(await until(async () => { const s = await D.ms(); return s.epoch.n === 1 && !s.following; }, 30000), "desktop: in epoch 1", await D.ms());
    check(await B.t.until(`memberDebug().state === "removed"`, 60000), "B: removed", await mdbg(B.t));
    check(await B.t.until(`!!document.querySelector("#member-removed-sheet")`, 10000), "B: the removed screen", await B.t.js(`document.body.innerText.slice(0, 300)`));
    check(await B.t.js(`document.querySelector("#member-removed-sheet h3").textContent.includes("연결을 끊었습니다")`), "B: '○○에서 이 기기의 연결을 끊었습니다'");
    check(await B.t.js(`memberDebug().removed.by[0]`) === d0.me, "B: removed by the desktop's member");
    check(await B.t.js(`!document.querySelector("#member-removed-sheet #rm-repair") && document.querySelector("#rm-way-back").textContent.includes("'기기 추가'로 새로 연결")`), "B: no '다시 연결' (a disconnected identity cannot), told to erase and connect anew", await B.t.js(`document.querySelector("#member-removed-sheet").innerText`));
    await B.t.js(`closeAll()`);
    await B.t.js(`patchItem(${J(D2)}, { name: "written by B after its removal" })`);
    await wait(4000);
    check((await dItem(D, D2)).name !== "written by B after its removal", "desktop: B's later write did not arrive");
    check(await B.t.js(`SYNC.st.peers.every((p) => p.linger || p.sync === "hello")`) === true, "B: syncs with nobody (documents only)", await B.t.js(`SYNC.st.peers`));
    await B.t.js(`openDevices()`);
    check(await B.t.until(`!!document.querySelector("#member-removed #mb-keep")`, 10000) && await B.t.js(`!document.querySelector("#member-removed #mb-repair")`), "B: the 기기 page offers erase or keep, no '다시 연결'");
    await B.t.js(`document.querySelector("#member-removed #mb-keep").click()`);
    check(await B.t.until(`memberDebug().state === "" && !document.querySelector("#member-removed")`, 10000), "B: '이 기기의 사본으로 계속 쓰기' keeps its copy");
    await B.t.js(`closeAll()`);

    // ---------------------------------------------------------------- 5
    step(5, "A comes back: it follows, its offline edits survive");
    A = await openBrowser(profA);
    await A.t.go("/");
    check(await A.t.until(`!!L.store && memberDebug().epoch.n === 1 && !memberDebug().follow`, 90000), "A followed into epoch 1 (fresh replica, base, replay)", await mdbg(A.t));
    // G4: `<base>0<n>_<fp>`, the fingerprint of the epoch on its path
    check(await A.t.js(`/^[a-z2-9]+01_[a-km-np-z2-9]{16}$/.test(L.store.device) && L.store.device.endsWith("_" + L.store.fps[1])`), "A: a replica id of epoch 1", await A.t.js(`L.store.device`));
    check(await until(async () => (await dItem(D, D1) || {}).name === "renamed by A offline", 30000), "desktop: A's offline rename", await dItem(D, D1));
    check(await until(async () => { const s = await D.state(); return s.items.filter((i) => i.id === DX || i.id === AX || i.id === MX).some((i) => i.star === 4); }, 30000), "desktop: A's offline star on the merged entry", (await D.state()).items.filter((i) => i.id === DX || i.id === AX));
    check(await conv(A.t, D), "A and the desktop converge in epoch 1");
    check(await A.t.js(`itemById(${J(D2)}).name`) !== "written by B after its removal", "A: nothing B wrote after its removal");
    check(await A.t.js(`memberDebug().lingers.length === 1 && memberDebug().lingers[0][0].n === 0`), "A lingers in room 0", await A.t.js(`memberDebug().lingers`));
    check(await A.t.until(`!!MB.rows && Object.values(MB.rows.rows).filter((r) => r.in).length === 2`, 20000), "A: two members now (the desktop and A)", await A.t.js(`MB.rows`));
    await noErrors(A.t, "A");

    // ---------------------------------------------------------------- 6
    step(6, "a second desktop joins through A's offer and is a member");
    await A.t.js(`openAddDevice()`);
    check(await A.t.until(`!!document.querySelector("#add-device #pair-pw:not([hidden])")`, 30000) && await A.t.js(`!document.querySelector("#pair-code")`), "A: after a 연결 끊기 the password is asked before a code");
    await A.t.js(`document.querySelector("#pair-pass").value = "not the password"; document.querySelector("#pair-pass-ok").click()`);
    check(await A.t.until(`document.querySelector("#pair-err").textContent === t("비밀번호가 틀렸습니다") && !document.querySelector("#pair-pw").hidden`, 30000), "A: a wrong password is said at once", await A.t.js(`document.querySelector("#add-device").innerText`));
    await A.t.js(`document.querySelector("#pair-pass").value = ${J(PW)}; document.querySelector("#pair-pass-ok").click()`);
    check(await A.t.until(`!!document.querySelector("#pair-code")`, 30000), "A shows a code");
    check(await A.t.js(`!document.querySelector("#pair-restored-row").hidden && !document.querySelector("#pair-restored").checked`), "A: the restored-PC switch is there, off");
    const acode = await A.t.js(`document.querySelector("#pair-code").textContent`);
    E = startDesktop("desk2", ["--library", path.join(tmp, "desk2-lib"), "--password", PW, "--join", acode]);
    check(await loaded(E, 90000), "desktop 2 joined", (await E.state() || {}).start);
    await A.t.js(`closeAll()`);
    const e0 = await E.ms();
    check(e0.epoch.n === 1 && !e0.waiting && !e0.removed_by, "desktop 2: in epoch 1, a member (not waiting)", e0);
    check(await until(async () => (await D.run({ cmd: "members" })).length === 3, 30000), "desktop: three members (desktop 2's record arrived)", await D.run({ cmd: "members" }));
    check(await conv(A.t, E, 90000), "A and desktop 2 converge");

    // ---------------------------------------------------------------- 7
    step(7, "A disconnects desktop 2 from the device list");
    await A.t.js(`openDevices()`);
    check(await A.t.until(`!!document.querySelector('[data-disc="${e0.me}"]')`, 30000), "A: '연결 끊기' on desktop 2's row", await A.t.js(`document.querySelector("#dev-tab-list").innerText`));
    await A.t.js(`document.querySelector('[data-disc="${e0.me}"]').click()`);
    check(await A.t.until(`!!document.querySelector("#confirm-dialog #dlg-ok")`, 10000), "the confirmation opens");
    const dlg = await A.t.js(`document.querySelector("#confirm-dialog").innerText`);
    check(dlg.includes("되찾을 수 없습니다") && dlg.includes("자동으로 따라옵니다") && dlg.includes("폴더 비밀번호도 바꾸세요"), "the three statements of §13.8", dlg);
    await A.t.js(`document.querySelector("#confirm-dialog #dlg-ok").click()`);
    check(await A.t.until(`memberDebug().epoch.n === 2 && !memberDebug().follow`, 60000), "A: issued, in epoch 2", await mdbg(A.t));
    check(await A.t.until(`!DS.devices().some((d) => d.member === ${J(e0.me)})`, 20000), "A: the disconnected desktop is gone from the device list", await A.t.js(`DS.devices()`));
    check(await A.t.until(`!!document.querySelector("#member-after #mb-pass")`, 10000), "A: the shortcut to change the library password");
    check(await until(async () => (await D.ms()).epoch.n === 2, 60000), "desktop: followed A's rekey", await D.ms());
    check(await until(async () => !!(await E.ms()).removed_by, 60000), "desktop 2: removed", await E.ms());
    check(await conv(A.t, D), "A and the desktop converge in epoch 2");
    await noErrors(A.t, "A");

    // ---------------------------------------------------------------- 8
    step(8, "password changed in A in epoch 2: the desktop reopens with it, a new browser joins with it");
    // Desktop 3 (for the contest of step 9) joins now: off from here on, in epoch 2.
    // (Before the change: the desktop's join does not take the ring bundle of a later epoch.)
    const LIB3 = path.join(tmp, "desk3-lib");
    let C = startDesktop("desk3", ["--library", LIB3, "--password", PW, "--join", await dCode(D)]);
    check(await loaded(C, 90000), "desktop 3 joined before the competing rekeys", (await C.state() || {}).start);
    await D.run({ cmd: "pair_cancel" });
    check(await dconv(D, C), "desktop 3 converged in epoch 2");
    const cme = (await C.ms()).me;
    check(await until(async () => (await D.run({ cmd: "members" })).some((m) => m.id === cme), 30000), "desktop: desktop 3 is a member");
    await C.quit();
    const keysBefore = fs.readFileSync(path.join(LIB, "keys.json"), "utf8");
    await A.t.js(`changePassword(${J(PW)}, ${J(PW2)})`);
    check(await A.t.js(`L.keys.bundle.e === 2`), "A: the bundle is a ring of epoch 2", await A.t.js(`L.keys.bundle`));
    check(await conv(A.t, D), "the change reached the desktop");
    // Equal records are not enough: the desktop adopts the synced password bundle
    // into keys.json in its next refresh, a moment after the merge. Quitting
    // before that leaves the old password in keys.json (a faster relay
    // made the test quit inside that window).
    check(await until(() => fs.readFileSync(path.join(LIB, "keys.json"), "utf8") !== keysBefore, 30000), "desktop: adopted the new password bundle (keys.json)");
    await D.quit();
    D = startDesktop("desk", ["--library", LIB, "--password", PW2]);
    check(await loaded(D), "desktop: the new password opens epoch 2 (ring bundle)", (await D.state() || {}).start);
    check(await conv(A.t, D), "converged again");
    const profF = newProfile();
    const F = await openBrowser(profF);
    check(await joinByCode(F.t, await dCode(D), PW2), "browser F joined with the new password");
    await D.run({ cmd: "pair_cancel" });
    check(await F.t.js(`memberDebug().epoch.n === 2 && L.keys.epochs.length === 3`), "F: in epoch 2 with the keys of the path", await mdbg(F.t));
    check(await conv(F.t, D), "F converged");
    await closeBrowser(F);
    const profR = newProfile();
    const R = await openBrowser(profR);
    check(await joinByCode(R.t, await dCode(D), PW2), "browser R joined before the competing rekeys");
    await D.run({ cmd: "pair_cancel" });
    check(await conv(R.t, D), "R converged in epoch 2");
    await closeBrowser(R);

    // ---------------------------------------------------------------- 9
    step(9, "A and the desktop disconnect each other while apart: a contest, asked about, not decided by seniority");
    await A.t.js(`syncEnginesStop()`);
    const dme = (await D.ms()).me, ame = (await mdbg(A.t)).me, epoch2 = (await D.ms()).epoch;
    await A.t.js(`memberDisconnect([${J(dme)}])`);
    await D.run({ cmd: "disconnect", member: ame });
    check(await A.t.js(`memberDebug().epoch.n`) === 3, "A: on its own branch (epoch 3)");
    await A.t.js(`syncEnginesStop(); syncStartEngine()`);
    check(await A.t.until(`memberDebug().contested.length === 1 && !!memberDebug().contested[0].on`, 60000), "A: hears of the counter-rekey: a contest, A on its own side", await mdbg(A.t));
    const ac = (await mdbg(A.t)).contested[0];
    check(ac.at.id === epoch2.id && ac.sides.length === 2 && !ac.answered && (ac.sides.find((s) => s.this) || {}).doc === ac.on && !(ac.sides.find((s) => !s.this) || {}).open, "A: the two sides; the desktop's does not hold A", ac);
    check(await A.t.js(`memberDebug().state === "" && memberDebug().epoch.n === 3`), "A: not removed, stays in epoch 3", await mdbg(A.t));
    await A.t.js(`closeAll()`); // (the 기기 sheet of step 7)
    check(await A.t.until(`!!document.querySelector("#content #member-contest")`, 10000), "A: the band over the library");
    const band = await A.t.js(`(document.querySelector("#member-contest") || {}).innerText || ""`);
    check(band.includes("서로의 연결을 끊었습니다") && band.includes("(이 기기) 쪽을 따릅니다"), "A: the band says who and which side", band);
    check(await A.t.js(`[...document.querySelectorAll("#member-contest [data-contest]")].map((b) => b.dataset.contest).join()`) === "keep", "A: only '이대로' (it cannot switch)");
    await shot(A.t, "web-band");
    check(await until(async () => { const c = (await D.ms()).contested; return c.length === 1 && !!c[0].on; }, 60000), "desktop: the same contest, on its own side", await D.ms());
    const dms = await D.ms(), dc = dms.contested[0];
    check(dms.epoch.n === 3 && !dms.removed_by && !dc.answered && (dc.sides.find((s) => s.this) || {}).doc === dc.on, "desktop: not removed, stays on its branch", dms);
    await A.t.js(`patchItem(${J(D2)}, { name: "written on A's side" })`);
    await wait(4000);
    check((await dItem(D, D2)).name !== "written on A's side", "no records cross between the sides");
    await A.t.js(`document.querySelector('#member-contest [data-contest="keep"]').click()`);
    check(await A.t.until(`memberDebug().contested[0].answered && !document.querySelector("#member-contest")`, 15000), "A: '이대로' answers its own side and the band goes", await mdbg(A.t));
    await noErrors(A.t, "A");

    const dw = await deskWindow(D);
    check(await dw.t.until(`!!document.querySelector("#content #member-contest")`, 60000), "desktop's window: the band over the library", await dw.t.js(`document.body.innerText.slice(0, 400)`));
    await shot(dw.t, "desktop-band");
    await dw.t.js(`document.querySelector('#member-contest [data-contest="keep"]').click()`);
    check(await until(async () => (await D.ms()).contested[0].answered, 30000), "desktop's window: '이대로' reaches the program", await D.ms());
    check(await dw.t.until(`!document.querySelector("#member-contest")`, 15000), "desktop's window: the band goes");
    await noErrors(dw.t, "desktop's window");
    await dw.stop();

    C = startDesktop("desk3", ["--library", LIB3, "--password", PW]);
    check(await loaded(C), "desktop 3 comes back", (await C.state() || {}).start);
    check(await until(async () => { const c = (await C.ms()).contested; return c.length === 1 && !c[0].on && c[0].sides.every((s) => s.open); }, 90000), "desktop 3 (still in epoch 2): stopped at the contest, either side open", await C.ms());
    const cms = await C.ms();
    check(cms.epoch.n === 2 && !cms.removed_by && cms.contested[0].sides.length === 2, "desktop 3: not moved", cms);
    const refused = await C.cmd({ cmd: "disconnect", member: ame });
    check(!refused.ok && /골라|Choose which side/.test(refused.error), "desktop 3: disconnects nothing before it answers", refused);
    const cw = await deskWindow(C);
    check(await cw.t.until(`!!document.querySelector("#contest-dialog .contest-side")`, 60000), "desktop 3's window: the question", await cw.t.js(`document.body.innerText.slice(0, 400)`));
    const q = await cw.t.js(`document.querySelector("#contest-dialog").innerText`);
    check(q.includes("서로의 연결을 끊었습니다") && q.includes("지금 손에 있는 기기 쪽을 고르세요") && q.includes("기록을 주고받지 않습니다") && q.includes("연결"), "desktop 3's window: who, the warning, no sync until answered", q);
    check(await cw.t.js(`document.querySelectorAll("#contest-dialog .contest-side:not([disabled])").length`) === 2, "desktop 3's window: both sides can be chosen");
    await shot(cw.t, "desktop-question");
    await cw.t.js(`document.querySelector('#contest-dialog .contest-side[data-member="${dme}"]').click()`);
    check(await until(async () => { const s = await C.ms(); return s.epoch.id === dms.epoch.id && !s.following; }, 90000), "desktop 3: followed the desktop's side", await C.ms());
    check(await dconv(D, C), "desktop 3 and the desktop converge");
    check(await cw.t.until(`!document.querySelector("#contest-dialog") && !document.querySelector("#member-contest")`, 15000), "desktop 3's window: the question and the band are gone");
    await cw.t.js(`openDevices()`);
    check(await cw.t.until(`document.querySelectorAll('#devices [data-contest="switch"]').length === 1`, 30000), "desktop 3's 기기 page keeps the way to switch sides", await cw.t.js(`(document.querySelector("#devices") || {}).innerText`));
    await cw.t.js(`document.querySelector('#devices [data-contest="switch"]').click()`);
    check(await cw.t.until(`!!document.querySelector("#confirm-dialog") && document.querySelector("#confirm-dialog").innerText.includes("잃어버린 기기 쪽을 고르면")`, 10000), "switching warns first");
    await shot(cw.t, "desktop-switch");
    await noErrors(cw.t, "desktop 3's window");
    await cw.stop();
    await C.quit();
    await noErrors(B.t, "B");

    // ---------------------------------------------------------------- 11
    step(11, "a browser paired after the cut (by F, still in epoch 2) is admitted by the desktop's side, asked, and follows");
    await A.t.js(`syncEnginesStop()`); // only the desktop's side meets J
    let F2 = await openBrowser(profF, "window.GLEANASH_NOSYNC = true;");
    await F2.t.go("/");
    await F2.t.until("!!L.store && !!MB.m", 30000);
    check(await F2.t.js("memberDebug().epoch.n") === 2, "F (kept offline): still in epoch 2");
    const fcode = await showCode(F2.t, PW2);
    const Jb = await openBrowser(newProfile(), "window.GLEANASH_FOLLOW_TRACE = true;");
    check(await joinByCode(Jb.t, fcode, PW2), "browser J joined through F's code");
    const mj = await mdbg(Jb.t);
    check(mj.chain[mj.chain.length - 1].cert.epoch.n === 2, "J: certified for epoch 2 (after the cut of epoch 3)", mj.chain.map((c) => c.cert.epoch));
    check(await Jb.t.until(`!!document.querySelector("#contest-dialog .contest-side:not([disabled])")`, 90000), "J: admitted by the desktop (lingering in room 2) and asked", await mdbg(Jb.t));
    const mq = await mdbg(Jb.t), jc = mq.contested[0];
    check(mq.admits >= 1 && mq.epoch.n === 2 && !jc.on && jc.sides.find((s) => s.member === dme).open && !jc.sides.find((s) => s.member === ame).open, "J: holds its admission, not moved, only the desktop's side open", mq);
    check(await Jb.t.js(`document.querySelector('#contest-dialog .contest-side[data-member="${ame}"]').disabled`) === true, "J: A's side cannot be chosen");
    await shot(Jb.t, "web-question");
    await Jb.t.js(`document.querySelector('#contest-dialog .contest-side[data-member="${dme}"]').click()`);
    check(await Jb.t.until("memberDebug().epoch.n === 3 && !memberDebug().follow", 90000), "J: followed into epoch 3", await mdbg(Jb.t));
    check(await conv(Jb.t, D), "J and the desktop converge");
    await closeBrowser(F2);
    F2 = await openBrowser(profF, "window.GLEANASH_FOLLOW_TRACE = true;");
    await F2.t.go("/");
    check(await F2.t.until(`document.querySelectorAll("#contest-dialog .contest-side:not([disabled])").length === 2`, 90000), "F, online again, is asked", await mdbg(F2.t));
    await F2.t.js(`document.querySelector('#contest-dialog .contest-side[data-member="${dme}"]').click()`);
    const followed = check(await F2.t.until("curEpoch().n === 3 && !MB.m?.follow", 90000), "F follows the side it chose");
    if (!followed) await reportFollow(F2.t, Jb.t, D);
    const converged = check(await conv(F2.t, D), "F and the desktop converge");
    if (followed && (TRACE_FOLLOW || !converged)) await reportFollow(F2.t, Jb.t, D);
    await noErrors(Jb.t, "J");
    await noErrors(F2.t, "F");

    const win = (await D.ms()).epoch;
    const branches = await A.t.js("MB.m.rekeys.filter((doc) => doc.from.n === 2).map((doc) => ({ id: docId(doc), doc }))");
    const first = branches.find((b) => b.id !== win.id), winner = branches.find((b) => b.id === win.id);
    if (!first || !winner) throw new Error("missing one of the competing rekeys");
    const R2 = await openBrowser(profR, "window.GLEANASH_NOSYNC = true; window.GLEANASH_FOLLOW_TRACE = true;");
    await R2.t.go("/");
    if (check(await R2.t.until("!!L.store && !!MB.m && curEpoch().n === 2", 30000), "R: still in epoch 2 while offline")) {
      await checkOverlappingStarts(R2.t, Jb.t, D, first, winner);
      await noErrors(R2.t, "R");
    }
  }

  // ---------------------------------------------------------------- 10
  if (step(10, "browsers only: re-pair after the linger window")) {
    const G = await openBrowser(newProfile(), "window.GLEANASH_LINGER_MS = 4000;");
    await G.t.go("/");
    await G.t.until(`!!document.querySelector("#w-create")`);
    await G.t.js(`document.querySelector("#w-create").click()`);
    await G.t.js(`document.querySelector("#pw").value = ${J(PWG)}; document.querySelector("#pw2").value = ${J(PWG)}; document.querySelector("#lb").click()`);
    check(await G.t.until(`!!document.querySelector("#fab")`, 40000), "G created a library");
    check(await G.t.js(`L.store.lib.length === 53 && L.store.lib[0] === "s" && L.store.lib === HCore.call("member.bound_lib", { sign: MB.m.ident.signPub })`), "G: v4 bound library id");
    check(await G.t.js(`MB.m.ident.v === 4 && MB.m.ident.k.extractable === false && !!MB.m.ident.s && !("sk" in MB.m.ident) && !("sign" in MB.m.ident) && !("ecdh" in MB.m.ident)`), "G: v4 identity: seeds sealed under a non-extractable key, no other private key");
    const G1 = await addPic(G.t, PICS.g1.toString("base64"), "g1.png");
    const profH = newProfile();
    const join = async (prof) => {
      const X = await openBrowser(prof);
      const code = await showCode(G.t, PWG);
      check(await joinByCode(X.t, code, PWG), "joined G's library");
      await G.t.js(`closeAll()`);
      return X;
    };
    let H = await join(profH);
    const I = await join(newProfile());
    const gme = (await mdbg(G.t)).me, ime = (await mdbg(I.t)).me;
    check(await until(async () => (await mdbg(H.t)).chain.length === 2, 5000), "H: certified by G");
    await H.t.until(`!!itemById(${J(G1)})`, 30000);
    await H.t.js(`syncEnginesStop()`);
    await H.t.js(`patchItem(${J(G1)}, { annotation: "H's offline memo" })`);
    await closeBrowser(H);
    await G.t.until(`!!MB.rows && !!Object.values(MB.rows.rows).find((r) => r.member === ${J(ime)})`, 30000);
    // Someone who only saw the code (PROTOCOL §9.4): no library key, no password.
    const offerCode = async () => {
      // A sheet just closed is still in the page while it leaves: its old code is not the new offer's.
      await G.t.until(`!document.querySelector("#add-device")`, 30000);
      return showCode(G.t, PWG);
    };
    const roster = () => G.t.js(`(async () => ({ records: (await memberChains()).length, admits: MB.m.admits.length, members: Object.keys(await memberMembers()).length }))()`);
    const onlooker = async (repair) => {
      const code = await offerCode();
      const r = await G.t.js(`(async () => {
        const id = await newIdent();
        window.__onlooker = CM("member.id", { sign: id.signPub });
        const hello = ${repair} ? { ...helloKeys(id), repair: true, chain: [await rootCard(L.store.lib, id, 1)] } : helloKeys(id);
        try { await HNet.pairJoin({ relay: L.relay || GLEANASH_RELAY, code: HNet.normalizeCode(${J(code)}), hello }); return "served"; } catch (e) { return e.message; }
      })()`);
      await G.t.js(`closeAll()`);
      return { r, who: await G.t.js(`window.__onlooker`) };
    };
    const before = await roster();
    const forged = await onlooker(true);
    check(forged.r === "Protocol: the offering device refused this device", "onlooker: a re-pair without a library key is refused", forged.r);
    const early = await onlooker(false);
    check(early.r === "served", "onlooker: a pairing hello gets the bundle and goes away", early.r);
    await wait(1000);
    check(J(await roster()) === J(before), "onlooker: no member record, no admission", { before, after: await roster() });
    await G.t.js(`memberDisconnect([${J(ime)}])`);
    check(await G.t.js(`memberDebug().epoch.n`) === 1, "G disconnected I (epoch 1)");
    check(await G.t.js(`!Object.keys(MB.m.rekeys[MB.m.rekeys.length - 1].wraps).includes(${J(early.who)})`), "onlooker: the rekey wraps no key to it");
    check(await I.t.until(`memberDebug().state === "removed"`, 60000), "I: removed");
    const icode = await offerCode();
    const admitted = await G.t.js(`MB.m.admits.length`);
    const back = await I.t.js(`memberRepair(HNet.normalizeCode(${J(icode)})).then(() => "ok", (e) => e.message)`);
    check(back === (await I.t.js(`repairRemoved().message`)), "I: the disconnected device cannot re-pair, and is told so", back);
    check((await G.t.js(`MB.m.admits.length`)) === admitted, "G: no admission for I");
    await G.t.js(`closeAll()`);
    await noErrors(I.t, "I");
    await closeBrowser(I); // (a removed device still hands out the documents it holds in room 0)
    await wait(4500);
    await G.t.go("/"); // the linger window is over: G no longer joins room 0
    check(await G.t.until(`!!SYNC.engine && SYNC.lingers.length === 0`, 30000), "G: no lingering room after the window", await G.t.js(`memberDebug().lingers`));
    H = await openBrowser(profH);
    await H.t.go("/");
    await H.t.until(`!!L.store && !!MB.m`, 60000); // (opened by now, the library may take longer than the pause below on a loaded machine)
    await wait(6000);
    check(await H.t.js(`memberDebug().epoch.n === 0 && memberDebug().rekeys === 0`), "H: back after the window, still in epoch 0, heard of no rekey", await mdbg(H.t));
    const code = await showCode(G.t, PWG);
    const rp = await H.t.js(`memberRepair(HNet.normalizeCode(${J(code)})).then(() => "ok", (e) => "ERR " + e.message)`);
    check(rp === "ok", "H: re-paired by G's code", rp);
    check(await H.t.until(`memberDebug().epoch.n === 1 && !memberDebug().follow`, 90000), "H: admitted and followed into epoch 1", await mdbg(H.t));
    check(await G.t.until(`(itemById(${J(G1)}) || {}).annotation === "H's offline memo"`, 30000), "G: H's offline memo survived the follow");
    check(await H.t.until(`(() => { const a = L.store.info(); return a.digest === ${J(await G.t.js(`L.store.info().digest`))}; })()`, 30000) || await G.t.until(`L.store.info().digest === ${J(await H.t.js(`L.store.info().digest`))}`, 20000), "G and H converge");
    for (const x of [G, H]) await noErrors(x.t, "browser");
    void gme;
  }

  // ---------------------------------------------------------------- 12
  if (step(12, "browsers only: paired on a branch that loses: told to reconnect, admitted again")) {
    const profG = newProfile(), profH = newProfile(), profP = newProfile();
    let G = await openBrowser(profG);
    const reopen = async (prof, init) => { const X = await openBrowser(prof, init); await X.t.go("/"); await X.t.until(`!!L.store && !!MB.m && !!SYNC.engine`, 60000); return X; };
    await G.t.go("/");
    await G.t.until(`!!document.querySelector("#w-create")`);
    await G.t.js(`document.querySelector("#w-create").click()`);
    await G.t.js(`document.querySelector("#pw").value = ${J(PWG)}; document.querySelector("#pw2").value = ${J(PWG)}; document.querySelector("#lb").click()`);
    check(await G.t.until(`!!document.querySelector("#fab")`, 40000), "G created a library");
    const join = async (by, prof) => {
      const X = await openBrowser(prof);
      await by.t.until(`!document.querySelector("#add-device")`, 30000);
      check(await joinByCode(X.t, await showCode(by.t, PWG), PWG), "joined"); // (past a 연결 끊기: the password first)
      await by.t.js(`closeAll()`);
      return X;
    };
    let H = await join(G, profH);
    const I = await join(G, newProfile());
    const members = (X, n) => until(async () => (await X.t.js(`(async () => Object.keys(await memberMembers()).length)()`)) === n, 30000);
    check(await members(G, 3) && await members(H, 3), "G and H know G, H and I");
    const ime = (await mdbg(I.t)).me;
    await closeBrowser(I);
    await closeBrowser(G);
    // H, alone, disconnects I and pairs P on its branch.
    await H.t.js(`memberDisconnect([${J(ime)}])`);
    let P = await join(H, profP);
    const pme = (await mdbg(P.t)).me;
    check(await until(async () => (await H.t.js(`(async () => (await memberChains()).some((c) => cardId(lastOf(c)) === ${J(pme)}))()`)), 30000), "H: P's own member record arrived");
    await H.t.until(`(() => !memberDebug().follow)()`, 30000);
    await closeBrowser(P);
    await closeBrowser(H);
    // G, which heard nothing of it, disconnects I too: the root's rekey wins.
    G = await reopen(profG);
    await G.t.js(`memberDisconnect([${J(ime)}])`);
    const winner = await G.t.js(`MB.m.rekeys[0]`);
    check(await G.t.js(`memberDebug().epoch.n === 1 && MB.m.rekeys.length === 1`), "G: its own epoch 1");
    // P hears of G's rekey (alone, so that nobody admits it yet): told to wait, and to reconnect.
    P = await reopen(profP, "window.GLEANASH_LOST_BRANCH_MS = 1500;");
    check(await P.t.js(`memberDebug().state === ""`), "P: on H's branch, nothing to say yet");
    await P.t.js(`(async () => { syncEnginesStop(); await memberRun(async () => { await memberDocsArrived([${J(winner)}], []); await memberDecided(await decideHere()); }); })()`);
    check(await P.t.js(`memberDebug().state === "waiting" && DS.member().lostBranch && memberDebug().lingers.some(([e]) => !e.n)`), "P: waiting, and it will go into epoch 0's room", await mdbg(P.t));
    check(await P.t.until(`!!document.querySelector("#member-lost-sheet")`, 15000), "P: the screen to reconnect from another device");
    check(await P.t.js(`document.querySelector("#member-lost-sheet h3").textContent === t("다른 기기에서 다시 연결하세요") && !!document.querySelector("#lost-repair") && memberStatusText() === t("동기화 멈춤 · 다시 연결 필요")`), "P: its title, button and status line");
    await shot(P.t, "12-lost-branch");
    // H comes back: it moves to G's branch and admits P again.
    H = await reopen(profH);
    check(await H.t.until(`!memberDebug().follow && docId(${J(winner)}) === curEpoch().id`, 90000), "H: moved to G's branch", await mdbg(H.t));
    check(await H.t.until(`MB.m.admits.some((a) => cardId(lastOf(a.member)) === ${J(pme)} && a.epoch.id === curEpoch().id)`, 60000), "H: admitted P again", await mdbg(H.t));
    await P.t.js(`syncStartEngine()`);
    check(await P.t.until(`memberDebug().state === "" && !memberDebug().follow && docId(${J(winner)}) === curEpoch().id`, 90000), "P: followed into G's epoch", await mdbg(P.t));
    check(await P.t.until(`!document.querySelector("#member-lost-sheet")`, 15000), "P: the screen is gone");
    check(await until(async () => (await P.t.js(`L.store.info().digest`)) === (await G.t.js(`L.store.info().digest`)), 30000), "P and G converge");
    for (const x of [G, H, P]) await noErrors(x.t, "browser");
  }

  // ---------------------------------------------------------------- 13
  if (step(13, "temporary devices: 'disconnect all' is one rekey")) {
    const T = startDesktop("desk-temp", ["--library", path.join(tmp, "temp-lib"), "--password", PW, "--create", "temporary devices"]);
    check(await loaded(T), "desktop: library created", T.log.slice(-5));
    const join = async (what) => {
      const X = await openBrowser(newProfile());
      check(await joinByCode(X.t, await dCode(T), PW), what + " joined");
      await T.run({ cmd: "pair_cancel" });
      return X;
    };
    /** A device that connected `hours` ago on a public PC (the mark the public-PC session will write). */
    const publicPc = async (name, hours) => {
      const X = await join(name);
      const me = (await mdbg(X.t)).me;
      await X.t.js(`setDeviceTemp(Date.now() - ${hours} * 3600e3)`);
      check(await conv(X.t, T), name + ": its mark synced");
      return { X, me };
    };
    const shot = async (t, name) => {
      if (!SHOTS) return;
      await wait(600);
      fs.mkdirSync(SHOTS, { recursive: true });
      fs.writeFileSync(path.join(SHOTS, name + ".png"), Buffer.from((await t.s("Page.captureScreenshot", { format: "png" })).result.data, "base64"));
    };
    const G = await join("G");
    await G.t.s("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
    const p1 = await publicPc("PC1", 13), p2 = await publicPc("PC2", 30), fresh = await publicPc("PC3", 1), stays = await publicPc("PC4", 30);
    for (const p of [p1, p2, fresh]) await closeBrowser(p.X);
    const offered = `JSON.stringify(staleTempDevices(DS.devices(), Date.now()).map((d) => d.member).sort())`;
    check(await G.t.until(`${offered} === ${J(J([p1.me, p2.me].sort()))}`, 60000), "G: offered the two gone for over 12 hours (not the one of an hour ago, not the connected one)", await G.t.js(`DS.devices()`));
    await G.t.js(`openMoreSheet()`);
    check(await G.t.until(`document.querySelector("#more-sheet .temp-devices")?.dataset.count === "2"`, 10000), "G: the notice by the settings' device row");
    await shot(G.t, "temp-more");
    await G.t.js(`closeAll()`);
    await wait(500);
    await G.t.js(`openDevices()`);
    check(await G.t.until(`document.querySelector("#devices .temp-devices")?.dataset.count === "2"`, 10000), "G: the notice above the device list", await G.t.js(`document.querySelector("#devices-body")?.innerText`));
    check(await G.t.js(`document.querySelectorAll("#dev-tab-list .dev-temp").length`) === 4, "G: four rows marked temporary (not the desktop, not G)");
    await shot(G.t, "temp-list");
    await G.t.js(`document.querySelector("#devices [data-temp-disc]").click()`);
    check(await G.t.until(`!!document.querySelector("#confirm-dialog #dlg-ok")`, 10000), "the confirmation opens");
    const dlg = await G.t.js(`document.querySelector("#confirm-dialog").innerText`);
    check(dlg.includes("임시 기기 2대를 모두 연결 끊기") && dlg.includes("되찾을 수 없습니다") && !(await G.t.js(`!!document.querySelector("#dlg-toggle")`)), "it says how many and the statements of §13.8; they added nobody", dlg);
    await shot(G.t, "temp-confirm");
    await G.t.js(`document.querySelector("#confirm-dialog #dlg-ok").click()`);
    check(await G.t.until(`memberDebug().epoch.n === 1 && !memberDebug().follow`, 60000), "G: one rekey, epoch 1", await mdbg(G.t));
    check(await G.t.until(`!DS.devices().some((d) => d.member === ${J(p1.me)} || d.member === ${J(p2.me)}) && !document.querySelector("#devices .temp-devices")`, 20000), "G: both gone from the list, and the notice", await G.t.js(`DS.devices()`));
    check(await until(async () => (await T.ms()).epoch.n === 1, 60000), "desktop: followed", await T.ms());
    check(await until(async () => (await T.run({ cmd: "members" })).length === 4, 30000), "desktop: four members (itself, G, the two temporary ones left)", await T.run({ cmd: "members" }));
    check(await stays.X.t.until(`memberDebug().epoch.n === 1 && !memberDebug().follow`, 90000), "the connected temporary device followed", await mdbg(stays.X.t));
    check(await stays.X.t.until(`(HCore.call("merge.doc", { h: libH(), id: L.store.device }) || {}).temp > 0`, 30000), "…and its record under the new id is still temporary", await stays.X.t.js(`DS.devices()`));
    check(await until(async () => (await T.run({ cmd: "devices" })).some((d) => d.member === stays.me && d.temp > 0), 30000), "desktop: `devices` says it is temporary", await T.run({ cmd: "devices" }));
    // The desktop's own path (its screen sends this for "disconnect all").
    const p5 = await publicPc("PC5", 13), p6 = await publicPc("PC6", 13);
    for (const p of [p5, p6]) await closeBrowser(p.X);
    check(await until(async () => (await T.run({ cmd: "devices" })).filter((d) => (d.member === p5.me || d.member === p6.me) && d.temp > 0 && !d.connected).length === 2, 60000), "desktop: sees both as temporary and gone", await T.run({ cmd: "devices" }));
    await T.run({ cmd: "disconnect_members", members: [p5.me, p6.me] });
    check(await until(async () => { const s = await T.ms(); return s.epoch.n === 2 && !s.following; }, 30000), "desktop: one rekey for both, epoch 2", await T.ms());
    const left = (await T.run({ cmd: "members" })).map((m) => m.id);
    check(left.length === 4 && !left.includes(p5.me) && !left.includes(p6.me), "both are no members", left);
    await noErrors(G.t, "G");
    await noErrors(stays.X.t, "PC4");
  }

  // ---------------------------------------------------------------- 14
  if (step(14, "browsers only: a photo synced to a follower but not to the issuer is carried")) {
    const profC = newProfile(), profA = newProfile(), profB = newProfile(), profD = newProfile();
    const TRACE = "window.GLEANASH_FOLLOW_TRACE = 1;";
    const reopen = async (prof, init) => { const X = await openBrowser(prof, init); await X.t.go("/"); await X.t.until(`!!L.store && !!MB.m && !!SYNC.engine`, 60000); return X; };
    let C = await openBrowser(profC);
    await C.t.go("/");
    await C.t.until(`!!document.querySelector("#w-create")`);
    await C.t.js(`document.querySelector("#w-create").click()`);
    await C.t.js(`document.querySelector("#pw").value = ${J(PWG)}; document.querySelector("#pw2").value = ${J(PWG)}; document.querySelector("#lb").click()`);
    check(await C.t.until(`!!document.querySelector("#fab")`, 40000), "C created a library");
    const join = async (prof) => {
      const X = await openBrowser(prof);
      await C.t.until(`!document.querySelector("#add-device")`, 30000);
      check(await joinByCode(X.t, await showCode(C.t, PWG), PWG), "joined C's library");
      await C.t.js(`closeAll()`);
      return X;
    };
    let A = await join(profA), B = await join(profB), D = await join(profD);
    const members = (X, n) => until(async () => (await X.t.js(`(async () => Object.keys(await memberMembers()).length)()`)) === n, 30000);
    for (const X of [C, A, B, D]) check(await members(X, 4), "knows the four members");
    const ame = (await mdbg(A.t)).me;
    await closeBrowser(C);
    // A adds a photo; B and D get it, C (closed) does not.
    const P = await addPic(A.t, PICS.x.toString("base64"), "p.png");
    const pname = await A.t.js(`itemById(${J(P)}).name`);
    check(!!P && await B.t.until(`!!itemById(${J(P)})`, 30000) && await D.t.until(`!!itemById(${J(P)})`, 30000), "B and D got A's photo");
    // The checkpoints (`noteSeen` after a remote delta) are saved in the meta `seen`.
    check(await B.t.until(`(async () => { const s = await L.store.meta("seen"); return Array.isArray(s) && s.length > 0; })()`, 15000), "B: checkpoints saved in the meta 'seen'", await B.t.js(`L.store.meta("seen")`));
    // B's checkpoint from 20 minutes ago covers the photo (as one taken then would); D's are all recent.
    await B.t.js(`(async () => { L.store.seen = [[Date.now() - 20 * 60e3, L.store.info().v]]; await L.store.setMeta("seen", L.store.seen); })()`);
    for (const X of [A, B, D]) await noErrors(X.t, "before the cut");
    await closeBrowser(A); await closeBrowser(B); await closeBrowser(D);
    // C, alone, disconnects A.
    C = await reopen(profC);
    await C.t.js(`memberDisconnect([${J(ame)}])`);
    check(await C.t.js(`memberDebug().epoch.n === 1 && !itemById(${J(P)})`), "C: epoch 1, its base lacks the photo", await mdbg(C.t));
    await closeBrowser(C);
    // A, not knowing yet, adds a picture; B and D get it in room 0. (An edit of the photo by A now would replace
    // its pre-cut version on B: then nothing of it is carried, as core `carry::adopt` says.)
    A = await reopen(profA); B = await reopen(profB, TRACE); D = await reopen(profD, TRACE);
    check(await B.t.js(`(async () => (await L.store.seenList()).some(([t]) => t < Date.now() - 15 * 60e3))()`), "B: the old checkpoint read back from the meta 'seen'");
    const Z = await addPic(A.t, PICS.g1.toString("base64"), "z.png");
    check(!!Z && await B.t.until(`!!itemById(${J(Z)})`, 30000) && await D.t.until(`!!itemById(${J(Z)})`, 30000), "B and D got A's post-cut writes");
    await closeBrowser(A);
    // B's first `carry.adopt` fails with NeedOpen: `adoptEntries` opens and tries again.
    await B.t.js(`(() => { const call = HCore.call; window.__needOpen = 0; HCore.call = (op, a) => { if (op === "carry.adopt" && !window.__needOpen++) { const e = new Error("NeedOpen (test)"); e.code = "NeedOpen"; throw e; } return call(op, a); }; })()`);
    // C comes back: B and D hear the rekey in room 0 and follow.
    C = await reopen(profC);
    for (const [X, n] of [[B, "B"], [D, "D"]]) check(await X.t.until(`memberDebug().epoch.n === 1 && !memberDebug().follow`, 90000), `${n}: followed into epoch 1`, await mdbg(X.t));
    const adopted = (X) => X.t.js(`syncTrace.filter((e) => e.event === "follow_adopt" || e.event === "follow_adopt_failed")`);
    const bAd = await adopted(B), dAd = await adopted(D);
    check(J(bAd.map((e) => [e.event, e.n])) === J([["follow_adopt", 1]]), "B: carried one record", bAd);
    check(await B.t.js(`window.__needOpen`) === 2, "B: carry.adopt tried again after NeedOpen", await B.t.js(`window.__needOpen`));
    check(dAd.length === 0, "D: no checkpoint old enough, nothing carried", dAd);
    check(await B.t.until(`(itemById(${J(P)}) || {}).name === ${J(pname)}`, 30000), "B: the photo", await B.t.js(`itemById(${J(P)})`));
    check(await B.t.js(`!itemById(${J(Z)})`), "B: A's post-cut picture stays out");
    for (const [X, n] of [[C, "C"], [D, "D"]]) {
      check(await X.t.until(`(itemById(${J(P)}) || {}).name === ${J(pname)}`, 60000), `${n}: the photo arrived through B`);
      check(await X.t.js(`!itemById(${J(Z)})`), `${n}: no post-cut picture`);
    }
    const dig = (X) => X.t.js(`L.store.info().digest`);
    check(await until(async () => (await dig(B)) === (await dig(C)) && (await dig(D)) === (await dig(C)), 30000), "B, C and D converge");
    for (const X of [B, C, D]) await noErrors(X.t, "after the follow");
  }
} catch (e) {
  console.log("  FAIL exception: " + (e.stack || e));
  fails++;
} finally {
  for (const d of desktops) if (!d.exited) { try { await d.quit(); } catch (_) { killTree(d.p.pid); } }
  for (const b of [...browsers]) await b.close();
  srv.close();
  await relay.stop();
  await rmrf(tmp);
}
console.log(fails ? `${fails} FAILED` : "all checks passed");
process.exit(fails ? 1 : 0);
