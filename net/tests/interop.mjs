// Interop suite for the peer transport against a local relay (wrangler dev):
// Rust peers (net/examples/netpeer.rs) and browser peers (web/js/net.js in
// headless Edge/Chrome, one browser process per peer) in every pairing.
//
//   cargo build -p gleanash-net --release --example netpeer
//   (cd relay && npm install)
//   node net/tests/interop.mjs [--browser <exe>] [--only rr,rb,br,bb,multi,wrongkey,dup,pairing,relay,resume] [--mb 50] [--quick]
//     [--repeat N] [--throughput-only]   (repeat the pair suites; stop each after the tunnel transfers)
//   Diagnosis: a failed tunnel check prints both peers' timeline (peer_up/down, path, requests,
//   senders started and stopped, the first gaps/mismatches with the stream and offset the bytes
//   came from); NET_DIAG=1 prints it also for passing rounds with a session reset or a superseded
//   sender; NETPEER_LAG_MS=<ms> makes Rust peers take commands late (widens request/peer_up races).
//
// Per pair: authenticate; 10,000 ordered messages each way; direct and tunnel
// throughput each way; a blob asked for twice at once (the second request
// replaces the first); tunnel->direct upgrade mid-transfer; direct->tunnel
// fallback mid-transfer (UDP / DataChannel silently blocked on both sides).
// Then resume after a forced disconnect (sender restarts at a random offset)
// on a fresh direct pair each way, and a relay restart in the middle of a
// tunnel transfer on another fresh pair. Then: three peers in a room, a peer
// with the wrong key in the room, pairing in every role combination with
// single use and expiry. Writes target/p3a/interop-<time>.json and prints a
// table.
import { spawn, execFileSync } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import readline from "node:readline";
import { fileURLToPath } from "node:url";
import { startRelay, killTree } from "../../relay/test/dev.mjs";
import { buildWasm } from "../../web/wasm.mjs";

const ROOT = path.join(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const argv = process.argv.slice(2);
const opt = (k, d) => { const i = argv.indexOf(k); return i >= 0 ? argv[i + 1] : d; };
const BROWSER = opt("--browser", "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe");
const ONLY = opt("--only", "rr,rb,br,bb,multi,wrongkey,dup,pairing,relay").split(",");
const MB = +opt("--mb", 50);
// Run each pair suite this many times (diagnosing intermittent failures).
const REPEAT = +opt("--repeat", 1);
const SIZE = MB << 20;
// The relay's hard cap is 10 MiB of sealed BLOB per stream, and the transport
// refuses to put a larger BLOB on the tunnel. Tunnel cases use a size safely
// below it; large transfers are direct-only.
const TMB = Math.min(MB, 9);
const T_SIZE = TMB << 20;
const RELAY_PORT = +opt("--port", 8831);
const PEER_BIN = path.join(ROOT, "target", "release", "examples", process.platform === "win32" ? "netpeer.exe" : "netpeer");
const OUT = path.join(ROOT, "target", "p3a");
const WASM = buildWasm();
fs.mkdirSync(OUT, { recursive: true });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const rhex = (n) => [...crypto.getRandomValues(new Uint8Array(n))].map((b) => b.toString(16).padStart(2, "0")).join("");
const TIMEOUTS = { peer_timeout: 60000, leave_grace: 5000, rto: 1500, direct_stall: 2000, ice: 15000, direct_retry: 2000, reconnect_max: 3000, handshake: 2000 };

let fails = 0;
const results = { started: new Date().toISOString(), checks: [], throughput: [] };
function check(ok, what, got) {
  console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 300)));
  results.checks.push({ ok: !!ok, what });
  if (!ok) fails++;
  return ok;
}

// ------------------------------------------------------------------ processes
const procs = new Set();
const profiles = []; // browser profile folders, removed at the end (locked right after a kill)
function cleanup() { for (const p of procs) killTree(p.pid); procs.clear(); }
process.on("exit", cleanup);

