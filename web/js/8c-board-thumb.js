// ------------------------------------------------------------------ mood board thumbnails
// A board has no synced preview. The device that shows its card draws the whole bounding box with Canvas2D from the
// previews of the items on it, and keeps the picture in its own store, sealed (`DS.boardThumbGet` / `boardThumbPut`),
// with the `rev` it was drawn from. A card (and the info sheet) is a host `[data-bthumb="<board id>"]`: its picture is
// checked when it is filled and after every change of the library, and drawn again only when what it shows differs.
// What it shows is `rev` plus what each picture element resolves to here: a locked item whose lock is closed has no
// ref, so it is a grey cell, and the picture drawn while it was open neither shows nor opens (its key needs that item's).

const BT_SIDE = 640;              // the long side of the picture
const BT_PAD = 8;                 // room around the bounding box (the card's corners are round)
const BT_SMALL = 24;              // an element smaller than this in the picture takes no preview: a cell of its first colour
const BT_BG = "#14161a";          // the board screen's ground (also the card's, where its shape differs)
const BT_CELL = "#2b2e34";        // nothing to show: deleted, behind a closed lock, no preview and no colour
const BT_VERSION = 2;             // of the drawing: a change here draws every board again
const BT_KEEP = 120;              // pictures held in memory

const BT = {
  cache: new Map(),               // board id -> {url, stamp, refs, wait: Set of record ids, seen: BT.gen when checked, again}
  queue: [], running: false,
  gen: 1,                         // changes of the library
  epoch: 0,                       // locks opened or closed, library closed: a drawing begun before is thrown away
  locks: "",                      // the locked folders open now
  timer: 0, tag: 0,
  came: new Map(),                // record id -> `seq` of its last preview event while boards are being brought up to date
  seq: 0,                         // preview events
  drawn: 0,                       // drawings made (tests)
};

/** What a board's host holds: the picture, or until there is one the board mark and the name. */
function boardThumbInner(it) {
  const c = BT.cache.get(it.id);
  return c ? `<img alt="" draggable="false" src="${c.url}">` : `<div class="ph brd"><div>${ico("board")}<small>${esc(it.name)}</small></div></div>`;
}
const boardThumbHosts = (id) => [...document.querySelectorAll(`[data-bthumb="${CSS.escape(id)}"]`)];
function boardThumbPaint(id) {
  // (a list being read again may not hold the entry for a moment: what was shown goes all the same)
  const c = BT.cache.get(id), it = entryOf(id) || { id, name: "" };
  for (const h of boardThumbHosts(id)) {
    const img = h.firstElementChild;
    if (!c || !img || img.getAttribute("src") !== c.url) h.innerHTML = boardThumbInner(it);
  }
}
function boardThumbDrop(id) {
  const c = BT.cache.get(id);
  if (!c) return;
  BT.cache.delete(id);
  boardThumbPaint(id);
  URL.revokeObjectURL(c.url);
}
function boardThumbForget() {
  BT.epoch++;
  for (const id of [...BT.cache.keys()]) boardThumbDrop(id);
}

/** A host of board `id` was just made: see that its picture is current. */
function boardThumbWant(id) {
  const c = BT.cache.get(id);
  if (c && c.seen === BT.gen && !c.again) return;
  if (!BT.queue.includes(id)) BT.queue.push(id);
  boardThumbPump();
}
/** One board at a time; a board whose card has scrolled away meanwhile waits until it is shown again. Nothing while a
 *  board screen covers the cards (an edit there would draw behind it at every commit). */
async function boardThumbPump() {
  if (BT.running) return;
  BT.running = true;
  try {
    while (BT.queue.length) {
      await new Promise((r) => setTimeout(r, 0)); // (the grid finishes placing its cards first)
      while (BOARD) await new Promise((r) => setTimeout(r, 300));
      const id = BT.queue.shift();
      if (!id || !boardThumbHosts(id).some((h) => { const card = h.closest(".card"); return !card || card._css !== "display:none"; })) continue;
      try { await boardThumbUpdate(id); } catch (e) { console.warn("board thumbnail", e); } // gone, or its folder was locked again
    }
  } finally { BT.running = false; BT.came.clear(); }
}

