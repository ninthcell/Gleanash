// The service worker's two doors (web/sw.js), run under Node with a made-up
// `self`: who may POST to the share target, and what an `/__orig/` answer looks like
// (headers, type, no navigation). The same in a real browser: share_orig.mjs.
//
//   node web/tests/sw_unit.mjs
import fs from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { fileURLToPath } from "node:url";

let fails = 0;
const check = (ok, what, got) => {
  console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got)));
  if (!ok) fails++;
};

const APP = "https://go.example.test";
const FILE = Uint8Array.from({ length: 3 * (1 << 20) }, (_, i) => i % 251);
const parked = new Map();
let pageMime = "video/mp4";
const page = {
  id: "p1",
  postMessage(msg, [port]) {
    const bytes = msg.token === "gone" ? null : FILE.slice(msg.start, Math.min(msg.end, FILE.length)).buffer;
    port.postMessage(bytes ? { ok: true, total: FILE.length, mime: pageMime, bytes } : { ok: false });
    port.close();
  },
};
const listeners = {};
const ports = [];
const sandbox = {
  self: { addEventListener: (t, f) => (listeners[t] = f), clients: { get: async () => page, matchAll: async () => [] } },
  location: new URL(APP + "/sw.js"),
  caches: { open: async () => ({ put: async (k, v) => parked.set(k, v) }) },
  MessageChannel: class extends MessageChannel { constructor() { super(); ports.push(this.port1); } },
  URL, Response, ReadableStream, File, Uint8Array, setTimeout, clearTimeout, encodeURIComponent,
};
// `Response.redirect` of Node wants an absolute address; a worker resolves it against itself.
sandbox.Response = class extends Response { static redirect(u, s) { return Response.redirect(new URL(u, APP), s); } };
vm.runInNewContext(fs.readFileSync(path.join(path.dirname(fileURLToPath(import.meta.url)), "..", "sw.js"), "utf8"), sandbox);

/** The worker's answer to a request (null: it lets it through). */
async function ask({ url, method = "GET", mode = "cors", referrer = "", headers = {}, form }) {
  let answer = null;
  listeners.fetch({
    request: { url: APP + url, method, mode, referrer, headers: new Headers(headers), formData: async () => form },
    clientId: "p1",
    respondWith: (p) => (answer = p),
  });
  return answer;
}

console.log("who may POST /share");
const share = async (headers, referrer = "") => {
  parked.clear();
  const form = new FormData();
  form.append("url", "https://example.com/a.jpg");
  form.append("files", new File([new Uint8Array([1, 2, 3])], "a.png", { type: "image/png" }));
  const r = await ask({ url: "/share", method: "POST", mode: "navigate", headers, referrer, form });
  return { status: r.status, parked: parked.size };
};
for (const [what, headers, referrer] of [
  ["no Origin, no Sec-Fetch-Site", {}],
  ["Sec-Fetch-Site: none", { "Sec-Fetch-Site": "none" }],
  ["Origin: null (the share sheet, or a page that hides itself)", { Origin: "null" }],
  ["the app's own origin", { Origin: APP }],
  ["an Android app as referrer", {}, "android-app://com.example.app/"],
]) {
  const r = await share(headers, referrer);
  check(r.status === 303 && r.parked === 2, "parked: " + what, r);
}
for (const [what, headers, referrer] of [
  ["Sec-Fetch-Site: cross-site", { "Sec-Fetch-Site": "cross-site" }],
  ["Sec-Fetch-Site: same-site", { "Sec-Fetch-Site": "same-site" }],
  ["another site's Origin", { Origin: "https://evil.example" }],
  ["another site's referrer", { Origin: "null" }, "https://evil.example/page"],
  ["a sibling host's Origin", { Origin: "https://x.go.example.test" }],
]) {
  const r = await share(headers, referrer);
  check(r.status === 403 && r.parked === 0, "refused: " + what, r);
}

console.log("/__orig/");
const guarded = (r) => r.headers.get("Content-Security-Policy") === "sandbox; default-src 'none'" && r.headers.get("X-Content-Type-Options") === "nosniff";
const orig = (o = {}) => ask({ url: "/__orig/tok", ...o });
let r = await orig();
let body = new Uint8Array(await r.arrayBuffer());
check(r.status === 200 && guarded(r) && r.headers.get("Content-Type") === "video/mp4" && body.length === FILE.length && Buffer.from(body).equals(Buffer.from(FILE)), "the whole file, streamed, with the headers", { status: r.status, length: body.length });
r = await orig({ headers: { Range: "bytes=100-199" } });
body = new Uint8Array(await r.arrayBuffer());
check(r.status === 206 && guarded(r) && r.headers.get("Content-Range") === `bytes 100-199/${FILE.length}` && Buffer.from(body).equals(Buffer.from(FILE.slice(100, 200))), "a range", r.headers.get("Content-Range"));
r = await orig({ headers: { Range: "bytes=-10" } });
check(r.status === 206 && guarded(r) && r.headers.get("Content-Range") === `bytes ${FILE.length - 10}-${FILE.length - 1}/${FILE.length}`, "a suffix range", r.headers.get("Content-Range"));
r = await orig({ headers: { Range: `bytes=${FILE.length}-` } });
check(r.status === 416 && guarded(r), "a range past the end", r.status);
r = await ask({ url: "/__orig/gone" });
check(r.status === 404 && guarded(r), "an unknown token", r.status);
r = await orig({ mode: "navigate" });
check(r.status === 404 && guarded(r) && (await r.text()) === "", "a navigation gets nothing", r.status);
for (const [mime, want] of [
  ["video/quicktime", "video/quicktime"],
  ["audio/x-ms-wma", "audio/x-ms-wma"],
  ["audio/mp4", "audio/mp4"],
  ["video/mp4,text/html", "application/octet-stream"],
  ["text/html", "application/octet-stream"],
  ["image/svg+xml", "application/octet-stream"],
  ["video/mp4; x=1", "application/octet-stream"],
  ["video/mp4\r\ntext/html", "application/octet-stream"],
  ["", "application/octet-stream"],
]) {
  pageMime = mime;
  for (const headers of [{}, { Range: "bytes=0-9" }]) {
    r = await orig({ headers });
    await r.arrayBuffer();
    check(r.headers.get("Content-Type") === want, `type ${JSON.stringify(mime)} → ${want}${headers.Range ? " (range)" : ""}`, r.headers.get("Content-Type"));
  }
}

for (const p of ports) p.close();
console.log(fails ? `${fails} FAILED` : "all checks passed");
process.exit(fails ? 1 : 0);