// static files for browser peers: /js/0-core.js, /js/net.js, /assets/core.wasm, /tests/net_driver.js, /tests/net_page*.{html,js}
const MIME = { ".js": "text/javascript", ".html": "text/html" };
const web = http.createServer((req, res) => {
  const p = decodeURIComponent(new URL(req.url, "http://x").pathname);
  const f = path.join(ROOT, "web", path.normalize(p));
  if (p === "/assets/core.wasm") { res.writeHead(200, { "content-type": "application/wasm", "cache-control": "no-store" }); return res.end(WASM); }
  if (!/^\/(js\/(0-core|net)\.js|tests\/net_driver\.js|tests\/net_page_boot\.js|tests\/net_page\.html)$/.test(p) || !fs.existsSync(f)) { res.writeHead(404); return res.end(); }
  // The deployed policy (web/build.mjs) with the local relay as the relay origin.
  const csp = `default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; connect-src 'self' ws://127.0.0.1:${RELAY_PORT}; worker-src 'self'; base-uri 'none'; object-src 'none'`;
  res.writeHead(200, { "content-type": MIME[path.extname(f)], "cache-control": "no-store", "content-security-policy": csp });
  res.end(fs.readFileSync(f));
});
await new Promise((r) => web.listen(0, "127.0.0.1", r));
const PAGE_ORIGIN = `http://localhost:${web.address().port}`;

let relay = await startRelay({ port: RELAY_PORT, vars: { ALLOWED_ORIGINS: PAGE_ORIGIN } });
const RELAY = relay.ws;

/** Common peer surface: cmd(obj), evs[], wait(pred, ms), close(). */
function eventsBox(name) {
  const evs = [];
  return {
    name, evs,
    push(e) { e.at = Date.now(); evs.push(e); if (process.env.NET_DEBUG || ["driver_error", "seq_error", "blob_gap", "auth_failed"].includes(e.ev)) console.log(`    [${name}]`, JSON.stringify(e).slice(0, 240)); },
    async wait(pred, ms = 30000, from = 0) { const end = Date.now() + ms; while (Date.now() < end) { for (let i = from; i < evs.length; i++) if (pred(evs[i])) return evs[i]; await sleep(25); } return null; },
    mark() { return evs.length; },
  };
}

function rustPeer(name) {
  if (!fs.existsSync(PEER_BIN)) throw new Error("build first: cargo build -p gleanash-net --release --example netpeer");
  const p = spawn(PEER_BIN, [], { stdio: ["pipe", "pipe", "pipe"], windowsHide: true });
  procs.add(p);
  const box = eventsBox(name);
  readline.createInterface({ input: p.stdout }).on("line", (l) => { try { box.push(JSON.parse(l)); } catch (_) { /* noise */ } });
  p.stderr.on("data", (d) => { if (process.env.NET_DEBUG) process.stderr.write(`[${name} stderr] ${d}`); });
  return Object.assign(box, {
    kind: "rust",
    cmd: (o) => p.stdin.write(JSON.stringify(o) + "\n"),
    async close() { try { p.stdin.write('{"cmd":"exit"}\n'); } catch (_) { /* gone */ } await sleep(300); killTree(p.pid); procs.delete(p); },
  });
}

async function browserPeer(name) {
  const prof = path.join(OUT, `edge-${name}-${rhex(4)}`);
  const port = 9500 + Math.floor(Math.random() * 400);
  const p = spawn(BROWSER, ["--headless=new", "--disable-gpu", "--no-first-run", "--no-default-browser-check", "--disable-extensions",
    "--disable-background-timer-throttling", "--disable-renderer-backgrounding", "--disable-backgrounding-occluded-windows",
    `--remote-debugging-port=${port}`, `--user-data-dir=${prof}`, "about:blank"], { stdio: "ignore", windowsHide: true });
  procs.add(p);
  let ver;
  for (let i = 0; i < 150 && !ver; i++) { await sleep(100); try { ver = await (await fetch(`http://127.0.0.1:${port}/json/version`)).json(); } catch (_) { /* starting */ } }
  if (!ver) throw new Error("browser did not start");
  const ws = new WebSocket(ver.webSocketDebuggerUrl);
  await new Promise((r) => (ws.onopen = r));
  let seq = 0;
  const pending = new Map();
  const box = eventsBox(name);
  ws.onmessage = (m) => {
    const msg = JSON.parse(m.data);
    if (msg.id && pending.has(msg.id)) { pending.get(msg.id)(msg); pending.delete(msg.id); }
    else if (msg.method === "Runtime.bindingCalled" && msg.params.name === "__ev") box.push(JSON.parse(msg.params.payload));
    else if (msg.method === "Runtime.exceptionThrown") box.push({ ev: "driver_error", error: msg.params.exceptionDetails.exception?.description || msg.params.exceptionDetails.text });
  };
  const send = (method, params = {}, sessionId) => new Promise((r) => { const id = ++seq; pending.set(id, r); ws.send(JSON.stringify({ id, method, params, sessionId })); });
  const { targetId } = (await send("Target.createTarget", { url: "about:blank" })).result;
  const sid = (await send("Target.attachToTarget", { targetId, flatten: true })).result.sessionId;
  await send("Runtime.enable", {}, sid);
  await send("Runtime.addBinding", { name: "__ev" }, sid);
  await send("Page.enable", {}, sid);
  await send("Page.navigate", { url: `${PAGE_ORIGIN}/tests/net_page.html` }, sid);
  for (let i = 0; i < 100; i++) { const r = await send("Runtime.evaluate", { expression: "window.ready === true", returnByValue: true }, sid); if (r.result?.result?.value) break; await sleep(100); }
  return Object.assign(box, {
    kind: "browser",
    cmd: (o) => send("Runtime.evaluate", { expression: `drive(${JSON.stringify(o)})`, awaitPromise: false }, sid),
    async close() { try { await send("Runtime.evaluate", { expression: `drive({cmd:"exit"})`, awaitPromise: true }, sid); } catch (_) { /* gone */ } await sleep(200); try { ws.close(); } catch (_) { /* gone */ } killTree(p.pid); procs.delete(p); profiles.push(prof); },
  });
}

