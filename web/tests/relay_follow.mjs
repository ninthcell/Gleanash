// Gleanash Go follows the library record's relay:
// the app as built in headless Edge, a desktop-side peer (sync/examples/syncpeer.rs, the desktop's own
// store and sync driver) and three local relays (relay/test/dev.mjs):
//   R1 the build's relay, R2 another relay, R3 a relay whose ALLOWED_ORIGINS refuses the page's origin.
// The page's `connect-src` is `'self' wss:` plus the build relay (ws://127.0.0.1 is plain ws); this test
// adds R2 and R3 to the served headers, as the TLS front of csp_relay.mjs would make them wss://.
//
//  1. the page is on R1 with the record's relay R1: no move, no toast; its first sync there writes
//     the device record's `relay`
//  2. the peer changes the record to R2 (`relay`, `relay_old`): the page moves to R2 (main connection and
//     lingering rooms follow `L.relay`), one toast, nothing again on a later merge; the peer (the desktop
//     stays on both relays; here it is restarted on R2) syncs there, the device record
//     says R2, `relay_prev` is gone; the device list marks a device whose record names the old relay
//  3. the record goes to R3, which refuses the origin: the page moves, gets no welcome, falls back to R2
//     (the waits are shortened here; the defaults are 30 s and 10 minutes), says so once, keeps syncing on R2,
//     and tries R3 again after the retry without a second toast; the fallback survives a reload (no wait on R3 at start)
//  4. the record goes back to R2: the page is on it already, the fallback and retry are dropped, no toast
//  5. the record goes to R4, a closed port: the page falls back to R2 once (one toast); then R2 dies as well:
//     after the wait the page goes to R4 and stays, with no more toasts and no going to and fro between the two
//  6. the old relay is already down when the record names R2: the page stays on the new address at once,
//     with no fall-back timer and no fall-back toast
//
// A busy machine must not change a result: every state is waited for until the page's move has ended (the toast is
// out and the stores are written), the relays the transport went to are recorded as they are set, and the next
// retry is far away while the fallback is looked at.
//
// Screenshots of what a person sees (Page.captureScreenshot, into --shots, default target/relay_follow_shots):
// the toast after moving with the record, the toast after falling back, and the device list's "On the old relay".
//
//   node web/tests/relay_follow.mjs [browser.exe] [--port 8881] [--shots dir]   (uses port .. port+2 and their +1000 inspector ports; port+3 stays closed)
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
const PORT = +arg("port", 8881);
const PW = "relay follow password";
// The wait for the new relay's welcome (30 s by default): long enough for a live local relay on a busy machine.
const WELCOME = 8000;
// A retry that does not come while the test looks at a fallback (the default is 10 minutes too).
const FAR = 600000;
const SHOTS = path.resolve(arg("shots", path.join(ROOT, "target", "relay_follow_shots")));
fs.mkdirSync(SHOTS, { recursive: true });
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 700))); if (!ok) fails++; return ok; };
const until = async (fn, ms = 30000, step = 100) => { const end = Date.now() + ms; for (;;) { let v; try { v = await fn(); } catch (_) { v = false; } if (v) return v; if (Date.now() > end) return false; await wait(step); } };

