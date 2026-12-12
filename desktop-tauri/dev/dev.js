// Diagnostic page of the Tauri shell: everything the shell offers, against a
// real library, through the same API the web UI's adapter will use:
//   invoke("gl", <envelope as UTF-8 bytes>) -> ArrayBuffer (the v1 answer)
//   listen("gl:event")  the dispatcher's events     listen("gl:shell") drop / window
//   http://gl.localhost/p/<id>, /o/<id>  previews and originals (Range)
//   invoke("shell", {op, args})  window buttons, drag out, cancel, dialogs
// window.HM is what the end-to-end script (tools/e2e.mjs) drives over CDP.
"use strict";

const T = window.__TAURI__;
const BASE = "http://gl.localhost";
const enc = new TextEncoder(), dec = new TextDecoder();
const $ = (id) => document.getElementById(id);
let seq = 0;

// ------------------------------------------------------------ transport
/** The fast path: raw bytes in and out. */
async function gl(env) {
  const buf = await T.core.invoke("gl", enc.encode(JSON.stringify(env)));
  return JSON.parse(dec.decode(buf));
}
/** Tauri's JSON path (measured for comparison). */
async function hmJson(env) { return T.core.invoke("gl_json", { req: env }); }
/** The protocol: POST the envelope to gl://ipc (measured for comparison). */
async function hmFetch(env) {
  const r = await fetch(BASE + "/ipc", { method: "POST", body: JSON.stringify(env), headers: { "Content-Type": "text/plain" } });
  return r.json();
}
/** One command; throws {code, error} on refusal. */
async function call(cmd, fields = {}) {
  const a = await gl({ v: 1, id: ++seq, cmd, ...fields });
  if (!a.ok) { const e = new Error(a.error); e.code = a.code; throw e; }
  return a.result;
}
function shell(op, args) { return T.core.invoke("shell", { op, args: args || null }); }

// ------------------------------------------------------------ log, status
function log(s) {
  const l = $("log");
  l.textContent = (new Date().toTimeString().slice(0, 8) + " " + s + "\n" + l.textContent).slice(0, 8000);
}
function fail(e) { log("! " + (e.code ? e.code + ": " : "") + (e.message || e)); setStatus(e.message || String(e)); }
function setStatus(s) { $("status").textContent = s; }
async function refreshStatus() {
  const st = await call("status");
  setStatus(st.state === "open" ? `열림 · ${st.name} · ${st.items}개` : st.state === "locked" ? "잠김 · 비밀번호를 입력해 주세요" : (st.error || "열린 스크랩북 없음"));
  if (st.dir) $("dir").textContent = st.dir;
  const set = await call("settings");
  $("keep").checked = set.keep_running; $("auto").checked = set.autostart;
  return st;
}

// ------------------------------------------------------------ the grid
const CELL = 160, GAP = 8, PAGE = 1000;
const S = { total: 0, rev: 0, pages: new Map(), want: new Set(), cells: new Map(), cols: 1, rows: 0, sel: null, query: {},
            firstThumbs: null, loaded: 0, tagSeq: 0, cancels: [], winReadyAt: null };
const grid = $("grid"), sizer = $("sizer");

async function fetchPage(p) {
  if (S.want.has(p)) return;
  S.want.add(p);
  try {
    const r = await call("list", { query: S.query, offset: p * PAGE, limit: PAGE });
    S.want.delete(p);
    S.total = r.total; S.rev = r.rev;
    S.pages.set(p, r.items);
    layout();
  } catch (e) { S.want.delete(p); if (e.code !== "no_library") fail(e); }
}
function itemAt(i) { const pg = S.pages.get(Math.floor(i / PAGE)); return pg && pg[i % PAGE]; }

function layout() {
  const w = grid.clientWidth - 16;
  S.cols = Math.max(1, Math.floor((w + GAP) / (CELL + GAP)));
  S.rows = Math.ceil(S.total / S.cols);
  sizer.style.height = S.rows * (CELL + GAP) + "px";
  $("count").textContent = S.total.toLocaleString() + "개";
  render();
}

