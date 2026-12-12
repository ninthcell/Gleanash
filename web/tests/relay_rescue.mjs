// A Gleanash Go left without its relay is brought back:
// the app as built in headless Edge (a phone: touch input, a fake camera that shows the QR the test draws), a desktop-side peer
// (sync/examples/syncpeer.rs: the desktop's own store and sync driver) and local relays:
//   R1 the build's relay, which dies, R2 where the library goes (the peer is on it), R3 a closed port.
// The page's `connect-src` is `'self' wss:` plus R1; this test adds R2 and R3 to the served headers (a user's relay is wss:// and needs no line).
// The waits are shortened (`relayDown` 3 s for the 30 s, `relayWelcome` 3 s for the QR address's 30 s).
//
//  1. the page syncs with the peer on R1; no notice
//  2. R1 dies, the peer moves to R2: after the wait the sync sheet says "can't reach the relay" with [QR scan]; offline (`navigator.onLine`
//     false) says nothing; a connected-again page (welcome) loses it at once (checked at the end of 5)
//  3. scanning: another library's QR, a QR with a wrong `m`, and a QR that is no relay QR are refused (a line in the scan sheet);
//     `meta.relay` and the transport stay as they were
//  4. a QR of a dead address (R3): taken, one toast "relay received", then once "can't reach the relay from the QR", the page stays there
//     (no going back to the old relay, no second toast over several waits)
//  5. the QR of R2: taken ("relay received"), syncs with the peer, the notice is gone, `meta.relay` = R2. The library record still says
//     R1 and does not take the page back. Then the record goes to R2 (no toast), and to R3 (followed as always: moved, fell back to R2)
//  6. a relay link opened in the browser (`#j=<code>&r=…&m=…`) takes the page from R3 to R2; one with a wrong `m` changes nothing
//  7. the relay answers and no device was met for 7 days: the other notice, with the number of days; the peer returning ends it
//
// Screenshots of what a person sees (into --shots, default target/relay_rescue_shots): a notice 30 s, b notice 7 days, c toast after the
// QR, d refused QR, e toast for a dead address.
//
//   node web/tests/relay_rescue.mjs [browser.exe] [--port 8991] [--shots dir]   (uses port .. port+1 and their +1000 inspector ports; port+2 stays closed)
import { spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import readline from "node:readline";
import { startRelay } from "../../relay/test/dev.mjs";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, killTree, EDGE } from "./cdp.mjs";
import { loadCore, HCore, HCrypto, MiniSession } from "./core_harness.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const arg = (k, d) => { const i = argv.indexOf("--" + k); return i >= 0 ? argv[i + 1] : d; };
const PORT = +arg("port", 8991);
const PW = "relay rescue password";
const SHOTS = path.resolve(arg("shots", path.join(ROOT, "target", "relay_rescue_shots")));
fs.mkdirSync(SHOTS, { recursive: true });
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 700))); if (!ok) fails++; return ok; };
const until = async (fn, ms = 30000, step = 100) => { const end = Date.now() + ms; for (;;) { let v; try { v = await fn(); } catch (_) { v = false; } if (v) return v; if (Date.now() > end) return false; await wait(step); } };

