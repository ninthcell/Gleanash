// Sustained tunnel throughput through the local relay with its default limits
// the interop suite's tunnel transfers are 9 MiB (144 chunks), which the
// 600-message burst covers, so they never reach the sustained rate limit. This
// sends many 9 MiB streams back to back over the tunnel (no direct path) and
// reports the aggregate rate and whether the relay closed the connection (4029).
//
//   cargo build -p gleanash-net --release --example netpeer
//   node net/tests/tunnel_sustain.mjs [--port 8841] [--streams 12] [--pace-ms 0] [--vars RATE_PER_SEC=2000,RATE_BURST=4000]
import { spawn } from "node:child_process";
import path from "node:path";
import readline from "node:readline";
import { fileURLToPath } from "node:url";
import { startRelay, killTree } from "../../relay/test/dev.mjs";

const ROOT = path.join(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const argv = process.argv.slice(2);
const opt = (k, d) => { const i = argv.indexOf(k); return i >= 0 ? argv[i + 1] : d; };
const PORT = +opt("--port", 8841), STREAMS = +opt("--streams", 12), PACE = +opt("--pace-ms", 0);
const vars = Object.fromEntries(String(opt("--vars", "")).split(",").filter(Boolean).map((kv) => kv.split("=")));
const BIN = path.join(ROOT, "target", "release", "examples", process.platform === "win32" ? "netpeer.exe" : "netpeer");
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const rhex = (n) => [...crypto.getRandomValues(new Uint8Array(n))].map((b) => b.toString(16).padStart(2, "0")).join("");
const SIZE = 9 << 20;

const procs = [];
function peer(name) {
  const p = spawn(BIN, [], { stdio: ["pipe", "pipe", "ignore"], windowsHide: true });
  procs.push(p);
  const evs = [];
  readline.createInterface({ input: p.stdout }).on("line", (l) => { try { const e = JSON.parse(l); e.at = Date.now(); evs.push(e); } catch (_) { /* noise */ } });
  return { name, evs, cmd: (o) => p.stdin.write(JSON.stringify(o) + "\n"),
    async wait(f, ms = 30000, from = 0) { const end = Date.now() + ms; while (Date.now() < end) { for (let i = from; i < evs.length; i++) if (f(evs[i])) return evs[i]; await sleep(20); } return null; } };
}

const relay = await startRelay({ port: PORT, vars });
let code = 0;
try {
  const A = peer("A"), B = peer("B");
  const dk = rhex(32), inst = () => rhex(6);
  const conn = (device) => ({ cmd: "connect", relay: relay.ws, dk, device, inst: inst(), stun: null, direct: false, tuning: {},
    timeouts: { peer_timeout: 60000, leave_grace: 5000, rto: 1500, direct_stall: 2000, ice: 15000, direct_retry: 2000, reconnect_max: 3000, handshake: 2000 } });
  A.cmd(conn("dev-A")); B.cmd(conn("dev-B"));
  const ua = await A.wait((e) => e.ev === "peer_up"), ub = await B.wait((e) => e.ev === "peer_up");
  if (!ua || !ub) throw new Error("peers did not come up");
  console.log(`relay vars: ${JSON.stringify(vars)}  path: ${ua.path}`);
  const t0 = Date.now();
  let ok = 0;
  for (let s = 1; s <= STREAMS; s++) {
    const m = B.evs.length;
    B.cmd({ cmd: "blob_expect", peer: ub.peer, stream: s, size: SIZE, seed: s * 7919, ...(PACE ? { pace_ms: PACE } : {}) });
    const d = await B.wait((e) => e.ev === "blob_done" && e.stream === s, 60000, m);
    if (d && d.ok) ok++;
    console.log(`  stream ${s}: ${d ? `${d.mb_s} MB/s${d.ok ? "" : " CORRUPT"}` : "TIMEOUT"}`);
    if (!d) break;
  }
  const secs = (Date.now() - t0) / 1000;
  const closes = [...A.evs, ...B.evs].filter((e) => e.ev === "relay" && e.up === false);
  const notices = [...A.evs, ...B.evs].filter((e) => e.ev === "notice").map((e) => e.text);
  console.log(`${ok}/${STREAMS} streams intact, ${(ok * 9 / secs).toFixed(1)} MB/s aggregate over ${secs.toFixed(1)} s (${Math.round(ok * 9 * 16 / secs)} chunks/s of 64 KiB)`);
  console.log(`relay connection drops: ${closes.length}${closes.length ? " " + JSON.stringify(closes.map((e) => e.reason)) : ""}${notices.length ? "  notices: " + JSON.stringify(notices.slice(0, 5)) : ""}`);
  code = ok === STREAMS ? 0 : 1;
} catch (e) {
  console.log("FAIL " + (e.stack || e));
  code = 1;
} finally {
  for (const p of procs) killTree(p.pid);
  await relay.stop();
}
process.exit(code);