function makeCell(i, it) {
  const el = document.createElement("div");
  el.className = "cell" + (it.id === S.sel ? " sel" : "");
  const r = Math.floor(i / S.cols), c = i % S.cols;
  el.style.cssText = `left:${8 + c * (CELL + GAP)}px;top:${r * (CELL + GAP)}px;width:${CELL}px;height:${CELL}px`;
  el.dataset.id = it.id;
  el.tag = "t" + ++S.tagSeq;
  el.done = !it.file;
  if (it.file) {
    const img = document.createElement("img");
    img.draggable = false;
    img.decoding = "async";
    img.onload = img.onerror = () => { el.done = true; S.loaded++; checkFirst(); };
    img.src = `${BASE}/p/${encodeURIComponent(it.id)}?c=${el.tag}`;
    el.appendChild(img);
  }
  const nm = document.createElement("div");
  nm.className = "nm"; nm.textContent = it.name + (it.ext && it.ext !== "url" ? "." + it.ext : "");
  el.appendChild(nm);
  sizer.appendChild(el);
  return el;
}

function render() {
  const top = grid.scrollTop, h = grid.clientHeight, rh = CELL + GAP;
  const r0 = Math.max(0, Math.floor(top / rh) - 2), r1 = Math.min(S.rows, Math.ceil((top + h) / rh) + 2);
  const lo = r0 * S.cols, hi = Math.min(S.total, r1 * S.cols);
  for (const [i, el] of S.cells) {
    const it = itemAt(i);
    if (i < lo || i >= hi || !it || it.id !== el.dataset.id) {
      // Scrolled away before its preview came: tell the shell to drop the request.
      if (!el.done) S.cancels.push(el.tag);
      const img = el.querySelector("img"); if (img) img.src = "";
      el.remove(); S.cells.delete(i);
    }
  }
  for (let i = lo; i < hi; i++) {
    if (S.cells.has(i)) continue;
    const it = itemAt(i);
    if (!it) { fetchPage(Math.floor(i / PAGE)); continue; }
    S.cells.set(i, makeCell(i, it));
  }
  if (S.cancels.length) { const tags = S.cancels.splice(0); shell("cancel", { tags }).catch(() => {}); }
  checkFirst();
}
grid.addEventListener("scroll", () => requestAnimationFrame(render), { passive: true });
window.addEventListener("resize", () => layout());

/** Start → first previews on screen (all visible cells loaded), once per window. */
function checkFirst() {
  if (S.firstThumbs || !S.cells.size) return;
  for (const el of S.cells.values()) if (!el.done) return;
  requestAnimationFrame(() => requestAnimationFrame(() => {
    if (S.firstThumbs) return;
    S.firstThumbs = performance.now();
    shell("mark", { name: "first_thumbs", data: { cells: S.cells.size, page_ms: S.firstThumbs } }).catch(() => {});
    log(`첫 미리보기 ${S.cells.size}개`);
  }));
}

function reloadList() { S.pages.clear(); S.want.clear(); fetchPage(0); }

// ------------------------------------------------------------ selection, info panel
async function select(id) {
  S.sel = id;
  for (const el of S.cells.values()) el.classList.toggle("sel", el.dataset.id === id);
  const it = await call("item", { id });
  $("pv").src = it.file ? `${BASE}/p/${encodeURIComponent(id)}` : "";
  $("i-name").textContent = it.name + (it.ext ? "." + it.ext : "");
  $("i-meta").textContent = `${it.width}×${it.height} · ${(it.size / 1048576).toFixed(2)} MB · ${it.mime || it.ext} · 원본 ${it.original_here ? "있음" : "없음"}`;
  showTags(it);
  $("note").value = it.annotation || "";
  return it;
}
function showTags(it) {
  const box = $("tags"); box.textContent = "";
  for (const t of it.tags || []) {
    const c = document.createElement("span"); c.className = "chip"; c.textContent = t;
    const x = document.createElement("button"); x.textContent = "×";
    x.onclick = () => call("edit", { ids: [it.id], edit: { remove_tags: [t] } }).catch(fail);
    c.appendChild(x); box.appendChild(c);
  }
  $("saved").textContent = JSON.stringify({ tags: it.tags, annotation: it.annotation || "" });
}

