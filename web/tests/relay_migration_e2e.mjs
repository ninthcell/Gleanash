// Moving a library to another relay, end to end (U8): the real desktop program twice
// (A, B: debug build, own profiles through GLEANASH_APPDATA, driven through the test-only control channel as relay_qr_e2e.mjs),
// the real built web app twice (C, D: headless Edge, shortened waits) and local relays R1 (the "official" one), R2, R3.
// One library, four members (a fifth joins at the very end). After every scenario the devices show the same vector and
// checksum, and at the end the last check repeats it for all five.
//
//  ① R1 → R2 while C is off: A moves, B and D follow, A and B stay on R1 (progress 3/4, C is the one missing); C is switched
//    on inside the deadline, finds A and B still on R1, follows the record to R2 → 4/4, one "all moved" toast on A and on B.
//  ③ R2 → R1 again (B changes it): everyone follows, 4/4, one more toast each.
//  ④ A → R2 and B → R3 at the same moment: one record wins everywhere (the merge is deterministic), the loser desktop and both
//    web pages end on the winner. Then A puts the library back on R1 (setup for ⑤).
//  ⑤ the official relay dies while C is off (this is also ②: a web page that was off is brought back with the relay QR):
//    R1's process is killed. A puts R2 in its settings: the pre-check passes and the save ends in under 5 s (no waiting for a
//    peer that cannot be reached). B gets A's relay link pasted into its relay field. D (page open) shows the notice and takes
//    the relay QR through its camera; C (page started only now) shows the notice after the wait and takes the same QR. The four
//    meet on R2 with one checksum, A and B show 4/4 and have left R1, one "all moved" toast on each.
//  ⑥ following over a direct connection: A and B open a direct connection (loopback), R2's process is killed, A puts R3 in its
//    settings, and B (nothing typed there) ends on R3 with the same checksum. C and D, left behind on R2, take the relay link.
//  A fifth device (a Go page, E) joins after every member has confirmed R3; the desktops would stay on the old relay for it
//    until it says which relay it is on. Checked: n/m shown meanwhile (printed), then gone, no second "all moved" toast, no other notice.
//  ⑦ is relay_qr_e2e.mjs, step 7 (the official relay dead while a device is added: a typed code ends in RelayDown, the link
//    pairs on R2); this script does not repeat it.
//
// Ports: --port .. --port+2 (relays R1..R3; wrangler's inspectors at +1000). Uses `cargo build -p gleanash-desktop` unless
// --desktop is given. DESK_LOG=1 prints the desktops' stderr.
//
//   node web/tests/relay_migration_e2e.mjs [browser.exe] [--port 8941] [--desktop path\to\gleanash-desktop.exe]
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
const PORT = +arg("port", 8941);
const PW = "relay migration e2e password";
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 900))); if (!ok) fails++; return ok; };
const until = async (fn, ms = 30000, step = 150) => { const end = Date.now() + ms; for (;;) { let v; try { v = await fn(); } catch (_) { v = false; } if (v) return v; if (Date.now() > end) return false; await wait(step); } };

// ---------------------------------------------------------------- pictures (PNG, written here)
const CRC = new Int32Array(256).map((_, n) => { let c = n; for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1; return c; });
const crc32 = (b) => { let c = -1; for (const x of b) c = CRC[(c ^ x) & 255] ^ (c >>> 8); return (c ^ -1) >>> 0; };
function png(w, h, seed) {
  const raw = Buffer.alloc((w * 3 + 1) * h);
  for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) { const o = y * (w * 3 + 1) + 1 + x * 3; raw[o] = (x * 255 / w + seed * 40) & 255; raw[o + 1] = (y * 255 / h) & 255; raw[o + 2] = (seed * 90 + x + y) & 255; }
  const chunk = (t, d) => { const len = Buffer.alloc(4); len.writeUInt32BE(d.length); const td = Buffer.concat([Buffer.from(t), d]); const c = Buffer.alloc(4); c.writeUInt32BE(crc32(td)); return Buffer.concat([len, td, c]); };
  const ihdr = Buffer.alloc(13); ihdr.writeUInt32BE(w, 0); ihdr.writeUInt32BE(h, 4); ihdr[8] = 8; ihdr[9] = 2;
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk("IHDR", ihdr), chunk("IDAT", zlib.deflateSync(raw)), chunk("IEND", Buffer.alloc(0))]);
}

