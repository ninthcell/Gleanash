// The Mac app driven by a test. WKWebView has no debugging port, so everything goes over the control channel of a debug build
// (src/control_stdin.rs): the dispatcher's commands, and `test_eval` / `test_shot` for the page (src/mac.rs `page_test`).
// The window opens off the screen and never becomes active, so nobody's work on this Mac is disturbed; no keyboard or
// mouse input is made.
import { spawn } from "node:child_process";

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

/**
 * Start `exe` with its own profile folder. `pos` is where its window goes ("x,y,width,height"; the default is off the screen).
 * Returns `{ ask, evaluate, until, shot, marks, events, quit, kill, exited }`.
 */
export function start({ exe, profile, args = [], env = {}, pos = "-6000,200,1280,800" }) {
  const p = spawn(exe, [...args, "--pos", pos], {
    env: { ...process.env, GLEANASH_APPDATA: profile, GLEANASH_TEST_CONTROL: "1", ...env },
    stdio: ["pipe", "pipe", "pipe"],
  });
  const app = { p, marks: [], events: [], stderr: "", exited: null };
  const waiting = new Map();
  let buf = "", n = 0, evals = 0;
  p.stdout.setEncoding("utf8");
  p.stdout.on("data", (d) => {
    buf += d;
    for (let i; (i = buf.indexOf("\n")) >= 0; buf = buf.slice(i + 1)) {
      const line = buf.slice(0, i).trim();
      if (!line.startsWith("@")) continue;
      let m;
      try { m = JSON.parse(line.slice(1)); } catch { continue; }
      if (m.mark) app.marks.push(m);
      else if (m.id !== undefined && waiting.has(m.id)) { waiting.get(m.id)(m); waiting.delete(m.id); }
      else app.events.push(m);
    }
  });
  p.stderr.setEncoding("utf8");
  p.stderr.on("data", (d) => { app.stderr += d; });
  p.on("exit", (code, signal) => { app.exited = { code, signal }; for (const f of waiting.values()) f({ ok: false, code: "exited", error: `the app ended: ${JSON.stringify(app.exited)}\n${app.stderr.slice(-1500)}` }); waiting.clear(); });

  /** One command to the dispatcher (or a test command of the shell); its result. */
  app.ask = (cmd, params = {}, ms = 60000) => new Promise((res, rej) => {
    if (app.exited) return rej(new Error(`${cmd}: the app ended ${JSON.stringify(app.exited)}\n${app.stderr.slice(-1500)}`));
    const id = ++n;
    const timer = setTimeout(() => { waiting.delete(id); rej(new Error(`${cmd}: no answer in ${ms} ms`)); }, ms);
    waiting.set(id, (m) => { clearTimeout(timer); m.ok ? res(m.result) : rej(Object.assign(new Error(`${cmd}: ${m.error || JSON.stringify(m)}`), { code: m.code })); });
    p.stdin.write(JSON.stringify({ id, cmd, ...params }) + "\n");
  });
  const raw = async (js) => {
    const r = await app.ask("test_eval", { js });
    if (r.error) throw new Error("page: " + r.error);
    return r.value;
  };
  /** `body` run in the page as the body of an async function; the value it returns (as JSON). */
  app.evaluate = async (body, ms = 60000) => {
    const id = ++evals;
    await raw(`(() => { const T = window.__gl_test || (window.__gl_test = {}); (async () => { ${body}\n })().then((v) => { T[${id}] = { v: v === undefined ? null : v }; }, (e) => { T[${id}] = { e: String((e && e.stack && e.message + "\\n" + e.stack) || e) }; }); return 1; })()`);
    for (const t0 = Date.now(); ;) {
      const r = await raw(`(() => { const T = window.__gl_test || {}, r = T[${id}]; if (!r) return ""; delete T[${id}]; return JSON.stringify(r); })()`);
      if (r) { const m = JSON.parse(r); if (m.e !== undefined) throw new Error("in the page: " + m.e); return m.v; }
      if (Date.now() - t0 > ms) throw new Error(`page: no value in ${ms} ms: ${body.slice(0, 200)}`);
      await sleep(30);
    }
  };
  /** Wait until the expression is truthy in the page (which may not be there yet); its value, or false after `ms`. */
  app.until = async (expr, ms = 20000) => {
    for (const t0 = Date.now(); ;) {
      let v = false;
      try { v = await app.evaluate(`try { return await (${expr}); } catch (_) { return false; }`); } catch (e) { if (!/no window|no page yet/.test(e.message)) throw e; }
      if (v) return v;
      if (Date.now() - t0 > ms) return false;
      await sleep(80);
    }
  };
  /** The page as a TIFF file. */
  app.shot = async (file) => { const r = await app.ask("test_shot", { path: file }); if (r.error) throw new Error("shot: " + r.error); };
  app.waitExit = async (ms = 30000) => { for (const t0 = Date.now(); !app.exited && Date.now() - t0 < ms;) await sleep(50); return app.exited; };
  app.quit = async () => { app.ask("quit").catch(() => {}); return app.waitExit(); };
  app.kill = () => { if (!app.exited) p.kill("SIGKILL"); };
  return app;
}