$("tag").addEventListener("keydown", (e) => {
  // Enter while the IME composes belongs to the IME (web/tests/ime_tag.mjs).
  if (e.key !== "Enter" || e.isComposing || e.keyCode === 229) return;
  const v = $("tag").value.trim();
  if (!v || !S.sel) return;
  $("tag").value = "";
  call("edit", { ids: [S.sel], edit: { add_tags: [v] } }).catch(fail);
});
$("savenote").onclick = () => S.sel && call("edit", { ids: [S.sel], edit: { annotation: $("note").value } }).catch(fail);

function openViewer(it) {
  const b = $("vbody"); b.textContent = "";
  const url = `${BASE}/o/${encodeURIComponent(it.id)}`;
  const m = (it.mime || "").startsWith("video/") ? document.createElement("video") : document.createElement("img");
  if (m.tagName === "VIDEO") { m.controls = true; m.autoplay = true; }
  m.src = url; b.appendChild(m); $("viewer").classList.add("on");
  return m;
}
function closeViewer() { const b = $("vbody"); for (const m of b.children) { m.src = ""; } b.textContent = ""; $("viewer").classList.remove("on"); }
$("vclose").onclick = closeViewer;
$("view").onclick = async () => { if (S.sel) openViewer(await call("item", { id: S.sel })); };
$("ext").onclick = () => S.sel && call("open_external", { id: S.sel }).catch(fail);
$("copy").onclick = () => S.sel && call("copy", { ids: [S.sel] }).then((r) => log(r.message)).catch(fail);

// Pointer: select; drag out of the window once the pointer moves with the button down.
let press = null;
sizer.addEventListener("pointerdown", (e) => {
  const el = e.target.closest(".cell"); if (!el || e.button !== 0) return;
  select(el.dataset.id).catch(fail);
  press = { x: e.clientX, y: e.clientY, id: el.dataset.id, started: false };
  shell("prepare_drag", { ids: [el.dataset.id] }).catch(() => {});
});
sizer.addEventListener("pointermove", (e) => {
  if (!press || press.started || !(e.buttons & 1)) return;
  if (Math.abs(e.clientX - press.x) + Math.abs(e.clientY - press.y) < 8) return;
  press.started = true;
  shell("drag_out", { ids: [press.id] }).then((r) => log("끌어내기: " + r)).catch(fail);
});
window.addEventListener("pointerup", () => { press = null; });
sizer.addEventListener("dblclick", async (e) => { const el = e.target.closest(".cell"); if (el) openViewer(await call("item", { id: el.dataset.id })); });
document.addEventListener("dragstart", (e) => e.preventDefault());

