// How web/js/net.js waits before it reconnects to the relay (docs/PROTOCOL.md §1.5), under Node, no relay:
// WebSocket, timers and the clock are stubs.
//   node web/tests/net_reconnect.mjs
// - 4008 (room full) doubles from reconnectMax up to roomFullMax, each wait ±25%; a connection that stayed up > 10 s starts over;
//   the `error room full` notice alone (our own close, no code) counts as 4008
// - 4030 waits 10 x reconnectMax ±25%; 4031 exactly 10 x reconnectMax
// - the app coming to the front (`retryIfRoomFull`) reconnects at once, and only while a 4008 wait is running
// - the `relay` event carries the close code
// 4000 (replaced) waits replacedWait (5 min), doubling to replacedMax (30 min), ±25%, then comes back under the same id and
//   instance (in the current room too); two connections that share both take it from each other ever more slowly
// A relay that refuses this device's id (4001) or hands it to another connection (4000). The app's code over the same
// transport (web/js/1d-syncapp.js, loaded as it is):
// - an older key epoch's room comes back by itself under an id and instance nobody has seen, with a growing wait
// - the current room reports a duplicate to the engine (which rotates the device id and connects again)
import fs from "node:fs";
import vm from "node:vm";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { createRequire } from "node:module";
import { HCore, loadCore } from "./core_harness.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const HNet = createRequire(import.meta.url)(path.join(here, "..", "js", "net.js"));
await loadCore();
globalThis.HCore = HCore;
const { Net } = HNet._;
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  ? got " + JSON.stringify(got))); if (!ok) fails++; };

let clock = 1000;
Object.defineProperty(globalThis, "performance", { value: { now: () => clock }, configurable: true });
const timers = [];
const realSet = globalThis.setTimeout, realClear = globalThis.clearTimeout;
globalThis.setTimeout = (fn, ms) => { const t = { fn, ms, at: clock + ms }; timers.push(t); return t; };
globalThis.clearTimeout = (t) => { const i = timers.indexOf(t); if (i >= 0) timers.splice(i, 1); };
const sockets = [];
class FakeWS {
  constructor(url) { this.url = url; this.readyState = 0; sockets.push(this); }
  close() { this.readyState = 3; queueMicrotask(() => this.onclose && this.onclose({ code: 1005, reason: "" })); }
  send() {}
}
globalThis.WebSocket = FakeWS;

const T = { reconnectMax: 10000, roomFullMax: 300000 };
const mk = () => {
  const net = new Net({ relay: "wss://relay.example", secrets: { room: "00".repeat(16), psk: null }, peerId: "me", timeouts: T });
  net.id = "me";
  const events = [];
  net.on("relay", (e) => events.push(e));
  return { net, events };
};
const lastTimer = () => timers.filter((t) => t.ms !== 3000 && t.ms !== 10000 /* connectTimer */).at(-1);
/** Open the newest socket, then let it be closed with `code` after `upMs`; return the wait the net chose. */
const cycle = async (net, code, upMs = 5, notice = false) => {
  const ws = sockets.at(-1);
  ws.readyState = 1;
  ws.onopen();
  clock += upMs;
  if (notice) ws.onmessage({ data: JSON.stringify({ t: "error", why: "room full" }) });
  if (notice) { await Promise.resolve(); await Promise.resolve(); } // our own close arrives as a microtask
  else ws.onclose({ code, reason: "" });
  const t = net.reconnectTimer;
  return t.ms;
};
const within = (ms, base) => ms >= base * 0.75 - 1 && ms <= base * 1.25 + 1;

