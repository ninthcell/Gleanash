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
  const MAX_COPY = 1000000;
  const MAX_QUERY = 200;
  const MAX_OUTLINE_NODES = 2000;
  const MAX_OUTLINE_DEPTH = 16;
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

  // Text selected in a rendered page is copied by the parent: an opaque-origin sandbox has no reliable
  // clipboard access (navigator.clipboard.writeText is refused or missing), so the frame hands the text
  // over as a validated message. Only plain text crosses the boundary.
  document.addEventListener("copy", (e) => {
    const sel = window.getSelection ? window.getSelection() : null;
    const text = sel ? String(sel).slice(0, MAX_COPY) : "";
    if (!text) return;
    e.preventDefault();
    let written = null;
    try { written = navigator.clipboard && navigator.clipboard.writeText ? navigator.clipboard.writeText(text) : null; } catch (_) { written = null; }
    if (written && typeof written.then === "function") {
      written.then(() => send({ gl: GL, t: "copied", ok: true }), () => send({ gl: GL, t: "copy", text }));
    } else {
      send({ gl: GL, t: "copy", text });
    }
  });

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

  // ---------------------------------------------------------------- document outline
  // The outline of a PDF is untrusted input: titles are kept as plain strings (shortened) and every item is
  // reduced to a 1-based page number, or an http(s) address when the entry is an external link.
  async function loadOutline() {
    if (!doc) return [];
    let raw;
    try { raw = await doc.getOutline(); } catch (_) { return []; }
    if (!Array.isArray(raw) || !raw.length) return [];
    let count = 0;
    const convert = async (items, depth) => {
      if (!Array.isArray(items) || depth > MAX_OUTLINE_DEPTH) return [];
      const out = [];
      for (const it of items) {
        if (count >= MAX_OUTLINE_NODES) break;
        if (!it || typeof it.title !== "string") continue;
        const title = it.title.replace(/\s+/g, " ").trim().slice(0, 500);
        if (!title) continue;
        let page = 0, url = null;
        try {
          if (typeof it.url === "string" && it.url) {
            url = isHttpUrl(it.url);
          } else if (it.dest !== undefined && it.dest !== null) {
            let dest = it.dest;
            if (typeof dest === "string") dest = await doc.getDestination(dest);
            if (Array.isArray(dest) && dest.length) {
              const ref = dest[0];
              if (ref && typeof ref === "object") {
                const idx = await doc.getPageIndex(ref);
                if (Number.isInteger(idx) && idx >= 0 && idx < doc.numPages) page = idx + 1;
              } else if (Number.isInteger(ref) && ref >= 0 && ref < doc.numPages) {
                page = ref + 1;
              }
            }
          }
        } catch (_) { page = 0; url = null; }
        const children = await convert(it.items, depth + 1);
        if (!page && !url && !children.length) continue;
        count++;
        const node = { title };
        if (page) node.page = page;
        if (url) node.url = url;
        if (children.length) node.children = children;
        out.push(node);
      }
      return out;
    };
    try { return await convert(raw, 0); } catch (_) { return []; }
  }

  // ---------------------------------------------------------------- document operations
  async function handleOpen(m) {
    if (!pdfjs) throw new FrameError("init");
    if (!isAB(m.bytes, MAX_PDF)) throw new FrameError("shape");
    if (m.password !== undefined && (typeof m.password !== "string" || m.password.length > 1024)) throw new FrameError("shape");
    if (m.viewer !== undefined && typeof m.viewer !== "boolean") throw new FrameError("shape");
    if (m.touch !== undefined && typeof m.touch !== "boolean") throw new FrameError("shape");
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
    if (m.viewer) await startViewer(m.touch === true);
    const outline = m.viewer ? await loadOutline() : [];
    send({ gl: GL, t: "outline", items: outline });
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
  const VIEW_PAD = 88;
  const VIEW_GAP = 8;
  const VIEW_ZOOM_MIN = 0.1;
  const VIEW_ZOOM_MAX = 8;
  const VIEW_PRELOAD = 2;
  const VIEW_FREE = 4;
  const VIEW_KEYS = new Set(["PageUp", "PageDown", "Home", "End", "ArrowLeft", "ArrowRight", "Escape"]);
  // The parent's controls follow the person's input in the frame (web/README.md "PDF"): `tap{}` is one touch tap
  // that no second tap followed within TAP_MS (a double tap zooms instead); `scrolled{}` is the first scroll of
  // a gesture (a scroll within INPUT_MS of a touch, the wheel or a scroll key); `pointer{x, y}` is where the
  // mouse is in the frame (at most once a frame), for the desktop's show-at-the-edge rule.
  const TAP_MS = 300;
  const INPUT_MS = 400;
  /** The person touched, turned the wheel or pressed a scroll key: the scrolls that follow are theirs. */
  const markInput = (v) => { v.inputAt = performance.now(); v.scrollSent = false; };
  const clamp = (x, lo, hi) => Math.max(lo, Math.min(hi, x));
  const clampZoom = (z) => clamp(z, VIEW_ZOOM_MIN, VIEW_ZOOM_MAX);
  const round4 = (x) => Math.round(x * 1e4) / 1e4;
  /** The room before the first page and after the last: what the parent's bars cover at the top and at the bottom. */
  let pads = { top: VIEW_PAD, bottom: VIEW_PAD };
  const isPads = (p) => isObj(p) && isInt(p.top, 0, 1000) && isInt(p.bottom, 0, 1000);
  /** Positions count from this far under the frame's top edge. A touch screen: from the end of the bars, so a page gone to is not behind them. */
  const lead = (v) => (v.touch ? pads.top : 0);

  function dropTextLayer(p) {
    if (p.textLayerTask) { try { p.textLayerTask.cancel(); } catch (_) { /* gone */ } p.textLayerTask = null; }
    if (p.textLayer) { p.textLayer.remove(); p.textLayer = null; }
    if (p.hitLayer) { p.hitLayer.remove(); p.hitLayer = null; }
    p.textDivs = null;
  }

  function stopViewer() {
    const v = viewer;
    if (!v) return;
    viewer = null;
    if (v.find) v.find.token++;
    if (v.raf) cancelAnimationFrame(v.raf);
    if (v.scrollRaf) cancelAnimationFrame(v.scrollRaf);
    if (v.ptrRaf) cancelAnimationFrame(v.ptrRaf);
    clearTimeout(v.tapTimer);
    clearTimeout(v.meters.timer);
    try { v.scroll.removeEventListener("scroll", v.onScroll); } catch (_) { /* gone */ }
    try {
      window.removeEventListener("touchstart", v.onTouch, true); window.removeEventListener("touchend", v.onTouch, true); window.removeEventListener("touchcancel", v.onTouch, true);
      window.removeEventListener("pointermove", v.onPointer, true); window.removeEventListener("pointerdown", v.onPointer, true);
    } catch (_) { /* gone */ }
    try { window.removeEventListener("keydown", v.onKey); window.removeEventListener("resize", v.onResize); } catch (_) { /* gone */ }
    try { document.removeEventListener("selectionchange", v.onSelection); } catch (_) { /* gone */ }
    if (v.ro) { try { v.ro.disconnect(); } catch (_) { /* gone */ } }
    for (const p of v.pages) {
      p.gen++;
      if (p.task) { try { p.task.cancel(); } catch (_) { /* gone */ } p.task = null; }
      dropTextLayer(p);
      if (p.canvas) { try { p.canvas.width = 0; p.canvas.height = 0; } catch (_) { /* gone */ } }
      if (p.links) { p.links.remove(); p.links = null; }
    }
    const viewEl = document.getElementById("view");
    if (viewEl) { viewEl.classList.remove("on"); viewEl.replaceChildren(); }
    const stage = document.getElementById("stage");
    if (stage) stage.style.display = "";
    v.pagesEl && v.pagesEl.replaceChildren();
  }

  // The scroll thumbs, the app's own (web/js/2-main.js scroll meters): placed from the scroll position on each
  // scroll, faded METER_FADE_MS after the last one; a mouse drags them (the scroll follows the thumb).
  const METER_FADE_MS = 650;
  const METER_INSET = 6;
  const METER_MIN = 20;
  function showMeters(v) {
    const m = v.meters, s = v.scroll;
    const place = (el, client, size, pos, along) => {
      const range = size - client;
      const track = along - 2 * METER_INSET;
      if (range <= 0 || track <= 0) { el.classList.remove("on"); return 0; }
      const len = Math.min(track, Math.max(METER_MIN, track * client / size));
      const travel = track - len;
      const at = METER_INSET + travel * clamp(pos / range, 0, 1);
      if (el === m.v) { el.style.height = len + "px"; el.style.transform = `translateY(${at}px)`; }
      else { el.style.width = len + "px"; el.style.transform = `translateX(${at}px)`; }
      el.classList.add("on");
      return travel;
    };
    m.travelV = place(m.v, s.clientHeight, s.scrollHeight, s.scrollTop, s.clientHeight);
    // (the horizontal one stops short of the vertical one's corner)
    m.travelH = place(m.h, s.clientWidth, s.scrollWidth, s.scrollLeft, s.clientWidth - 10);
    clearTimeout(m.timer);
    if (!m.drag) m.timer = setTimeout(() => { m.v.classList.remove("on"); m.h.classList.remove("on"); }, METER_FADE_MS);
  }
  function bindMeters(v) {
    const m = v.meters, s = v.scroll;
    for (const el of [m.v, m.h]) {
      const vert = el === m.v;
      el.addEventListener("pointerdown", (e) => {
        if (e.button !== 0 || e.pointerType !== "mouse" || (vert ? m.travelV : m.travelH) <= 0) return;
        e.preventDefault(); e.stopPropagation();
        m.drag = { vert, at: vert ? e.clientY : e.clientX, from: vert ? s.scrollTop : s.scrollLeft };
        try { el.setPointerCapture(e.pointerId); } catch (_) { /* synthetic */ }
        clearTimeout(m.timer);
      });
      el.addEventListener("pointermove", (e) => {
        if (!m.drag || m.drag.vert !== vert) return;
        const d = (vert ? e.clientY : e.clientX) - m.drag.at;
        if (vert) s.scrollTop = m.drag.from + d * (s.scrollHeight - s.clientHeight) / (m.travelV || 1);
        else s.scrollLeft = m.drag.from + d * (s.scrollWidth - s.clientWidth) / (m.travelH || 1);
      });
      const end = () => { if (m.drag && m.drag.vert === vert) { m.drag = null; showMeters(v); } };
      el.addEventListener("lostpointercapture", end);
      el.addEventListener("pointerup", end);
    }
  }

  async function startViewer(touch) {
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
    scroll.appendChild(pagesEl);
    const meterV = document.createElement("div"), meterH = document.createElement("div");
    meterV.className = "meter v"; meterH.className = "meter h";
    meterV.setAttribute("aria-hidden", "true"); meterH.setAttribute("aria-hidden", "true");
    viewEl.replaceChildren(scroll, meterV, meterH);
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
      scrollRaf: 0, pinching: false, lastSent: "", pts: new Map(), g: null, lastTap: 0, tapTimer: 0, touch: !!touch,
      inputAt: -Infinity, touching: 0, scrollSent: false, ptrRaf: 0, ptr: null,
      onScroll: null, onTouch: null, onPointer: null,
      meters: { v: meterV, h: meterH, timer: 0, drag: null, travelV: 0, travelH: 0 }, onKey: null, onResize: null, onSelection: null, ro: null, lastH: 0, lastW: 0,
      find: { q: "", matches: [], byPage: null, index: -1, token: 0, id: 0 },
    };
    for (let i = 0; i < n; i++) {
      const el = document.createElement("div");
      el.className = "pg";
      el.dataset.page = String(i + 1);
      el.style.aspectRatio = String(1 / ratio);
      const p = { num: i + 1, el, canvas: null, links: null, task: null, gen: 0, rendering: false, renderedKey: "", ratio, textLayer: null, textLayerTask: null, textDivs: null, hitLayer: null };
      v.pages.push(p);
      pagesEl.appendChild(el);
    }
    v.baseW = fitBaseW(scroll, v.ratios);
    v.lastW = viewWidth(scroll);
    v.lastH = scroll.clientHeight;
    layoutViewer(v);
    bindViewerInput(v);
    v.onScroll = () => {
      if (viewer !== v) return;
      // A scroll the person makes (a drag, a fling, the wheel, a scroll key) is told once per gesture:
      // the parent hides its controls while one reads. Scrolls the parent asks for (goto, find) are not.
      if (!v.scrollSent && !v.pinching && (v.touching > 0 || performance.now() - v.inputAt < INPUT_MS)) {
        v.scrollSent = true;
        send({ gl: GL, t: "scrolled" });
      }
      showMeters(v);
      if (v.scrollRaf) return;
      v.scrollRaf = requestAnimationFrame(() => {
        v.scrollRaf = 0;
        if (viewer !== v || v.pinching) return;
        updateViewVisible(v);
        sendView(v);
      });
    };
    scroll.addEventListener("scroll", v.onScroll, { passive: true });
    bindMeters(v);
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

  // 100 % is the height fit: the first page fills the view between the top and bottom pads, but never
  // grows wider than the viewport (a narrow portrait screen still fits the width).
  function viewWidth(scroll) {
    return Math.max(1, Math.round(scroll.clientWidth || window.innerWidth || 300));
  }

  function fitBaseW(scroll, ratios) {
    const w = viewWidth(scroll);
    const h = Math.max(1, Math.round(scroll.clientHeight || window.innerHeight || 400));
    const ratio = ratios && ratios[0] > 0 ? ratios[0] : 1;
    const availH = Math.max(1, h - pads.top - pads.bottom);
    return Math.max(1, Math.min(w, Math.floor(availH / ratio)));
  }

  function layoutViewer(v) {
    if (!v) return;
    const pw = v.baseW * v.zoom;
    v.pagesEl.style.width = pw + "px";
    v.pagesEl.style.paddingTop = pads.top + "px";
    v.pagesEl.style.paddingBottom = pads.bottom + "px";
    v.scroll.classList.toggle("zoomed", v.zoom > 1.0005);
    let y = pads.top;
    for (let i = 0; i < v.n; i++) {
      const h = pw * v.ratios[i];
      v.tops[i] = y;
      v.heights[i] = h;
      y += h + VIEW_GAP;
    }
    v.total = v.n ? y - VIEW_GAP + pads.bottom : pads.top + pads.bottom;
  }

  function viewPos(v) {
    if (!v || !v.n) return { page: 1, offset: 0, zoom: v ? round4(v.zoom) : 1, pages: 0 };
    const y = v.scroll.scrollTop + lead(v);
    let idx = 0;
    if (y >= v.tops[0]) {
      let lo = 0, hi = v.n - 1;
      while (lo <= hi) {
        const m = (lo + hi) >> 1;
        if (v.tops[m] <= y + 1) { idx = m; lo = m + 1; } else hi = m - 1; // (+ 1: Safari cuts a scroll position to whole pixels)
      }
    }
    const max = Math.max(0, v.scroll.scrollHeight - v.scroll.clientHeight);
    if (max > 0 && v.scroll.scrollTop >= max - 1) idx = v.n - 1; // (at the end the last page is current)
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
    v.scroll.scrollTop = v.tops[idx] + off * v.heights[idx] - lead(v);
  }

  /** The pages fitted to the frame and the pads as they are now, at the place `from` had (the beginning stays the beginning). */
  function refitViewer(v, from) {
    v.baseW = fitBaseW(v.scroll, v.ratios);
    v.lastW = viewWidth(v.scroll);
    v.lastH = v.scroll.clientHeight;
    layoutViewer(v);
    if (from.start) v.scroll.scrollTop = 0;
    else restoreViewerPos(v, from);
    updateViewVisible(v, true);
    sendView(v, true);
  }
  const viewPlace = (v) => ({ ...viewPos(v), start: v.scroll.scrollTop < 1 });

  function setPads(top, bottom) {
    if (top === pads.top && bottom === pads.bottom) return;
    const v = viewer, from = v && viewPlace(v), turned = top !== pads.top;
    pads = { top, bottom };
    if (!v) return;
    // A browser's bar at the bottom comes and goes with the scroll (resizeViewer): then only the room after the last page changes.
    if (turned) refitViewer(v, from);
    else layoutViewer(v);
  }

  function resizeViewer(v) {
    if (viewer !== v) return;
    const w = viewWidth(v.scroll);
    const h = v.scroll.clientHeight;
    // In a touch-first browser (a phone or a tablet) the browser's bars and the on-screen keyboard
    // come and go with the scroll and change only the height of the frame. Refitting to that would
    // shrink the pages every time the bars return (on iOS the bounce past the last page counts as
    // scrolling up), so there the base width refits only when the width changes (a turn of the
    // device). The desktop still refits for a height-only resize.
    if (v.touch && Math.abs(w - v.lastW) < 1) { v.lastH = h; return; }
    const baseW = fitBaseW(v.scroll, v.ratios);
    if (Math.abs(baseW - v.baseW) < 1 && Math.abs(h - v.lastH) < 1 && Math.abs(w - v.lastW) < 1) return;
    refitViewer(v, viewPlace(v));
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
    dropTextLayer(p);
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
        if (p.canvas || p.links || p.task || p.renderedKey || p.rendering || p.textLayer) freeViewPage(p);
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
    dropTextLayer(p);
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
      await renderTextLayer(v, p, page, cssW / base.width, myGen);
      if (viewer !== v || myGen !== p.gen) return;
      p.renderedKey = key;
      p.el.classList.add("loaded");
      paintPageHits(v, p);
    } finally {
      if (p.gen === myGen) p.rendering = false;
    }
  }

  async function renderTextLayer(v, p, page, scale, myGen) {
    dropTextLayer(p);
    let textContent;
    try { textContent = await page.getTextContent(); } catch (_) { return; }
    if (viewer !== v || myGen !== p.gen) return;
    const container = document.createElement("div");
    container.className = "textLayer";
    container.style.setProperty("--total-scale-factor", String(scale));
    let task;
    try {
      task = new pdfjs.TextLayer({ textContentSource: textContent, container, viewport: page.getViewport({ scale }) });
    } catch (_) { return; }
    container.style.width = "100%";
    container.style.height = "100%";
    p.textLayerTask = task;
    p.textLayer = container;
    p.el.appendChild(container);
    try { await task.render(); } catch (_) { return; }
    if (viewer !== v || myGen !== p.gen || p.textLayer !== container) return;
    p.textLayerTask = null;
    p.textDivs = task.textDivs;
    paintPageHits(v, p);
  }

  function viewerKey(v, key) {
    if (!viewer || viewer !== v) return;
    if (key === "PageDown" || key === "PageUp" || key === "Home" || key === "End") markInput(v);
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
    setViewerZoom(v, Math.abs(v.zoom - 1) > 0.01 ? 1 : 2.5, x, y);
  }

  // ---------------------------------------------------------------- finding text
  function normaliseFind(s) {
    return String(s).toLowerCase().replace(/\s+/g, " ").trim();
  }

  async function pageFindText(page) {
    const tc = await page.getTextContent();
    const items = [];
    for (const it of tc.items || []) {
      if (it && typeof it.str === "string") items.push(it);
    }
    let norm = "";
    const map = [];
    for (let ii = 0; ii < items.length; ii++) {
      const it = items[ii], s = it.str;
      if (it.hasEOL && norm.length && !norm.endsWith(" ")) {
        norm += " ";
        map.push({ item: ii, off: s.length });
      }
      for (let oi = 0; oi < s.length; oi++) {
        const ch = s[oi];
        if (/\s/.test(ch) || ch === "\u00a0" || ch === "\u200b") {
          if (!norm.length || norm.endsWith(" ")) continue;
          norm += " ";
          map.push({ item: ii, off: oi });
        } else {
          const low = ch.toLowerCase();
          for (let k = 0; k < low.length; k++) { norm += low[k]; map.push({ item: ii, off: oi }); }
        }
      }
    }
    return { items, norm, map };
  }

  function firstTextNode(el) {
    if (!el) return null;
    for (const n of el.childNodes) {
      if (n.nodeType === 3 && n.nodeValue && n.nodeValue.length) return n;
      if (n.nodeType === 1) { const f = firstTextNode(n); if (f) return f; }
    }
    return null;
  }

  function paintPageHits(v, p) {
    if (p.hitLayer) { p.hitLayer.remove(); p.hitLayer = null; }
    const f = v && v.find;
    if (!f || !f.q || !f.matches.length || !p.textLayer || !p.textDivs) return;
    const by = f.byPage && f.byPage.get(p.num);
    if (!by || !by.length) return;
    const pr = p.el.getBoundingClientRect();
    let rects = 0;
    for (const idx of by) {
      const m = f.matches[idx];
      const se = p.textDivs[m.startItem], ee = p.textDivs[m.endItem];
      const sn = firstTextNode(se), en = firstTextNode(ee);
      if (!sn || !en) continue;
      const range = document.createRange();
      try {
        range.setStart(sn, clamp(m.startOff, 0, sn.length));
        range.setEnd(en, clamp(m.endOff + 1, 0, en.length));
      } catch (_) { continue; }
      for (const r of range.getClientRects()) {
        if (!(r.width > 0.5 && r.height > 0.5)) continue;
        if (rects++ >= 400) break;
        if (!p.hitLayer) {
          p.hitLayer = document.createElement("div");
          p.hitLayer.className = "find-hits";
          p.el.appendChild(p.hitLayer);
        }
        const d = document.createElement("div");
        d.className = "find-hit" + (idx === f.index ? " cur" : "");
        d.style.left = (r.left - pr.left) + "px";
        d.style.top = (r.top - pr.top) + "px";
        d.style.width = r.width + "px";
        d.style.height = r.height + "px";
        p.hitLayer.appendChild(d);
      }
    }
  }

  function paintFindHits(v) {
    if (viewer !== v) return;
    for (const p of v.pages) {
      if (p.textLayer || p.hitLayer) paintPageHits(v, p);
    }
  }

  function selectFindMatch(v, idx, scrollTo) {
    const f = v.find;
    if (!f || !f.matches.length) return null;
    f.index = clamp(idx, 0, f.matches.length - 1);
    const m = f.matches[f.index];
    if (scrollTo) {
      const h = v.heights[m.page - 1] || 0;
      const target = v.tops[m.page - 1] + clamp(m.offset - 0.12, 0, 1) * h;
      v.scroll.scrollTop = Math.max(0, target - lead(v));
      updateViewVisible(v, true);
      sendView(v, true);
    }
    paintFindHits(v);
    return m;
  }

  function sendFound(m, f, extra) {
    const idx = f.matches.length ? f.index + 1 : 0;
    const mm = f.matches.length ? f.matches[f.index] : null;
    const msg = {
      gl: GL, t: "found", id: m.id,
      index: idx, total: f.matches.length,
      page: mm ? mm.page : 0, offset: mm ? round4(mm.offset) : 0,
    };
    if (extra) Object.assign(msg, extra);
    send(msg);
  }

  async function startFind(m) {
    const v = viewer;
    if (!v) { send({ gl: GL, t: "found", id: m.id, index: 0, total: 0, page: 0, offset: 0, cancelled: true }); return; }
    const f = v.find;
    const token = ++f.token;
    const q = normaliseFind(m.q);
    if (!q) {
      f.q = ""; f.matches = []; f.byPage = null; f.index = -1; f.id = m.id;
      paintFindHits(v);
      sendFound(m, f);
      return;
    }
    if (q === f.q && f.matches.length && m.dir !== 0) {
      const n = f.matches.length;
      const idx = m.dir > 0 ? (f.index + 1 + n) % n : (f.index - 1 + n) % n;
      const mm = selectFindMatch(v, idx, true);
      sendFound(m, f);
      return;
    }
    if (q === f.q && f.matches.length && m.dir === 0) {
      // A repeated query with dir 0 starts again from the page on screen.
    }
    f.q = q; f.matches = []; f.byPage = null; f.index = -1; f.id = m.id;
    paintFindHits(v);
    const cur = viewPos(v);
    const matches = [];
    const base = doc;
    if (!base) { sendFound(m, f); return; }
    for (let pn = 1; pn <= v.n; pn++) {
      if (token !== f.token || viewer !== v) return;
      let page, txt;
      try {
        page = await base.getPage(pn);
        if (token !== f.token || viewer !== v) return;
        txt = await pageFindText(page);
      } catch (_) { continue; }
      if (token !== f.token || viewer !== v) return;
      const vp1 = page.getViewport({ scale: 1 });
      let from = 0;
      while (true) {
        const at = txt.norm.indexOf(q, from);
        if (at < 0) break;
        const a = txt.map[at], b = txt.map[at + q.length - 1];
        if (a && b) {
          let offset = 0;
          const tr = txt.items[a.item] && txt.items[a.item].transform;
          if (Array.isArray(tr) && tr.length >= 6) {
            const pt = vp1.convertToViewportPoint(tr[4], tr[5]);
            offset = clamp(pt[1] / (vp1.height || 1), 0, 1);
          }
          matches.push({
            page: pn, startItem: a.item, startOff: a.off,
            endItem: b.item, endOff: b.off, offset,
          });
        }
        from = at + Math.max(1, q.length);
      }
      send({ gl: GL, t: "finding", id: m.id, page: pn, pages: v.n });
      await new Promise((r) => setTimeout(r, 0));
    }
    if (token !== f.token || viewer !== v) return;
    f.matches = matches;
    f.byPage = new Map();
    for (let i = 0; i < matches.length; i++) {
      const pg = matches[i].page;
      if (!f.byPage.has(pg)) f.byPage.set(pg, []);
      f.byPage.get(pg).push(i);
    }
    if (!matches.length) { f.index = -1; paintFindHits(v); sendFound(m, f); return; }
    let idx;
    if (m.dir < 0) {
      idx = matches.length - 1;
      for (let i = matches.length - 1; i >= 0; i--) {
        const mm = matches[i];
        if (mm.page < cur.page || (mm.page === cur.page && mm.offset <= cur.offset + 0.01)) { idx = i; break; }
      }
    } else {
      idx = 0;
      for (let i = 0; i < matches.length; i++) {
        const mm = matches[i];
        if (mm.page > cur.page || (mm.page === cur.page && mm.offset >= cur.offset - 0.01)) { idx = i; break; }
      }
    }
    selectFindMatch(v, idx, true);
    sendFound(m, f);
  }

  function bindViewerInput(v) {
    const scroll = v.scroll;
    v.onSelection = () => {
      if (viewer !== v || !v.g) return;
      const sel = window.getSelection ? window.getSelection() : null;
      if (!sel || sel.isCollapsed) return;
      for (const id of [...v.pts.keys()]) { try { scroll.releasePointerCapture(id); } catch (_) { /* gone */ } }
      v.pts.clear();
      v.g = null;
    };
    document.addEventListener("selectionchange", v.onSelection);
    v.onKey = (e) => {
      if (viewer !== v) return;
      const k = e.key;
      if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && k.toLowerCase() === "f") {
        e.preventDefault();
        send({ gl: GL, t: "findKey" });
        return;
      }
      if (e.target && e.target.closest && e.target.closest("input, textarea")) return;
      markInput(v); // (the arrow keys and Space scroll natively)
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

    v.onTouch = (e) => {
      if (viewer !== v) return;
      v.touching = e.touches ? e.touches.length : 0;
      markInput(v); // (on the last finger's lift too: a fling scrolls on)
    };
    window.addEventListener("touchstart", v.onTouch, { capture: true, passive: true });
    window.addEventListener("touchend", v.onTouch, { capture: true, passive: true });
    window.addEventListener("touchcancel", v.onTouch, { capture: true, passive: true });
    v.onPointer = (e) => {
      if (viewer !== v || e.pointerType !== "mouse") return;
      v.ptr = { x: Math.round(e.clientX), y: Math.round(e.clientY) };
      if (e.type === "pointerdown") markInput(v); // (a drag of a zoomed page scrolls it)
      if (v.ptrRaf) return;
      v.ptrRaf = requestAnimationFrame(() => {
        v.ptrRaf = 0;
        if (viewer !== v || !v.ptr) return;
        send({ gl: GL, t: "pointer", x: v.ptr.x, y: v.ptr.y });
      });
    };
    window.addEventListener("pointermove", v.onPointer, true);
    window.addEventListener("pointerdown", v.onPointer, true);

    scroll.addEventListener("wheel", (e) => {
      if (!e.ctrlKey && !e.metaKey) { markInput(v); return; }
      e.preventDefault();
      const rect = scroll.getBoundingClientRect();
      setViewerZoom(v, v.zoom * Math.exp(-e.deltaY * 0.0015), e.clientX - rect.left, e.clientY - rect.top);
    }, { passive: false });

    scroll.addEventListener("dblclick", (e) => {
      if (e.target.closest && e.target.closest(".link, .textLayer")) return;
      e.preventDefault();
      viewerToggleZoom(v, e.clientX, e.clientY);
    });

    scroll.addEventListener("pointerdown", (e) => {
      if (e.pointerType === "mouse" && e.button !== 0) return;
      const onLink = !!(e.target.closest && e.target.closest(".link"));
      const onText = !!(e.target.closest && e.target.closest(".textLayer"));
      const sel = window.getSelection ? window.getSelection() : null;
      // Mouse dragging over the text layer selects text (native); touch uses a long press, and once a
      // selection exists it owns the pointer. The scroll gesture stays out of both.
      clearTimeout(v.tapTimer); v.tapTimer = 0; // (a second touch: a double tap, a drag or a pinch, not a tap)
      if (onText && (e.pointerType === "mouse" || (sel && !sel.isCollapsed))) return;
      if (!onText) { try { scroll.setPointerCapture(e.pointerId); } catch (_) { /* synthetic */ } }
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
        // Zoomed in: a mouse drag pans both axes here. Touch panning is native (touch-action: pan-x
        // pan-y on #scroll.zoomed) so both axes keep their momentum and a diagonal drag pans both.
        if (v.g.pointerType === "mouse") {
          scroll.scrollLeft = v.g.sl - dx;
          scroll.scrollTop = v.g.st - dy;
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
        if (v.lastTap && now - v.lastTap.t < TAP_MS && Math.hypot(e.clientX - v.lastTap.x, e.clientY - v.lastTap.y) < 32) {
          v.lastTap = 0;
          viewerToggleZoom(v, e.clientX, e.clientY);
        } else {
          v.lastTap = { t: now, x: e.clientX, y: e.clientY };
          // One tap shows or hides the parent's controls, once it is clear no second tap follows.
          clearTimeout(v.tapTimer);
          v.tapTimer = setTimeout(() => {
            v.tapTimer = 0;
            const sel = window.getSelection ? window.getSelection() : null;
            if (viewer === v && (!sel || sel.isCollapsed)) send({ gl: GL, t: "tap" });
          }, TAP_MS);
        }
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
    if (!(typeof zoom === "number" && Number.isFinite(zoom) && zoom >= VIEW_ZOOM_MIN && zoom <= VIEW_ZOOM_MAX)) throw new FrameError("shape");
    viewer.zoom = zoom;
    layoutViewer(viewer);
    const idx = m.page - 1;
    viewer.scroll.scrollTop = viewer.tops[idx] + offset * viewer.heights[idx] - lead(viewer);
    viewer.scroll.scrollLeft = 0;
    updateViewVisible(viewer, true);
    sendView(viewer, true);
  }

  function handleViewerZoom(m) {
    if (!viewer) throw new FrameError("open");
    if (!(typeof m.scale === "number" && Number.isFinite(m.scale) && m.scale >= VIEW_ZOOM_MIN && m.scale <= VIEW_ZOOM_MAX)) throw new FrameError("shape");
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
        if (m.touch !== undefined && typeof m.touch !== "boolean") return;
        if (m.pads !== undefined && !isPads(m.pads)) return;
        if (m.pads) setPads(m.pads.top, m.pads.bottom);
        enqueue(undefined, "open", () => handleOpen(m));
        break;
      }
      case "pads": {
        if (isPads(m)) setPads(m.top, m.bottom);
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
      case "find": {
        if (!isInt(m.id, 0, 0xffffffff) || typeof m.q !== "string" || m.q.length > MAX_QUERY) return;
        if (m.dir !== -1 && m.dir !== 0 && m.dir !== 1) return;
        startFind(m);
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