// ------------------------------------------------------------ library controls
let dir = "";
$("pick").onclick = async () => { const p = await shell("pick_folder", { title: "스크랩북 폴더" }); if (p.length) { dir = p[0]; $("dir").textContent = dir; } };
$("open").onclick = () => call("open", { dir, password: $("pw").value }).then(() => { $("pw").value = ""; }).catch(fail);
$("create").onclick = () => call("create", { dir, name: $("libname").value || "Gleanash", password: $("pw").value }).then(() => { $("pw").value = ""; }).catch(fail);
$("close").onclick = () => call("close").catch(fail);
$("quit").onclick = () => call("quit").catch(fail);
$("addfiles").onclick = async () => { const p = await shell("pick_files", { title: "추가할 파일" }); if (p.length) call("upload", { paths: p }).then((r) => log(r.message)).catch(fail); };
$("paste").onclick = () => call("paste").then((r) => log(r.message)).catch(fail);
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") closeViewer();
  const typing = /^(INPUT|TEXTAREA)$/.test(document.activeElement && document.activeElement.tagName);
  if (e.ctrlKey && e.key.toLowerCase() === "v" && !typing) { e.preventDefault(); call("paste").then((r) => log(r.message)).catch(fail); }
});
$("keep").onchange = () => call("set_settings", { keep_running: $("keep").checked }).catch(fail);
$("auto").onchange = () => call("set_settings", { autostart: $("auto").checked }).catch(fail);
$("search").addEventListener("input", () => { S.query = { search: $("search").value }; reloadList(); });
$("bench").onclick = async () => { log("측정 중…"); const r = await benchList(3); for (const x of r) log(`${x.method} ${x.what}: ${x.ms.map((v) => v.toFixed(1)).join(" / ")} ms`); };

// ------------------------------------------------------------ window buttons
$("w-min").onclick = () => shell("minimize");
$("w-max").onclick = () => shell("toggle_maximize").then(winState);
$("w-close").onclick = () => shell("close");
$("w-top").onclick = async () => winState(await shell("on_top", { on: !$("w-top").classList.contains("on") }));
$("dragzone").addEventListener("mousedown", (e) => {
  if (e.button !== 0) return;
  if (e.detail === 2) shell("toggle_maximize").then(winState); else shell("drag");
});
function winState(s) {
  if (!s) return;
  $("w-top").classList.toggle("on", !!s.on_top);
  $("w-max").innerHTML = s.maximized
    ? '<svg width="12" height="12" viewBox="0 0 12 12"><rect x="1.5" y="3.5" width="7" height="7" rx="1"/><path d="M3.5 3.5v-2h7v7h-2"/></svg>'
    : '<svg width="12" height="12" viewBox="0 0 12 12"><rect x="1.5" y="1.5" width="9" height="9" rx="1"/></svg>';
}

// ------------------------------------------------------------ events
const EV = { library: 0, sync: 0, progress: 0 };
T.event.listen("gl:event", (e) => {
  const ev = e.payload;
  EV[ev.ev] = (EV[ev.ev] || 0) + 1;
  HM.events.push({ ev: ev.ev, at: performance.now(), n: ev.items ? ev.items.length : undefined, rev: ev.rev, ids: ev.items ? ev.items.slice(0, 20).map((i) => i.id) : undefined });
  if (HM.events.length > 500) HM.events.splice(0, 100);
  if (ev.ev === "library") {
    log(`library rev ${ev.rev}${ev.full ? " (전체)" : ` · 바뀜 ${ev.items.length} · 지움 ${ev.removed.length}`}`);
    if (S.sel && ev.items && ev.items.some((i) => i.id === S.sel)) showTags(ev.items.find((i) => i.id === S.sel));
    reloadList();
  } else if (ev.ev === "progress") { if (ev.text) setStatus(ev.text); else refreshStatus().catch(() => {}); }
  else if (ev.ev === "opened" || ev.ev === "closed") { log(ev.ev); refreshStatus().catch(() => {}); if (ev.ev === "closed") { S.pages.clear(); S.total = 0; layout(); } else reloadList(); }
  else if (ev.ev === "sync") { /* frequent: counted only */ }
  else log(ev.ev + " " + JSON.stringify(ev).slice(0, 120));
});
T.event.listen("gl:shell", (e) => {
  const s = e.payload;
  if (s.kind === "drop") {
    $("drop").style.display = "none";
    HM.drops.push(s);
    if (s.web) {
      // A browser's picture: the bytes stay in the shell, the token asks for them to be added.
      log("놓음(웹): " + s.web.count + "개 " + (s.web.src || s.web.url || ""));
      shell("web_drop", { token: s.web.token }).then((a) => { HM.webAnswers.push(a); log(a.ok ? a.result.message : a.error); }).catch(fail);
      return;
    }
    log("놓음: " + s.paths.length + "개");
    call("upload", { paths: s.files }).then((r) => log(r.message)).catch(fail);
  } else if (s.kind === "drag") {
    $("drop").style.display = s.on ? "block" : "none";
  } else if (s.kind === "window") winState(s);
});