/** Bring board `id`'s picture up to date: kept in memory, else read from this device's store, else drawn (and stored). */
async function boardThumbUpdate(id) {
  // `since` before the first await: a preview that comes at any point from here on is in `BT.came` after it (
  // the flag `again` it set on the picture shown so far goes with that picture).
  const gen = BT.gen, epoch = BT.epoch, since = BT.seq, it = entryOf(id) || (await DS.item(id));
  if (!it || !it.board || !it.board.n) return boardThumbDrop(id); // an empty board keeps the placeholder
  const c = await DS.boardGet(id);
  const refs = [...new Set(Object.values(c.refs))].sort();
  const items = new Map();
  for (let i = 0; i < refs.length; i += 32) {
    await Promise.all(refs.slice(i, i + 32).map(async (x) => { const e = DS.get(x) || (await DS.item(x)); if (e) items.set(x, e); }));
  }
  const stamp = await boardThumbStamp(c, items);
  if (epoch !== BT.epoch) return boardThumbWant(id);
  let cur = BT.cache.get(id);
  if (cur && cur.stamp === stamp && !cur.again) { cur.seen = gen; return; }
  // Drawn from an entry the board no longer shows here (moved behind a closed lock, deleted for good): it goes at once.
  if (cur && cur.refs.some((x) => !refs.includes(x))) { boardThumbDrop(id); cur = null; }
  if (!cur) {
    const kept = boardThumbUnpack(await DS.boardThumbGet(id, refs).catch(() => null));
    if (epoch !== BT.epoch) return boardThumbWant(id);
    if (kept && kept.head.stamp === stamp) {
      boardThumbShow(id, kept.picture, { stamp, refs, wait: new Set(kept.head.wait), seen: gen });
      if (!kept.head.wait.length) return;
      // (drawn while previews were missing: tried once more, they may be here now)
    }
  }
  const { picture, wait } = await boardThumbDraw(c, items);
  BT.drawn++;
  if (epoch !== BT.epoch) return boardThumbWant(id);
  boardThumbShow(id, picture, { stamp, refs, wait: new Set(wait), seen: gen });
  if (wait.some((r) => (BT.came.get(r) || 0) > since)) { BT.cache.get(id).again = true; boardThumbSoon(); }
  const head = { rev: c.board.rev, stamp, wait };
  await DS.boardThumbPut(id, refs, boardThumbPack(head, picture)).catch((e) => console.warn("board thumbnail not stored", e));
}
function boardThumbShow(id, picture, entry) {
  const old = BT.cache.get(id);
  BT.cache.delete(id);
  BT.cache.set(id, { ...entry, again: false, url: URL.createObjectURL(new Blob([picture], { type: "image/jpeg" })) });
  boardThumbPaint(id);
  if (old) URL.revokeObjectURL(old.url);
  for (const k of BT.cache.keys()) { if (BT.cache.size <= BT_KEEP) break; if (!boardThumbHosts(k).length) boardThumbDrop(k); }
}

/** What the picture would show: the board's `rev`, what each picture element resolves to here and whether it has a preview. */
async function boardThumbStamp(c, items) {
  const shown = Object.keys(c.refs).sort().map((e) => { const it = items.get(c.refs[e]); return [e, c.refs[e], it ? (it.has_thumb ? 1 : 0) : -1]; });
  const text = JSON.stringify([BT_VERSION, c.board.rev, shown, [...(c.hidden || [])].sort()]);
  return HCrypto.b64e(new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text))));
}
/** The stored form: the header's length (4 bytes), the header {rev, stamp, wait} as JSON, the JPEG. */
function boardThumbPack(head, picture) {
  const h = new TextEncoder().encode(JSON.stringify(head));
  const out = new Uint8Array(4 + h.length + picture.length);
  new DataView(out.buffer).setUint32(0, h.length);
  out.set(h, 4);
  out.set(picture, 4 + h.length);
  return out;
}
function boardThumbUnpack(bytes) {
  if (!bytes || bytes.length < 4) return null;
  try {
    const n = new DataView(bytes.buffer, bytes.byteOffset).getUint32(0);
    const head = JSON.parse(new TextDecoder().decode(bytes.subarray(4, 4 + n)));
    return Array.isArray(head.wait) ? { head, picture: bytes.subarray(4 + n) } : null;
  } catch (_) { return null; }
}