const mk = (kind, name) => (kind === "r" ? rustPeer(name) : browserPeer(name));
const TUNING = JSON.parse(opt("--tuning", "{}"));
const conn = (dk, device, extra = {}) => ({ tuning: TUNING, cmd: "connect", relay: RELAY, dk, device, inst: rhex(6), stun: null, direct: true, timeouts: TIMEOUTS, ...extra });

// ------------------------------------------------------------------ helpers
async function upPair(A, B, dk) {
  A.cmd(conn(dk, "dev-" + A.name));
  B.cmd(conn(dk, "dev-" + B.name));
  const ua = await A.wait((e) => e.ev === "peer_up");
  const ub = await B.wait((e) => e.ev === "peer_up");
  return { ua, ub };
}

let streamNo = 1;
/** tx sends SIZE bytes to rx; `during(progress)` may disturb; returns the receiver's blob_done. */
async function transfer(tx, rx, rxPeerIdOfTx, { during, timeout = 240000, size = SIZE, paceMs = 0, reask = false } = {}) {
  const stream = streamNo++;
  const m = rx.mark();
  rx.cmd({ cmd: "blob_expect", peer: rxPeerIdOfTx, stream, size, seed: stream * 7919, ...(paceMs ? { pace_ms: paceMs } : {}) });
  if (reask) rx.cmd({ cmd: "blob_reask", stream });
  let fired = false;
  const end = Date.now() + timeout;
  while (Date.now() < end) {
    const done = rx.evs.slice(m).find((e) => e.ev === "blob_done" && e.stream === stream);
    if (done) return done;
    if (during && !fired) {
      const prog = rx.evs.slice(m).filter((e) => e.ev === "blob_progress" && e.stream === stream).pop();
      if (prog) { const r = await during(prog.got); if (r) fired = true; }
    }
    await sleep(25);
  }
  return null;
}

async function waitPath(P, path, ms = 25000, from = 0) {
  return P.wait((e) => (e.ev === "path" && e.path === path) || (e.ev === "peer_up" && e.path === path), ms, from);
}

// Events that explain a broken transfer, from both peers, in time order.
const DIAG_EVS = new Set(["peer_up", "peer_down", "path", "relay", "blob_resume", "blob_send_start", "blob_send_stop", "blob_queued", "blob_gap", "blob_bad", "blob_stale", "blob_done"]);
function timeline(peers, marks) {
  const t0 = Math.min(...peers.map((P, i) => P.evs[marks[i]]?.at ?? Infinity));
  return peers.flatMap((P, i) => P.evs.slice(marks[i]).filter((e) => DIAG_EVS.has(e.ev)).map((e) => {
    const { at, stats, ...rest } = e;
    void stats;
    return { ms: at - t0, who: P.name, ...rest };
  })).sort((a, b) => a.ms - b.ms);
}
function explain(what, peers, marks) {
  const tl = timeline(peers, marks);
  console.log(`    timeline for "${what}" (ms from the first event):`);
  for (const e of tl.slice(0, 80)) { const { ms, who, ...r } = e; console.log(`      ${String(ms).padStart(6)} ${who.padEnd(6)} ${JSON.stringify(r)}`); }
  (results.diag ??= []).push({ what, timeline: tl });
}

function record(pair, direction, path, done, note = "") {
  if (process.env.NET_DEBUG) console.log("    record", pair, direction, path, JSON.stringify(done));
  results.throughput.push({ pair, direction, path, mb_s: done ? done.mb_s : null, ms: done ? done.ms : null, note });
}