{
  const { net, events } = mk();
  net.connectRelay();
  const waits = [];
  for (let i = 0; i < 8; i++) {
    waits.push(await cycle(net, 4008));
    net.reconnectTimer.fn(); // the wait is over
  }
  const base = [10000, 20000, 40000, 80000, 160000, 300000, 300000, 300000];
  check(waits.every((w, i) => within(w, base[i])), "4008: 10 s, 20 s, 40 s, 80 s, 160 s, then 5 minutes, each ±25%", waits);
  check(new Set(waits.slice(5)).size > 1, "the waits are jittered (not all the same)", waits);
  check(events.every((e) => e.up === false ? e.code === 4008 : true) && events.some((e) => e.code === 4008), "the relay event carries code 4008", events.slice(0, 2));
  // Stayed up 11 s: starts over at reconnectMax.
  const w = await cycle(net, 4008, 11000);
  check(within(w, 10000), "after a connection longer than 10 s the 4008 wait starts over", w);
  net.reconnectTimer.fn();
  check(within(await cycle(net, 4008), 20000), "…and doubles again from there");
  net.closed = true;
}
{
  const { net, events } = mk();
  net.connectRelay();
  const w = await cycle(net, 1005, 5, true);
  check(within(w, 10000), "the `error room full` notice alone (own close, no code) is a 4008 wait", w);
  check(events.some((e) => e.up === false && e.code === 4008), "…and is reported as code 4008", events);
  net.closed = true;
}
{
  const { net } = mk();
  net.connectRelay();
  const waits = [];
  for (let i = 0; i < 6; i++) { waits.push(await cycle(net, 4030)); net.reconnectTimer.fn(); }
  check(waits.every((w) => within(w, 100000)), "4030: 10 x reconnectMax ±25% every time", waits);
  check(new Set(waits).size > 1, "…jittered", waits);
  net.closed = true;
}
{
  const { net } = mk();
  net.connectRelay();
  const waits = [];
  for (let i = 0; i < 3; i++) { waits.push(await cycle(net, 4031)); net.reconnectTimer.fn(); }
  check(waits.every((w) => w === 100000), "4031: exactly 10 x reconnectMax, as before", waits);
  net.closed = true;
}
{
  const { net } = mk();
  net.connectRelay();
  await cycle(net, 4008);
  const n = sockets.length;
  check(net.retryIfRoomFull() === true && sockets.length === n + 1, "back in front during a 4008 wait: reconnects at once");
  const w = await cycle(net, 4008);
  check(within(w, 20000), "…and the next wait keeps its place in the doubling (20 s)", w);
  net.reconnectTimer.fn();
  net.closed = false;
  // A wait for another reason is left alone.
  await cycle(net, 1006);
  const m = sockets.length;
  check(net.retryIfRoomFull() === false && sockets.length === m, "not during any other wait");
  net.closed = true;
}
{
  const { net, events } = mk();
  net.connectRelay();
  const waits = [];
  for (let i = 0; i < 5; i++) { waits.push(await cycle(net, 4000)); net.reconnectTimer.fn(); }
  const base = [300000, 600000, 1200000, 1800000, 1800000];
  check(waits.every((w, i) => within(w, base[i])), "4000: 5, 10, 20, then 30 minutes, each ±25%, and it comes back every time", waits);
  check(events.some((e) => e.up === false && e.code === 4000), "the relay event carries code 4000");
  const held = await cycle(net, 4000, 2400000); // 40 minutes: no more than the other of two copies waits
  check(within(held, 1800000), "holding the id for 40 minutes does not start the waits over", held);
  net.reconnectTimer.fn();
  const fresh = await cycle(net, 4000, 3700000);
  check(within(fresh, 300000), "after more than an hour connected the wait is 5 minutes again", fresh);
  net.closed = true;
}
{
  // Two connections with one id and instance (a copied browser profile), on a relay that follows §1.4: the newcomer is admitted and
  // the other socket closed 4000. A day on the stub clock.
  timers.splice(0);
  const two = [mk().net, mk().net];
  let held = null; // [net, socket] the relay holds
  const admit = (net) => {
    const ws = sockets.at(-1), old = held;
    held = [net, ws];
    ws.readyState = 1;
    ws.onopen();
    if (old) old[1].onclose({ code: 4000, reason: "replaced" });
  };
  for (const n of two) { n.connectRelay(); admit(n); }
  const end = clock + 86400000, waits = [];
  for (;;) {
    const waiting = two.find((n) => n !== held[0]);
    const t = waiting.reconnectTimer;
    if (t.at > end) break;
    waits.push(t.ms);
    clock = Math.max(clock, t.at);
    t.fn();
    admit(waiting);
  }
  const base = [300000, 300000, 600000, 600000, 1200000, 1200000];
  check(waits.every((w, i) => within(w, base[i] || 1800000)), "two copies: the waits grow to 30 minutes and never start over", waits.slice(0, 12));
  check(waits.length >= 40 && waits.length <= 70, "…about two swaps an hour, and neither is stopped for good", waits.length);
  for (const n of two) n.closed = true;
  timers.splice(0);
}
{
  const tick = () => new Promise((r) => realSet(r, 30));
  const fire = async () => { for (const t of timers.splice(0)) t.fn(); await tick(); };
  const query = (ws) => Object.fromEntries(new URL(ws.url).searchParams);
  const psk = new Uint8Array(48).fill(7);
  const k = { room: "11".repeat(16), psk };
  const fed = [];
  const app = vm.createContext({
    HNet, URL, performance: globalThis.performance, console: { log: console.log, warn() {}, error: console.error },
    setTimeout: globalThis.setTimeout, clearTimeout: globalThis.clearTimeout, setInterval: () => 0, clearInterval() {},
    addEventListener() {}, document: { addEventListener() {} },
    L: { relay: "wss://relay.example", keys: { inst: "stable-inst", ...k }, store: { device: "dev1", leader: true } },
    curEpoch: () => ({}), eqE: () => true, relaySame: (a, b) => a === b,
  });
  vm.runInContext(fs.readFileSync(path.join(here, "..", "js", "1d-syncapp.js"), "utf8") + `;globalThis.SYNC = SYNC;`, app);
  const own = await HNet.peerIdFor(psk, "dev1");

  // An older epoch's room (no replica, documents only).
  const l = { epoch: {}, eng: { input: (m) => fed.push(m) }, net: null, k, up: new Set(), gen: 0 };
  app.SYNC.lingers.push(l);
  await app.syncConnectLinger(l, k);
  let ws = sockets.at(-1);
  check(query(ws).id === own && query(ws).inst === "stable-inst", "old room: first under this device's own relay id", query(ws));
  /** The newest socket is refused (`dup`) or replaced (4000); returns the wait chosen and the socket that follows, if any. */
  const turnedAway = async (how) => {
    const old = sockets.at(-1), n = sockets.length;
    timers.splice(0);
    old.readyState = 1;
    old.onopen();
    if (how === "dup") old.onmessage({ data: JSON.stringify({ t: "dup" }) });
    else { old.onmessage({ data: JSON.stringify({ t: "welcome", you: query(old).id, peers: [] }) }); old.onclose({ code: 4000, reason: "replaced" }); }
    await tick();
    const wait = Math.max(0, ...timers.map((t) => t.ms).filter((ms) => ms >= 400 && ms !== 10000));
    await fire();
    return { wait, next: sockets.length > n ? query(sockets.at(-1)) : null };
  };
  const a = await turnedAway("dup");
  check(a.next && a.next.id !== own && a.next.inst !== "stable-inst" && /^[A-Za-z0-9_-]{16}$/.test(a.next.id), "old room: refused as a duplicate, it comes back under a random id and instance", a);
  l.up.add("peer-1");
  const b = await turnedAway("replaced");
  check(b.next && a.next && b.next.id !== a.next.id && b.next.id !== own, "old room: its id taken over (4000), it comes back under another", b);
  check(fed.some((m) => m.in === "peer_down" && m.peer === "peer-1") && !l.up.has("peer-1"), "old room: the peers of the dropped connection go down", fed);
  check(a.wait === 500 && b.wait === 1000, "old room: the wait doubles", [a.wait, b.wait]);
  const n = sockets.length;
  app.SYNC.lingers.splice(0);
  await turnedAway("dup");
  check(sockets.length === n, "old room: nothing comes back once the engines are stopped");

  // The current room: the engine is told, rotates the device id, and asks for a new connection (Machine, `Input::Duplicate`).
  const mine = [];
  app.SYNC.engine = { o: { cfg: { room: {} } }, input: (m) => mine.push(m), status: () => { throw 0; } };
  await app.syncConnect("dev1");
  check(query(sockets.at(-1)).id === own, "current room: this device's own relay id");
  const c = await turnedAway("dup");
  check(!c.next && mine.some((m) => m.in === "duplicate"), "current room: a duplicate goes to the engine, the transport waits for it", mine);
  await app.syncConnect("dev2");
  const own2 = await HNet.peerIdFor(psk, "dev2");
  check(query(sockets.at(-1)).id === own2, "…and the new device id connects");

  // The current room, its id and instance taken over (4000).
  const dups = mine.filter((m) => m.in === "duplicate").length;
  const d = await turnedAway("replaced");
  check(within(d.wait, 300000), "current room: replaced, it waits about 5 minutes", d.wait);
  check(d.next && d.next.id === own2 && d.next.inst === "stable-inst", "…and comes back under the same id and instance", d.next);
  check(mine.filter((m) => m.in === "duplicate").length === dups, "…without rotating the device id");
}
globalThis.setTimeout = realSet;
globalThis.clearTimeout = realClear;
console.log(fails ? `\n${fails} FAILED` : "\nall ok");
process.exit(fails ? 1 : 0);