// ---------------------------------------------------------------- the drawing
/** The preview of `item` decoded, or null (not on this device yet: the source asks a peer and says `blob`). */
async function boardThumbPicture(item) {
  const url = await DS.thumb(item, "bt" + ++BT.tag);
  if (!url) return null;
  const img = new Image();
  if (!url.startsWith("blob:")) img.crossOrigin = "anonymous"; // (the desktop's gl.localhost: a tainted canvas could not be read)
  img.src = url;
  try { await img.decode(); } catch (_) { return null; }
  return img;
}
/** The board's bounding box on a canvas, long side `BT_SIDE`: {picture: JPEG bytes, wait: record ids whose preview was missing}. */
async function boardThumbDraw(c, items) {
  const els = Object.entries(c.elements).filter(([, e]) => boardKind(e))
    .map(([id, e]) => ({ id, e, g: boardGeometry(e), item: (c.refs[id] && items.get(c.refs[id])) || null }));
  els.sort((p, q) => { const a = p.e.z || "", z = q.e.z || ""; return a < z ? -1 : a > z ? 1 : p.id < q.id ? -1 : 1; }); // (as the board screen)
  let x0 = Infinity, y0 = Infinity, x1 = -Infinity, y1 = -Infinity;
  for (const { g } of els) { x0 = Math.min(x0, g.x0); y0 = Math.min(y0, g.y0); x1 = Math.max(x1, g.x1); y1 = Math.max(y1, g.y1); }
  if (!els.length) x0 = y0 = x1 = y1 = 0;
  const s = (BT_SIDE - 2 * BT_PAD) / Math.max(1e-6, x1 - x0, y1 - y0);
  const cv = document.createElement("canvas");
  cv.width = Math.max(64, Math.round((x1 - x0) * s) + 2 * BT_PAD);
  cv.height = Math.max(64, Math.round((y1 - y0) * s) + 2 * BT_PAD);
  const ctx = cv.getContext("2d");
  ctx.fillStyle = BT_BG;
  ctx.fillRect(0, 0, cv.width, cv.height);
  ctx.imageSmoothingQuality = "high";
  const ox = cv.width / 2 - ((x0 + x1) / 2) * s, oy = cv.height / 2 - ((y0 + y1) / 2) * s;
  const font = getComputedStyle(document.body).fontFamily;
  const wait = new Set();
  const wants = (el) => boardKind(el.e).item && el.item && el.item.has_thumb && Math.max(el.g.w, el.g.h) * s >= BT_SMALL;
  // A few previews at a time, in layer order: a board of 500 never holds 500 decoded pictures.
  for (let i = 0; i < els.length; i += 8) {
    const part = els.slice(i, i + 8);
    const pics = await Promise.all(part.map((el) => (wants(el) ? boardThumbPicture(el.item) : null)));
    part.forEach((el, k) => {
      const { e, g, item } = el, pic = pics[k];
      if (wants(el) && !pic) for (const r of [item.id, ...(item.members || [])]) wait.add(r);
      const w = Math.max(1, g.w * s), h = Math.max(1, g.h * s);
      ctx.save();
      ctx.translate(ox + (g.x + g.w / 2) * s, oy + (g.y + g.h / 2) * s);
      ctx.rotate((g.r * Math.PI) / 180);
      boardKind(e).thumb(ctx, { e, item, pic, w, h, s, font });
      ctx.restore();
    });
  }
  const blob = await new Promise((r) => cv.toBlob(r, "image/jpeg", 0.85));
  if (!blob) throw new Error("the canvas gave no picture");
  return { picture: new Uint8Array(await blob.arrayBuffer()), wait: [...wait] };
}
/** A picture element: its preview, or a cell of the item's main colour. Drawn about the box's centre. */
function boardThumbCell(ctx, { e, item, pic, w, h }) {
  if (pic) {
    const f = e.f || 0;
    if (f) ctx.scale(f & 1 ? -1 : 1, f & 2 ? -1 : 1);
    const nw = pic.naturalWidth, nh = pic.naturalHeight, crop = e.crop;
    const sx0 = crop ? (nw * crop[0]) / 10000 : 0, sy0 = crop ? (nh * crop[1]) / 10000 : 0;
    const cw = crop ? (nw * crop[2]) / 10000 : nw, ch = crop ? (nh * crop[3]) / 10000 : nh;
    const fit = Math.max(w / cw, h / ch), sw = w / fit, sh = h / fit; // (cover within the shown part, as the board screen)
    ctx.drawImage(pic, sx0 + (cw - sw) / 2, sy0 + (ch - sh) / 2, sw, sh, -w / 2, -h / 2, w, h);
  } else {
    const colour = item && item.palette && item.palette[0];
    ctx.fillStyle = colour ? hex(colour) : BT_CELL;
    ctx.fillRect(-w / 2, -h / 2, w, h);
  }
  if (e.gray) { // (`ctx.filter` is missing in some Safari versions; this blend is everywhere)
    ctx.globalCompositeOperation = "saturation";
    ctx.fillStyle = "#000";
    ctx.fillRect(-w / 2, -h / 2, w, h);
  }
}
/** A text element, simply: its lines wrapped to the box; too small to read, a bar per line. Drawn about the box's centre. */
function boardThumbText(ctx, { e, w, h, s, font }) {
  const size = ((e.size || 0) / BOARD_UNIT) * s, lines = String(e.text || "").split("\n");
  const left = -w / 2 + size / 4, room = Math.max(1, w - size / 2); // (the screen's quarter em on each side)
  if (e.bg) { ctx.fillStyle = "rgba(255,255,255,.1)"; ctx.fillRect(-w / 2, -h / 2, w, h); }
  ctx.fillStyle = BOARD_TEXT_COLORS[(e.color || 0) % BOARD_TEXT_COLORS.length];
  ctx.beginPath(); ctx.rect(-w / 2, -h / 2, w, h); ctx.clip();
  if (size < 4) {
    ctx.globalAlpha = 0.7;
    lines.forEach((l, i) => { if (l.trim()) ctx.fillRect(left, -h / 2 + (i * 1.4 + 0.35) * size, Math.min(room, l.length * size * 0.6), Math.max(1, size * 0.7)); });
    return;
  }
  ctx.font = `${size}px ${font}`;
  ctx.textBaseline = "middle";
  let y = -h / 2 + size * 0.7;
  const put = (line) => { ctx.fillText(line, left, y); y += size * 1.4; };
  for (const l of lines) {
    let line = "";
    for (const ch of l) {
      if (line && ctx.measureText(line + ch).width > room) {
        const cut = line.lastIndexOf(" ");
        put(cut > 0 ? line.slice(0, cut) : line);
        line = cut > 0 ? line.slice(cut + 1) : "";
        if (y > h / 2) return;
      }
      line += ch;
    }
    put(line);
    if (y > h / 2) return;
  }
}

// ---------------------------------------------------------------- when to look again
const boardThumbLocks = () => DS.folders().filter((f) => f.locked && f.open).map((f) => f.id).sort().join(",");
/** Check every host on the page, a moment after the last change. */
function boardThumbSoon() {
  clearTimeout(BT.timer);
  BT.timer = setTimeout(() => { for (const h of document.querySelectorAll("[data-bthumb]")) boardThumbWant(h.dataset.bthumb); }, 150);
}
DS.on((ev) => {
  if (ev.t === "closed") boardThumbForget();
  else if (ev.t === "library") {
    const locks = boardThumbLocks();
    if (locks !== BT.locks) { BT.locks = locks; boardThumbForget(); } // a lock opened or closed: nothing drawn before stays on screen
    BT.gen++;
    boardThumbSoon();
  } else if (ev.t === "blob") {
    BT.seq++;
    if (BT.running) BT.came.set(ev.id, BT.seq);
    let any = false;
    for (const c of BT.cache.values()) if (c.wait.has(ev.id)) any = c.again = true;
    if (any) boardThumbSoon();
  }
});