// ------------------------------------------------------------------ pair suite
async function pairSuite(tag) {
  const [ka, kb] = tag.split("");
  console.log(`\n== ${tag}: ${ka === "r" ? "rust" : "browser"} A <-> ${kb === "r" ? "rust" : "browser"} B`);
  const A = await mk(ka, `${tag}-A`), B = await mk(kb, `${tag}-B`);
  try {
    const dk = rhex(32);
    const { ua, ub } = await upPair(A, B, dk);
    if (!check(ua && ub, "both peers authenticated (peer_up)", { ua, ub })) return;
    check(ua.device === "dev-" + B.name && ub.device === "dev-" + A.name, "peer_up carries the authenticated device id");
    const aSeesB = ua.peer, bSeesA = ub.peer;

    // 10,000 ordered messages each way, concurrently (the direct upgrade may happen meanwhile)
    A.cmd({ cmd: "send_many", peer: aSeesB, n: 10000 });
    B.cmd({ cmd: "send_many", peer: bSeesA, n: 10000 });
    const sa = await B.wait((e) => e.ev === "seq_done", 60000), sb = await A.wait((e) => e.ev === "seq_done", 60000);
    check(sa && sa.ok && sb && sb.ok, "10,000 messages each way, in order, exactly once", { sa, sb });

    const direct = (await waitPath(A, "direct")) && (await waitPath(B, "direct"));
    check(!!direct, "direct DataChannel came up (host / prflx on this machine)");

    if (direct) {
      record(tag, "A->B", "direct", await transfer(A, B, bSeesA));
      record(tag, "B->A", "direct", await transfer(B, A, aSeesB));
    }
    // tunnel only
    let m = A.mark();
    const tMarks = [A.mark(), B.mark()];
    A.cmd({ cmd: "set_direct", on: false }); B.cmd({ cmd: "set_direct", on: false });
    if (direct) check(!!(await waitPath(A, "tunnel", 10000, m)), "set_direct(false): moved to the tunnel");
    const t1 = await transfer(A, B, bSeesA, { size: T_SIZE });
    record(tag, "A->B", "tunnel", t1);
    const t2 = await transfer(B, A, aSeesB, { size: T_SIZE });
    record(tag, "B->A", "tunnel", t2);
    const tunnelWhat = `${TMB} MB each way over the tunnel, intact`;
    if (!check(t1 && t1.ok && t2 && t2.ok, tunnelWhat, { t1, t2 })) explain(`${tag}: ${tunnelWhat}`, [A, B], tMarks);
    else if (process.env.NET_DIAG && [A, B].some((P, i) => P.evs.slice(tMarks[i]).some((e) => e.ev === "peer_down" || e.ev === "blob_send_stop"))) explain(`${tag}: (passed) ${tunnelWhat}`, [A, B], tMarks);

    // Two requests for one blob in flight: after a session reset (above, a
    // path change with over-cap frames unacknowledged can cause one) the
    // receiver may send its want on the new session and then, on the
    // peer_up it had not read yet, ask again. Each request has its own
    // transport stream id; the sender stops the older one and the receiver
    // drops its chunks (without it both copies are counted
    // as one stream and the tunnel check fails with bad 2 / bad 129).
    const tMark = A.mark(), rMark = B.mark();
    const twice = await transfer(A, B, bSeesA, { size: T_SIZE, reask: true });
    const starts = A.evs.slice(tMark).filter((e) => e.ev === "blob_send_start" && e.stream === twice?.stream).length;
    const twiceWhat = "a repeated request while the first is in flight replaces it, intact";
    if (!check(twice && twice.ok && starts === 2, twiceWhat, { twice, starts })) explain(`${tag}: ${twiceWhat}`, [A, B], [tMark, rMark]);
    else console.log(`         (${twice.stale} chunks of the first request arrived and were dropped)`);
    if (argv.includes("--throughput-only")) return;

    // tunnel -> direct mid-transfer: enable direct as soon as bytes flow. The
    // tunnel size stays below the relay's 10 MiB BLOB cap; larger BLOBs are
    // direct-only and are covered by the sync tests, not this transport suite.
    m = B.mark();
    const up = await transfer(A, B, bSeesA, { size: T_SIZE, during: async (got) => { if (got < 1 << 20) return false; A.cmd({ cmd: "set_direct", on: true }); B.cmd({ cmd: "set_direct", on: true }); return true; } });
    const switched = B.evs.slice(m).find((e) => e.ev === "path" && e.path === "direct") || (await waitPath(B, "direct", 30000, m));
    check(up && up.ok && switched, "tunnel -> direct upgrade mid-transfer, intact", { up, switched: !!switched });
    record(tag, "A->B", "tunnel->direct", up, `upgrade requested at ~1 MB of ${TMB} MB`);

    // direct -> tunnel mid-transfer: the DataChannel silently stops delivering on both sides
    if (await waitPath(A, "direct", 20000, 0)) {
      m = A.mark();
      // Paced (64 KiB per 5 ms, at most about 12 MB/s): unpaced, the direct
      // path moved the 9 MB in 97 ms on renderpc and the transfer was done
      // before the block (in a sweep-style run). Progress is reported
      // every 4 MiB, so the block comes at about 4 MiB.
      let doneBeforeBlock = null;
      const down = await transfer(B, A, aSeesB, { size: T_SIZE, paceMs: 5, during: async (got) => {
        if (got < 1 << 20) return false;
        A.cmd({ cmd: "block_udp", on: true }); B.cmd({ cmd: "block_udp", on: true });
        doneBeforeBlock = A.evs.slice(m).some((e) => e.ev === "blob_done");
        return true;
      } });
      // The receiver can report blob_done just before the path event that
      // carried its last bytes; give either peer a moment to report the
      // fallback instead of assuming the transfer failed.
      let fell = A.evs.slice(m).find((e) => e.ev === "path" && e.path === "tunnel")
        || B.evs.slice(m).find((e) => e.ev === "path" && e.path === "tunnel");
      if (!fell) fell = await waitPath(A, "tunnel", 5000, m);
      if (!fell) fell = await waitPath(B, "tunnel", 5000, m);
      check(doneBeforeBlock === false, "the path was blocked while the transfer was still running", { doneBeforeBlock });
      check(down && down.ok && !!fell, "direct -> tunnel fallback mid-transfer (UDP/DataChannel blocked), intact", { down, fell: !!fell });
      record(tag, "B->A", "direct->tunnel", down, "paced, path blocked at ~4 MB");
      A.cmd({ cmd: "block_udp", on: false }); B.cmd({ cmd: "block_udp", on: false });
    } else check(false, "direct path back before the fallback test");

  } finally {
    await A.close(); await B.close();
  }
}