// ------------------------------------------------------------ measurements (also for tools/e2e.mjs)
const median = (a) => { const s = [...a].sort((x, y) => x - y); return s[Math.floor(s.length / 2)]; };
/** List transfer by each transport: one page of 1,000 and every item (pages of 1,000, in order). */
async function benchList(reps = 3) {
  const methods = { raw: gl, json: hmJson, fetch: hmFetch };
  const out = [];
  const first = await call("list", { offset: 0, limit: 1 });
  const total = first.total;
  for (const [name, f] of Object.entries(methods)) {
    const page = [], all = [], par = [];
    let bytes = 0;
    for (let r = 0; r < reps; r++) {
      let t = performance.now();
      const a = await f({ v: 1, id: ++seq, cmd: "list", offset: 0, limit: 1000 });
      page.push(performance.now() - t);
      bytes = JSON.stringify(a).length;
      t = performance.now();
      let n = 0;
      for (let off = 0; off < total; off += 1000) { const x = await f({ v: 1, id: ++seq, cmd: "list", offset: off, limit: 1000 }); n += x.result.items.length; }
      all.push(performance.now() - t);
      if (n !== total) throw new Error(`${name}: got ${n} of ${total}`);
      t = performance.now();
      const ps = [];
      for (let off = 0; off < total; off += 1000) ps.push(f({ v: 1, id: ++seq, cmd: "list", offset: off, limit: 1000 }));
      await Promise.all(ps);
      par.push(performance.now() - t);
    }
    out.push({ method: name, what: "page 1000", ms: page, median: median(page), bytes });
    out.push({ method: name, what: `all ${total} (in order)`, ms: all, median: median(all) });
    out.push({ method: name, what: `all ${total} (all pages at once)`, ms: par, median: median(par) });
  }
  return out;
}

/** Scroll the grid to the end at `speed` px/s; frame times and previews loaded. */
function scrollBench(speed = 40000, maxSeconds = 120) {
  return new Promise((res) => {
    const frames = []; let last = performance.now(); const t0 = last; const loaded0 = S.loaded;
    const step = (now) => {
      frames.push(now - last);
      grid.scrollTop += speed * (now - last) / 1000; last = now;
      const end = grid.scrollTop + grid.clientHeight >= grid.scrollHeight - 2;
      if (end || now - t0 > maxSeconds * 1000) {
        const s = [...frames].sort((a, b) => a - b), q = (p) => s[Math.min(s.length - 1, Math.floor(p * s.length))];
        res({ seconds: (now - t0) / 1000, frames: frames.length, p50: q(.5), p95: q(.95), p99: q(.99), max: s[s.length - 1], thumbs: S.loaded - loaded0, end });
      } else requestAnimationFrame(step);
    };
    requestAnimationFrame(step);
  });
}

window.HM = {
  call, gl, hmJson, hmFetch, shell, select, openViewer, closeViewer, benchList, scrollBench, reloadList, S, events: [], drops: [], webAnswers: [], EV,
  waitFirstThumbs: async (ms = 60000) => { const t = performance.now(); while (!S.firstThumbs && performance.now() - t < ms) await new Promise((r) => setTimeout(r, 25)); return S.firstThumbs; },
};

// ------------------------------------------------------------ boot
(async () => {
  winState(await shell("window").catch(() => null));
  requestAnimationFrame(() => requestAnimationFrame(() => shell("ready").catch(() => {})));
  try {
    const st = await refreshStatus();
    if (st.state === "open") reloadList();
  } catch (e) { fail(e); }
})();
