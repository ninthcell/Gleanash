// PDF documents: the parent side of the isolated render frame (web/pdf-frame.html + web/pdf-frame.js).
// pdf.js runs in an <iframe sandbox="allow-scripts"> (opaque origin, no allow-same-origin), so a pdf.js
// script bug cannot reach the library's keys, IndexedDB, this page's DOM or storage; it sees the one PDF
// passed to `open` and replies only through validated postMessage objects (contract: web/README.md "PDF").
//
//   const h = pdfOpen(bytes, { onLink, onPassword, onError, parent, title }); // handle, iframe appended
//   const ready = await h.ready;        // { pages }
//   const thumb = await h.thumb(320);   // Blob (image/png, first page)
//   const info = await h.render(1, 600); // { page, width, height, pixelWidth, pixelHeight }
//   h.unlock("password"); h.close();
//   const blob = await pdfThumb(bytes, 320); // one-shot first-page preview
(() => {
  "use strict";
  const GL = "pdf";
  const MAX_ASSET = 4 * 1024 * 1024;
  const MAX_WIDTH = 8192;
  const MAX_PAGE = 100000;
  const ASSET_PATH = /^(?:cmaps|standard_fonts|wasm)\/[A-Za-z0-9_.-]+$/;
  const isObj = (v) => v !== null && typeof v === "object" && !Array.isArray(v);
  const isInt = (v, lo, hi) => Number.isInteger(v) && v >= lo && v <= hi;
  const isWidth = (v) => typeof v === "number" && Number.isFinite(v) && v >= 1 && v <= MAX_WIDTH;
  const isAssetPath = (p) => typeof p === "string" && p.length <= 160 && !p.includes("..") && ASSET_PATH.test(p);
  const httpUrl = (s) => {
    if (typeof s !== "string" || s.length > 4096) return null;
    try {
      const u = new URL(s);
      return u.protocol === "http:" || u.protocol === "https:" ? u.href : null;
    } catch (_) { return null; }
  };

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
    let nextId = 1;
    let readySettled = false;
    let resolveReady, rejectReady;
    const ready = new Promise((res, rej) => { resolveReady = res; rejectReady = rej; });
    let loadedResolve;
    const loaded = new Promise((res) => { loadedResolve = res; });
    const pending = new Map(); // request id -> { kind, resolve, reject, timer }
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
          if (!isInt(m.pages, 0, 1000000)) return;
          settleReady(true, { pages: m.pages });
          break;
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
          post({ gl: GL, t: "open", bytes }, [bytes]);
        }).catch((err) => settleReady(false, err));
      }, { once: true });
      if (URL_FRAME) iframe.src = GLEANASH_PDF_FRAME;
      else iframe.srcdoc = mods.frameHtml;
      (opts.parent || document.body).appendChild(iframe);
    }).catch((err) => settleReady(false, err));

    const request = (kind, msg) => new Promise((resolve, reject) => {
      const id = nextId++;
      const timer = setTimeout(() => {
        if (!pending.has(id)) return;
        pending.delete(id);
        reject(Object.assign(new Error("pdf frame timeout: " + kind), { code: "timeout" }));
      }, 30000);
      pending.set(id, { kind, resolve, reject, timer });
      ready.then(() => {
        if (closed) return;
        post(Object.assign({ gl: GL, id }, msg));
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
      unlock(password) {
        if (typeof password === "string" && password.length <= 1024) post({ gl: GL, t: "password", password });
      },
      close() {
        if (closed) return;
        closed = true;
        window.removeEventListener("message", onMessage);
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