// ------------------------------------------------------- resume, fresh pair
// A direct path and no earlier UDP-blocking: the transport must not reset a
// session for the relay's BLOB cap while the transfer is on the direct path.
async function resumeSuite(tag) {
  console.log(`\n== resume: ${tag}`);
  const [ka, kb] = tag.split("");
  // One fresh pair per direction: a finished 100 MB direct transfer can leave
  // over-cap unacknowledged frames, and a later path change would reset the
  // session (correct: they must not go on the tunnel). Do not let that
  // expected reset decide the other direction's result.
  for (const [txk, rxk, dir] of [[ka, kb, "A->B"], [kb, ka, "B->A"]]) {
    const tx = await mk(txk, `${tag}-r${dir[0]}`), rx = await mk(rxk, `${tag}-r${dir[3]}`);
    try {
      const dk = rhex(32);
      const { ua, ub } = await upPair(tx, rx, dk);
      if (!check(ua && ub, `${dir}: both peers authenticated (peer_up)`, { ua, ub })) continue;
      // upPair(tx, rx): ub is the receiver's peer_up, so ub.peer is the
      // sender's id as the receiver knows it (both directions).
      const rxSeesTx = ub.peer;
      const directBoth = (await waitPath(tx, "direct", 30000, 0)) && (await waitPath(rx, "direct", 30000, 0));
      if (!check(!!directBoth, `${dir}: direct path on both peers for the resume test`)) continue;
      const cut = (2 + Math.floor(Math.random() * Math.max(1, MB - 4))) << 20;
      const m = rx.mark();
      const res = await transfer(tx, rx, rxSeesTx, { size: 2 * SIZE, timeout: 60000, during: async (got) => { if (got < cut) return false; tx.cmd({ cmd: "restart", down_ms: 300 }); return true; } });
      const resumed = rx.evs.slice(m).find((e) => e.ev === "blob_resume");
      check(res && res.ok && resumed && resumed.offset > 0, `${dir}: sender restarted (requested at ≥ ${cut >> 20} MB), receiver resumed from ${resumed ? (resumed.offset / 1048576).toFixed(1) : "?"} MB, intact`, { res, resumed });
    } finally { await tx.close(); await rx.close(); }
  }
}

