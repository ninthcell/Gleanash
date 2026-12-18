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
  let viewer = null;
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
    stopViewer();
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

  async function addLinks(page, cssViewport, container) {
    const links = container || document.getElementById("links");
    if (!links) return;
    links.replaceChildren();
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
      if (links.isConnected) links.appendChild(el);
    }
  }

  // ---------------------------------------------------------------- document operations
  async function handleOpen(m) {
    if (!pdfjs) throw new FrameError("init");
    if (!isAB(m.bytes, MAX_PDF)) throw new FrameError("shape");
    if (m.password !== undefined && (typeof m.password !== "string" || m.password.length > 1024)) throw new FrameError("shape");
    if (m.viewer !== undefined && typeof m.viewer !== "boolean") throw new FrameError("shape");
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
    if (m.viewer) await startViewer();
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

  // ---------------------------------------------------------------- continuous viewer mode
  // The frame owns the vertical scroll and the pages of one document: page-sized slots give the
  // scroll height, only pages near the screen get a canvas, and a canvas far from the screen is
  // dropped. The parent gets `view{page, offset, zoom, pages}` and can `goto`, `zoom` or ask the
  // state; horizontal swipes and Left/Right ask the parent to move to the neighbouring item.
  const VIEW_PAD_TOP = 88;
  const VIEW_PAD_BOTTOM = 88;
  const VIEW_GAP = 8;
  const VIEW_ZOOM_MAX = 8;
  const VIEW_PRELOAD = 2;
  const VIEW_FREE = 4;
  const VIEW_KEYS = new Set(["PageUp", "PageDown", "Home", "End", "ArrowLeft", "ArrowRight", "Escape"]);
  const clamp = (x, lo, hi) => Math.max(lo, Math.min(hi, x));
  const clampZoom = (z) => clamp(z, 1, VIEW_ZOOM_MAX);
  const round4 = (x) => Math.round(x * 1e4) / 1e4;

  function stopViewer() {
    const v = viewer;
    if (!v) return;
    viewer = null;
    if (v.raf) cancelAnimationFrame(v.raf);
    if (v.scrollRaf) cancelAnimationFrame(v.scrollRaf);
    try { v.scroll.removeEventListener("scroll", v.onScroll); } catch (_) { /* gone */ }
    try { window.removeEventListener("keydown", v.onKey); window.removeEventListener("resize", v.onResize); } catch (_) { /* gone */ }
    if (v.ro) { try { v.ro.disconnect(); } catch (_) { /* gone */ } }
    for (const p of v.pages) {
      p.gen++;
      if (p.task) { try { p.task.cancel(); } catch (_) { /* gone */ } p.task = null; }
      if (p.canvas) { try { p.canvas.width = 0; p.canvas.height = 0; } catch (_) { /* gone */ } }
    }
    const viewEl = document.getElementById("view");
    if (viewEl) { viewEl.classList.remove("on"); viewEl.replaceChildren(); }
    const stage = document.getElementById("stage");
    if (stage) stage.style.display = "";
    v.pagesEl && v.pagesEl.replaceChildren();
  }

  async function startViewer() {
    stopViewer();
    const stage = document.getElementById("stage");
    const viewEl = document.getElementById("view");
    if (!viewEl) throw new FrameError("view");
    if (stage) stage.style.display = "none";
    viewEl.classList.add("on");
    const scroll = document.createElement("div");
    scroll.id = "scroll";
    scroll.tabIndex = 0;
    const pagesEl = document.createElement("div");
    pagesEl.id = "pages";
    pagesEl.style.paddingTop = VIEW_PAD_TOP + "px";
    pagesEl.style.paddingBottom = VIEW_PAD_BOTTOM + "px";
    scroll.appendChild(pagesEl);
    viewEl.replaceChildren(scroll);
    const n = doc.numPages;
    let ratio = 792 / 612;
    if (n > 0) {
      try {
        const p1 = await doc.getPage(1);
        const b = p1.getViewport({ scale: 1 });
        ratio = b.height / b.width;
      } catch (_) { /* keep letter */ }
    }
    const v = viewer = {
      scroll, pagesEl, n,
      pages: [], ratios: new Array(n).fill(ratio), tops: new Array(n).fill(0), heights: new Array(n).fill(0),
      baseW: 1, zoom: 1, total: 0, jobs: [], active: 0, needFrom: 0, needTo: -1,
      scrollRaf: 0, pinching: false, lastSent: "", pts: new Map(), g: null, lastTap: 0,
      onScroll: null, onKey: null, onResize: null, ro: null, lastH: 0,
    };
    for (let i = 0; i < n; i++) {
      const el = document.createElement("div");
      el.className = "pg";
      el.dataset.page = String(i + 1);
      el.style.aspectRatio = String(1 / ratio);
      const p = { num: i + 1, el, canvas: null, links: null, task: null, gen: 0, rendering: false, renderedKey: "", ratio };
      v.pages.push(p);
      pagesEl.appendChild(el);
    }
    v.baseW = Math.max(1, Math.round(scroll.clientWidth || window.innerWidth || 300));
    v.lastH = scroll.clientHeight;
    layoutViewer(v);
    bindViewerInput(v);
    v.onScroll = () => {
      if (viewer !== v || v.scrollRaf) return;
      v.scrollRaf = requestAnimationFrame(() => {
        v.scrollRaf = 0;
        if (viewer !== v || v.pinching) return;
        updateViewVisible(v);
        sendView(v);
      });
    };
    scroll.addEventListener("scroll", v.onScroll, { passive: true });
    v.onResize = () => resizeViewer(v);
    window.addEventListener("resize", v.onResize);
    if (window.ResizeObserver) {
      v.ro = new ResizeObserver(() => resizeViewer(v));
      v.ro.observe(viewEl);
    }
    updateViewVisible(v);
    scroll.scrollTop = 0;
    sendView(v, true);
  }

  function layoutViewer(v) {
    if (!v) return;
    const pw = v.baseW * v.zoom;
    v.pagesEl.style.width = pw + "px";
    v.scroll.classList.toggle("zoomed", v.zoom > 1.0005);
    let y = VIEW_PAD_TOP;
    for (let i = 0; i < v.n; i++) {
      const h = pw * v.ratios[i];
      v.tops[i] = y;
      v.heights[i] = h;
      y += h + VIEW_GAP;
    }
    v.total = v.n ? y - VIEW_GAP + VIEW_PAD_BOTTOM : VIEW_PAD_TOP + VIEW_PAD_BOTTOM;
  }

  function viewPos(v) {
    if (!v || !v.n) return { page: 1, offset: 0, zoom: v ? round4(v.zoom) : 1, pages: 0 };
    const y = v.scroll.scrollTop;
    let idx = 0;
    if (y >= v.tops[0]) {
      let lo = 0, hi = v.n - 1;
      while (lo <= hi) {
        const m = (lo + hi) >> 1;
        if (v.tops[m] <= y + 0.5) { idx = m; lo = m + 1; } else hi = m - 1;
      }
    }
    const max = Math.max(0, v.scroll.scrollHeight - v.scroll.clientHeight);
    if (max > 0 && y >= max - 1) idx = v.n - 1; // (at the end the last page is current)
    let off = (y - v.tops[idx]) / (v.heights[idx] || 1);
    off = clamp(off, 0, 1);
    return { page: idx + 1, offset: round4(off), zoom: round4(v.zoom), pages: v.n };
  }

  function sendView(v, force) {
    if (viewer !== v) return;
    const p = viewPos(v);
    const key = `${p.page}|${p.offset}|${p.zoom}|${p.pages}`;
    if (!force && key === v.lastSent) return;
    v.lastSent = key;
    send({ gl: GL, t: "view", page: p.page, offset: p.offset, zoom: p.zoom, pages: p.pages });
  }

  function restoreViewerPos(v, pos) {
    if (!v.n) return;
    const idx = clamp((pos.page || 1) - 1, 0, v.n - 1);
    const off = clamp(pos.offset || 0, 0, 1);
    v.scroll.scrollTop = v.tops[idx] + off * v.heights[idx];
  }

  function resizeViewer(v) {
    if (viewer !== v) return;
    const w = Math.max(1, Math.round(v.scroll.clientWidth || window.innerWidth || 300));
    const h = v.scroll.clientHeight;
    if (Math.abs(w - v.baseW) < 1 && Math.abs(h - v.lastH) < 1) return;
    const pos = viewPos(v);
    v.baseW = w;
    v.lastH = h;
    layoutViewer(v);
    restoreViewerPos(v, pos);
    updateViewVisible(v, true);
    sendView(v, true);
  }

  function setViewerZoom(v, z, ax, ay, opts = {}) {
    if (viewer !== v) return;
    z = clampZoom(z);
    if (Math.abs(z - v.zoom) < 0.0005) return;
    const aw = ax === undefined ? v.scroll.clientWidth / 2 : ax;
    const ah = ay === undefined ? v.scroll.clientHeight / 2 : ay;
    const oldZoom = v.zoom;
    const cy = v.scroll.scrollTop + ah;
    let idx = 0;
    if (v.n && cy >= v.tops[0]) {
      let lo = 0, hi = v.n - 1;
      while (lo <= hi) {
        const m = (lo + hi) >> 1;
        if (v.tops[m] <= cy) { idx = m; lo = m + 1; } else hi = m - 1;
      }
    }
    const frac = v.n ? clamp((cy - v.tops[idx]) / (v.heights[idx] || 1), 0, 1) : 0;
    const oldLeft = v.scroll.scrollLeft;
    v.zoom = z;
    layoutViewer(v);
    if (v.n) {
      v.scroll.scrollTop = v.tops[idx] + frac * v.heights[idx] - ah;
      const ratio = z / oldZoom;
      const maxLeft = Math.max(0, v.scroll.scrollWidth - v.scroll.clientWidth);
      v.scroll.scrollLeft = clamp((oldLeft + aw) * ratio - aw, 0, maxLeft);
    }
    if (!opts.defer) {
      updateViewVisible(v, true);
      sendView(v, true);
    }
  }

  function finishViewerZoom(v) {
    if (viewer !== v || !v.pinching) return;
    v.pinching = false;
    updateViewVisible(v, true);
    sendView(v, true);
  }

  function freeViewPage(p) {
    p.gen++;
    if (p.task) { try { p.task.cancel(); } catch (_) { /* gone */ } p.task = null; }
    p.rendering = false;
    if (p.canvas) { try { p.canvas.width = 0; p.canvas.height = 0; } catch (_) { /* gone */ } p.canvas.remove(); p.canvas = null; }
    if (p.links) { p.links.remove(); p.links = null; }
    p.el.classList.remove("loaded");
    p.renderedKey = "";
  }

  function updateViewVisible(v, force) {
    if (viewer !== v || !v.n) return;
    const top = v.scroll.scrollTop, vh = v.scroll.clientHeight || 1, bottom = top + vh;
    let visFrom = v.n, visTo = -1;
    for (let i = 0; i < v.n; i++) {
      if (v.tops[i] + v.heights[i] >= top - 0.5 && v.tops[i] <= bottom + 0.5) {
        if (i < visFrom) visFrom = i;
        if (i > visTo) visTo = i;
      }
    }
    if (visTo < 0) { visFrom = 0; visTo = 0; } // (no overlap: keep the first)
    const needFrom = Math.max(0, visFrom - VIEW_PRELOAD);
    const needTo = Math.min(v.n - 1, visTo + VIEW_PRELOAD);
    const freeFrom = Math.max(0, visFrom - VIEW_FREE);
    const freeTo = Math.min(v.n - 1, visTo + VIEW_FREE);
    v.needFrom = needFrom; v.needTo = needTo;
    for (let i = 0; i < v.n; i++) {
      if (i < freeFrom || i > freeTo) {
        const p = v.pages[i];
        if (p.canvas || p.links || p.task || p.renderedKey || p.rendering) freeViewPage(p);
      }
    }
    const key = v.baseW + "|" + v.zoom;
    v.jobs = v.jobs.filter((i) => i >= needFrom && i <= needTo);
    for (let i = needFrom; i <= needTo; i++) {
      const p = v.pages[i];
      if (p.renderedKey !== key && !p.rendering && !v.jobs.includes(i)) v.jobs.push(i);
    }
    pumpViewJobs(v);
  }

  function pumpViewJobs(v) {
    while (viewer === v && v.active < 2 && v.jobs.length) {
      const i = v.jobs.shift();
      if (i < v.needFrom || i > v.needTo) continue;
      const p = v.pages[i];
      const key = v.baseW + "|" + v.zoom;
      if (p.renderedKey === key && p.canvas && !p.rendering) continue;
      if (p.rendering) continue;
      v.active++;
      renderViewPage(v, p)
        .catch(() => { /* a page that cannot be drawn stays a placeholder */ })
        .finally(() => { if (viewer === v) { v.active--; pumpViewJobs(v); } });
    }
  }

  async function renderViewPage(v, p) {
    if (viewer !== v || !doc) return;
    p.rendering = true;
    const myGen = ++p.gen;
    const key = v.baseW + "|" + v.zoom;
    try {
      const page = await doc.getPage(p.num);
      if (viewer !== v || myGen !== p.gen) return;
      const base = page.getViewport({ scale: 1 });
      const ratio = base.height / base.width;
      if (Math.abs(ratio - v.ratios[p.num - 1]) > 1e-4) {
        v.ratios[p.num - 1] = ratio;
        p.el.style.aspectRatio = String(1 / ratio);
        layoutViewer(v);
      }
      const pw = v.baseW * v.zoom;
      const cssW = pw, cssH = pw * v.ratios[p.num - 1];
      let canvas = p.canvas;
      if (!canvas) {
        canvas = document.createElement("canvas");
        p.el.appendChild(canvas);
        p.canvas = canvas;
      }
      const dpr = Math.min(2, Math.max(1, window.devicePixelRatio || 1));
      const cw = Math.max(1, Math.min(MAX_WIDTH, Math.round(cssW * dpr)));
      const ch = Math.max(1, Math.min(MAX_WIDTH, Math.round(cssH * dpr)));
      if (canvas.width !== cw || canvas.height !== ch) { canvas.width = cw; canvas.height = ch; }
      const viewport = page.getViewport({ scale: cw / base.width });
      if (p.task) { try { p.task.cancel(); } catch (_) { /* gone */ } p.task = null; }
      const task = page.render({ canvasContext: canvas.getContext("2d"), viewport, intent: "print" });
      p.task = task;
      try {
        await task.promise;
      } catch (e) {
        if (myGen === p.gen && !(e && (e.name === "RenderingCancelledException" || /cancel/i.test(e.name || "")))) throw e;
        return;
      }
      if (viewer !== v || myGen !== p.gen) return;
      p.task = null;
      let links = p.links;
      if (!links) {
        links = document.createElement("div");
        links.className = "links";
        p.el.appendChild(links);
        p.links = links;
      }
      const cssViewport = page.getViewport({ scale: cssW / base.width });
      await addLinks(page, cssViewport, links);
      if (viewer !== v || myGen !== p.gen) return;
      p.renderedKey = key;
      p.el.classList.add("loaded");
    } finally {
      if (p.gen === myGen) p.rendering = false;
    }
  }

  function viewerKey(v, key) {
    if (!viewer || viewer !== v) return;
    if (key === "PageDown") v.scroll.scrollTop += Math.max(40, Math.round(v.scroll.clientHeight * 0.9));
    else if (key === "PageUp") v.scroll.scrollTop -= Math.max(40, Math.round(v.scroll.clientHeight * 0.9));
    else if (key === "Home") v.scroll.scrollTop = 0;
    else if (key === "End") v.scroll.scrollTop = v.scroll.scrollHeight;
    else if (key === "ArrowLeft") { send({ gl: GL, t: "nav", dir: -1 }); return; }
    else if (key === "ArrowRight") { send({ gl: GL, t: "nav", dir: 1 }); return; }
    else if (key === "Escape") { send({ gl: GL, t: "close" }); return; }
    sendView(v, true);
  }

  function viewerToggleZoom(v, clientX, clientY) {
    const rect = v.scroll.getBoundingClientRect();
    const x = clientX - rect.left, y = clientY - rect.top;
    setViewerZoom(v, v.zoom > 1.01 ? 1 : 2.5, x, y);
  }

  function bindViewerInput(v) {
    const scroll = v.scroll;
    v.onKey = (e) => {
      if (viewer !== v) return;
      if (e.target && e.target.closest && e.target.closest("input, textarea")) return;
      const k = e.key;
      if (VIEW_KEYS.has(k)) {
        e.preventDefault();
        viewerKey(v, k);
      } else if (k === "+" || k === "=") {
        e.preventDefault();
        setViewerZoom(v, v.zoom * 1.25);
      } else if (k === "-") {
        e.preventDefault();
        setViewerZoom(v, v.zoom / 1.25);
      } else if (k === "0") {
        e.preventDefault();
        setViewerZoom(v, 1);
      }
    };
    window.addEventListener("keydown", v.onKey);

    scroll.addEventListener("wheel", (e) => {
      if (!e.ctrlKey && !e.metaKey) return;
      e.preventDefault();
      const rect = scroll.getBoundingClientRect();
      setViewerZoom(v, v.zoom * Math.exp(-e.deltaY * 0.0015), e.clientX - rect.left, e.clientY - rect.top);
    }, { passive: false });

    scroll.addEventListener("dblclick", (e) => {
      if (e.target.closest && e.target.closest(".link")) return;
      e.preventDefault();
      viewerToggleZoom(v, e.clientX, e.clientY);
    });

    scroll.addEventListener("pointerdown", (e) => {
      if (e.pointerType === "mouse" && e.button !== 0) return;
      const onLink = !!(e.target.closest && e.target.closest(".link"));
      try { scroll.setPointerCapture(e.pointerId); } catch (_) { /* synthetic */ }
      v.pts.set(e.pointerId, { x: e.clientX, y: e.clientY });
      if (v.pts.size === 1) {
        v.g = {
          kind: "one", pointerType: e.pointerType, sx: e.clientX, sy: e.clientY,
          sl: scroll.scrollLeft, st: scroll.scrollTop, moved: false, dir: null, link: onLink, t: Date.now(),
        };
      } else if (v.pts.size === 2) {
        const [a, b] = [...v.pts.values()];
        v.g = {
          kind: "pinch", d: Math.hypot(a.x - b.x, a.y - b.y) || 1,
          zoom: v.zoom, mx: (a.x + b.x) / 2, my: (a.y + b.y) / 2,
        };
        v.pinching = true;
      }
    });

    scroll.addEventListener("pointermove", (e) => {
      if (!v.pts.has(e.pointerId) || !v.g) return;
      v.pts.set(e.pointerId, { x: e.clientX, y: e.clientY });
      if (v.g.kind === "pinch" && v.pts.size >= 2) {
        const [a, b] = [...v.pts.values()];
        const d = Math.hypot(a.x - b.x, a.y - b.y);
        if (!d) return;
        const rect = scroll.getBoundingClientRect();
        setViewerZoom(v, v.g.zoom * (d / v.g.d), v.g.mx - rect.left, v.g.my - rect.top, { defer: true });
        return;
      }
      if (v.g.kind !== "one") return;
      const dx = e.clientX - v.g.sx, dy = e.clientY - v.g.sy;
      if (Math.hypot(dx, dy) > 8) v.g.moved = true;
      if (v.zoom > 1.01) {
        if (v.g.pointerType === "mouse") {
          scroll.scrollLeft = v.g.sl - dx;
          scroll.scrollTop = v.g.st - dy;
        } else if (v.g.dir !== "v") {
          scroll.scrollLeft = v.g.sl - dx;
        }
        return;
      }
      if (!v.g.dir && v.g.moved) v.g.dir = Math.abs(dx) > Math.abs(dy) ? "h" : "v";
    });

    const end = (e) => {
      if (!v.pts.has(e.pointerId) || !v.g) return;
      v.pts.delete(e.pointerId);
      if (v.pinching && v.pts.size === 0) { finishViewerZoom(v); v.g = null; return; }
      if (v.g.kind === "pinch") {
        const [a] = [...v.pts.values()];
        v.g = { kind: "one", pointerType: e.pointerType, sx: a.x, sy: a.y, sl: scroll.scrollLeft, st: scroll.scrollTop, moved: true, dir: null, link: false, t: Date.now() };
        return;
      }
      if (v.g.kind !== "one") { v.g = null; return; }
      const dx = e.clientX - v.g.sx, dy = e.clientY - v.g.sy, dt = Date.now() - v.g.t;
      if (e.type === "pointerup" && !v.g.moved && !v.g.link && v.g.pointerType !== "mouse") {
        const now = Date.now();
        if (v.lastTap && now - v.lastTap.t < 300 && Math.hypot(e.clientX - v.lastTap.x, e.clientY - v.lastTap.y) < 32) {
          v.lastTap = 0;
          viewerToggleZoom(v, e.clientX, e.clientY);
        } else v.lastTap = { t: now, x: e.clientX, y: e.clientY };
      } else if (e.type === "pointerup" && v.g.dir === "h" && v.zoom <= 1.01 && !v.g.link) {
        const w = scroll.clientWidth;
        const strong = Math.abs(dx) > Math.min(80, w * 0.22) || (Math.abs(dx) > 40 && dt < 250);
        if (strong) send({ gl: GL, t: "nav", dir: dx < 0 ? 1 : -1 });
      }
      v.g = null;
    };
    scroll.addEventListener("pointerup", end);
    scroll.addEventListener("pointercancel", end);
  }

  function handleViewerGoto(m) {
    if (!viewer) throw new FrameError("open");
    if (!isInt(m.page, 1, MAX_PAGE) || m.page > viewer.n) throw new FrameError("page");
    const offset = m.offset === undefined ? 0 : m.offset;
    const zoom = m.zoom === undefined ? viewer.zoom : m.zoom;
    if (!(typeof offset === "number" && Number.isFinite(offset) && offset >= 0 && offset <= 1)) throw new FrameError("shape");
    if (!(typeof zoom === "number" && Number.isFinite(zoom) && zoom >= 1 && zoom <= VIEW_ZOOM_MAX)) throw new FrameError("shape");
    viewer.zoom = zoom;
    layoutViewer(viewer);
    const idx = m.page - 1;
    viewer.scroll.scrollTop = viewer.tops[idx] + offset * viewer.heights[idx];
    viewer.scroll.scrollLeft = 0;
    updateViewVisible(viewer, true);
    sendView(viewer, true);
  }

  function handleViewerZoom(m) {
    if (!viewer) throw new FrameError("open");
    if (!(typeof m.scale === "number" && Number.isFinite(m.scale) && m.scale >= 1 && m.scale <= VIEW_ZOOM_MAX)) throw new FrameError("shape");
    setViewerZoom(viewer, m.scale);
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
      case "goto": {
        if (!isInt(m.id, 0, 0xffffffff) || !isInt(m.page, 1, MAX_PAGE)) return;
        if (m.offset !== undefined && !(typeof m.offset === "number" && Number.isFinite(m.offset))) return;
        if (m.zoom !== undefined && !(typeof m.zoom === "number" && Number.isFinite(m.zoom))) return;
        enqueue(m.id, "goto", () => {
          handleViewerGoto(m);
          const p = viewPos(viewer);
          send({ gl: GL, t: "viewed", id: m.id, page: p.page, offset: p.offset, zoom: p.zoom, pages: p.pages });
        });
        break;
      }
      case "zoom": {
        if (!isInt(m.id, 0, 0xffffffff) || !(typeof m.scale === "number" && Number.isFinite(m.scale))) return;
        enqueue(m.id, "zoom", () => {
          handleViewerZoom(m);
          const p = viewPos(viewer);
          send({ gl: GL, t: "viewed", id: m.id, page: p.page, offset: p.offset, zoom: p.zoom, pages: p.pages });
        });
        break;
      }
      case "state": {
        if (!isInt(m.id, 0, 0xffffffff)) return;
        enqueue(m.id, "state", () => {
          if (!viewer) throw new FrameError("open");
          const p = viewPos(viewer);
          send({ gl: GL, t: "viewed", id: m.id, page: p.page, offset: p.offset, zoom: p.zoom, pages: p.pages });
        });
        break;
      }
      case "key": {
        if (typeof m.key !== "string" || !VIEW_KEYS.has(m.key) || !viewer) return;
        viewerKey(viewer, m.key);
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
