// Gleanash service worker: offline app shell (including core.wasm) and the
// Android share target (files are parked here, then sealed and stored by the
// page). The library itself lives in IndexedDB / OPFS (web/js/1a-store.js).
// Updates are manual while the app is open: a new version
// installs and then waits; the page offers "Update" and only that tap switches the
// open page to it. The active version serves only its own shell. But the browser
// activates a waiting worker by itself once no page of the old one is open (
// web/tests/sw_activation.mjs), so the next start after every window was closed runs
// the new version without a tap.
const V = "{{V}}";
const SHELL = "gleanash-shell-" + V;
const SHARE = "gleanash-share";
const ASSETS = ["/app.js?v=" + V, "/style.css?v=" + V, "/icon.svg", "/icon-192.png"]; // the static build rewrites this line
const SHELL_FILES = ["/", ...ASSETS];

self.addEventListener("install", (e) => {
  // No skipWaiting(): the new version waits until the user taps "Update" or every old page is gone.
  e.waitUntil(caches.open(SHELL).then((c) => c.addAll(SHELL_FILES.map((u) => new Request(u, { cache: "reload" })))));
});

self.addEventListener("message", (e) => {
  const msg = e.data || {};
  if (msg.type === "skipWaiting") self.skipWaiting();
  else if (msg.type === "version" && e.ports[0]) e.ports[0].postMessage(V);
});

self.addEventListener("activate", (e) => {
  e.waitUntil(
    caches.keys()
      // Old shells.
      .then((keys) => Promise.all(keys.filter((k) => k.startsWith("gleanash-shell-") && k !== SHELL).map((k) => caches.delete(k))))
      .then(() => self.clients.claim())
  );
});

/**
 * A share comes from the system's share sheet, never from a web page. Chromium shows the worker a
 * POST's `Origin` but not its `Sec-Fetch-Site` (added after the worker). A page can hide both (`no-referrer`
 * gives `Origin: null`, as the share sheet may), so the page asks before it saves anything (js/5-upload.js).
 */
function fromAWebPage(request) {
  const site = request.headers.get("Sec-Fetch-Site");
  if (site && site !== "none") return true;
  const elsewhere = (s) => /^https?:/.test(s || "") && new URL(s).origin !== location.origin;
  return elsewhere(request.headers.get("Origin")) || elsewhere(request.referrer);
}

/**
 * A parked share is plain bytes in this browser profile until the page saves it or the person refuses it.
 * One left behind (the tab closed, saving failed: retried when the app opens) goes after SHARE_TTL, and older ones go
 * first, oldest first, so that all that waits is at most SHARE_MAX_BYTES (the newest share itself always parks).
 * The page drops expired ones too (js/5-upload.js), and logging out drops all of them (js/1b-session.js).
 */
const SHARE_TTL = 24 * 3600 * 1000;
const SHARE_MAX_BYTES = 1024 * 1024 * 1024;
const shareStamp = (req) => new URL(req.url).pathname.split("/")[2] || "";

async function dropShare(cache, stamp) {
  for (const k of await cache.keys()) if (shareStamp(k) === stamp) await cache.delete(k);
}

async function pruneShares(cache, newest, newestBytes) {
  const keys = await cache.keys();
  const stamps = [...new Set(keys.map(shareStamp))].filter((s) => s && s !== newest).sort((a, b) => Number(b) - Number(a));
  let room = SHARE_MAX_BYTES - newestBytes;
  for (const s of stamps) {
    const meta = keys.find((k) => shareStamp(k) === s && k.url.endsWith("/meta"));
    let bytes = 0; // no meta: still parking, or a worker stopped partway (the age limit takes it)
    if (meta) try { bytes = Number((await (await cache.match(meta)).json()).bytes) || 0; } catch (_) { /* unreadable: the age limit */ }
    if (!(Date.now() - Number(s) < SHARE_TTL) || bytes > room) await dropShare(cache, s);
    else room -= bytes;
  }
}

async function parkShare(request) {
  if (fromAWebPage(request)) return new Response("", { status: 403 });
  const stamp = String(Date.now());
  let cache = null;
  try {
    const form = await request.formData();
    cache = await caches.open(SHARE);
    let n = 0, bytes = 0;
    for (const f of form.getAll("files")) {
      if (!(f instanceof File) || f.size === 0) continue;
      const headers = { "Content-Type": f.type || "application/octet-stream", "X-Name": encodeURIComponent(f.name || "") };
      await cache.put(`/__share/${stamp}/${n++}`, new Response(f, { headers }));
      bytes += f.size;
    }
    const text = (k) => { const v = form.get(k); return typeof v === "string" ? v : ""; }; // (a form may send a file there)
    const meta = { title: text("title"), text: text("text"), url: text("url"), files: n, bytes };
    await cache.put(`/__share/${stamp}/meta`, new Response(JSON.stringify(meta), { headers: { "Content-Type": "application/json" } }));
    await pruneShares(cache, stamp, bytes).catch(() => {});
    return Response.redirect("/?share=" + stamp, 303);
  } catch (err) {
    // What this share parked before it failed (a full disk) goes: nothing will ask about it.
    if (cache) await dropShare(cache, stamp).catch(() => {});
    return Response.redirect("/#share-error=" + encodeURIComponent(String(err)), 303);
  }
}