// ------------------------------------------------------- relay restart, alone
// A fresh pair: a large direct transfer in another suite can leave over-cap
// unacknowledged BLOB frames, and a path change would then reset the session
// (the transport must not put them on the tunnel). Keep this test isolated.
async function relaySuite() {
  console.log("\n== relay restart during a tunnel transfer");
  const A = await mk("r", "relay-A"), B = await mk("r", "relay-B");
  try {
    const dk = rhex(32);
    const { ua, ub } = await upPair(A, B, dk);
    if (!check(ua && ub, "both peers authenticated (peer_up)", { ua, ub })) return;
    A.cmd({ cmd: "set_direct", on: false }); B.cmd({ cmd: "set_direct", on: false });
    await sleep(500);
    // The sender is paced (64 KiB per pace ms): unpaced, the tunnel moves the whole file
    // in about 0.1 s on renderpc and it was done before the relay stopped (sweep full).
    // The relay is stopped at the first progress. Paced at 20 ms (about
    // 3 MB/s, 3 s for the file) it still finished first once under a loaded sweep full:
    // stopping the relay (taskkill of wrangler and workerd) can take
    // seconds there. So "mid-transfer" is read from the receiver's own events (its relay
    // went down before the blob was done), and a try that missed is made again, slower.
    let tries = [], m = 0, mA = 0, rr = null, relayBack = false;
    for (const paceMs of [20, 60, 150]) {
      m = B.mark(); mA = A.mark();
      let upMark = m, stopMs = null;
      rr = await transfer(A, B, ub.peer, { size: T_SIZE, timeout: 300000, paceMs, during: async (got) => {
        if (got <= 0) return false;
        const t0 = Date.now();
        await relay.stop();
        stopMs = Date.now() - t0;
        upMark = B.mark();
        relay = await startRelay({ port: RELAY_PORT, vars: { ALLOWED_ORIGINS: PAGE_ORIGIN } });
        return true;
      } });
      relayBack = B.evs.slice(upMark).some((e) => e.ev === "relay" && e.up) || !!(await B.wait((e) => e.ev === "relay" && e.up, 30000, upMark));
      const evs = B.evs.slice(m);
      const downAt = evs.findIndex((e) => e.ev === "relay" && !e.up), doneAt = evs.findIndex((e) => e.ev === "blob_done");
      const mid = downAt >= 0 && (doneAt < 0 || downAt < doneAt);
      tries.push({ paceMs, stopMs, mid });
      if (mid) break;
    }
    const downs = [...A.evs.slice(mA), ...B.evs.slice(m)].filter((e) => e.ev === "peer_down");
    check(tries.at(-1).mid, `the relay stopped while the transfer was still running (try ${tries.length})`, { tries });
    check(rr && rr.ok && relayBack && downs.length === 0, "relay restart mid-transfer: reconnected, session kept, intact", { rr, relayBack, downs, tries });
  } finally { await A.close(); await B.close(); }
}

// ------------------------------------------------------------------ several peers, wrong key
async function multiSuite() {
  console.log("\n== three peers in one room (rust, browser, browser)");
  const P = [await mk("r", "m-R"), await mk("b", "m-B1"), await mk("b", "m-B2")];
  try {
    const dk = rhex(32);
    for (const p of P) p.cmd(conn(dk, "dev-" + p.name));
    const ups = await Promise.all(P.map(async (p) => { const a = await p.wait((e) => e.ev === "peer_up", 30000); const b = await p.wait((e) => e.ev === "peer_up" && e !== a, 30000, p.evs.indexOf(a) + 1); return [a, b]; }));
    check(ups.every(([a, b]) => a && b && a.peer !== b.peer), "every peer sees the two others", ups.map((x) => x.map((e) => e && e.device)));
    // each sends 1,000 messages to each other
    for (const p of P) for (const u of p.evs.filter((e) => e.ev === "peer_up")) p.cmd({ cmd: "send_many", peer: u.peer, n: 1000 });
    const dones = await Promise.all(P.map(async (p) => { const a = await p.wait((e) => e.ev === "seq_done", 30000); const b = await p.wait((e) => e.ev === "seq_done" && e !== a, 30000, p.evs.indexOf(a) + 1); return [a, b]; }));
    check(dones.every(([a, b]) => a && a.ok && b && b.ok), "1,000 ordered messages between every pair");
  } finally { for (const p of P) await p.close(); }
}

