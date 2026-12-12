// A minimal Chrome DevTools Protocol client for the phone tools (tools/phone-trace.mjs): the app's page of a
// Chrome reached through `adb forward`. No dependencies (Node 22+ has WebSocket).
const APP = /^https:\/\/gleanash\.pages\.dev\//;

/** The app's page: {send(method, params), eval(expression) → value, close()}. `port`: the forwarded DevTools port. */
export async function attach(port, match = APP) {
  const list = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
  const t = list.find((x) => x.type === "page" && match.test(x.url));
  if (!t) throw new Error(`no app page on port ${port}: open the PWA on the phone (adb forward tcp:${port} localabstract:chrome_devtools_remote)`);
  const ws = new WebSocket(t.webSocketDebuggerUrl);
  await new Promise((res, rej) => { ws.onopen = res; ws.onerror = () => rej(new Error("DevTools socket refused")); });
  let id = 0;
  const waiting = new Map(), listeners = [];
  ws.onmessage = (e) => {
    const m = JSON.parse(e.data);
    if (m.id === undefined) { for (const f of listeners) f(m); return; }
    const w = waiting.get(m.id);
    if (!w) return;
    waiting.delete(m.id);
    if (m.error) w.rej(new Error(m.error.message)); else w.res(m.result);
  };
  const send = (method, params = {}) => new Promise((res, rej) => {
    waiting.set(++id, { res, rej });
    ws.send(JSON.stringify({ id, method, params }));
  });
  const evaluate = async (expression) => {
    const r = await send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
    if (r.exceptionDetails) throw new Error("in the page: " + (r.exceptionDetails.exception?.description || r.exceptionDetails.text));
    return r.result.value;
  };
  return { send, eval: evaluate, on: (f) => listeners.push(f), close: () => ws.close(), url: t.url };
}