// ---------------------------------------------------------------- originals as streams
// `/__orig/<token>`: an original the page opened for ranged reads (web/js/4a-stream.js). This worker
// holds no keys and reads no storage: it asks the page for the bytes of each request over a
// MessageChannel; the page decrypts only the segments covering them (docs/FILE_FORMAT.md). An original still
// arriving answers with what is here, a short 206 (the page's reply is shorter than
// asked; Content-Range says what it is), and a request past the received front waits in the page.
const ORIG = "/__orig/";
const PIECE = 1 << 20;
// The bytes and the type are a synced record's: nothing of an answer may run as a page of this origin.
const ORIG_HEADERS = { "Content-Security-Policy": "sandbox; default-src 'none'", "X-Content-Type-Options": "nosniff" };
const mediaType = (m) => (/^(video|audio)\/[a-z0-9.+-]+$/.test(m) ? m : "application/octet-stream");
const origAnswer = (body, status, headers) => new Response(body, { status, headers: { ...headers, ...ORIG_HEADERS } });

async function askPage(clientId, token, start, end) {
  const tried = [];
  if (clientId) { const c = await self.clients.get(clientId); if (c) tried.push(c); }
  for (const c of await self.clients.matchAll({ type: "window" })) if (!tried.some((x) => x.id === c.id)) tried.push(c);
  for (const c of tried) {
    const r = await new Promise((res) => {
      const ch = new MessageChannel();
      // The limit restarts whenever the page says it is waiting ({wait: true}, every ~2 s, for bytes of an
      // original still arriving): a request waits as long as its page is alive; a page that is gone fails after 20 s.
      let t = setTimeout(() => res(null), 20000);
      ch.port1.onmessage = (ev) => {
        if (ev.data && ev.data.wait) { clearTimeout(t); t = setTimeout(() => res(null), 20000); return; }
        clearTimeout(t);
        res(ev.data);
      };
      c.postMessage({ type: "orig", token, start, end }, [ch.port2]);
    });
    if (r && r.ok) return r;
  }
  return null;
}

async function serveOriginal(e, url) {
  if (e.request.mode === "navigate") return origAnswer("", 404); // a player reads it; it is never a page ("open video in new tab")
  const token = url.pathname.slice(ORIG.length);
  const cid = e.clientId || e.resultingClientId;
  const m = /^bytes=(\d*)-(\d*)$/.exec((e.request.headers.get("Range") || "").trim());
  let start = 0, endIncl = null;
  if (m && m[1] === "") {
    // A suffix range: the total first.
    const probe = await askPage(cid, token, 0, 0);
    if (!probe) return origAnswer("", 404);
    start = Math.max(0, probe.total - Number(m[2] || 0));
  } else if (m) {
    start = Number(m[1]);
    endIncl = m[2] === "" ? null : Number(m[2]);
  }
  const want = endIncl === null ? PIECE : Math.min(PIECE, endIncl - start + 1);
  const first = await askPage(cid, token, start, start + want);
  if (!first) return origAnswer("", 404);
  const total = first.total;
  if (m) {
    if (start >= total && total > 0) return origAnswer("", 416, { "Content-Range": `bytes */${total}` });
    const last = start + first.bytes.byteLength - 1;
    return origAnswer(first.bytes, 206, { "Content-Type": mediaType(first.mime), "Content-Range": `bytes ${start}-${last}/${total}`, "Content-Length": String(first.bytes.byteLength), "Accept-Ranges": "bytes" });
  }
  // No Range: the whole file as a stream, a piece at a time.
  let at = first.bytes.byteLength;
  const body = new ReadableStream({
    start(c) { c.enqueue(new Uint8Array(first.bytes)); if (at >= total) c.close(); },
    async pull(c) {
      const r = await askPage(cid, token, at, Math.min(total, at + PIECE));
      if (!r || !r.bytes.byteLength) { c.error(new Error("the original is not available")); return; }
      c.enqueue(new Uint8Array(r.bytes));
      at += r.bytes.byteLength;
      if (at >= total) c.close();
    },
  });
  return origAnswer(body, 200, { "Content-Type": mediaType(first.mime), "Content-Length": String(total), "Accept-Ranges": "bytes" });
}

/** This version's copy of a shell file (the network only when it is missing). */
async function fromShell(key, request) {
  const c = await caches.open(SHELL);
  const hit = await c.match(key);
  if (hit) return hit;
  const res = await fetch(request);
  if (res.ok && res.type === "basic") c.put(key, res.clone());
  return res;
}

self.addEventListener("fetch", (e) => {
  const url = new URL(e.request.url);
  if (url.origin !== location.origin) return;
  if (e.request.method === "POST" && url.pathname === "/share") {
    e.respondWith(parkShare(e.request));
    return;
  }
  if (e.request.method !== "GET") return;
  if (url.pathname.startsWith(ORIG)) {
    e.respondWith(serveOriginal(e, url));
    return;
  }

  // App shell: always this version's own files.
  if (url.pathname === "/" || url.pathname === "/index.html") e.respondWith(fromShell("/", e.request));
  else if (SHELL_FILES.includes(url.pathname + url.search)) e.respondWith(fromShell(url.pathname + url.search, e.request));
});