// ---------------------------------------------------------------- setup
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-relaymove-"));
const OUT = path.join(tmp, "dist");
const R1 = `ws://127.0.0.1:${PORT}`, R2 = `ws://127.0.0.1:${PORT + 1}`, R3 = `ws://127.0.0.1:${PORT + 2}`;
const host = (u) => u.replace("ws://", "");
let DESK = arg("desktop", "");
if (!DESK) {
  const b = spawnSync("cargo", ["build", "-p", "gleanash-desktop"], { cwd: ROOT, encoding: "utf8" });
  if (b.status !== 0) { console.error(b.stderr); process.exit(1); }
  DESK = path.join(ROOT, "target", "debug", process.platform === "win32" ? "gleanash-desktop.exe" : "gleanash-desktop");
}
const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${OUT}`, `--relay=${R1}`], { encoding: "utf8" });
if (r.status !== 0) { console.error(r.stderr); process.exit(1); }
console.log("  " + r.stdout.trim());
{
  // The build's CSP allows only R1 as `ws://`; a deploy build allows any `wss:` (csp_relay.mjs), so R2 and R3 are added here.
  const f = path.join(OUT, "_headers");
  const h = fs.readFileSync(f, "utf8");
  if (!h.includes(`connect-src 'self' wss: ${R1}`)) { console.error("the build's CSP does not name the local relay"); process.exit(1); }
  fs.writeFileSync(f, h.replace(`connect-src 'self' wss: ${R1}`, `connect-src 'self' wss: ${R1} ${R2} ${R3}`));
}
const PICS = [];
for (let i = 1; i <= 8; i++) { const f = path.join(tmp, `p${i}.png`); fs.writeFileSync(f, png(200 + i * 20, 160 + i * 10, i)); PICS.push(f); }

// ---------------------------------------------------------------- the desktop program
const desktops = [];
function startDesktop(name, args) {
  const app = path.join(tmp, name + "-appdata");
  fs.mkdirSync(app, { recursive: true });
  fs.writeFileSync(path.join(app, "desktop-beta.json"), JSON.stringify({ tray_hint_shown: true }));
  const p = spawn(DESK, [...args, "--relay", R1, "--background"], { stdio: ["pipe", "pipe", "pipe"], windowsHide: true, env: { ...process.env, GLEANASH_APPDATA: app, GLEANASH_TEST_CONTROL: "1" } });
  const d = { kind: "desktop", name, p, events: [], waiting: new Map(), seq: 0, log: [], exited: false };
  p.on("exit", () => { d.exited = true; });
  readline.createInterface({ input: p.stdout }).on("line", (l) => {
    if (!l.startsWith("@")) return d.log.push(l);
    let m; try { m = JSON.parse(l.slice(1)); } catch (_) { return; }
    if (m.id != null && d.waiting.has(m.id)) { d.waiting.get(m.id)(m); d.waiting.delete(m.id); } else d.events.push(m);
  });
  readline.createInterface({ input: p.stderr }).on("line", (l) => { d.log.push(l); if (process.env.DESK_LOG) console.log(`    [${name}] ${l}`); });
  d.cmd = (c, ms = 60000) => new Promise((ok) => {
    const id = ++d.seq;
    const t = setTimeout(() => { d.waiting.delete(id); ok({ ok: false, error: "timeout: " + c.cmd }); }, ms);
    d.waiting.set(id, (m) => { clearTimeout(t); ok(m); });
    try { p.stdin.write(JSON.stringify({ v: 1, id, ...c }) + "\n"); } catch (e) { clearTimeout(t); ok({ ok: false, error: String(e) }); }
  });
  d.run = async (c, ms) => { const m = await d.cmd(c, ms); if (!m.ok) throw new Error(`${name} ${c.cmd}: ${m.error}`); return m.result; };
  d.state = async () => (await d.cmd({ cmd: "state" }, 10000)).result;
  d.settings = () => d.run({ cmd: "settings" }, 15000);
  /** Offer a device and wait for the code; returns { code, link }. */
  d.offer = async () => {
    await d.cmd({ cmd: "pair_cancel" });
    const from = d.events.length;
    await d.run({ cmd: "pair_offer" });
    const ev = await until(() => d.events.slice(from).find((e) => e.ev === "pair_code" || e.ev === "pair_failed"), 30000, 100);
    if (!ev || ev.ev !== "pair_code") throw new Error("no pair_code: " + JSON.stringify(ev));
    return { code: ev.code, link: ev.link, from };
  };
  /** The texts of the notices (events) so far that match `re`. */
  d.said = (re) => d.events.filter((e) => e.ev === "notice" && re.test(e.text)).length;
  d.quit = async () => {
    const answer = await d.cmd({ cmd: "quit" }, 5000);
    const exited = await until(() => d.exited, 20000);
    if (!exited) killTree(p.pid);
    check(answer.ok && exited && p.exitCode === 0, `${name}: quit cleanly`, { answer, exited, code: p.exitCode, log: d.log.slice(-8) });
  };
  desktops.push(d);
  return d;
}