// ---------------------------------------------------------------- build: app, syncpeer
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-relayfollow-"));
const OUT = path.join(tmp, "dist");
const R1 = `ws://127.0.0.1:${PORT}`, R2 = `ws://127.0.0.1:${PORT + 1}`, R3 = `ws://127.0.0.1:${PORT + 2}`, R4 = `ws://127.0.0.1:${PORT + 3}`;
let r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${OUT}`, `--relay=${R1}`], { encoding: "utf8" });
if (r.status !== 0) { console.error(r.stderr); process.exit(1); }
console.log("  " + r.stdout.trim());
// R2, R3 and R4 are plain ws on this machine: add them to connect-src (a user's own relay is wss:// and needs no such line).
const hp = path.join(OUT, "_headers");
const hdr = fs.readFileSync(hp, "utf8");
if (!hdr.includes(`connect-src 'self' wss: ${R1}`)) { console.error("unexpected connect-src in _headers"); process.exit(1); }
fs.writeFileSync(hp, hdr.replace(`connect-src 'self' wss: ${R1}`, `connect-src 'self' wss: ${R1} ${R2} ${R3} ${R4}`));
r = spawnSync("cargo", ["build", "-p", "gleanash-sync", "--features", "native", "--release", "--example", "syncpeer"], { cwd: ROOT, encoding: "utf8" });
if (r.status !== 0) { console.error(r.stderr); process.exit(1); }
const SYNCPEER = path.join(ROOT, "target", "release", "examples", process.platform === "win32" ? "syncpeer.exe" : "syncpeer");

// ---------------------------------------------------------------- the library, made here as a desktop would
await loadCore();
const raw = HCrypto.random(32);
const DK_HEX = Buffer.from(raw).toString("hex");
const DK = await HCrypto.aesKey(raw.slice());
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
/** The desktop-side peer on `relay`; the same folder again is the same device (a clean stop keeps its id). */
async function startPeer(relay) {
  const p = new Peer("desk");
  peers.push(p);
  const dir = path.join(tmp, "desk");
  const e = await p.cmd({ cmd: "open", dir: path.join(dir, "lib"), app: path.join(dir, "app"), lib: LIB, bundle: { salt: BUNDLE.salt, iter: BUNDLE.iter, wrapped_dk: BUNDLE.wrapped_dk }, dk: DK_HEX, relay, role: "archive", fetcher: false, instance: "inst-desk" });
  p.device = e.device;
  return p;
}
const sealOp = async (o) => ({ t: "put", id: o.id, kind: o.kind, v: await HCrypto.sealRecord(DK, o.kind, o.id, o.doc) });
/** The peer's replica opened here, to make an edit the way the desktop does (sealed, committed on the peer). */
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
/** The peer's device record (the desktop's), with the `relay` it says it is on. */
const peerDeviceRecord = (p, relay) => peerWrite(p, (h, clock) => HCore.call("merge.edit_meta", { h, clock, now: Date.now(), id: p.device, kind: "d", device: { name: "Test desktop", kind: "desktop", role: "archive", created: 1 }, set: { relay } }));

// ---------------------------------------------------------------- relays and the browser
const relays = [
  await startRelay({ port: PORT }),
  await startRelay({ port: PORT + 1 }),
  await startRelay({ port: PORT + 2, vars: { ALLOWED_ORIGINS: "https://not-the-gleanash-origin.invalid" } }),
];  // (PORT + 3, R4, has no relay)
const srv = await serveDist(OUT);
const profiles = [];
let B, a, P;
const newBrowser = async () => { const pr = fs.mkdtempSync(path.join(tmp, "profile-")); profiles.push(pr); return browser({ exe: EXE, profile: pr, base: srv.base }); };
/** Before the page's own script: the shortened waits (the defaults are 30 s and 10 minutes) and a record of the toasts. */
const prepareTab = async (tab, times) => {
  await tab.s("Page.addScriptToEvaluateOnNewDocument", { source: `globalThis.GLEANASH_RELAY_TIMES = ${JSON.stringify(times)}; globalThis.__toasts = [];
    document.addEventListener("DOMContentLoaded", () => { const o = globalThis.toast; if (typeof o === "function") { globalThis.__toastRaw = o; globalThis.toast = (m, k) => { __toasts.push(String(m)); return o(m, k); }; } });` });
};
/** From now on `__at` lists every relay the transport is set to, starting with the one it is on (a sampler would be late). */
const recordRelays = (tab) => tab.js(`(() => { let at = SYNC.relayAt; globalThis.__at = [at];
  Object.defineProperty(SYNC, "relayAt", { configurable: true, enumerable: true, get: () => at, set: (v) => { if (v !== at) globalThis.__at.push(v); at = v; } }); })()`);
const toasts = (tab) => tab.js(`JSON.stringify(__toasts)`).then((s) => JSON.parse(s));
const relayState = (tab) => tab.js(`JSON.stringify({ relay: L.relay, want: L.relayWant, prev: L.relayPrev, at: SYNC.relayAt, up: SYNC.relayUp, peers: SYNC.st ? SYNC.st.peers.map((p) => p.sync) : [] })`).then((s) => JSON.parse(s));
const metaOf = (tab, key) => tab.js(`L.store.meta(${JSON.stringify(key)}).then((v) => JSON.stringify(v == null ? null : v))`).then((s) => JSON.parse(s));
/** Wait until the stored meta holds `want`: the page writes it a moment after its own state changes. */
const stored = (tab, want, ms = 20000) => until(async () => { for (const [k, v] of Object.entries(want)) if ((await metaOf(tab, k)) !== v) return false; return true; }, ms);
/** The page's transport has moved to `relay`: by then the move is stored and told (syncConnect comes last). */
const movedTo = (relay) => `L.relayWant === ${JSON.stringify(relay)} && SYNC.relayAt === ${JSON.stringify(relay)}`;
/** The page as it is now, as a PNG in SHOTS. A toast is shown again with its recorded text first (it hides after 2.8 s). */
async function shot(tab, name, { toast: msg, sheet } = {}) {
  if (msg) await tab.js(`__toastRaw(${JSON.stringify(msg)}); true`); // not through the recorder
  if (sheet) await tab.js(`${sheet}; true`);
  await wait(450);
  const r = await tab.s("Page.captureScreenshot", { format: "png" });
  if (r.result && r.result.data) { fs.writeFileSync(path.join(SHOTS, name), Buffer.from(r.result.data, "base64")); console.log(`  shot ${path.join(SHOTS, name)}`); } else console.log("  no screenshot", name, r.error);
}
const host = (u) => u.replace("ws://", "");
const moved = (list, relay) => list.filter((m) => m.includes(host(relay)) && m.includes("이 기기도 옮겼습니다"));
const failed = (list) => list.filter((m) => m.includes("연결할 수 없어 옛 릴레이로"));

try {
  // ---------------------------------------------------------------- 1. on R1: nothing moves, the device record says R1
  console.log("1: the page joins on R1; the record's relay is R1");
  P = await startPeer(R1);
  const lib0 = HCore.call("merge.edit_meta", { h: scratch, clock: sclock, now: Date.now(), id: "library", kind: "n", set: { name: "Relay follow", keys: KEYS, relay: R1 } });
  await P.cmd({ cmd: "commit", ops: [await sealOp(lib0)] });
  B = await newBrowser();
  a = await B.tab();
  // Short waits for the whole test (the defaults are 30 s and 10 minutes). The retry is long: step 3 brings it on itself.
  await prepareTab(a, { relayWelcome: WELCOME, relayRetry: FAR });
  await a.go("/");
  const joined = await a.js(`(async () => { if (!(await joinLibrary(${JSON.stringify(BUNDLE)}, ${JSON.stringify(PW)}))) return "wrong password"; enterLibrary(); return true; })()`);
  check(joined === true && (await a.until(`!!S.lib && !!SYNC.engine && !!L.view`, 30000)), "the page joined the library, engine running", joined);
  check(await a.until(`SYNC.st && SYNC.st.peers.some((p) => p.sync === "in_sync")`, 30000), "in sync with the desktop peer on R1", await relayState(a));
  let st = await relayState(a);
  check(st.relay === R1 && st.want === R1 && st.prev === "" && st.at === R1, "L.relay = R1 (the record's), nothing to fall back to", st);
  const dev = await a.js(`L.store.device`);
  check(await a.until(`(L.view.meta[L.store.device] || {}).relay === ${JSON.stringify(R1)}`, 20000), "its first sync wrote the device record's `relay` (R1)", await a.js(`JSON.stringify({ relay: (L.view.meta[L.store.device] || {}).relay, memo: L.relayDevMemo, busy: L.relayDevBusy, st: SYNC.st && SYNC.st.peers.map((p) => p.sync), up: SYNC.relayUp, at: SYNC.relayAt, r: L.relay, leader: L.store.leader })`));
  check((await toasts(a)).filter((m) => m.includes("릴레이")).length === 0, "no relay toast: nothing moved", await toasts(a));
  const defaults = await a.js(`(() => { const g = globalThis.GLEANASH_RELAY_TIMES; globalThis.GLEANASH_RELAY_TIMES = undefined; const o = JSON.stringify(syncRelayTimes()); globalThis.GLEANASH_RELAY_TIMES = g; return o; })()`);
  check(defaults === JSON.stringify({ welcome: 30000, retry: 600000 }), "without the test knobs: welcome within 30 s, retry every 10 minutes", defaults);

  // ---------------------------------------------------------------- 2. the record goes to R2
  console.log("2: another device changes the record's relay to R2");
  await peerSetRelay(P, R2, [R1]);
  check(await a.until(movedTo(R2), 30000), "the page merged the record and wants R2", await relayState(a));
  st = await relayState(a);
  check(st.relay === R2 && st.prev === R1 && st.at === R2, "it moved: transport on R2, R1 kept as relay_prev", st);
  check(await stored(a, { relay: R2, relay_prev: R1 }), "stored: meta.relay = R2, meta.relay_prev = R1");
  let t = await toasts(a);
  check(moved(t, R2).length === 1, "one toast: another device changed the relay to R2 and this one moved too", t);
  await shot(a, "a-toast-moved.png", { toast: t.find((m) => m.includes("이 기기도 옮겼습니다")) });
  check(!!(await metaOf(a, "relay_noticed")), "relay_noticed recorded (<relay>|<stamp>)", await metaOf(a, "relay_noticed"));
  // The desktop is on both relays in the finished design (U3); here it is restarted on R2.
  await P.stop();
  P = await startPeer(R2);
  check(await a.until(`SYNC.relayUp && SYNC.st && SYNC.st.peers.some((p) => p.sync === "in_sync")`, 40000), "the page and the peer sync on R2", await relayState(a));
  check(await a.until(`(L.view.meta[L.store.device] || {}).relay === ${JSON.stringify(R2)}`, 20000), "the first sync on R2 wrote the device record's `relay` (R2)", await a.js(`JSON.stringify({ relay: (L.view.meta[L.store.device] || {}).relay, memo: L.relayDevMemo, busy: L.relayDevBusy, st: SYNC.st && SYNC.st.peers.map((p) => p.sync), up: SYNC.relayUp, at: SYNC.relayAt, r: L.relay, leader: L.store.leader })`));
  check((await a.until(`L.relayPrev === ""`, 20000)) && (await stored(a, { relay_prev: "" })), "and dropped relay_prev", await relayState(a));
  // The peer sees the page's device record (relay R2).
  const peerSees = await until(async () => {
    const snap = (await P.cmd({ cmd: "snapshot" })).snapshot;
    const h = HCore.call("replica.restore", { snapshot: snap }).h;
    try { const s = new MiniSession(h, DK, "desk-viewer"); const v = await s.view(); return (v.meta[dev] || {}).relay === R2; } finally { HCore.call("obj.free", { h }); }
  }, 20000, 300);
  check(peerSees, "the desktop side reads the page's device record: relay R2");
  // The lingering rooms (old key epochs) go to L.relay as well: none here, so only the shape is checked.
  check(await a.js(`typeof syncReconnectLingers === "function" && SYNC.lingers.every((l) => l.k && l.up instanceof Set)`), "lingering rooms keep their key and peers for a reconnect");
  // Device list: the desktop's record says R1 (it has not moved), then R2.
  await peerDeviceRecord(P, R1);
  check(await a.until(`(L.view.meta[${JSON.stringify(P.device)}] || {}).relay === ${JSON.stringify(R1)}`, 20000), "the desktop's device record (relay R1) reached the page");
  const rows1 = await a.js(`JSON.stringify(DS.devices().map((d) => ({ id: d.id, this: !!d.this, old: relayDeviceOld(d), html: deviceRowHtml(d).includes("옛 릴레이에 있음") })))`).then(JSON.parse);
  const deskRow = rows1.find((x) => x.id === P.device), meRow = rows1.find((x) => x.this);
  check(deskRow && deskRow.old && deskRow.html, "device list: the desktop whose record names R1 is marked 'On the old relay'", rows1);
  check(meRow && !meRow.old && !meRow.html, "this device (on R2) is not", rows1);
  await shot(a, "c-devices-old-relay-desktop.png", { sheet: "openDevices()" });
  await a.js(`closeAll()`); await wait(300);
  await peerDeviceRecord(P, R2);
  check(await a.until(`(L.view.meta[${JSON.stringify(P.device)}] || {}).relay === ${JSON.stringify(R2)}`, 20000), "the desktop's device record now says R2");
  const rows2 = await a.js(`JSON.stringify(DS.devices().map((d) => ({ id: d.id, old: relayDeviceOld(d), html: deviceRowHtml(d).includes("옛 릴레이에 있음") })))`).then(JSON.parse);
  check(rows2.every((x) => !x.old && !x.html), "device list: nobody marked once its record says R2", rows2);
  t = await toasts(a);
  check(moved(t, R2).length === 1 && t.filter((m) => m.includes("릴레이")).length === 1, "still one relay toast after the later merges (the move is told once)", t);

  // ---------------------------------------------------------------- 3. the record goes to R3, which refuses the origin
  console.log("3: the record's relay becomes R3, which does not accept the page's origin");
  await recordRelays(a);
  await peerSetRelay(P, R3, [R2, R1]);
  check(await a.until(`L.relayWant === ${JSON.stringify(R3)}`, 30000), "the page merged the record and wants R3", await relayState(a));
  check(await a.until(`L.relay === ${JSON.stringify(R2)} && L.relayPrev === ${JSON.stringify(R2)} && SYNC.relayAt === ${JSON.stringify(R2)}`, 40000), "no welcome from R3: back on R2 (the fallback), the wanted relay stays R3", await relayState(a));
  t = await toasts(a);
  check(moved(t, R3).length === 1, "the move to R3 was told once", t);
  check(failed(t).length === 1 && failed(t)[0].includes(host(R3)), "one toast: can't reach the new relay (R3), staying on the old one", t);
  await shot(a, "b-toast-fell-back.png", { toast: failed(t)[0] });
  check(await a.until(`SYNC.relayUp && SYNC.st && SYNC.st.peers.some((p) => p.sync === "in_sync")`, 30000), "it syncs with the peer on R2 again", await relayState(a));
  check((await a.js(`JSON.stringify(__at)`)).includes(R3), "R3 was really tried (the transport went there first)", await a.js(`JSON.stringify(__at)`));
  check(await a.js(`relayDeviceOld({ this: true })`) === true, "this device's row says it is on the old relay");
  check(await a.js(`deviceRowHtml(DS.devices().find((d) => d.this)).includes("옛 릴레이에 있음")`), "…in the device list");
  await shot(a, "c-devices-old-relay-this.png", { sheet: "openDevices()" });
  await a.js(`closeAll()`); await wait(300);
  // The retry (10 minutes by default; brought on here, 1 s from now) tries R3 again and falls back again without telling again.
  const at0 = await a.js(`__at.filter((x) => x === ${JSON.stringify(R3)}).length`);
  await a.js(`SYNC.timeouts = { relayWelcome: ${WELCOME}, relayRetry: 4000 }; L.relayRetryAt = Date.now() + 1000; syncConnect(L.store.device); true`);
  check(await a.until(`__at.filter((x) => x === ${JSON.stringify(R3)}).length >= ${at0 + 1} && SYNC.relayAt === ${JSON.stringify(R2)}`, 30000), "the retry went to R3 again and fell back again", await a.js(`JSON.stringify(__at)`));
  t = await toasts(a);
  check(failed(t).length === 1 && moved(t, R3).length === 1, "…without another toast", t);
  check(await stored(a, { relay: R3, relay_prev: R2 }), "stored: meta.relay = R3 (the record's), meta.relay_prev = R2");
  const rec = await a.js(`JSON.stringify(L.view.meta.library.relay)`);
  check(JSON.parse(rec) === R3, "the library record itself is untouched by the page (Go never writes it)");

  // The fallback survives a reload: the page starts on R2 while a retry is not due (here: a long retry).
  await a.js(`SYNC.timeouts = { relayWelcome: ${WELCOME}, relayRetry: ${FAR} }; true`);
  check(await until(async () => { const s = await metaOf(a, "relay_retry"); return s && s > Date.now() + FAR / 2; }, 60000, 200), "the next fall back stored a retry time ~10 min ahead (meta.relay_retry)", await metaOf(a, "relay_retry"));
  await B.send("Target.closeTarget", { targetId: a.targetId });
  await wait(600);
  a = await B.tab();
  await prepareTab(a, { relayWelcome: WELCOME, relayRetry: FAR });
  await a.go("/");
  check(await a.until(`!!S.lib && !!SYNC.engine && !!L.view && !!SYNC.relayAt`, 30000), "reopened: library and engine back");
  st = await relayState(a);
  check(st.relay === R2 && st.want === R3 && st.prev === R2 && st.at === R2, "after the reload: the transport starts on R2 (no wait on R3), R3 still wanted", st);
  check(await a.until(`SYNC.relayUp && SYNC.st && SYNC.st.peers.some((p) => p.sync === "in_sync")`, 30000), "and syncs with the peer on R2");
  check((await toasts(a)).filter((m) => m.includes("릴레이")).length === 0, "no toast again after the reload", await toasts(a));

  // ---------------------------------------------------------------- 4. the record goes back to R2
  console.log("4: the record's relay is R2 again");
  await recordRelays(a);
  await peerSetRelay(P, R2, [R3, R2, R1]);
  check(await a.until(`L.relayWant === ${JSON.stringify(R2)}`, 30000), "the page merged the record and wants R2", await relayState(a));
  st = await relayState(a);
  check(st.relay === R2 && st.prev === "" && st.at === R2, "it is on R2 already: no fallback left, no reconnect", st);
  check(await stored(a, { relay: R2, relay_prev: "", relay_retry: 0 }), "stored: meta.relay = R2, relay_prev and relay_retry cleared");
  check((await toasts(a)).filter((m) => m.includes("릴레이")).length === 0, "no toast (this device did not move)", await toasts(a));
  await wait(1500);
  check(!(await a.js(`JSON.stringify(__at)`)).includes(R3) && (await a.js(`relayDeviceOld({ this: true })`)) === false, "R3 is not tried again, and this device is no longer marked", await a.js(`JSON.stringify(__at)`));

  // ---------------------------------------------------------------- 5. the new relay is dead, the old one dies too
  console.log("5: the record's relay is R4 (nothing listens there); then R2 dies as well");
  // The retry leaves time to stop R2 and for its wait to run out; the test then waits past the retry, so a page that went
  // to and fro would show it.
  await a.js(`SYNC.timeouts = { relayWelcome: ${WELCOME}, relayRetry: 25000 }; globalThis.__at = [SYNC.relayAt]; globalThis.__toasts.length = 0; true`);
  await peerSetRelay(P, R4, [R2, R3, R1]);
  check(await a.until(`L.relayWant === ${JSON.stringify(R4)} && L.relay === ${JSON.stringify(R2)} && L.relayPrev === ${JSON.stringify(R2)} && SYNC.relayAt === ${JSON.stringify(R2)}`, 30000), "R4 gave no welcome: back on R2", await relayState(a));
  t = await toasts(a);
  check(moved(t, R4).length === 1 && failed(t).length === 1 && failed(t)[0].includes(host(R4)), "one move toast and one fall-back toast", t);
  const retryAt = await a.js(`L.relayRetryAt`);
  await relays[1].stop(); // R2 dies (the peer was on it too)
  check(await a.until(`L.relay === ${JSON.stringify(R4)} && L.relayPrev === ""  && SYNC.relayAt === ${JSON.stringify(R4)}`, 30000), "R2 gave no welcome either: the page is on the record's R4 now, nothing left to fall back to", await relayState(a));
  check(await stored(a, { relay: R4, relay_prev: "", relay_retry: 0 }), "stored: meta.relay = R4, relay_prev and relay_retry cleared");
  const seq = await a.js(`JSON.stringify(__at)`).then(JSON.parse);
  await wait(Math.max(WELCOME, retryAt - Date.now()) + 2000); // past the time the retry would have come, and past a wait
  const seq2 = await a.js(`JSON.stringify(__at)`).then(JSON.parse);
  const compact = (l) => l.filter((x, i) => x !== l[i - 1]);
  check(JSON.stringify(compact(seq2)) === JSON.stringify([R2, R4, R2, R4]) && seq2.length === seq.length, "it went R2 → R4 → R2 → R4 and stopped: no to and fro between the two", seq2);
  t = await toasts(a);
  check(failed(t).length === 1 && moved(t, R4).length === 1, "still one fall-back toast in all", t);

  // ---------------------------------------------------------------- 6. the old relay is down when the record's relay changes
  console.log("6: the transport is down when the record names R2: no fall-back is armed");
  // (R4 is closed, so the page is offline now: SYNC.relayUp is false.)
  check(await a.js(`SYNC.relayUp === false`), "the page is offline (R4 is closed)");
  await a.js(`globalThis.__toasts.length = 0; globalThis.__at = [SYNC.relayAt]; true`);
  await a.js(`adoptRelay({ meta: { library: { relay: ${JSON.stringify(R2)}, _h: { relay: "stamp-6" } } } })`);
  st = await relayState(a);
  check(st.relay === R2 && st.want === R2 && st.prev === "" && st.at === R2, "it went to R2 with nothing to fall back to", st);
  await wait(WELCOME + 2000); // longer than the wait
  st = await relayState(a);
  const seq6 = await a.js(`JSON.stringify(__at)`).then(JSON.parse);
  check(st.relay === R2 && st.prev === "" && JSON.stringify(compact(seq6)) === JSON.stringify([R4, R2]), "it stays on R2 (dead as well): no timer took it away", seq6);
  check(failed(await toasts(a)).length === 0, "no fall-back toast", await toasts(a));
  check(a.errors.length === 0, "no script errors in the page", a.errors);
} catch (e) {
  console.log("  FAIL  " + (e && e.stack || e));
  fails++;
} finally {
  if (B) await B.close();
  for (const p of peers) await p.stop();
  srv.close();
  for (const rl of relays) await rl.stop();
  await rmrf(tmp);
}
console.log(fails ? `\n${fails} FAILED` : "\nall ok");
process.exit(fails ? 1 : 0);
