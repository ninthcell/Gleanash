// Isolated PDF render frame: loaded by web/pdf-frame.html in an <iframe sandbox="allow-scripts"> (opaque
// origin: no cookies, storage, IndexedDB, library keys or parent DOM). The parent sends the pdf.js modules
// and the decrypted PDF bytes by postMessage; this script imports the modules from blob: URLs, asks the
// parent for CMaps / standard fonts / wasm (the frame cannot fetch its own origin), renders into its own
// <canvas>, and answers only with small validated postMessage objects. Contract: web/README.md, "PDF".
(() => {
  "use strict";
  const GL = "pdf";
  const PARENT = window.parent;
  const MAX_PDF = 512 * 1024 * 1024;
  const MAX_SCRIPT = 16 * 1024 * 1024;
  const MAX_ASSET = 4 * 1024 * 1024;
  const MAX_WIDTH = 8192;
  const MAX_PAGE = 100000;
  const ASSET_PATH = /^(?:cmaps|standard_fonts|wasm)\/[A-Za-z0-9_.-]+$/;
  const isObj = (v) => v !== null && typeof v === "object" && !Array.isArray(v);
  const isAB = (v, max) => v instanceof ArrayBuffer && v.byteLength > 0 && v.byteLength <= max;
  const isInt = (v, lo, hi) => Number.isInteger(v) && v >= lo && v <= hi;
  const isWidth = (v) => typeof v === "number" && Number.isFinite(v) && v >= 1 && v <= MAX_WIDTH;
  const isAssetPath = (p) => typeof p === "string" && p.length <= 160 && !p.includes("..") && ASSET_PATH.test(p);
  const isHttpUrl = (s) => {
    if (typeof s !== "string" || s.length > 4096) return null;
    try {
      const u = new URL(s);
      return u.protocol === "http:" || u.protocol === "https:" ? u.href : null;
    } catch (_) { return null; }
  };

  let parentOrigin = null;
  let pdfjs = null;
  let workerBytes = null;
  let loadingTask = null;
  let doc = null;
  let currentWorker = null;
  let pendingPassword = null;
  let workerUrls = [];
  let chain = Promise.resolve();
  const assetCache = new Map();
  const assetPending = new Map();

  class FrameError extends Error {
    constructor(code) { super(code); this.code = code; }
  }

  function send(m, transfer) {
    if (!parentOrigin) return;
    try { PARENT.postMessage(m, parentOrigin, transfer || []); } catch (_) { /* parent gone */ }
  }

  function errorCode(kind, e) {
    if (e instanceof FrameError) return e.code;
    if (e && e.name === "InvalidPDFException") return "invalid";
    if (e && e.name === "PasswordException") return "password";
    if (e && e.name === "AbortException") return "aborted";
    return kind;
  }

  function enqueue(id, kind, fn) {
    chain = chain.then(fn).catch((e) => {
      const m = { gl: GL, t: "error", code: errorCode(kind, e) };
      if (id !== undefined) m.id = id;
      send(m);
    });
  }

  // ---------------------------------------------------------------- assets (via the parent)
  function requestAsset(path) {
    if (!isAssetPath(path)) return Promise.reject(new Error("bad asset path"));
    if (assetCache.has(path)) return Promise.resolve(assetCache.get(path));
    if (assetPending.has(path)) return assetPending.get(path).promise;
    let resolve, reject;
    const promise = new Promise((res, rej) => { resolve = res; reject = rej; });
    const timer = setTimeout(() => { assetPending.delete(path); reject(new Error("asset timeout")); }, 20000);
    assetPending.set(path, { promise, resolve, reject, timer });
    send({ gl: GL, t: "asset", path });
    return promise;
  }

  function onAssetReply(m) {
    if (!isAssetPath(m.path)) return;
    const p = assetPending.get(m.path);
    if (!p) return;
    assetPending.delete(m.path);
    clearTimeout(p.timer);
    if (m.t === "asset" && isAB(m.bytes, MAX_ASSET)) {
      const bytes = new Uint8Array(m.bytes);
      assetCache.set(m.path, bytes);
      p.resolve(bytes);
    } else if (m.t === "assetError") {
      p.reject(new Error("asset refused"));
    } else {
      p.reject(new Error("bad asset reply"));
    }
  }

  class FrameBinaryDataFactory {
    async fetch({ kind, filename }) {
      const dir = kind === "cMapUrl" ? "cmaps/" : kind === "standardFontDataUrl" ? "standard_fonts/" : kind === "wasmUrl" ? "wasm/" : null;
      if (!dir || typeof filename !== "string") throw new Error("unknown binary data");
      return requestAsset(dir + filename);
    }
  }

  // ---------------------------------------------------------------- pdf.js and its worker
  const blobUrl = (part) => URL.createObjectURL(new Blob([part], { type: "text/javascript" }));

  async function initPdfjs(lib, worker) {
    if (pdfjs) return;
    const url = blobUrl(lib);
    const mod = await import(url);
    URL.revokeObjectURL(url);
    pdfjs = mod;
    workerBytes = worker;
  }

  /**
   * A real worker: pdf.js asks for `new Worker(url, { type: "module" })`, but a module worker from a blob:
   * URL does not start in an opaque-origin sandbox in Chromium. A classic blob worker imports the worker
   * module itself and reports when its message handlers are ready; messages sent before that would be lost.
   */
  async function createWorker() {
    const modUrl = blobUrl(workerBytes);
    const wrapper = `import(${JSON.stringify(modUrl)}).then(() => postMessage({ gl: ${JSON.stringify(GL)}, loaded: true }), (e) => postMessage({ gl: ${JSON.stringify(GL)}, loaded: false, error: String(e) }));`;
    const url = blobUrl(wrapper);
    workerUrls.push(modUrl, url);
    const w = new Worker(url);
    try {
      await new Promise((resolve, reject) => {
        const timer = setTimeout(() => reject(new Error("worker load timeout")), 8000);
        w.onerror = () => { clearTimeout(timer); reject(new Error("worker error")); };
        w.onmessage = (e) => {
          const d = e.data;
          if (!isObj(d) || d.gl !== GL || typeof d.loaded !== "boolean") return;
          clearTimeout(timer);
          if (d.loaded) resolve(); else reject(new Error("worker load failed"));
        };
      });
      w.onerror = null;
      w.onmessage = null;
      return { worker: w, pdfWorker: new pdfjs.PDFWorker({ port: w }) };
    } catch (e) {
      try { w.terminate(); } catch (_) { /* gone */ }
      throw e;
    }
  }

  async function destroyDoc() {
    pendingPassword = null;
    if (loadingTask) {
      try { await loadingTask.destroy(); } catch (_) { /* gone */ }
      loadingTask = null;
    }
    doc = null;
    if (currentWorker) {
      try { currentWorker.terminate(); } catch (_) { /* gone */ }
      currentWorker = null;
    }
    for (const u of workerUrls.splice(0)) URL.revokeObjectURL(u);
    const links = document.getElementById("links");
    if (links) links.replaceChildren();
  }

  const clearLinks = () => document.getElementById("links").replaceChildren();

  async function addLinks(page, cssViewport) {
    const links = document.getElementById("links");
    clearLinks();
    let annotations;
    try { annotations = await page.getAnnotations({ intent: "display" }); } catch (_) { return; }
    for (const a of annotations) {
      if (!a || a.subtype !== "Link") continue;
      const url = isHttpUrl(a.url) || isHttpUrl(a.unsafeUrl);
      if (!url || !Array.isArray(a.rect) || a.rect.length !== 4) continue;
      const [x1, y1] = cssViewport.convertToViewportPoint(a.rect[0], a.rect[1]);
      const [x2, y2] = cssViewport.convertToViewportPoint(a.rect[2], a.rect[3]);
      const left = Math.min(x1, x2), top = Math.min(y1, y2);
      const width = Math.abs(x2 - x1), height = Math.abs(y2 - y1);
      if (!(width > 0 && height > 0)) continue;
      const el = document.createElement("div");
      el.className = "link";
      el.style.left = left + "px";
      el.style.top = top + "px";
      el.style.width = width + "px";
      el.style.height = height + "px";
      el.addEventListener("click", (ev) => {
        ev.preventDefault();
        ev.stopPropagation();
        send({ gl: GL, t: "link", url });
      });
      links.appendChild(el);
    }
  }

  // ---------------------------------------------------------------- document operations
  async function handleOpen(m) {
    if (!pdfjs) throw new FrameError("init");
    if (!isAB(m.bytes, MAX_PDF)) throw new FrameError("shape");
    if (m.password !== undefined && (typeof m.password !== "string" || m.password.length > 1024)) throw new FrameError("shape");
    await destroyDoc();
    let pdfWorker = null;
    try {
      const w = await createWorker();
      currentWorker = w.worker;
      pdfWorker = w.pdfWorker;
    } catch (_) {
      // Worker unavailable: pdf.js's fake worker runs in this frame's main thread. The frame itself is the
      // isolated process boundary (opaque origin), so the parser still has no library keys or storage.
      const url = blobUrl(workerBytes);
      workerUrls.push(url);
      try {
        await import(url); // sets globalThis.pdfjsWorker.WorkerMessageHandler
      } catch (e) {
        throw new FrameError("worker");
      }
    }
    const params = {
      data: new Uint8Array(m.bytes),
      enableScripting: false,
      // pdf.js 6 has no eval in glyph paths (isNumberArray is asserted in the worker); passing the old
      // option is harmless and documents the hardening this renderer relies on.
      isEvalSupported: false,
      enableXfa: false,
      useWorkerFetch: false,
      cMapUrl: "/pdfjs/cmaps/",
      standardFontDataUrl: "/pdfjs/standard_fonts/",
      wasmUrl: "/pdfjs/wasm/",
      cMapPacked: true,
      BinaryDataFactory: FrameBinaryDataFactory,
      verbosity: pdfjs.VerbosityLevel.ERRORS,
    };
    if (typeof m.password === "string") params.password = m.password;
    if (pdfWorker) params.worker = pdfWorker;
    let task;
    try {
      task = pdfjs.getDocument(params);
    } catch (e) {
      throw new FrameError(errorCode("open", e));
    }
    loadingTask = task;
    task.onPassword = (updatePassword, reason) => {
      pendingPassword = { update: updatePassword };
      send({ gl: GL, t: "password", wrong: reason === 2 });
    };
    let d;
    try {
      d = await task.promise;
    } catch (e) {
      throw new FrameError(errorCode("open", e));
    }
    if (loadingTask !== task) return;
    doc = d;
    pendingPassword = null;
    clearLinks();
    send({ gl: GL, t: "ready", pages: d.numPages });
  }

  function handlePassword(m) {
    if (!pendingPassword || typeof m.password !== "string" || m.password.length > 1024) return;
    const p = pendingPassword;
    pendingPassword = null;
    p.update(m.password);
  }

  async function handleRender(m) {
    if (!doc) throw new FrameError("open");
    if (!isInt(m.page, 1, MAX_PAGE) || m.page > doc.numPages) throw new FrameError("page");
    if (!isWidth(m.width)) throw new FrameError("shape");
    const page = await doc.getPage(m.page);
    const base = page.getViewport({ scale: 1 });
    const cssWidth = m.width;
    const cssHeight = m.width * base.height / base.width;
    const ratio = Math.min(2, Math.max(1, window.devicePixelRatio || 1));
    const viewport = page.getViewport({ scale: (cssWidth * ratio) / base.width });
    const canvas = document.getElementById("page");
    canvas.width = Math.max(1, Math.round(viewport.width));
    canvas.height = Math.max(1, Math.round(viewport.height));
    canvas.style.width = cssWidth + "px";
    canvas.style.height = cssHeight + "px";
    const ctx = canvas.getContext("2d");
    // "print" intent draws without requestAnimationFrame: the frame may be off screen (a hidden thumbnail
    // frame, a page below the fold), where a throttled rAF would never fire and the render would never finish.
    await page.render({ canvasContext: ctx, viewport, intent: "print" }).promise;
    await addLinks(page, page.getViewport({ scale: cssWidth / base.width }));
    send({
      gl: GL, t: "rendered", id: m.id, page: m.page,
      width: cssWidth, height: cssHeight,
      pixelWidth: canvas.width, pixelHeight: canvas.height,
    });
  }

  async function handleThumb(m) {
    if (!doc) throw new FrameError("open");
    if (!isWidth(m.width)) throw new FrameError("shape");
    const page = await doc.getPage(1);
    const base = page.getViewport({ scale: 1 });
    const viewport = page.getViewport({ scale: m.width / base.width });
    const canvas = document.createElement("canvas");
    canvas.width = Math.max(1, Math.round(viewport.width));
    canvas.height = Math.max(1, Math.round(viewport.height));
    await page.render({ canvasContext: canvas.getContext("2d"), viewport, intent: "print" }).promise;
    const blob = await new Promise((res, rej) => {
      canvas.toBlob((b) => b ? res(b) : rej(new Error("toBlob")), "image/png");
    });
    const bytes = await blob.arrayBuffer();
    send({
      gl: GL, t: "thumb", id: m.id, page: 1,
      width: canvas.width, height: canvas.height, mime: "image/png", bytes,
    }, [bytes]);
  }

  // ---------------------------------------------------------------- messages
  window.addEventListener("message", (ev) => {
    if (ev.source !== PARENT) return;
    const m = ev.data;
    if (!isObj(m) || m.gl !== GL || typeof m.t !== "string") return;
    if (parentOrigin === null) {
      if (m.t !== "init" || typeof ev.origin !== "string" || ev.origin === "null") return;
      parentOrigin = ev.origin;
    } else if (ev.origin !== parentOrigin) {
      return;
    }
    switch (m.t) {
      case "init": {
        if (pdfjs || !isAB(m.lib, MAX_SCRIPT) || !isAB(m.worker, MAX_SCRIPT)) return;
        const lib = m.lib, worker = m.worker;
        enqueue(undefined, "init", async () => {
          await initPdfjs(lib, worker);
          send({ gl: GL, t: "loaded", version: pdfjs.version });
        });
        break;
      }
      case "open": {
        if (!isAB(m.bytes, MAX_PDF)) return;
        if (m.password !== undefined && (typeof m.password !== "string" || m.password.length > 1024)) return;
        enqueue(undefined, "open", () => handleOpen(m));
        break;
      }
      case "render": {
        if (!isInt(m.id, 0, 0xffffffff) || !isInt(m.page, 1, MAX_PAGE) || !isWidth(m.width)) return;
        enqueue(m.id, "render", () => handleRender(m));
        break;
      }
      case "thumb": {
        if (!isInt(m.id, 0, 0xffffffff) || !isWidth(m.width)) return;
        enqueue(m.id, "thumb", () => handleThumb(m));
        break;
      }
      case "password": {
        // Not queued behind `chain`: it answers an `open` that is still awaiting the password.
        if (typeof m.password !== "string" || m.password.length > 1024) return;
        handlePassword(m);
        break;
      }
      case "asset":
      case "assetError":
        onAssetReply(m);
        break;
      default:
        break;
    }
  });
})();
