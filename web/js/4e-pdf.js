// PDF documents: the parent side of the isolated render frame (web/pdf-frame.html + web/pdf-frame.js).
// pdf.js runs in an <iframe sandbox="allow-scripts"> (opaque origin, no allow-same-origin), so a pdf.js
// script bug cannot reach the library's keys, IndexedDB, this page's DOM or storage; it sees the one PDF
// passed to `open` and replies only through validated postMessage objects (contract: web/README.md "PDF").
//
//   const h = pdfOpen(bytes, { onLink, onPassword, onError, onView, onNav, onClose, onFindKey, onCopy, onTap, onScrolled, onPointer, parent, title, viewer, touch, pads });
//   const ready = await h.ready;        // { pages }
//   const thumb = await h.thumb(320);   // Blob (image/png, first page)
//   const info = await h.render(1, 600); // { page, width, height, pixelWidth, pixelHeight }
//   // viewer mode (opts.viewer): continuous scroll in the frame; onView(state), onNav(dir), onClose, onFindKey,
//   // onTap (one touch tap), onScrolled (the person scrolls), onPointer(x, y) (the mouse, in page coordinates)
//   const pos = await h.position();     // { page, offset, zoom } (offset is 0..1 within the page)
//   await h.goto({ page: 5, offset: 0.5, zoom: 2 }); await h.setZoom(1); h.key("PageDown");
//   const outline = await h.outline();  // [{ title, page?, url?, children? }]
//   const hit = await h.find("사과", 1, ({ page, pages }) => {}); // { index, total, page, offset }
//   h.setPads({ top: 125, bottom: 106 }); // what the page's bars cover at the top and the bottom of the frame
//   h.unlock("password"); h.close();
//   const blob = await pdfThumb(bytes, 320); // one-shot first-page preview
(() => {
  "use strict";
  const GL = "pdf";
  const MAX_ASSET = 4 * 1024 * 1024;
  const MAX_WIDTH = 8192;
  const MAX_PAGE = 100000;
  const MAX_COPY = 1000000;
  const MAX_QUERY = 200;
  const MAX_OUTLINE_NODES = 2000;
  const MAX_OUTLINE_DEPTH = 16;
  const ASSET_PATH = /^(?:cmaps|standard_fonts|wasm)\/[A-Za-z0-9_.-]+$/;
  const isObj = (v) => v !== null && typeof v === "object" && !Array.isArray(v);
  const isInt = (v, lo, hi) => Number.isInteger(v) && v >= lo && v <= hi;
  const isWidth = (v) => typeof v === "number" && Number.isFinite(v) && v >= 1 && v <= MAX_WIDTH;
  const isOffset = (v) => typeof v === "number" && Number.isFinite(v) && v >= 0 && v <= 1;
  const MIN_ZOOM = 0.1;
  const MAX_ZOOM = 8;
  const isZoom = (v) => typeof v === "number" && Number.isFinite(v) && v >= MIN_ZOOM && v <= MAX_ZOOM;
  const isPages = (v) => isInt(v, 0, 1000000);
  const isPads = (p) => isObj(p) && isInt(p.top, 0, 1000) && isInt(p.bottom, 0, 1000);
  const isAssetPath = (p) => typeof p === "string" && p.length <= 160 && !p.includes("..") && ASSET_PATH.test(p);
  const httpUrl = (s) => {
    if (typeof s !== "string" || s.length > 4096) return null;
    try {
      const u = new URL(s);
      return u.protocol === "http:" || u.protocol === "https:" ? u.href : null;
    } catch (_) { return null; }
  };
  const say = (msg, kind) => { try { if (typeof toast === "function") toast(t(msg), kind); } catch (_) { /* no ui */ } };
  const clipboardWrite = async (text) => {
    try {
      if (navigator.clipboard && navigator.clipboard.writeText) {
        await navigator.clipboard.writeText(text);
        return true;
      }
    } catch (_) { /* fall through */ }
    try {
      const ta = document.createElement("textarea");
      ta.value = text;
      ta.setAttribute("readonly", "");
      ta.style.cssText = "position:fixed;left:-10000px;top:0;opacity:0;pointer-events:none";
      document.body.appendChild(ta);
      const prev = document.activeElement;
      ta.focus(); ta.select();
      const ok = document.execCommand("copy");
      ta.remove();
      try { if (prev && prev.focus) prev.focus(); } catch (_) { /* gone */ }
      return !!ok;
    } catch (_) { return false; }
  };
  /** An outline from the frame, reduced to safe strings, page numbers and http(s) addresses only. */
  function cleanOutline(items, depth = 0, count = { n: 0 }) {
    if (!Array.isArray(items) || depth > MAX_OUTLINE_DEPTH) return [];
    const out = [];
    for (const it of items) {
      if (count.n >= MAX_OUTLINE_NODES) break;
      if (!isObj(it) || typeof it.title !== "string" || !it.title || it.title.length > 2000) continue;
      const node = { title: it.title };
      if (isInt(it.page, 1, MAX_PAGE)) node.page = it.page;
      const u = httpUrl(it.url);
      if (u) node.url = u;
      const children = it.children === undefined ? [] : cleanOutline(it.children, depth + 1, count);
      if (children.length) node.children = children;
      if (!node.page && !node.url && !children.length) continue;
      count.n++;
      out.push(node);
    }
    return out;
  }

  // The desktop shell (Tauri) loads /pdf-frame.html by URL: WebView2's custom protocol does not serve its
  // script to an about:srcdoc frame. In the browser the frame gets the page text through srcdoc: a
  // sandboxed navigation to /pdf-frame.html is not controlled by the service worker and fails offline,
  // while a srcdoc frame's script and asset requests come from the offline shell.
  const URL_FRAME = typeof window !== "undefined" && !!window.__TAURI__;
  // The frame HTML and the pdf.js modules are fetched once from the site and copied to each frame
  // (transferred buffers detach).
  let modules = null;
  function pdfModules() {
    if (!modules) {
      const get = (name) => fetch(GLEANASH_PDF + name).then((r) => {
        if (!r.ok) throw new Error("pdf.js " + name + " " + r.status);
        return r.arrayBuffer();
      });
      const frame = URL_FRAME ? Promise.resolve(null) : fetch(GLEANASH_PDF_FRAME).then((r) => {
        if (!r.ok) throw new Error("pdf frame " + r.status);
        return r.text();
      });
      modules = Promise.all([get("pdf.min.mjs"), get("pdf.worker.min.mjs"), frame])
        .then(([lib, worker, frameHtml]) => ({ lib: new Uint8Array(lib), worker: new Uint8Array(worker), frameHtml }))
        .catch((e) => { modules = null; throw e; });
    }
    return modules;
  }
  const copyTransfer = (u8) => { const copy = u8.slice(); return { copy, buffer: copy.buffer }; };

  function toPdfBytes(input) {
    if (input instanceof ArrayBuffer) return Promise.resolve(input.slice(0));
    if (ArrayBuffer.isView(input)) return Promise.resolve(input.buffer.slice(input.byteOffset, input.byteOffset + input.byteLength));
    if (typeof Blob !== "undefined" && input instanceof Blob) return input.arrayBuffer();
    return Promise.reject(new TypeError("pdfOpen: bytes must be an ArrayBuffer, a typed array or a Blob"));
  }

  /**
   * Open `bytes` in a new sandboxed frame. The handle is returned at once; `handle.ready` settles when the PDF
   * is parsed, `handle.render` and `handle.thumb` wait for it. `opts.offscreen` keeps the frame out of sight
   * (used by pdfThumb).
   */
  function pdfOpen(input, opts = {}) {
    const iframe = document.createElement("iframe");
    iframe.setAttribute("sandbox", "allow-scripts");
    iframe.setAttribute("referrerpolicy", "no-referrer");
    iframe.setAttribute("title", typeof opts.title === "string" ? opts.title : "PDF");
    if (opts.offscreen) {
      Object.assign(iframe.style, { position: "fixed", left: "-10000px", top: "0", width: "1px", height: "1px", border: "0", opacity: "0", pointerEvents: "none" });
    } else {
      Object.assign(iframe.style, { width: "100%", height: "100%", border: "0" });
    }

    let closed = false;
    let pads = opts.pads; // (the newest: a phone may turn while the frame starts)
    let nextId = 1;
    let readySettled = false;
    let resolveReady, rejectReady;
    const ready = new Promise((res, rej) => { resolveReady = res; rejectReady = rej; });
    let loadedResolve;
    const loaded = new Promise((res) => { loadedResolve = res; });
    const pending = new Map(); // request id -> { kind, resolve, reject, timer }
    const outlineWaiters = []; // resolvers waiting for the frame's outline message
    let outlineKnown = false, outlineValue = [], activeFind = null;
    const bytesP = toPdfBytes(input).then((buf) => ({ buf }), (err) => ({ err }));
    const modulesP = pdfModules();

    const post = (m, transfer) => {
      if (closed || !iframe.contentWindow) return;
      iframe.contentWindow.postMessage(m, "*", transfer || []);
    };
    const settleReady = (ok, value) => {
      if (readySettled) return;
      readySettled = true;
      if (ok) resolveReady(value); else rejectReady(value instanceof Error ? value : new Error(String(value)));
    };

    const fetchAsset = async (path) => {
      try {
        const r = await fetch(GLEANASH_PDF + path);
        if (!r.ok) return null;
        return await r.arrayBuffer();
      } catch (_) { return null; }
    };

    const onMessage = (ev) => {
      if (closed) return;
      if (ev.source !== iframe.contentWindow || ev.origin !== "null") return; // the sandboxed frame is opaque
      const m = ev.data;
      if (!isObj(m) || m.gl !== GL || typeof m.t !== "string") return;
      switch (m.t) {
        case "loaded":
          if (typeof m.version === "string") loadedResolve(m.version);
          break;
        case "ready":
          if (!isPages(m.pages)) return;
          settleReady(true, { pages: m.pages });
          break;
        case "view":
        case "viewed": {
          if (!isInt(m.page, 1, MAX_PAGE) || !isOffset(m.offset) || !isZoom(m.zoom) || !isPages(m.pages)) return;
          const state = { page: m.page, offset: m.offset, zoom: m.zoom, pages: m.pages };
          if (m.t === "view") {
            if (typeof opts.onView === "function") { try { opts.onView(state); } catch (_) { /* caller */ } }
          } else {
            if (!isInt(m.id, 0, 0xffffffff)) return;
            const p = pending.get(m.id);
            if (!p || !(p.kind === "goto" || p.kind === "zoom" || p.kind === "state")) return;
            pending.delete(m.id); clearTimeout(p.timer);
            p.resolve(state);
          }
          break;
        }
        case "nav":
          if (m.dir !== -1 && m.dir !== 1) return;
          if (typeof opts.onNav === "function") { try { opts.onNav(m.dir); } catch (_) { /* caller */ } }
          break;
        case "close":
          if (typeof opts.onClose === "function") { try { opts.onClose(); } catch (_) { /* caller */ } }
          break;
        case "findKey":
          if (typeof opts.onFindKey === "function") { try { opts.onFindKey(); } catch (_) { /* caller */ } }
          break;
        case "tap":
          if (typeof opts.onTap === "function") { try { opts.onTap(); } catch (_) { /* caller */ } }
          break;
        case "scrolled":
          if (typeof opts.onScrolled === "function") { try { opts.onScrolled(); } catch (_) { /* caller */ } }
          break;
        case "pointer": {
          // (frame coordinates, made the page's: the frame is where the iframe is)
          const ok = (n) => typeof n === "number" && Number.isFinite(n) && n >= -100000 && n <= 100000;
          if (!ok(m.x) || !ok(m.y) || typeof opts.onPointer !== "function") return;
          const r = iframe.getBoundingClientRect();
          try { opts.onPointer(r.left + m.x, r.top + m.y); } catch (_) { /* caller */ }
          break;
        }
        case "rendered": {
          if (!isInt(m.id, 0, 0xffffffff)) return;
          const p = pending.get(m.id);
          if (!p || p.kind !== "render") return;
          if (!isInt(m.page, 1, MAX_PAGE) || !isWidth(m.width) || !(typeof m.height === "number" && Number.isFinite(m.height) && m.height > 0)) return;
          if (!isInt(m.pixelWidth, 1, 65535) || !isInt(m.pixelHeight, 1, 65535)) return;
          pending.delete(m.id); clearTimeout(p.timer);
          p.resolve({ page: m.page, width: m.width, height: m.height, pixelWidth: m.pixelWidth, pixelHeight: m.pixelHeight });
          break;
        }
        case "thumb": {
          if (!isInt(m.id, 0, 0xffffffff)) return;
          const p = pending.get(m.id);
          if (!p || p.kind !== "thumb") return;
          if (m.mime !== "image/png" && m.mime !== "image/webp") return;
          if (!(m.bytes instanceof ArrayBuffer) || m.bytes.byteLength === 0 || m.bytes.byteLength > 16 * 1024 * 1024) return;
          if (!isInt(m.width, 1, MAX_WIDTH) || !isInt(m.height, 1, MAX_WIDTH * 8)) return;
          pending.delete(m.id); clearTimeout(p.timer);
          p.resolve({ blob: new Blob([m.bytes], { type: m.mime }), width: m.width, height: m.height });
          break;
        }
        case "password":
          if (typeof m.wrong !== "boolean" && m.wrong !== undefined) return;
          if (typeof opts.onPassword === "function") { try { opts.onPassword(!!m.wrong); } catch (_) { /* caller */ } }
          break;
        case "error": {
          const code = typeof m.code === "string" && /^[a-z_]{1,32}$/.test(m.code) ? m.code : "frame";
          if (isInt(m.id, 0, 0xffffffff) && pending.has(m.id)) {
            const p = pending.get(m.id);
            pending.delete(m.id); clearTimeout(p.timer);
            p.reject(Object.assign(new Error("pdf frame: " + code), { code }));
          } else if (!readySettled) {
            settleReady(false, Object.assign(new Error("pdf open: " + code), { code }));
            if (typeof opts.onError === "function") { try { opts.onError(code); } catch (_) { /* caller */ } }
          } else if (typeof opts.onError === "function") {
            try { opts.onError(code); } catch (_) { /* caller */ }
          }
          break;
        }
        case "link": {
          const u = httpUrl(m.url);
          if (u && typeof opts.onLink === "function") { try { opts.onLink(u); } catch (_) { /* caller */ } }
          break;
        }
        case "outline": {
          if (outlineKnown) break;
          outlineKnown = true;
          outlineValue = cleanOutline(m.items);
          for (const w of outlineWaiters.splice(0)) { clearTimeout(w.timer); w.resolve(outlineValue); }
          break;
        }
        case "finding": {
          if (!isInt(m.id, 0, 0xffffffff) || !isInt(m.page, 1, MAX_PAGE) || !isInt(m.pages, 1, MAX_PAGE)) return;
          if (activeFind && activeFind.id === m.id && typeof activeFind.onProgress === "function") {
            try { activeFind.onProgress({ page: m.page, pages: m.pages }); } catch (_) { /* caller */ }
          }
          break;
        }
        case "found": {
          if (!isInt(m.id, 0, 0xffffffff)) return;
          const p = pending.get(m.id);
          if (!p || p.kind !== "find") return;
          if (!isInt(m.index, 0, 1000000) || !isInt(m.total, 0, 1000000) || m.index > m.total) return;
          if (!isInt(m.page, 0, MAX_PAGE) || !isOffset(m.offset)) return;
          if (m.total > 0 && (m.page < 1 || m.index < 1)) return;
          pending.delete(m.id); clearTimeout(p.timer);
          if (activeFind && activeFind.id === m.id) activeFind = null;
          p.resolve({ index: m.index, total: m.total, page: m.page, offset: m.offset });
          break;
        }
        case "copy": {
          if (typeof m.text !== "string" || !m.text.length || m.text.length > MAX_COPY) return;
          const text = m.text;
          clipboardWrite(text).then((ok) => {
            if (!ok) say("복사하지 못했습니다", "err");
            else if (typeof opts.onCopy === "function") { try { opts.onCopy(); } catch (_) { /* caller */ } }
            else say("복사했습니다");
          });
          break;
        }
        case "copied": {
          if (m.ok !== true) return;
          if (typeof opts.onCopy === "function") { try { opts.onCopy(); } catch (_) { /* caller */ } }
          else say("복사했습니다");
          break;
        }
        case "asset": {
          if (!isAssetPath(m.path)) return;
          const path = m.path;
          fetchAsset(path).then((buf) => {
            if (closed) return;
            if (buf && buf.byteLength > 0 && buf.byteLength <= MAX_ASSET) post({ gl: GL, t: "asset", path, bytes: buf }, [buf]);
            else post({ gl: GL, t: "assetError", path });
          });
          break;
        }
        default:
          break;
      }
    };

    window.addEventListener("message", onMessage);
    Promise.all([modulesP, bytesP]).then(([mods, data]) => {
      if (closed) return;
      iframe.addEventListener("load", () => {
        if (closed) return;
        const lib = copyTransfer(mods.lib), worker = copyTransfer(mods.worker);
        post({ gl: GL, t: "init", lib: lib.buffer, worker: worker.buffer }, [lib.buffer, worker.buffer]);
        loaded.then(() => {
          if (closed) return;
          if (data.err) throw data.err;
          const bytes = data.buf;
          const openMsg = { gl: GL, t: "open", bytes };
          if (opts.viewer) openMsg.viewer = true;
          if (opts.touch === true) openMsg.touch = true;
          if (isPads(pads)) openMsg.pads = { top: pads.top, bottom: pads.bottom };
          post(openMsg, [bytes]);
        }).catch((err) => settleReady(false, err));
      }, { once: true });
      if (URL_FRAME) iframe.src = GLEANASH_PDF_FRAME;
      else iframe.srcdoc = mods.frameHtml;
      (opts.parent || document.body).appendChild(iframe);
    }).catch((err) => settleReady(false, err));

    const request = (kind, msg, timeoutMs = 30000) => new Promise((resolve, reject) => {
      const id = nextId++;
      const timer = setTimeout(() => {
        if (!pending.has(id)) return;
        pending.delete(id);
        if (kind === "find" && activeFind && activeFind.id === id) activeFind = null;
        reject(Object.assign(new Error("pdf frame timeout: " + kind), { code: "timeout" }));
      }, timeoutMs);
      pending.set(id, { kind, resolve, reject, timer });
      ready.then(() => {
        if (closed) return;
        if (pending.get(id)) post(Object.assign({ gl: GL, id }, msg));
      }, (err) => {
        if (pending.has(id)) { pending.delete(id); clearTimeout(timer); reject(err); }
      });
    });

    const handle = {
      el: iframe,
      ready,
      render(page, width) {
        if (!isInt(page, 1, MAX_PAGE) || !isWidth(width)) return Promise.reject(new RangeError("pdf render: page or width"));
        return request("render", { t: "render", page, width });
      },
      /** Current continuous-view position `{page, offset, zoom}`. */
      position() {
        return request("state", { t: "state" }).then((s) => ({ page: s.page, offset: s.offset, zoom: s.zoom }));
      },
      /** Go to `{page, offset?, zoom?}` in the continuous view; resolves to the position now shown. */
      goto(pos) {
        if (!isObj(pos) || !isInt(pos.page, 1, MAX_PAGE)) return Promise.reject(new RangeError("pdf goto: page"));
        if (pos.offset !== undefined && !isOffset(pos.offset)) return Promise.reject(new RangeError("pdf goto: offset"));
        if (pos.zoom !== undefined && !isZoom(pos.zoom)) return Promise.reject(new RangeError("pdf goto: zoom"));
        const msg = { t: "goto", page: pos.page };
        if (pos.offset !== undefined) msg.offset = pos.offset;
        if (pos.zoom !== undefined) msg.zoom = pos.zoom;
        return request("goto", msg).then((s) => ({ page: s.page, offset: s.offset, zoom: s.zoom }));
      },
      /** Zoom to an absolute scale in the continuous view; resolves to the position now shown. */
      setZoom(scale) {
        if (!isZoom(scale)) return Promise.reject(new RangeError("pdf zoom: scale"));
        return request("zoom", { t: "zoom", scale }).then((s) => ({ page: s.page, offset: s.offset, zoom: s.zoom }));
      },
      /** Scroll the continuous view by a key (`PageUp`, `PageDown`, `Home`, `End`). */
      key(key) {
        const keys = ["PageUp", "PageDown", "Home", "End", "ArrowLeft", "ArrowRight", "Escape"];
        if (typeof key === "string" && keys.includes(key)) post({ gl: GL, t: "key", key });
      },
      /** The document's outline (`[{title, page?, url?, children?}]`); [] when it has none. */
      outline() {
        if (outlineKnown) return Promise.resolve(outlineValue);
        if (closed) return Promise.reject(new Error("pdf frame closed"));
        return new Promise((resolve, reject) => {
          const w = { resolve, reject, timer: setTimeout(() => {
            const i = outlineWaiters.indexOf(w);
            if (i >= 0) outlineWaiters.splice(i, 1);
            resolve([]);
          }, 15000) };
          outlineWaiters.push(w);
        });
      },
      /**
       * Find `q` in the document. `dir`: 0 starts a search from the page shown, 1 next match, -1 previous.
       * An empty `q` cancels a search. Resolves `{index (1-based, 0 for none), total, page, offset}`.
       */
      find(q, dir = 0, onProgress) {
        if (typeof q !== "string" || q.length > MAX_QUERY) return Promise.reject(new RangeError("pdf find: query"));
        if (dir !== -1 && dir !== 0 && dir !== 1) return Promise.reject(new RangeError("pdf find: dir"));
        if (activeFind) {
          const old = activeFind;
          activeFind = null;
          const rec = pending.get(old.id);
          if (rec) {
            pending.delete(old.id); clearTimeout(rec.timer);
            rec.reject(Object.assign(new Error("pdf find cancelled"), { code: "cancelled" }));
          }
        }
        if (closed) return Promise.reject(new Error("pdf frame closed"));
        const id = nextId++;
        const rec = { kind: "find", id, onProgress: typeof onProgress === "function" ? onProgress : null };
        const promise = new Promise((resolve, reject) => {
          rec.resolve = resolve; rec.reject = reject;
          rec.timer = setTimeout(() => {
            if (!pending.has(id)) return;
            pending.delete(id);
            if (activeFind && activeFind.id === id) activeFind = null;
            reject(Object.assign(new Error("pdf frame timeout: find"), { code: "timeout" }));
          }, 120000);
        });
        pending.set(id, rec);
        activeFind = rec;
        ready.then(() => {
          if (closed) return;
          if (pending.get(id)) post({ gl: GL, id, t: "find", q, dir });
        }, (err) => {
          if (pending.has(id)) { pending.delete(id); clearTimeout(rec.timer); if (activeFind === rec) activeFind = null; rec.reject(err); }
        });
        return promise;
      },
      /** The room to leave before the first page and after the last, in px: what the page's bars cover there. */
      setPads(p) {
        if (!isPads(p)) return;
        pads = p;
        post({ gl: GL, t: "pads", top: p.top, bottom: p.bottom });
      },
      unlock(password) {
        if (typeof password === "string" && password.length <= 1024) post({ gl: GL, t: "password", password });
      },
      close() {
        if (closed) return;
        closed = true;
        window.removeEventListener("message", onMessage);
        for (const w of outlineWaiters.splice(0)) { clearTimeout(w.timer); w.reject(new Error("pdf frame closed")); }
        activeFind = null;
        for (const p of pending.values()) { clearTimeout(p.timer); p.reject(new Error("pdf frame closed")); }
        pending.clear();
        iframe.remove();
      },
    };
    // thumb resolves to the Blob; thumbSize keeps width and height as well.
    handle.thumb = (width) => {
      if (!isWidth(width)) return Promise.reject(new RangeError("pdf thumb: width"));
      return request("thumb", { t: "thumb", width }).then((r) => r.blob);
    };
    handle.thumbSize = (width) => {
      if (!isWidth(width)) return Promise.reject(new RangeError("pdf thumb: width"));
      return request("thumb", { t: "thumb", width });
    };
    return handle;
  }

  /** First page of a PDF as a PNG Blob, `width` pixels wide (the frame is closed afterwards). */
  async function pdfThumb(bytes, width) {
    const h = pdfOpen(bytes, { offscreen: true });
    try {
      await h.ready;
      return await h.thumb(width);
    } finally {
      h.close();
    }
  }

  window.pdfOpen = pdfOpen;
  window.pdfThumb = pdfThumb;
})();