async function wrongKeySuite() {
  console.log("\n== a peer with the wrong key in the room (knows the room id, not the PSK)");
  const A = await mk("r", "w-A"), B = await mk("b", "w-B"), X = await mk("r", "w-X"), Y = await mk("b", "w-Y");
  try {
    const dk = rhex(32);
    const { ua, ub } = await upPair(A, B, dk);
    X.cmd(conn(dk, "dev-x", { psk_dk: rhex(32) }));
    Y.cmd(conn(dk, "dev-y", { psk_dk: rhex(32) }));
    const fa = await A.wait((e) => e.ev === "auth_failed", 20000);
    const fb = await B.wait((e) => e.ev === "auth_failed", 20000);
    await sleep(3000);
    const intrudersUp = [A, B].flatMap((p) => p.evs.filter((e) => e.ev === "peer_up" && /dev-[xy]/.test(e.device)));
    const xUp = [X, Y].flatMap((p) => p.evs.filter((e) => e.ev === "peer_up"));
    check(fa && fb && intrudersUp.length === 0 && xUp.length === 0, "wrong-key peers are rejected on both sides (auth_failed, never peer_up)", { fa: !!fa, fb: !!fb, intrudersUp, xUp });
    A.cmd({ cmd: "send_many", peer: ua.peer, n: 2000 });
    const s = await B.wait((e) => e.ev === "seq_done", 30000);
    check(s && s.ok, "the legitimate pair keeps working");
    void ub;
  } finally { await A.close(); await B.close(); await X.close(); await Y.close(); }
}

async function dupSuite() {
  console.log("\n== the same device id twice in a room (§2.6-3)");
  const A = await mk("r", "d-A"), B = await mk("b", "d-B"), C = await mk("r", "d-C"), O = await mk("r", "d-O");
  try {
    const dk = rhex(32);
    O.cmd(conn(dk, "dev-other"));
    A.cmd(conn(dk, "dev-same"));
    check(!!(await O.wait((e) => e.ev === "peer_up", 20000)), "first copy admitted and authenticated");
    B.cmd(conn(dk, "dev-same"));
    C.cmd(conn(dk, "dev-same"));
    const db = await B.wait((e) => e.ev === "dup", 15000), dc = await C.wait((e) => e.ev === "dup", 15000);
    check(db && dc, "later copies (browser, rust) are refused with a duplicate notice", { db: !!db, dc: !!dc });
    await sleep(2000);
    check(!A.evs.some((e) => e.ev === "dup" || (e.ev === "relay" && !e.up)), "the first copy keeps its connection");
    // restart with the same instance is a reconnect, not a duplicate
    A.cmd({ cmd: "restart", down_ms: 0 });
    const back = await O.wait((e) => e.ev === "peer_up" && e.device === "dev-same", 20000, O.evs.findIndex((e) => e.ev === "peer_up") + 1);
    check(back && !A.evs.some((e) => e.ev === "dup"), "a restart with the same instance id is not taken for a duplicate");
  } finally { await A.close(); await B.close(); await C.close(); await O.close(); }
}

