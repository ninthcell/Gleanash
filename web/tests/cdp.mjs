// Shared helpers for the browser tests: a headless Edge/Chrome driven over
// the DevTools protocol (no npm packages), and a small static server for a
// web/build.mjs output that applies its generated _headers (so the CSP is
// exercised as deployed).
import { spawn, execFile, execFileSync } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";

// The browser the tests fall back to when no path is given. tools/sweep.mjs passes its own (SWEEP_BROWSER, else Edge on Windows, Chrome or
// Edge on macOS); a test run by hand on a Mac uses SWEEP_BROWSER or Chrome here. Windows is as it was.
export const EDGE = process.platform === "darwin"
  ? process.env.SWEEP_BROWSER || "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
  : "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe";
export const wait = (ms) => new Promise((r) => setTimeout(r, ms));

export function killTree(pid) {
  try {
    if (process.platform === "win32") execFileSync("taskkill", ["/T", "/F", "/PID", String(pid)], { stdio: "ignore" });
    else process.kill(pid, "SIGKILL");
  } catch (_) { /* gone */ }
}

/**
 * On Windows, stop every Edge/Chrome process of `profile` until none is left (resolves with the milliseconds
 * that took, or -1 after `limitMs`). Killing only the process tree is not enough: a child that was reparented
 * when its root died kept the profile locked for good, and the next browser on that profile could not open
 * it. `t0` lets a caller measure from before its own taskkill.
 */