// ---------------------------------------------------------------- relays and browsers
const relays = { 1: await startRelay({ port: PORT }), 2: await startRelay({ port: PORT + 1 }), 3: await startRelay({ port: PORT + 2 }) };
const srv = await serveDist(OUT);
const TIMES = { relayDown: 4000, relayWelcome: 8000, relayRetry: 6000 };
const browsers = new Set();
/** A phone for the page: touch, a camera showing `qrCanvas`, the shortened waits and a record of the toasts, before the page's own script. */
async function prepareTab(tab) {
  await tab.s("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  await tab.s("Emulation.setDeviceMetricsOverride", { width: 420, height: 860, deviceScaleFactor: 1, mobile: true });
  await tab.s("Page.addScriptToEvaluateOnNewDocument", { source: `globalThis.GLEANASH_RELAY_TIMES = ${JSON.stringify(TIMES)}; globalThis.__toasts = [];
    document.addEventListener("DOMContentLoaded", () => { const o = globalThis.toast; if (typeof o === "function") { globalThis.__toastRaw = o; globalThis.toast = (m, k) => { __toasts.push(String(m)); return o(m, k); }; } });` });
}
/** A web device: its own profile (kept when the browser is closed: `off()` / `on()` are "the phone is switched off and on"). */
function newWeb(name) {
  const w = { kind: "web", name, profile: fs.mkdtempSync(path.join(tmp, "profile-" + name + "-")), b: null, tab: null };
  w.on = async (url = "/") => {
    w.b = await browser({ exe: EXE, profile: w.profile, base: srv.base });
    browsers.add(w.b);
    w.tab = await w.b.tab();
    await prepareTab(w.tab);
    await w.tab.go(url);
    return w;
  };
  w.off = async () => { browsers.delete(w.b); await w.b.close(); w.b = w.tab = null; };
  /** A real page load (a changed hash alone would not run the start-up again). */
  w.reopen = async (url) => { await w.tab.s("Page.navigate", { url: "about:blank" }); await wait(300); await w.tab.go(url); };
  w.toasts = () => w.tab.js(`JSON.stringify(__toasts)`).then((s) => JSON.parse(s));
  w.relay = () => w.tab.js(`JSON.stringify({ relay: L.relay, want: L.relayWant, at: SYNC.relayAt, up: SYNC.relayUp, help: DS.sync().help, peers: SYNC.st ? SYNC.st.peers.map((p) => p.sync) : [] })`).then((s) => JSON.parse(s));
  return w;
}
const nav = { n: 0 };
const joinScreen = (tab) => tab.until(`document.querySelector("#lf") && document.querySelector("#lf").dataset.mode === "join"`, 15000);
const outcome = (tab, ms = 90000) => until(async () => tab.js(`!document.querySelector("#pw").hidden ? "pw" : (document.querySelector("#err").textContent ? "err" : "")`), ms, 200);
/** The camera: a canvas the test draws QR codes on. */
const cameraSetup = (tab) => tab.js(`(() => {
  window.qrCanvas = document.createElement("canvas"); qrCanvas.width = qrCanvas.height = 320;
  window.drawQr = (text) => {
    const qr = HQR.encode(text), ctx = qrCanvas.getContext("2d"), cell = Math.floor(320 / (qr.size + 8));
    ctx.fillStyle = "#fff"; ctx.fillRect(0, 0, 320, 320); ctx.fillStyle = "#000";
    qr.modules.forEach((row, y) => row.forEach((black, x) => { if (black) ctx.fillRect((x + 4) * cell, (y + 4) * cell, cell, cell); }));
  };
  qrCanvas.getContext("2d").fillStyle = "#fff"; qrCanvas.getContext("2d").fillRect(0, 0, 320, 320);
  navigator.mediaDevices.getUserMedia = async () => qrCanvas.captureStream();
  return true; })()`);
/** The sync sheet's notice → [QR scan] → the camera shows `text`. */
async function scan(tab, text) {
  await cameraSetup(tab);
  await tab.js(`closeAll(); openDevices(); true`);
  if (!(await tab.until(`!!document.querySelector("#relay-scan")`, 10000))) throw new Error("no [QR scan] button in the sheet");
  await tab.js(`document.querySelector("#relay-scan").click(); true`);
  if (!(await tab.until(`!!document.querySelector("#relay-scan-sheet") && !!document.querySelector("#relay-camera").srcObject`, 10000))) throw new Error("the camera did not open");
  await tab.js(`drawQr(${JSON.stringify(text)}); true`);
}
/** A web device joins through the desktop's pairing link. */
async function joinWeb(w, A) {
  const o = await A.offer();
  await w.on(`/?n=${++nav.n}#${o.link.split("#")[1]}`);
  if (!(await joinScreen(w.tab))) throw new Error(w.name + ": no join screen");
  await w.tab.js(`document.querySelector("#lb").click()`);
  if (await outcome(w.tab) !== "pw") throw new Error(w.name + ": " + await w.tab.js(`document.querySelector("#err").textContent`));
  await w.tab.js(`document.querySelector("#pw").value = ${JSON.stringify(PW)}; document.querySelector("#lb").click()`);
  if (!(await w.tab.until(`!!document.querySelector("#fab")`, 40000))) throw new Error(w.name + ": did not enter the library");
}

// ---------------------------------------------------------------- the four devices and what they say
const norm = (v) => JSON.stringify(Object.fromEntries(Object.entries(v || {}).sort()));
async function fp(d) {
  if (d.kind === "desktop") { const s = await d.state(); return s && s.v ? { v: norm(s.v), digest: s.digest, items: (s.items || []).length } : null; }
  const i = await d.tab.js(`(() => { const i = L.store.info(); return { v: i.v, digest: i.digest, items: (L.view && L.view.items ? L.view.items.length : -1) }; })()`);
  return i && i.v ? { v: norm(i.v), digest: i.digest, items: i.items } : null;
}
const same = (fps) => fps.every((f) => f && f.digest && f.digest === fps[0].digest && f.v === fps[0].v);
/** The devices (those switched on) show one vector and one checksum. */
async function converged(devs, what, ms = 90000) {
  let last = [];
  const ok = await until(async () => { last = []; for (const d of devs) last.push(await fp(d)); return same(last); }, ms, 300);
  return check(ok, `${what}: ${devs.map((d) => d.name).join(", ")} have the same vector and checksum`, devs.map((d, i) => [d.name, last[i] && last[i].digest]));
}
/** The relay the library lives on, as each desktop's settings and its engine say it. */
async function onRelay(devs, relay, what, ms = 90000) {
  let got = [];
  const ok = await until(async () => {
    got = [];
    for (const d of devs) {
      if (d.kind === "desktop") { const s = await d.settings(), st = await d.state(); got.push([d.name, s.relay, st.sync && st.sync.relay]); }
      else { const x = await d.relay(); got.push([d.name, x.relay, x.at, x.up]); }
    }
    return got.every((g) => g[1] === relay && (g[2] === relay) && (g[3] === undefined || g[3] === true));
  }, ms, 300);
  return check(ok, `${what}: ${devs.map((d) => d.name).join(", ")} are on ${host(relay)} (settings and engine)`, got);
}
/** A picture added on `d` reaches everyone. */
let pic = 0;
async function addPicture(d, devs, what) {
  const id = await d.run({ cmd: "add", path: PICS[pic++ % PICS.length] });
  const ok = await until(async () => {
    for (const x of devs) {
      if (x.kind === "desktop") { if (!((await x.state()).items || []).some((i) => i.id === id)) return false; }
      else if (!(await x.tab.js(`!!itemById(${JSON.stringify(id)})`))) return false;
    }
    return true;
  }, 90000, 300);
  check(ok, `${what}: a picture added on ${d.name} is on ${devs.map((x) => x.name).join(", ")}`);
}
const moveState = async (d) => (await d.settings()).relay_move;
const ALL_MOVED = /모든 기기가 새 릴레이로/;
const results = [];
let startFails = 0;
const begin = () => { startFails = fails; };
const end = (id, what, test) => results.push([id, what, test, fails === startFails ? "ok" : "FAIL"]);

setTimeout(() => { console.log("  FAIL watchdog: the script took more than 20 minutes"); process.exit(1); }, 20 * 60000).unref();
let A, B, C, D, E;
try {
  // ---------------------------------------------------------------- 0. the library on R1: two desktops, two web pages
  console.log("0: A creates the library on R1; B joins by its code, C and D by its link; direct connections off");
  A = startDesktop("A", ["--library", path.join(tmp, "A-lib"), "--password", PW, "--create", "Relay move"]);
  check(await until(async () => { const s = await A.state(); return s && s.loaded && s.open; }, 60000, 200), "A: library created and open");
  await A.run({ cmd: "add", path: PICS[pic++] });
  B = startDesktop("B", []);
  await until(async () => (await B.state()) !== undefined, 30000, 200);
  const oB = await A.offer();
  const joined = await B.cmd({ cmd: "join", dir: path.join(tmp, "B-lib"), code: oB.code, password: PW }, 120000);
  check(joined.ok, "B joined with the code", joined);
  check(await until(async () => { const s = await B.state(); return s && s.open; }, 60000, 200), "B: the library is open");
  for (const d of [A, B]) await d.run({ cmd: "set_settings", direct: false }, 60000);
  C = newWeb("C"); D = newWeb("D");
  await joinWeb(C, A);
  await joinWeb(D, A);
  check((await C.relay()).relay === R1 && (await D.relay()).relay === R1, "C and D are on R1");
  check(await until(async () => (await A.state()).sync.peers.length === 3 && (await B.state()).sync.peers.length === 3, 90000, 300), "every device sees the three others", [(await A.state()).sync.peers.length, (await B.state()).sync.peers.length]);
  await converged([A, B, C, D], "start");
  check((await A.settings()).direct === false && (await B.settings()).direct === false, "A and B have direct connections off");
  check((await A.state()).sync.peers.every((p) => !p.direct), "…and none is open");

  // ---------------------------------------------------------------- ① R1 → R2 while C is off
  console.log("① R1 → R2 while C is off; C is switched on inside the deadline and follows");
  begin();
  await C.off();
  let a0 = A.said(ALL_MOVED), b0 = B.said(ALL_MOVED);
  const t1 = Date.now();
  const s1 = await A.run({ cmd: "set_settings", relay: R2 }, 120000);
  check(Date.now() - t1 < 4500, "A saved R2 (the pre-check passed) without waiting for the peers", Date.now() - t1);
  check(!!s1.relay_move && s1.relay_move.total === 4, "A shows the move with the four members", s1.relay_move);
  await onRelay([A, B, D], R2, "①");
  await converged([A, B, D], "① three of four");
  check(await until(async () => { const m = await moveState(A); return m && m.moved === 3 && m.total === 4 && m.left.length === 1; }, 60000, 300), "A: 3/4, one device left (C)", await moveState(A));
  check(!!(await moveState(B)), "B: still waiting for C too");
  await addPicture(A, [B, D], "① while C is off");
  await C.on("/");
  check(await C.tab.until(`!!S.lib && !!SYNC.engine && !!L.view`, 40000), "C: switched on, the library opens", await C.relay());
  check(await until(async () => (await C.relay()).relay === R2, 60000, 300), "C finds A and B on R1, follows the record to R2", await C.relay());
  await onRelay([A, B, C, D], R2, "①");
  await converged([A, B, C, D], "①");
  check(await until(async () => (await moveState(A)) === null && (await moveState(B)) === null, 60000, 300), "A and B: 4/4, nothing left to wait for (they leave R1)", [await moveState(A), await moveState(B)]);
  check(await until(() => A.said(ALL_MOVED) === a0 + 1 && B.said(ALL_MOVED) === b0 + 1, 15000, 200), "one 'all devices moved' toast on A and one on B", [A.said(ALL_MOVED) - a0, B.said(ALL_MOVED) - b0]);
  end("①", "R1 → R2, C off then on", "relay_migration_e2e ①");

  // ---------------------------------------------------------------- ③ back to R1
  console.log("③ R2 → R1 again, changed on B");
  begin();
  a0 = A.said(ALL_MOVED); b0 = B.said(ALL_MOVED);
  const s3 = await B.run({ cmd: "set_settings", relay: R1 }, 120000);
    await onRelay([A, B, C, D], R1, "③");
  await converged([A, B, C, D], "③");
  check(await until(async () => (await moveState(A)) === null && (await moveState(B)) === null, 60000, 300), "A and B: 4/4 again", [await moveState(A), await moveState(B)]);
  check(await until(() => A.said(ALL_MOVED) === a0 + 1 && B.said(ALL_MOVED) === b0 + 1, 15000, 200), "one more toast each", [A.said(ALL_MOVED) - a0, B.said(ALL_MOVED) - b0]);
  await addPicture(B, [A, C, D], "③");
  end("③", "R2 → R1 back", "relay_migration_e2e ③");

  // ---------------------------------------------------------------- ④ two desktops change it at the same time
  console.log("④ A → R2 and B → R3 at the same moment");
  begin();
  const sets = await Promise.all([A.run({ cmd: "set_settings", relay: R2 }, 120000), B.run({ cmd: "set_settings", relay: R3 }, 120000)]);
    let W;
  check(await until(async () => { const a = (await A.settings()).relay, b = (await B.settings()).relay; if (a === b && (a === R2 || a === R3)) { W = a; return true; } return false; }, 90000, 300), "A and B end on the same relay (R2 or R3)", [(await A.settings()).relay, (await B.settings()).relay]);
  if (!W) throw new Error("A and B never agreed on a relay");
  console.log(`      the record that won names ${host(W)}; the loser's notices: A ${A.said(/같은 때에/)}, B ${B.said(/같은 때에/)}`);
  await onRelay([A, B, C, D], W, "④");
  await converged([A, B, C, D], "④");
  check(A.said(/같은 때에/) + B.said(/같은 때에/) <= 1, "at most one desktop (the loser) says it changed at the same time", [A.said(/같은 때에/), B.said(/같은 때에/)]);
  check(!(await A.state()).sync.diverged && !(await B.state()).sync.diverged, "no desktop is diverged");
  await addPicture(A, [B, C, D], "④");
  // Setup for ⑤: the library back on R1, everything confirmed.
  a0 = A.said(ALL_MOVED); b0 = B.said(ALL_MOVED);
  await A.run({ cmd: "set_settings", relay: R1 }, 120000);
  await onRelay([A, B, C, D], R1, "④ back on R1");
  await converged([A, B, C, D], "④ back on R1");
  check(await until(async () => (await moveState(A)) === null && (await moveState(B)) === null, 90000, 300), "A and B: everyone is on R1, nothing left to wait for", [await moveState(A), await moveState(B)]);
  end("④", "A → R2 ‖ B → R3, then back to R1", "relay_migration_e2e ④");

  if (process.env.E2E_UNTIL === "4") throw new Error("stopped after ④ (E2E_UNTIL=4, a debugging switch)");

  // ---------------------------------------------------------------- ⑤ + ② the official relay dies, C is off
  console.log("⑤ R1 is killed while C is off; A → R2, B gets A's link, D and C take the relay QR");
  begin();
  await addPicture(A, [B, C, D], "⑤ before");
  await C.off();
  a0 = A.said(ALL_MOVED); b0 = B.said(ALL_MOVED);
  const c0 = (await fp(A));
  await relays[1].stop();
  check(await until(async () => !(await D.relay()).up, 30000, 200), "D lost R1", await D.relay());
  const t5 = Date.now();
  await A.run({ cmd: "set_settings", relay: R2 }, 120000);
  const took = Date.now() - t5;
  // The answer comes at once; the engine restarts on R2 after the record had its moment to reach peers (up to 5 s): with nobody to reach, at once.
  check(took < 4500, `A: the pre-check passed and the save ended in ${(took / 1000).toFixed(1)} s`, took);
  const upOn2 = await until(async () => (await A.settings()).relay === R2 && (await A.state()).sync.relay === R2, 20000, 100);
  check(upOn2, `A: the engine is on R2 after ${((Date.now() - t5) / 1000).toFixed(1)} s (the restart on a dead relay, not a wait for peers)`, [(await A.settings()).relay, (await A.state()).sync.relay]);
  const linkA = (await A.settings()).relay_link;
  check(!!linkA && linkA.includes("#r=") && linkA.includes("&m=") && linkA.includes(encodeURIComponent(R2).replace(/%3A/g, ":")), "A's relay link names R2", linkA);
  await B.run({ cmd: "set_settings", relay: linkA }, 120000);
  await onRelay([A, B], R2, "⑤");
  await converged([A, B], "⑤ A and B on R2");
  check(await until(async () => { const m = await moveState(A); return m && m.moved === 2 && m.total === 4; }, 60000, 300), "A: 2/4 (C and D still on the dead R1)", await moveState(A));
  // D: the page is open; the notice shows after the wait; the relay QR is scanned.
  check(await until(async () => { const x = await D.relay(); return x.help && x.help.kind === "down"; }, 30000, 300), "D: after the wait, the notice 'can't reach the relay'", await D.relay());
  await scan(D.tab, linkA);
  check(await until(async () => { const x = await D.relay(); return x.relay === R2 && x.at === R2 && x.up; }, 60000, 300), "D took R2 from the QR", await D.relay());
  const tD = await D.toasts();
  check(tD.filter((m) => m === `릴레이를 받았습니다: ${host(R2)}`).length === 1, "D: one 'relay received' toast", tD);
  await converged([A, B, D], "⑤ D joined");
  check(await until(async () => { const m = await moveState(A); return m && m.moved === 3 && m.total === 4; }, 60000, 300), "A: 3/4 (only C left)", await moveState(A));
  // C: switched on only now (this is ②): the page starts on the dead R1.
  await C.on("/");
  check(await C.tab.until(`!!S.lib && !!SYNC.engine && !!L.view`, 40000), "C: switched on with R1 dead, the library opens");
  check(await until(async () => { const x = await C.relay(); return x.help && x.help.kind === "down"; }, 30000, 300), "C: after the wait, the notice 'can't reach the relay'", await C.relay());
  await scan(C.tab, linkA);
  check(await until(async () => { const x = await C.relay(); return x.relay === R2 && x.at === R2 && x.up; }, 60000, 300), "C took R2 from the QR", await C.relay());
  const tC = await C.toasts();
  check(tC.filter((m) => m === `릴레이를 받았습니다: ${host(R2)}`).length === 1, "C: one 'relay received' toast", tC);
  await onRelay([A, B, C, D], R2, "⑤");
  await converged([A, B, C, D], "⑤");
  check((await fp(A)).items >= c0.items + 0, "no item lost");
  check(await until(async () => (await moveState(A)) === null && (await moveState(B)) === null, 60000, 300), "A and B: 4/4, they stay on nothing but R2", [await moveState(A), await moveState(B)]);
  check(await until(() => A.said(ALL_MOVED) === a0 + 1 && B.said(ALL_MOVED) === b0 + 1, 15000, 200), "one 'all devices moved' toast on A and one on B", [A.said(ALL_MOVED) - a0, B.said(ALL_MOVED) - b0]);
  check(await until(async () => (await C.relay()).help === null && (await D.relay()).help === null, 20000, 300), "C and D: the notice is gone", [(await C.relay()).help, (await D.relay()).help]);
  await addPicture(B, [A, C, D], "⑤ after");
  end("⑤", "R1 killed, A → R2, B pastes the link, C and D scan", "relay_migration_e2e ⑤");
  end("②", "a web page that was off is brought back by the relay QR", "relay_migration_e2e ⑤ (C)");

  // ---------------------------------------------------------------- ⑥ following over the direct connection
  console.log("⑥ A and B are connected directly; R2 is killed; A → R3; B follows without being touched");
  begin();
  for (const d of [A, B]) await d.run({ cmd: "set_settings", direct: true }, 60000);
  const direct = async (d) => { const s = await d.state(); return s.sync && s.sync.peers.some((p) => p.kind === "desktop" && p.direct); };
  check(await until(async () => (await direct(A)) && (await direct(B)), 90000, 500), "A and B have a direct connection (loopback)", [(await A.state()).sync.peers, (await B.state()).sync.peers]);
  await converged([A, B, C, D], "⑥ before");
  await relays[2].stop();
  a0 = A.said(ALL_MOVED); b0 = B.said(ALL_MOVED);
  await wait(2500);
  check((await direct(A)) && (await direct(B)), "R2 is gone: the direct session stays");
  await A.run({ cmd: "set_settings", relay: R3 }, 120000);
    check(await until(async () => (await B.settings()).relay === R3, 60000, 300), "B (nothing typed on it) now has R3", (await B.settings()).relay);
  await onRelay([A, B], R3, "⑥");
  await converged([A, B], "⑥");
  const x = await A.run({ cmd: "add", path: PICS[pic++ % PICS.length] });
  check(await until(async () => ((await B.state()).items || []).some((i) => i.id === x), 60000, 300), "a picture added on A after the move reaches B");
  // C and D, still on the dead R2, take A's relay link (a link opened in the browser).
  const link6 = (await A.settings()).relay_link;
  for (const w of [C, D]) {
    console.log(`      ${w.name} before the link: ${JSON.stringify(await w.relay())}`);
    await w.reopen("/" + link6.slice(link6.indexOf("#")));
    check(await w.tab.until(`!!S.lib && !!SYNC.engine && !!L.view && L.relay === ${JSON.stringify(R3)}`, 40000), `${w.name}: the relay link opened in the browser puts the page on R3`, await w.relay());
  }
  await onRelay([A, B, C, D], R3, "⑥ all four");
  await converged([A, B, C, D], "⑥ all four");
  check(await until(async () => (await moveState(A)) === null && (await moveState(B)) === null, 60000, 300), "A and B: 4/4", [await moveState(A), await moveState(B)]);
  check(await until(() => A.said(ALL_MOVED) === a0 + 1 && B.said(ALL_MOVED) === b0 + 1, 15000, 200), "one 'all devices moved' toast on A and one on B", [A.said(ALL_MOVED) - a0, B.said(ALL_MOVED) - b0]);
  end("⑥", "direct: R2 killed, A → R3, B follows by itself", "relay_migration_e2e ⑥");

  // ---------------------------------------------------------------- a device that joins after everyone has moved
  console.log("late join: a new device joins after every member has confirmed R3: the desktops stay on the old relay for it until it is confirmed");
  begin();
  a0 = A.said(ALL_MOVED); b0 = B.said(ALL_MOVED);
  const notices0 = [A.events.filter((e) => e.ev === "notice").length, B.events.filter((e) => e.ev === "notice").length];
  E = newWeb("E");
  const seen = [];
  const wch = { stop: false };
  const watcher = (async () => { for (let i = 0; i < 400 && !wch.stop; i++) { try { const m = await moveState(A); seen.push(m ? `${m.moved}/${m.total}` : "-"); } catch (_) { /* busy */ } await wait(150); } })();
  await joinWeb(E, A);
  check(await until(async () => (await E.relay()).relay === R3 && (await E.relay()).up, 60000, 300), "E paired through the link's relay (R3)", await E.relay());
  check(await until(async () => (await moveState(A)) === null && (await moveState(B)) === null, 60000, 300), "A and B: nothing left to wait for once E has said which relay it is on", [await moveState(A), await moveState(B)]);
  wch.stop = true; await watcher;
  const shown = [...new Set(seen)];
  console.log(`      A's "devices on the new relay" over that time: ${shown.join(" ")}`);
  check(A.said(ALL_MOVED) === a0 && B.said(ALL_MOVED) === b0, "no second 'all moved' toast for the new device", [A.said(ALL_MOVED) - a0, B.said(ALL_MOVED) - b0]);
  check(A.events.filter((e) => e.ev === "notice").length === notices0[0] && B.events.filter((e) => e.ev === "notice").length === notices0[1], "no other notice on A or B", A.events.filter((e) => e.ev === "notice").slice(notices0[0]));
  check((await E.toasts()).length === 0, "E: no toast", await E.toasts());
  await converged([A, B, C, D, E], "late join");
  await addPicture(A, [B, C, D, E], "late join");
  end("late join", "new device after all confirmed", "relay_migration_e2e late join");

  // ---------------------------------------------------------------- the end
  console.log("the end: every device, one checksum");
  const finals = [];
  for (const d of [A, B, C, D, E]) finals.push([d.name, (await fp(d)).digest]);
  check(same(await Promise.all([A, B, C, D, E].map(fp))), "A, B, C, D and E show the same checksum", finals);
  for (const w of [C, D, E]) check(w.tab.errors.length === 0, `${w.name}: no script errors in the page`, w.tab.errors);
  await B.quit();
  await A.quit();
} catch (e) {
  console.log("  FAIL exception: " + (e.stack || e));
  fails++;
} finally {
  for (const d of desktops) if (!d.exited) killTree(d.p.pid);
  for (const b of browsers) await b.close().catch(() => {});
  srv.close();
  for (const rl of Object.values(relays)) await rl.stop().catch(() => {});
  await rmrf(tmp);
}
console.log("\nscenario | test | result");
for (const [id, what, test, res] of results) console.log(`${id} | ${what} (${test}) | ${res}`);
console.log("⑦ | official relay dead while a device is added (relay_qr_e2e.mjs, step 7; not repeated here) | -");
console.log(fails ? `\n${fails} FAILED` : "\nall checks passed");
process.exit(fails ? 1 : 0);