// ------------------------------------------------------------------ pairing
async function pairingSuite() {
  console.log("\n== pairing (offer x join)");
  const bundle = { lib: "lib-" + rhex(4), relay: "wss://relay.example", salt: "c2FsdA==", iter: 600000, wrapped_dk: "d3JhcHBlZA==", name: "c2VhbGVk" };
  for (const combo of ["rr", "rb", "br", "bb"]) {
    const O = await mk(combo[0], `p-${combo}-O`), J = await mk(combo[1], `p-${combo}-J`), J2 = await mk(combo[1], `p-${combo}-J2`);
    try {
      O.cmd({ cmd: "pair_offer", relay: RELAY, bundle });
      const code = await O.wait((e) => e.ev === "pair_code", 20000);
      if (!check(code && /^[0-9A-Z]{4}-[0-9A-Z]{4}-[0-9A-Z]{4}$/.test(code.code), `${combo}: offer shows a code`, code)) continue;
      J.cmd({ cmd: "pair_join", relay: RELAY, code: code.code.toLowerCase(), timeout_ms: 30000 });
      const jr = await J.wait((e) => e.ev === "pair_result", 40000);
      const or = await O.wait((e) => e.ev === "pair_result", 20000);
      const canon = (o) => JSON.stringify(Object.keys(o).sort().map((k) => [k, o[k]]));
      const same = jr && jr.ok && canon(jr.bundle) === canon(bundle);
      check(same && or && or.ok, `${combo}: ${combo[0] === "r" ? "rust" : "browser"} offers, ${combo[1] === "r" ? "rust" : "browser"} joins: bundle delivered, both report success`, { jr, or });
      // single use: the code does not work again, and says so quickly (the offer left its room)
      const t2 = Date.now();
      J2.cmd({ cmd: "pair_join", relay: RELAY, code: code.code, timeout_ms: 30000 });
      const j2 = await J2.wait((e) => e.ev === "pair_result", 40000);
      const ms2 = Date.now() - t2;
      check(j2 && !j2.ok && /NoOffer/.test(j2.error) && ms2 < 10000, `${combo}: a used code finds nobody, fast (${ms2} ms)`, j2);
    } finally { await O.close(); await J.close(); await J2.close(); }
  }
  // expiry, and a second device during the window
  for (const k of ["r", "b"]) {
    const O = await mk(k, `px-${k}-O`), J = await mk(k === "r" ? "b" : "r", `px-${k}-J`);
    try {
      O.cmd({ cmd: "pair_offer", relay: RELAY, bundle, expiry_ms: 3000 });
      const code = await O.wait((e) => e.ev === "pair_code", 20000);
      const or = await O.wait((e) => e.ev === "pair_result", 10000);
      check(or && !or.ok && /Expired/.test(or.error), `${k === "r" ? "rust" : "browser"} offer expires`, or);
      const t1 = Date.now();
      J.cmd({ cmd: "pair_join", relay: RELAY, code: code.code, timeout_ms: 30000 });
      const jr = await J.wait((e) => e.ev === "pair_result", 40000);
      const ms1 = Date.now() - t1;
      check(jr && !jr.ok && /NoOffer/.test(jr.error) && ms1 < 10000, `joining with an expired code fails fast (${ms1} ms)`, jr);
    } finally { await O.close(); await J.close(); }
  }
  // a wrong code fails fast; an offering device that arrives after the joiner is still found
  for (const k of ["r", "b"]) {
    const O = await mk(k === "r" ? "b" : "r", `pl-${k}-O`), J = await mk(k, `pl-${k}-J`);
    try {
      const t0 = Date.now();
      J.cmd({ cmd: "pair_join", relay: RELAY, code: "ZZZZ-ZZZZ-ZZZ" + "Z", timeout_ms: 30000 });
      const wr = await J.wait((e) => e.ev === "pair_result", 40000);
      const ms0 = Date.now() - t0;
      check(wr && !wr.ok && /NoOffer/.test(wr.error) && ms0 < 10000, `${k === "r" ? "rust" : "browser"} joiner: a wrong code fails fast (${ms0} ms)`, wr);
      const code = "LATE-" + rhex(2).toUpperCase().replace(/[^0-9A-Z]/g, "0") + "-9RTD";
      const m = J.mark();
      J.cmd({ cmd: "pair_join", relay: RELAY, code, timeout_ms: 30000 });
      await sleep(1500);
      O.cmd({ cmd: "pair_offer", relay: RELAY, bundle, code });
      const jr = await J.wait((e) => e.ev === "pair_result", 40000, m);
      const or = await O.wait((e) => e.ev === "pair_result", 20000);
      check(jr && jr.ok && or && or.ok, `${k === "r" ? "rust" : "browser"} joiner first, offer 1.5 s later: still paired`, { jr, or });
    } finally { await O.close(); await J.close(); }
  }
}

// ------------------------------------------------------------------ run
try {
  for (const t of ONLY) {
    if (["rr", "rb", "br", "bb"].includes(t)) {
      for (let i = 0; i < REPEAT; i++) {
        if (REPEAT > 1) console.log(`\n-- ${t}: round ${i + 1} of ${REPEAT}`);
        await pairSuite(t);
        if (!argv.includes("--throughput-only")) await resumeSuite(t);
      }
    }
    else if (t === "multi") await multiSuite();
    else if (t === "wrongkey") await wrongKeySuite();
    else if (t === "dup") await dupSuite();
    else if (t === "pairing") await pairingSuite();
    else if (t === "relay") await relaySuite();
    else if (t === "resume") await resumeSuite("rr");
  }
} catch (e) {
  check(false, "suite crashed: " + (e.stack || e));
} finally {
  await relay.stop();
  web.close();
  cleanup();
  await sleep(1000);
  for (const d of profiles) { try { fs.rmSync(d, { recursive: true, force: true }); } catch (_) { /* still locked */ } }
}
results.finished = new Date().toISOString();
results.fails = fails;
const file = path.join(OUT, `interop-${results.started.replace(/[:.]/g, "-")}.json`);
fs.writeFileSync(file, JSON.stringify(results, null, 2));
console.log("\nthroughput (MB/s, receiver clock, single machine):");
for (const r of results.throughput) console.log(`  ${r.pair.padEnd(3)} ${r.direction.padEnd(5)} ${r.path.padEnd(15)} ${String(r.mb_s ?? "-").padStart(6)}  ${r.note}`);
console.log(`\n${results.checks.length - fails}/${results.checks.length} checks passed  (${file})`);
process.exit(fails ? 1 : 0);