function killProfile(profile, limitMs = 120000, t0 = Date.now()) {
  if (process.platform !== "win32") return Promise.resolve(0);
  const dir = String(profile).replace(/'/g, "''");
  const ps = `$dir = '${dir}'; $d = Get-Date; while ($true) {
  $procs = @(Get-CimInstance Win32_Process -Filter "Name='msedge.exe' OR Name='chrome.exe'" | Where-Object { $_.CommandLine -and $_.CommandLine.Contains($dir) });
  if ($procs.Count -eq 0) { 'gone'; break }
  foreach ($p in $procs) { try { Stop-Process -Id $p.ProcessId -Force -ErrorAction Stop } catch {} }
  if (((Get-Date) - $d).TotalMilliseconds -ge ${limitMs}) { 'left'; break }
  Start-Sleep -Milliseconds 200
}`;
  return new Promise((r) => execFile("powershell", ["-NoProfile", "-NonInteractive", "-Command", ps], { windowsHide: true }, (e, so) =>
    r(String(so || "").trim() === "gone" ? Date.now() - t0 : -1)));
}

const MIME = { ".html": "text/html; charset=utf-8", ".js": "text/javascript; charset=utf-8", ".css": "text/css; charset=utf-8", ".svg": "image/svg+xml", ".png": "image/png", ".gif": "image/gif", ".ico": "image/x-icon", ".json": "application/json", ".webmanifest": "application/manifest+json", ".txt": "text/plain", ".wasm": "application/wasm" };

/** Serve a build directory with its _headers. Returns { base, close, setRoot }. */
export async function serveDist(dir, port = 0) {
  let root = path.resolve(dir);
  function headersFor(p) {
    const out = {};
    let rule = null;
    for (const line of fs.readFileSync(path.join(root, "_headers"), "utf8").split(/\r?\n/)) {
      if (!line.trim() || line.startsWith("#")) continue;
      if (!/^\s/.test(line)) { const pat = line.trim(); rule = pat.endsWith("*") ? p.startsWith(pat.slice(0, -1)) : p === pat; continue; }
      if (rule) { const i = line.indexOf(":"); out[line.slice(0, i).trim()] = line.slice(i + 1).trim(); }
    }
    return out;
  }
  const srv = http.createServer((req, res) => {
    const p = decodeURIComponent(new URL(req.url, "http://x").pathname);
    const file = path.join(root, p === "/" ? "index.html" : p);
    if (!file.startsWith(root) || p.startsWith("/_") || !fs.existsSync(file) || fs.statSync(file).isDirectory()) { res.statusCode = 404; return res.end("not found"); }
    res.writeHead(200, { "Content-Type": MIME[path.extname(file)] || "application/octet-stream", ...headersFor(p) });
    res.end(fs.readFileSync(file));
  });
  await new Promise((r) => srv.listen(port, "127.0.0.1", r));
  return { base: `http://localhost:${srv.address().port}`, port: srv.address().port, close: () => srv.close(), setRoot: (d) => { root = path.resolve(d); } };
}

/**
 * A headless browser with its own profile. `tab()` opens a page in the default context (shared storage).
 * `gpu`: a real window with the GPU instead (needs a desktop session): small, in the screen's top-left corner.
 * Its anti-occlusion switches are needed: a window Windows thinks is covered never requests its media.
 */
export async function browser({ exe = EDGE, profile, lang = "ko-KR", base, args = [], gpu = false }) {
  // The browser picks a free DevTools port itself (port 0) and writes it to DevToolsActivePort in
  // the profile: a random port from a fixed range could be another test's browser or a relay's
  // inspector, and this test would then drive (or close) someone else's browser.
  // --disable-sync: Edge otherwise signs the fresh profile in with the Windows account (a
  // sync-confirmation dialog) and syncs that account's extensions into it within seconds
  // (seen: a userscript manager opening its pages); --disable-extensions keeps any out.
  const portFile = path.join(profile, "DevToolsActivePort");
  try { fs.rmSync(portFile, { force: true }); } catch (_) { /* a killed browser's file still held: overwritten */ }
  const mode = gpu
    ? ["--window-position=0,0", "--window-size=480,360", "--disable-backgrounding-occluded-windows", "--disable-renderer-backgrounding", "--disable-features=CalculateNativeWinOcclusion"]
    : ["--headless=new", "--disable-gpu"];
  const proc = spawn(exe, [...mode, "--no-first-run", "--no-default-browser-check", "--disable-sync", "--disable-extensions", "--remote-debugging-port=0", `--user-data-dir=${profile}`, `--lang=${lang}`, `--accept-lang=${lang}`, ...args, "about:blank"], { stdio: "ignore" });
  let ver;
  // 30 s: a loaded machine (other browser suites, a busy disk) can keep a fresh headless Edge from writing its
  // DevTools port for longer than the old 15 s. A browser that is merely slow gets the extra time; one that
  // failed is killed (with any process of its profile) before the error goes back to the caller's retry.
  const startBy = Date.now() + 30000;
  while (Date.now() < startBy && !ver) {
    await wait(100);
    try {
      const [port, wsPath] = fs.readFileSync(portFile, "utf8").split(/\r?\n/);
      const v = await (await fetch(`http://127.0.0.1:${port}/json/version`, { signal: AbortSignal.timeout(2000) })).json();
      if (v.webSocketDebuggerUrl && v.webSocketDebuggerUrl.endsWith(wsPath)) ver = v; // this browser, not an earlier one's file
    } catch (_) { /* not up yet */ }
  }
  if (!ver) {
    killTree(proc.pid);
    await killProfile(profile, 30000);
    throw new Error("browser did not start");
  }
  const ws = new WebSocket(ver.webSocketDebuggerUrl);
  await new Promise((r, j) => { ws.onopen = r; ws.onerror = j; });
  let seq = 0, macUserAgent = "";
  const pending = new Map(), listeners = [];
  ws.onmessage = (m) => {
    const msg = JSON.parse(m.data);
    if (msg.id && pending.has(msg.id)) { pending.get(msg.id)(msg); pending.delete(msg.id); }
    else if (msg.method) for (const l of listeners) l(msg);
  };
  ws.onclose = () => { for (const f of pending.values()) f({ error: { message: "closed" } }); pending.clear(); };
  // Every call answers within 60 s (a crashed page never answers).
  const send = (method, params = {}, sessionId) => new Promise((r) => {
    if (ws.readyState !== 1) return r({ error: { message: "closed" } });
    const id = ++seq;
    const timer = setTimeout(() => { pending.delete(id); r({ error: { message: "timeout: " + method } }); }, 60000);
    pending.set(id, (m) => { clearTimeout(timer); r(m); });
    ws.send(JSON.stringify({ id, method, params, sessionId }));
  });

  /** `net`: record failed requests in `netFail` (Network domain on: not for tests that move big bodies). */
  async function tab({ context, net } = {}) {
    const params = { url: "about:blank" };
    if (context) params.browserContextId = context;
    const { targetId } = (await send("Target.createTarget", params)).result;
    const sid = (await send("Target.attachToTarget", { targetId, flatten: true })).result.sessionId;
    const s = (m, p) => send(m, p, sid);
    const errors = [], bindings = new Map(), logs = [], paused = [], netFail = [], netUrl = new Map(), dialogs = [];
    listeners.push((msg) => {
      if (msg.sessionId !== sid) return;
      if (msg.method === "Network.requestWillBeSent") netUrl.set(msg.params.requestId, msg.params.request.url);
      if (msg.method === "Network.loadingFailed") netFail.push(`${new Date().toISOString()} ${netUrl.get(msg.params.requestId) || "?"}: ${msg.params.errorText}${msg.params.canceled ? " (canceled)" : ""}`);
      if (msg.method === "Runtime.exceptionThrown") errors.push(msg.params.exceptionDetails.exception?.description || msg.params.exceptionDetails.text);
      if (msg.method === "Runtime.consoleAPICalled") { const text = msg.params.args.map((a) => a.value ?? a.description).join(" "); logs.push(msg.params.type + ": " + text); if (process.env.PAGE_LOG) console.log("    [page]", text.slice(0, 300)); }
      if (msg.method === "Debugger.paused") paused.push(msg.params);
      if (msg.method === "Page.javascriptDialogOpening") dialogs.push(msg.params); // answered by the test (Page.handleJavaScriptDialog)
      if (msg.method === "Runtime.bindingCalled" && bindings.has(msg.params.name)) bindings.get(msg.params.name)(msg.params.payload);
    });
    await s("Page.enable"); await s("Runtime.enable"); if (net) await s("Network.enable");
    await s("Emulation.setDeviceMetricsOverride", { width: 420, height: 860, deviceScaleFactor: 1, mobile: false });
    // On a Mac the browser's navigator.platform is "MacIntel", and the app reads "MacIntel" with touch points as an iPad
    // (web/js/5c-install.js ENV.ios: Safari's desktop-site mode), which puts it in temporary mode with the install gate. The tests
    // emulate touch (maxTouchPoints 5) on a desktop browser, which a real Mac never has: they say "Win32", as the Windows runs do
    //A test that picks its own user agent (install_gate, lan_help) overrides this afterwards.
    if (process.platform === "darwin") await s("Emulation.setUserAgentOverride", { userAgent: macUserAgent ||= (await send("Browser.getVersion")).result.userAgent, platform: "Win32" });
    await s("Page.addScriptToEvaluateOnNewDocument", { source: `window.__csp = []; addEventListener("securitypolicyviolation", (e) => __csp.push(e.violatedDirective + " " + e.blockedURI));` });
    const js = async (expr) => {
      const r = await s("Runtime.evaluate", { expression: expr, awaitPromise: true, returnByValue: true });
      if (r.error) return "EXCEPTION " + r.error.message;
      const x = r.result;
      if (x && x.exceptionDetails) return "EXCEPTION " + (x.exceptionDetails.exception?.description || x.exceptionDetails.text);
      return x && x.result && x.result.value;
    };
    /**
     * A page script that may take longer than one call's 60 s (it writes a file piece by piece, every piece a durable
     * transaction: seconds on a quiet machine, minutes while other tests flush the same drive): started in the page and
     * asked for every 200 ms, for at most `ms`. Returns what `js` would: its value, or "EXCEPTION …".
     */
    let taskSeq = 0;
    const long = async (expr, ms = 300000) => {
      const name = `__task${++taskSeq}`;
      const started = await js(`(() => { const t = window.${name} = { done: false }; Promise.resolve().then(() => (${expr})).then((v) => { t.value = v; t.done = true; }, (e) => { t.error = String((e && (e.stack || e.message)) || e); t.done = true; }); return true; })()`);
      if (started !== true) return started;
      for (const end = Date.now() + ms; ;) {
        const t = await js(`window.${name}.done ? window.${name} : null`);
        if (typeof t === "string" && t.startsWith("EXCEPTION")) return t;
        if (t) { await js(`delete window.${name}`); return t.error !== undefined ? "EXCEPTION " + t.error : t.value; }
        if (Date.now() > end) return `EXCEPTION timeout: the page script did not end in ${ms / 1000} s`;
        await wait(200);
      }
    };
    const until = async (expr, ms = 15000) => { const end = Date.now() + ms; while (Date.now() < end) { const v = await js(expr); if (v && !(typeof v === "string" && v.startsWith("EXCEPTION"))) return true; await wait(100); } return false; };
    /**
     * For a state the page shows only for a moment (a scroll thumb that fades 650 ms after the last scroll, a toast): polling it
     * with `until` misses it when each call takes longer than that (a loaded machine). `latch(expr)` watches the document's class
     * and child changes in the page and remembers that `expr` was true at any of them (and now); wait for it with
     * `until(latched)` (the returned name's page variable). Install it before whatever causes the state.
     */
    let latchSeq = 0;
    const latch = async (expr) => {
      const name = `__latch${++latchSeq}`;
      await js(`(() => { window.${name} = false; const look = () => { if (!window.${name}) { try { if (${expr}) window.${name} = true; } catch (_) { /* not there yet */ } } }; new MutationObserver(look).observe(document, { subtree: true, childList: true, attributes: true, attributeFilter: ["class", "style"] }); look(); })()`);
      return `window.${name}`;
    };
    const go = async (url) => { await s("Page.navigate", { url: (base || "") + url }); await until(`document.readyState === "complete" && !document.querySelector(".boot")`, 20000); };
    const bind = async (name, fn) => { bindings.set(name, fn); await s("Runtime.addBinding", { name }); };
    const close = () => send("Target.closeTarget", { targetId });
    return { s, js, long, until, latch, go, bind, close, errors, logs, paused, netFail, dialogs, targetId };
  }
  return {
    proc, send, tab,
    async newContext() { return (await send("Target.createBrowserContext")).result.browserContextId; },
    async close() { try { await send("Browser.close"); } catch (_) { /* gone */ } ws.close(); await wait(300); killTree(proc.pid); await killProfile(profile, 10000); },
    /**
     * Kill the whole browser at once (a crash), then stop every process of this profile still left.
     * On Windows a killed process can leave a child behind (reparented when the root died) or stay
     * in the process list holding its files while its last I/O drains (seen: over a minute with the
     * disk busy, a strict IndexedDB write in flight). A browser started on the profile meanwhile
     * finds IndexedDB's LevelDB LOCK taken, or Edge forwards the new start to the old process and
     * never writes a new DevTools port, so the test must wait until none is left. Resolves with the
     * milliseconds that took (-1: still there after 120 s).
     */
    async kill() {
      ws.close();
      const t0 = Date.now();
      killTree(proc.pid);
      if (process.platform !== "win32") return 0;
      return killProfile(profile, 120000, t0);
    },
  };
}

/** Remove a directory, retrying while a killed browser still holds files. */
export async function rmrf(dir) {
  for (let i = 0; i < 60; i++) {
    try { fs.rmSync(dir, { recursive: true, force: true }); if (!fs.existsSync(dir)) return; } catch (_) { /* still locked */ }
    await wait(500);
  }
  console.log("  (could not remove " + dir + ")");
}