// ---------------------------------------------------------------- build: app, syncpeer
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-relayrescue-"));
const OUT = path.join(tmp, "dist");
const R1 = `ws://127.0.0.1:${PORT}`, R2 = `ws://127.0.0.1:${PORT + 1}`, R3 = `ws://127.0.0.1:${PORT + 2}`;
let r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${OUT}`, `--relay=${R1}`], { encoding: "utf8" });
if (r.status !== 0) { console.error(r.stderr); process.exit(1); }
console.log("  " + r.stdout.trim());
const hp = path.join(OUT, "_headers");
const hdr = fs.readFileSync(hp, "utf8");
if (!hdr.includes(`connect-src 'self' wss: ${R1}`)) { console.error("unexpected connect-src in _headers"); process.exit(1); }
fs.writeFileSync(hp, hdr.replace(`connect-src 'self' wss: ${R1}`, `connect-src 'self' wss: ${R1} ${R2} ${R3}`));
r = spawnSync("cargo", ["build", "-p", "gleanash-sync", "--features", "native", "--release", "--example", "syncpeer"], { cwd: ROOT, encoding: "utf8" });
if (r.status !== 0) { console.error(r.stderr); process.exit(1); }
const SYNCPEER = path.join(ROOT, "target", "release", "examples", process.platform === "win32" ? "syncpeer.exe" : "syncpeer");

// ---------------------------------------------------------------- the library, made here as a desktop would
await loadCore();
const raw = HCrypto.random(32);
const DK_HEX = Buffer.from(raw).toString("hex");
const DK = await HCrypto.aesKey(raw);
const LIB = HCore.call("member.bound_lib", { sign: Buffer.alloc(2592, 7).toString("base64") });
const BUNDLE = { lib: LIB, relay: R1, ...(await HCrypto.newBundle(PW, raw.slice(), 2000)) };
const KEYS = { salt: BUNDLE.salt, iter: BUNDLE.iter, wrapped_dk: BUNDLE.wrapped_dk };
const scratch = HCore.call("replica.new", { lib: LIB, device: "scratch" }).h;
const sclock = HCore.call("clock.new", { device: "scratch" }).h;

class Peer {
  constructor(name) {
    this.name = name;
    this.p = spawn(SYNCPEER, [], { stdio: ["pipe", "pipe", "pipe"], windowsHide: true });
    this.seq = 0; this.wait = new Map();
    readline.createInterface({ input: this.p.stdout }).on("line", (l) => {
      let e; try { e = JSON.parse(l); } catch (_) { return; }
      const w = e.tag != null && this.wait.get(e.tag);
      if (w) { this.wait.delete(e.tag); w(e); }
    });
    readline.createInterface({ input: this.p.stderr }).on("line", (l) => { if (process.env.PEER_LOG) console.log(`    [${name} stderr] ${l}`); });
  }
  cmd(c, ms = 60000) {
    const tag = ++this.seq;
    return new Promise((res, rej) => {
      const timer = setTimeout(() => { this.wait.delete(tag); rej(new Error(`${this.name}: ${c.cmd} timed out`)); }, ms);
      this.wait.set(tag, (e) => { clearTimeout(timer); if (e.ev === "error") rej(new Error(`${this.name}: ${c.cmd}: ${e.error}`)); else res(e); });
      this.p.stdin.write(JSON.stringify({ ...c, tag }) + "\n");
    });
  }
  async stop() { try { await this.cmd({ cmd: "stop" }, 20000); } catch (_) { /* gone */ } await until(() => this.p.exitCode !== null, 5000); killTree(this.p.pid); }
}
const peers = [];
/** The desktop-side peer on `relay`; the same folder again is the same device. */
async function startPeer(relay) {
  const p = new Peer("desk");
  peers.push(p);
  const dir = path.join(tmp, "desk");
  const e = await p.cmd({ cmd: "open", dir: path.join(dir, "lib"), app: path.join(dir, "app"), lib: LIB, bundle: { salt: BUNDLE.salt, iter: BUNDLE.iter, wrapped_dk: BUNDLE.wrapped_dk }, dk: DK_HEX, relay, role: "archive", fetcher: false, instance: "inst-desk" });
  p.device = e.device;
  return p;
}
const sealOp = async (o) => ({ t: "put", id: o.id, kind: o.kind, v: await HCrypto.sealRecord(DK, o.kind, o.id, o.doc) });
async function peerWrite(p, make) {
  const snap = (await p.cmd({ cmd: "snapshot" })).snapshot;
  const h = HCore.call("replica.restore", { snapshot: snap }).h;
  try {
    const s = new MiniSession(h, DK, "desk-editor");
    await s.open();
    const out = make(h, s.clock);
    const ops = [];
    for (const o of [].concat(out)) ops.push(await sealOp(o));
    await p.cmd({ cmd: "commit", ops });
  } finally { HCore.call("obj.free", { h }); }
}
/** The library record's relay as the desktop writes it: `relay` and `relay_old`. */
const peerSetRelay = (p, relay, old) => peerWrite(p, (h, clock) => HCore.call("merge.edit_meta", { h, clock, now: Date.now(), id: "library", kind: "n", set: { relay, relay_old: old.map((url) => ({ url, until: Date.now() + 90 * 864e5 })) } }));

// ---------------------------------------------------------------- relays and the browser
const relays = [await startRelay({ port: PORT }), await startRelay({ port: PORT + 1 })]; // R3 (PORT + 2) has no relay
const srv = await serveDist(OUT);
const profiles = [];
let B, a, P;
const newBrowser = async () => { const pr = fs.mkdtempSync(path.join(tmp, "profile-")); profiles.push(pr); return browser({ exe: EXE, profile: pr, base: srv.base }); };
const TIMES = { relayDown: 3000, relayWelcome: 3000, relayRetry: 4000 };
/** Before the page's own script: the shortened waits, a record of the toasts, a switchable `navigator.onLine`, a camera that shows `qrCanvas`. */
const prepareTab = async (tab) => {
  await tab.s("Page.addScriptToEvaluateOnNewDocument", { source: `globalThis.GLEANASH_RELAY_TIMES = ${JSON.stringify(TIMES)}; globalThis.__toasts = []; globalThis.__online = true;
    Object.defineProperty(Navigator.prototype, "onLine", { get: () => globalThis.__online !== false, configurable: true });
    document.addEventListener("DOMContentLoaded", () => { const o = globalThis.toast; if (typeof o === "function") { globalThis.__toastRaw = o; globalThis.toast = (m, k) => { __toasts.push(String(m)); return o(m, k); }; } });` });
};
const toasts = (tab) => tab.js(`JSON.stringify(__toasts)`).then((s) => JSON.parse(s));
const relayState = (tab) => tab.js(`JSON.stringify({ relay: L.relay, want: L.relayWant, prev: L.relayPrev, at: SYNC.relayAt, up: SYNC.relayUp, over: L.relayQrOver, qr: L.relayQr, peers: SYNC.st ? SYNC.st.peers.map((p) => p.sync) : [], help: DS.sync().help })`).then((s) => JSON.parse(s));
const metaOf = (tab, key) => tab.js(`L.store.meta(${JSON.stringify(key)}).then((v) => JSON.stringify(v == null ? null : v))`).then((s) => JSON.parse(s));
const host = (u) => u.replace("ws://", "");
async function shot(tab, name, { toast: msg } = {}) {
  if (msg) await tab.js(`__toastRaw(${JSON.stringify(msg)}); true`); // a toast hides after 2.8 s: shown again with its recorded text
  await wait(450);
  const r = await tab.s("Page.captureScreenshot", { format: "png" });
  if (r.result && r.result.data) { fs.writeFileSync(path.join(SHOTS, name), Buffer.from(r.result.data, "base64")); console.log(`  shot ${path.join(SHOTS, name)}`); } else console.log("  no screenshot", name, r.error);
}
/** Open the app at `url` as a fresh load (a change of the hash alone would not reload the page). */
const reopen = async (tab, url) => { await tab.s("Page.navigate", { url: "about:blank" }); await wait(300); await tab.go(url); };
/** A relay QR/link text: `ok` (this library's key), `wrong` (the last character of `m` changed), `other` (another library's key). */
const linkFor = (tab, relay, mode = "ok") => tab.js(`(async () => {
  let psk = L.keys.psk;
  if (${JSON.stringify(mode)} === "other") psk = await crypto.subtle.importKey("raw", crypto.getRandomValues(new Uint8Array(48)), { name: "HMAC", hash: "SHA-384" }, false, ["sign"]);
  let p = await HNet.relayQrParams(${JSON.stringify(relay)}, psk);
  if (${JSON.stringify(mode)} === "wrong") p = p.slice(0, -1) + (p.endsWith("A") ? "B" : "A");
  return location.origin + "/#" + p; })()`);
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
/** The sync sheet's notice → [QR scan] → the camera shows `text`. Resolves once the QR was read (the sheet's state is the caller's to check). */
async function scan(tab, text) {
  await tab.js(`closeAll(); openDevices(); true`);
  if (!(await tab.until(`!!document.querySelector("#relay-scan")`, 10000))) throw new Error("no [QR scan] button in the sheet");
  await tab.js(`document.querySelector("#relay-scan").click(); true`);
  if (!(await tab.until(`!!document.querySelector("#relay-scan-sheet") && !!document.querySelector("#relay-camera").srcObject`, 10000))) throw new Error("the camera did not open");
  await tab.js(`drawQr(${JSON.stringify(text)}); true`);
}

try {
  // ---------------------------------------------------------------- 1. on R1 with the peer
  console.log("1: the page syncs with the peer on R1");
  P = await startPeer(R1);
  const lib0 = HCore.call("merge.edit_meta", { h: scratch, clock: sclock, now: Date.now(), id: "library", kind: "n", set: { name: "Relay rescue", keys: KEYS, relay: R1 } });
  await P.cmd({ cmd: "commit", ops: [await sealOp(lib0)] });
  B = await newBrowser();
  a = await B.tab();
  await a.s("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  await a.s("Emulation.setDeviceMetricsOverride", { width: 420, height: 860, deviceScaleFactor: 2, mobile: true });
  await prepareTab(a);
  await a.go("/");
  const joined = await a.js(`(async () => { if (!(await joinLibrary(${JSON.stringify(BUNDLE)}, ${JSON.stringify(PW)}))) return "wrong password"; enterLibrary(); return true; })()`);
  check(joined === true && (await a.until(`!!S.lib && !!SYNC.engine && !!L.view`, 30000)), "the page joined the library, engine running", joined);
  check(await a.until(`SYNC.st && SYNC.st.peers.some((p) => p.sync === "in_sync")`, 30000), "in sync with the peer on R1", await relayState(a));
  check(await a.until(`!!L.view.meta.library && L.view.meta.library.relay === ${JSON.stringify(R1)}`, 20000), "the library record (relay R1) has reached the page");
  let st = await relayState(a);
  check(st.help === null, "no relay notice while the relay answers", st);
  check(await a.js(`canScanPairCode()`) === true, "the page is a phone for the scanner (touch, camera API)");
  await cameraSetup(a);

  // ---------------------------------------------------------------- 2. R1 dies, the peer is on R2: the notice
  console.log("2: R1 dies; the peer moves to R2");
  await P.stop();
  await relays[0].stop();
  check(await a.until(`!SYNC.relayUp`, 20000), "the page lost R1", await relayState(a));
  check((await relayState(a)).help === null, "within the wait there is no notice yet", await relayState(a));
  P = await startPeer(R2);
  check(await a.until(`DS.sync().help && DS.sync().help.kind === "down"`, 30000), "after the wait the sync state says the relay cannot be reached", await relayState(a));
  const helpDown = await a.js(`JSON.stringify(DS.sync().help)`).then(JSON.parse);
  check(helpDown.host === host(R1), "…naming the relay", helpDown);
  await a.js(`openDevices(); true`);
  check(await a.until(`!!document.querySelector("#relay-help") && !!document.querySelector("#relay-scan")`, 10000), "the device sheet shows the notice and [QR scan]");
  const noticeText = await a.js(`document.querySelector("#relay-help").textContent`);
  check(noticeText.includes(host(R1)) && noticeText.includes("인터넷 연결을 확인하세요") && noticeText.includes("QR을 스캔하세요"), "the notice's words", noticeText);
  await shot(a, "a-notice-relay-down.png");
  // Offline: nothing but "offline".
  await a.js(`globalThis.__online = false; syncStatusChanged(); true`);
  check(await a.until(`!document.querySelector("#relay-help")`, 5000) && (await a.js(`DS.sync().help`)) === null, "offline (navigator.onLine false): no notice, the page only says offline", await relayState(a));
  await a.js(`globalThis.__online = true; syncStatusChanged(); true`);
  check(await a.until(`!!document.querySelector("#relay-help")`, 5000), "online again: the notice is back");
  await a.js(`closeAll(); true`); await wait(300);

  // ---------------------------------------------------------------- 3. refused QR codes
  console.log("3: QR codes that are refused");
  const before = await relayState(a);
  const refuse = async (what, text, line) => {
    await scan(a, text);
    check(await a.until(`!!document.querySelector("#relay-scan-err") && document.querySelector("#relay-scan-err").textContent !== ""`, 15000), `${what}: a line in the scan sheet`);
    const got = await a.js(`document.querySelector("#relay-scan-err").textContent`);
    check(got === line, `${what}: "${line}"`, got);
    const now = await relayState(a);
    check(now.relay === before.relay && now.want === before.want && now.at === before.at && (await metaOf(a, "relay")) === R1, `${what}: meta.relay and the transport stay on R1`, now);
    return got;
  };
  await refuse("another library's QR", await linkFor(a, R2, "other"), "이 스크랩북의 QR 코드가 아닙니다");
  await refuse("a QR with a wrong m", await linkFor(a, R2, "wrong"), "이 스크랩북의 QR 코드가 아닙니다");
  await shot(a, "d-qr-refused.png");
  await a.js(`closeAll(); true`); await wait(300);
  await scan(a, "https://example.com/#j=invalid");
  check(await a.until(`document.querySelector("#relay-scan-err").textContent.includes("동기화 설정에 있는 QR 코드")`, 15000), "a QR that is no relay QR: asked for the QR in sync settings, the camera stays open", await a.js(`document.querySelector("#relay-scan-err").textContent`));
  check((await relayState(a)).relay === R1, "…and nothing changed");
  await a.js(`closeAll(); true`); await wait(300);

  // ---------------------------------------------------------------- 4. a QR of a dead address
  console.log("4: a QR whose relay (R3) does not answer");
  await scan(a, await linkFor(a, R3));
  check(await a.until(`L.relay === ${JSON.stringify(R3)} && SYNC.relayAt === ${JSON.stringify(R3)}`, 20000), "the page took R3 from the QR and connects there", await relayState(a));
  st = await relayState(a);
  check(st.want === R3 && st.prev === "" && (await metaOf(a, "relay")) === R3 && (await metaOf(a, "relay_prev")) === "", "meta.relay = R3, nothing to fall back to", st);
  let t = await toasts(a);
  check(t.filter((m) => m === `릴레이를 받았습니다: ${host(R3)}`).length === 1, "one toast: relay received", t);
  check(await until(async () => (await toasts(a)).some((m) => m.includes("QR의 릴레이") && m.includes(host(R3))), 15000), "after the wait: one toast, can't reach the relay from the QR", await toasts(a));
  t = await toasts(a);
  await shot(a, "e-toast-qr-relay-unreachable.png", { toast: t.find((m) => m.includes("QR의 릴레이")) });
  await wait(2 * TIMES.relayWelcome + 1500); // several waits: no going back to R1, no second toast, no to and fro
  st = await relayState(a);
  t = await toasts(a);
  check(st.relay === R3 && st.at === R3 && st.prev === "", "the page stays on R3 (no going back to the old address)", st);
  check(t.filter((m) => m.includes("QR의 릴레이")).length === 1 && t.filter((m) => m.includes("옛 릴레이")).length === 0, "still one 'can't reach' toast, no fall-back toast", t);
  await a.js(`closeAll(); true`); await wait(300);

  // ---------------------------------------------------------------- 5. the QR of R2
  console.log("5: the QR of R2, where the peer is");
  await a.js(`globalThis.__toasts.length = 0; true`);
  // From before the scan on: R2 answers, so a "cannot reach R2" notice must not show at any moment (the notice of the dead R3 was
  // still published, with R2's name, until the next one-second tick).
  await a.js(`globalThis.__helpBad = []; clearInterval(globalThis.__helpProbe); globalThis.__helpProbe = setInterval(() => { try { const h = DS.sync().help; if (h && h.host === ${JSON.stringify(host(R2))}) __helpBad.push(JSON.stringify({ help: h, at: Math.round(performance.now()), relayAt: SYNC.relayAt })); } catch (_) {} }, 20); true`);
  await scan(a, await linkFor(a, R2));
  check(await a.until(`L.relay === ${JSON.stringify(R2)} && SYNC.relayAt === ${JSON.stringify(R2)}`, 20000), "the page took R2 from the QR", await relayState(a));
  t = await toasts(a);
  check(t.filter((m) => m === `릴레이를 받았습니다: ${host(R2)}`).length === 1, "one toast: relay received", t);
  await shot(a, "c-toast-relay-received.png", { toast: `릴레이를 받았습니다: ${host(R2)}` });
  check(await a.until(`SYNC.relayUp && SYNC.st && SYNC.st.peers.some((p) => p.sync === "in_sync")`, 40000), "the page and the peer sync on R2", await relayState(a));
  st = await relayState(a);
  check(st.help === null, "the notice is gone", st);
  const helpBad = await a.js(`clearInterval(globalThis.__helpProbe); JSON.stringify(__helpBad)`).then(JSON.parse);
  check(helpBad.length === 0, "…and it was not shown at any moment on the way (R2 answers)", helpBad.slice(0, 3));
  check((await metaOf(a, "relay")) === R2 && (await metaOf(a, "relay_qr")) !== null && String(await metaOf(a, "relay_qr")).startsWith(R1 + "|"), "stored: meta.relay = R2; meta.relay_qr names the record state it stands over (relay R1)", await metaOf(a, "relay_qr"));
  const recRelay = await a.js(`L.view.meta.library.relay`);
  check(recRelay === R1, "the library record still says R1 (the peer never changed it)", recRelay);
  await a.js(`refreshLib().then(() => true)`); await wait(800);
  st = await relayState(a);
  check(st.relay === R2 && st.want === R2 && st.at === R2, "a merge of the old record does not take the page back to R1", st);
  check(await a.until(`(L.view.meta[L.store.device] || {}).relay === ${JSON.stringify(R2)}`, 20000), "its first sync on R2 wrote the device record's relay (R2)");
  // The record catches up: R2, no toast. Then R3: followed as always (moved, no welcome, back to R2).
  await peerSetRelay(P, R2, [R1]);
  check(await a.until(`L.view.meta.library.relay === ${JSON.stringify(R2)}`, 30000), "the record now says R2");
  await wait(800);
  check((await toasts(a)).filter((m) => m.includes("릴레이")).length === 1, "…and nothing more is said (only the 'relay received')", await toasts(a));
  await peerSetRelay(P, R3, [R2, R1]);
  check(await a.until(`L.relayWant === ${JSON.stringify(R3)}`, 30000), "the record's new relay R3 is followed (what the record says later is not blocked by the QR)", await relayState(a));
  check(await a.until(`L.relay === ${JSON.stringify(R2)} && L.relayPrev === ${JSON.stringify(R2)}`, 20000), "…no welcome from R3: back on R2 as always", await relayState(a));
  await peerSetRelay(P, R2, [R3, R2, R1]);
  check(await a.until(`L.relayWant === ${JSON.stringify(R2)} && L.relayPrev === ""`, 30000), "the record goes back to R2: settled", await relayState(a));

  // ---------------------------------------------------------------- 6. a relay link opened in the browser
  console.log("6: a link opened in the browser");
  const keyNow = await a.js(`(() => { const lib = L.view.meta.library; return relayOfRecord(lib) + "|" + ((lib._h && lib._h.relay) || ""); })()`);
  const goodLink = await linkFor(a, R2), wrongLink = await linkFor(a, R2, "wrong");
  // Put the page on R3 as an earlier QR would have, standing over the record's present state.
  await a.js(`L.store.setMetas({ relay: ${JSON.stringify(R3)}, relay_prev: "", relay_retry: 0, relay_qr: ${JSON.stringify(keyNow)} }).then(() => true)`);
  await reopen(a, wrongLink.slice(wrongLink.indexOf("/#")));
  check(await a.until(`!!S.lib && !!SYNC.engine && !!L.view`, 30000), "reopened with a link whose m is wrong");
  await wait(1500);
  st = await relayState(a);
  check(st.relay === R3 && !(await a.js(`location.hash`)), "a wrong m changes nothing (still R3), the address bar is cleared", st);
  await reopen(a, goodLink.slice(goodLink.indexOf("/#")).replace("/#", "/#j=K7QM2XPA9RTD&"));
  check(await a.until(`!!S.lib && !!SYNC.engine && !!L.view && L.relay === ${JSON.stringify(R2)}`, 30000), "reopened with `#j=…&r=…&m=…`: the page is on R2", await relayState(a));
  check(await a.until(`SYNC.relayUp && SYNC.st && SYNC.st.peers.some((p) => p.sync === "in_sync")`, 40000), "and syncs with the peer there", await relayState(a));
  check((await metaOf(a, "relay")) === R2 && !(await a.js(`location.hash`)), "stored: meta.relay = R2; the address bar is cleared");
  // The same link again, on the relay the page has: quiet.
  await a.js(`globalThis.__toasts.length = 0; true`);
  await reopen(a, goodLink.slice(goodLink.indexOf("/#")));
  check(await a.until(`!!S.lib && !!SYNC.engine && !!L.view`, 30000), "reopened with the same link again");
  await wait(1200);
  check((await toasts(a)).filter((m) => m.includes("릴레이를 받았습니다")).length === 0 && (await relayState(a)).relay === R2, "a link for the relay the page is on says nothing", await toasts(a));
  await cameraSetup(a);

  // ---------------------------------------------------------------- 7. the relay answers, nobody was met for 7 days
  console.log("7: no device met for 7 days, the relay answers");
  await P.stop();
  check(await a.until(`SYNC.st && SYNC.st.peers.length === 0 && SYNC.relayUp`, 30000), "the peer left; the relay answers", await relayState(a));
  check((await relayState(a)).help === null, "right after: no notice");
  await a.js(`(async () => { L.peerSeen = Date.now() - 8 * 864e5; await L.store.setMeta("peer_seen", L.peerSeen); syncStatusSoon(0); return true; })()`);
  check(await a.until(`DS.sync().help && DS.sync().help.kind === "alone"`, 15000), "after 8 days the sync state says nobody was found", await relayState(a));
  check((await a.js(`DS.sync().help.days`)) === 8, "…and how many days", await a.js(`JSON.stringify(DS.sync().help)`));
  await a.js(`closeAll(); openDevices(); true`);
  check(await a.until(`!!document.querySelector("#relay-help") && document.querySelector("#relay-help").dataset.kind === "alone" && !!document.querySelector("#relay-scan")`, 10000), "the device sheet shows it with [QR scan]");
  const aloneText = await a.js(`document.querySelector("#relay-help").textContent`);
  check(aloneText.includes("8일 동안 찾지 못했습니다") && aloneText.includes("기기 추가"), "the 7-day words", aloneText);
  await shot(a, "b-notice-no-device-7-days.png");
  await a.js(`closeAll(); true`); await wait(300);
  P = await startPeer(R2);
  check(await a.until(`SYNC.st && SYNC.st.peers.some((p) => p.sync === "in_sync") && DS.sync().help === null`, 40000), "a device is met again: the notice is gone", await relayState(a));
  check(a.errors.length === 0, "no script errors in the page", a.errors);
} catch (e) {
  console.log("  FAIL  " + (e && e.stack || e));
  fails++;
} finally {
  if (B) await B.close();
  for (const p of peers) await p.stop();
  srv.close();
  for (const rl of relays) await rl.stop().catch(() => {});
  await rmrf(tmp);
}
console.log(fails ? `\n${fails} FAILED` : "\nall ok");
process.exit(fails ? 1 : 0);
