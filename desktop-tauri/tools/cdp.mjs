// Minimal Chrome DevTools Protocol client (Node 22 WebSocket) for the shell's
// WebView2, started with --remote-debugging-port (test mode only).
export async function connect(port, { timeout = 30000, match = "tauri.localhost" } = {}) {
  const t0 = Date.now();
  let target;
  for (;;) {
    try {
      const list = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
      target = list.find((x) => x.type === "page" && x.url.includes(match));
      if (target) break;
    } catch (_) { /* not up yet */ }
    if (Date.now() - t0 > timeout) throw new Error("no CDP target");
    await new Promise((r) => setTimeout(r, 100));
  }
  const ws = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((r, j) => { ws.onopen = r; ws.onerror = j; });
  let id = 0;
  const pending = new Map(), handlers = [];
  let closed = false;
  ws.onclose = () => { closed = true; for (const { rej } of pending.values()) rej(new Error("CDP closed")); pending.clear(); };
  ws.onmessage = (m) => {
    const d = JSON.parse(m.data);
    if (d.id && pending.has(d.id)) { const { res, rej } = pending.get(d.id); pending.delete(d.id); d.error ? rej(new Error(JSON.stringify(d.error))) : res(d.result); }
    else for (const h of handlers) h(d);
  };
  const send = (method, params = {}) => new Promise((res, rej) => { const i = ++id; pending.set(i, { res, rej }); ws.send(JSON.stringify({ id: i, method, params })); });
  const evaluate = async (expr) => {
    const r = await send("Runtime.evaluate", { expression: expr, awaitPromise: true, returnByValue: true });
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception ? r.exceptionDetails.exception.description : JSON.stringify(r.exceptionDetails));
    return r.result.value;
  };
  return { send, evaluate, on: (h) => handlers.push(h), close: () => ws.close(), get closed() { return closed; } };
}
