// The web app's CSP lets the page reach a relay that is not the build's relay
// (`https:` was added for dragged pictures:
// `connect-src 'self' wss: https:`), and still blocks plain http: and ws:.
//
// - a deploy-style build (`--relay=wss://relay.build.invalid`): `_headers` has exactly
//   `connect-src 'self' wss: https:` and no mention of the build relay;
// - a local relay (relay/test/dev.mjs, wrangler dev, plain ws on 127.0.0.1) behind a TLS
//   front on another port with a self-signed test certificate (web/tests/fixtures/tls-test-*.pem,
//   test use only; the browser starts with --ignore-certificate-errors), so it is a `wss://`
//   address like a user's own relay. The page, served with the generated headers, opens it
//   the way js/net.js does (`/v1/room/<32 hex>?id=…&inst=…`) and gets the relay's `welcome`,
//   with no CSP violation;
// - controls: `ws://` to the same relay and `fetch("http://…")` are blocked by `connect-src`;
//   `fetch("https://…")` and a `wss:` address that is not a relay are not blocked by CSP
//   (they just fail to connect).
//
//   node web/tests/csp_relay.mjs [browser.exe] [--port 8861]
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import https from "node:https";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { startRelay } from "../../relay/test/dev.mjs";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const PORT = +(argv[argv.indexOf("--port") + 1] || 0) || 8861;
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 500))); if (!ok) fails++; return ok; };

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-csp-"));
const OUT = path.join(tmp, "dist");
const BUILD_RELAY = "wss://relay.build.invalid";
const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${OUT}`, `--relay=${BUILD_RELAY}`], { encoding: "utf8" });
if (r.status !== 0) { console.error(r.stderr || r.stdout); process.exit(1); }
console.log("  " + r.stdout.trim());

// ---------------------------------------------------------------- the generated headers
const headers = fs.readFileSync(path.join(OUT, "_headers"), "utf8");
const csp = (headers.match(/Content-Security-Policy: (.*)/) || [])[1] || "";
const connect = csp.split(";").map((s) => s.trim()).find((s) => s.startsWith("connect-src"));
check(connect === "connect-src 'self' wss: https:", "_headers: connect-src is exactly 'self' wss: https:", connect);
check(!headers.includes("build.invalid"), "_headers: the build relay is not in the CSP");
check(!/connect-src[^;]*\b(http|ws):/.test(csp), "_headers: connect-src allows no http: or ws:");
check(fs.readdirSync(path.join(OUT, "assets")).some((f) => /^app-.*\.js$/.test(f) && fs.readFileSync(path.join(OUT, "assets", f), "utf8").includes(BUILD_RELAY)), "the build relay is still the app's default (in app.js)");

// ---------------------------------------------------------------- a local relay behind TLS
const relay = await startRelay({ port: PORT });
const tlsFront = https.createServer({
  key: fs.readFileSync(path.join(ROOT, "web", "tests", "fixtures", "tls-test-key.pem")),
  cert: fs.readFileSync(path.join(ROOT, "web", "tests", "fixtures", "tls-test-cert.pem")),
}, (req, res) => { res.statusCode = 404; res.end("websocket only"); });
tlsFront.on("upgrade", (req, socket, head) => {
  const up = net.connect(PORT, "127.0.0.1", () => {
    let raw = `${req.method} ${req.url} HTTP/1.1\r\n`;
    for (let i = 0; i < req.rawHeaders.length; i += 2) raw += `${req.rawHeaders[i]}: ${req.rawHeaders[i + 1]}\r\n`;
    up.write(raw + "\r\n"); if (head.length) up.write(head);
    socket.pipe(up); up.pipe(socket);
  });
  const end = () => { socket.destroy(); up.destroy(); };
  up.on("error", end); socket.on("error", end); socket.on("close", end); up.on("close", end);
});
await new Promise((res) => tlsFront.listen(0, "127.0.0.1", res));
const WSS = `wss://localhost:${tlsFront.address().port}`;
console.log(`  local relay ${relay.ws} behind ${WSS}`);

const srv = await serveDist(OUT);
const profile = fs.mkdtempSync(path.join(tmp, "profile-"));
let b;
try {
  b = await browser({ exe: EXE, profile, base: srv.base, args: ["--ignore-certificate-errors"] });
  const t = await b.tab();
  await t.go("/");
  const room = "ab".repeat(16);
  /** Open a WebSocket as js/net.js does; resolve with what happened, with the CSP violations seen meanwhile. */
  const open = (url) => t.js(`new Promise((res) => {
    window.__csp = [];
    let ws; try { ws = new WebSocket(${JSON.stringify(url)}); } catch (e) { return res(JSON.stringify({ threw: e.name, csp: __csp })); }
    const done = (o) => { try { ws.close(); } catch (_) {} setTimeout(() => res(JSON.stringify({ ...o, csp: __csp })), 150); };
    const timer = setTimeout(() => done({ timeout: true }), 8000);
    ws.onmessage = (e) => { clearTimeout(timer); done({ opened: true, first: String(e.data).slice(0, 120) }); };
    ws.onerror = () => { clearTimeout(timer); done({ error: true }); };
  })`).then((s) => JSON.parse(s));

  // The page uses a relay that is not the build relay.
  const ok = await open(`${WSS}/v1/room/${room}?id=csp-test-a&inst=1`);
  check(ok.opened && /"t":"welcome"/.test(ok.first), "the page connects to a wss:// relay that is not the build relay and gets welcome", ok);
  check(!ok.csp.length, "no CSP violation for that connection", ok.csp);

  // Controls: what stays closed.
  const plain = await open(`${relay.ws}/v1/room/${room}?id=csp-test-b&inst=1`);
  check(!plain.opened && plain.csp.some((v) => v.startsWith("connect-src")), "ws:// to the same relay is blocked by connect-src", plain);
  /** fetch() from the page; how it ended and the CSP violations it caused. */
  const fetchFrom = async (url) => {
    const s = await t.js(`(window.__csp = [], fetch(${JSON.stringify(url)}).then(() => "reached", () => "failed"))`);
    await wait(100);
    return { s, csp: JSON.parse(await t.js("JSON.stringify(__csp)")) };
  };
  const http = await fetchFrom("http://example.invalid/x");
  check(http.s === "failed" && http.csp.some((v) => v.startsWith("connect-src")), "fetch to an http:// address is blocked by connect-src", http);
  const secure = await fetchFrom("https://example.invalid/x");
  check(secure.s === "failed" && !secure.csp.length, "fetch to an https:// address is not stopped by CSP (it only fails to connect)", secure);
  const other = await open(`wss://localhost:1/v1/room/${room}?id=csp-test-c&inst=1`);
  check(!other.opened && !other.csp.length, "another wss:// address is not stopped by CSP (it only fails to connect)", other);
} finally {
  if (b) await b.close();
  srv.close(); tlsFront.close(); await relay.stop();
  await rmrf(tmp);
}
console.log(fails ? `\n${fails} FAILED` : "\nall ok");
process.exit(fails ? 1 : 0);
