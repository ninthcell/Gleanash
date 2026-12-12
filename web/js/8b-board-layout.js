// ------------------------------------------------------------------ the mood board screen: align, arrange, group
// The first half is pure (no DOM, no BOARD; web/tests/board_layout.mjs loads this file in Node): boxes in, moves out.
// A box is {x0, y0, x1, y1} in world px, the upright box around an element however it is turned and whatever its kind,
// so everything here is a move. The second half puts it on the board: one `boardChange` (one undo step, one commit).

const BOARD_GAP = 10;        // world px between two that are aligned or arranged (PureRef's padding)
const BOARD_EPS = 0.05;      // less than half a board unit: not an overlap, not a move

/** The upright box around the boxes (null: none). */
function boardUnion(boxes) {
  if (!boxes.length) return null;
  const u = { x0: Infinity, y0: Infinity, x1: -Infinity, y1: -Infinity };
  for (const b of boxes) { u.x0 = Math.min(u.x0, b.x0); u.y0 = Math.min(u.y0, b.y0); u.x1 = Math.max(u.x1, b.x1); u.y1 = Math.max(u.y1, b.y1); }
  return u;
}

// ---------------------------------------------------------------- groups
// A group is an element `t: "grp"`; its members name it in `g`, and a group may be in a group.
/**
 * The groups the element `e` is in, outermost first. `get`: element by id. A group that is not there ends the chain
 *; a loop (two devices put two groups into each other) counts as one group, its least id.
 */
function boardGroupsOf(get, e) {
  const path = [];
  for (let g = e.g; g;) {
    const at = path.indexOf(g);
    if (at >= 0) return [path.slice(at).sort()[0], ...path.slice(0, at).reverse()];
    const group = get(g);
    if (!group || group.t !== "grp") break;
    path.push(g);
    g = group.g;
  }
  return path.reverse();
}
/** `ids` and everything in an outermost group with one of them: what is selected together. `els`: [{id, e}]. */
function boardWholeGroups(els, get, ids) {
  const out = new Set(ids), top = (el) => boardGroupsOf(get, el.e)[0];
  const tops = new Set(els.filter((el) => out.has(el.id)).map(top).filter(Boolean));
  if (tops.size) for (const el of els) if (tops.has(top(el))) out.add(el.id);
  return [...out];
}
/**
 * `els` ([{id, e}]) as the things that are moved as one: an outermost group with all of its elements, or an element in
 * no group. `inside`: when that is one group only, its own parts (to align or arrange within it).
 */
function boardUnits(els, get, inside) {
  const paths = els.map((el) => boardGroupsOf(get, el.e));
  for (let depth = 0; ; depth++) {
    const units = new Map();
    els.forEach((el, i) => {
      const key = paths[i][depth] || el.id;
      if (!units.has(key)) units.set(key, []);
      units.get(key).push(el);
    });
    if (inside && els.length > 1 && units.size === 1 && paths.every((p) => p[depth])) continue;
    return [...units.values()];
  }
}

// ---------------------------------------------------------------- align (each answers [dx, dy] per box)
/**
 * Push the boxes `dir` ("left", "right", "top", "bottom"): each goes as far that way as the farthest one reaches, or
 * up to the gap before a box already there that is in its way.
 */
function boardPush(boxes, dir) {
  const vert = dir === "top" || dir === "bottom", back = dir === "right" || dir === "bottom";
  // `a`: along the push (smaller = farther), `c`: across it.
  const v = boxes.map((b) => {
    const [lo, hi, c0, c1] = vert ? [b.y0, b.y1, b.x0, b.x1] : [b.x0, b.x1, b.y0, b.y1];
    return { a0: back ? -hi : lo, a1: back ? -lo : hi, c0, c1 };
  });
  const edge = Math.min(...v.map((q) => q.a0)), placed = [], out = [];
  for (const i of v.map((_, i) => i).sort((p, q) => v[p].a0 - v[q].a0 || v[p].c0 - v[q].c0 || p - q)) {
    const q = v[i];
    let at = edge;
    for (const o of placed) if (q.c0 < o.c1 - BOARD_EPS && o.c0 < q.c1 - BOARD_EPS) at = Math.max(at, o.end + BOARD_GAP);
    placed.push({ c0: q.c0, c1: q.c1, end: at + q.a1 - q.a0 });
    const d = back ? q.a0 - at : at - q.a0;
    out[i] = vert ? [0, d] : [d, 0];
  }
  return out;
}
/** All on one pile, their middles on that of `boxes[anchor]`. */
function boardPile(boxes, anchor) {
  const mid = (b) => [(b.x0 + b.x1) / 2, (b.y0 + b.y1) / 2], [ax, ay] = mid(boxes[anchor]);
  return boxes.map((b) => { const [x, y] = mid(b); return [ax - x, ay - y]; });
}
/** One row (or column, `vert`) in the order they stand now, from the left (top) of them all, their tops (left sides) level. */
function boardLine(boxes, vert) {
  const u = boardUnion(boxes), a = vert ? "y0" : "x0", c = vert ? "x0" : "y0", out = [];
  let at = u[a];
  for (const i of boxes.map((_, i) => i).sort((p, q) => boxes[p][a] - boxes[q][a] || boxes[p][c] - boxes[q][c] || p - q)) {
    const b = boxes[i];
    out[i] = vert ? [u.x0 - b.x0, at - b.y0] : [at - b.x0, u.y0 - b.y0];
    at += (vert ? b.y1 - b.y0 : b.x1 - b.x0) + BOARD_GAP;
  }
  return out;
}

// ---------------------------------------------------------------- arrange (shelf packing)
/**
 * The boxes of `order` put on shelves at most `width` wide (one wider stands alone): {at: [x, y] per box, w, h}.
 * `firstFit`: a box goes on the first shelf with room, otherwise only ever on the last (the order reads on).
 */
function boardShelves(boxes, order, width, firstFit) {
  const shelves = [], at = [], shelfOf = [];
  for (const i of order) {
    const w = boxes[i].x1 - boxes[i].x0, h = boxes[i].y1 - boxes[i].y0;
    const room = (s) => s.w + BOARD_GAP + w <= width + BOARD_EPS;
    let s = firstFit ? shelves.find(room) : shelves.length && room(shelves[shelves.length - 1]) ? shelves[shelves.length - 1] : null;
    if (!s) shelves.push((s = { w: -BOARD_GAP, h: 0 }));
    at[i] = [s.w + BOARD_GAP, 0];
    shelfOf[i] = s;
    s.w += BOARD_GAP + w;
    s.h = Math.max(s.h, h);
  }
  let y = 0, w = 0;
  for (const s of shelves) { s.y = y; y += s.h + BOARD_GAP; w = Math.max(w, s.w); }
  for (const i of order) at[i][1] = shelfOf[i].y;
  return { at, w, h: y - BOARD_GAP };
}
/** The shelves that show largest in a window of the shape `aspect` (width / height), of many widths. */
function boardBestShelves(boxes, order, aspect, firstFit) {
  const widths = order.map((i) => boxes[i].x1 - boxes[i].x0);
  const least = Math.max(...widths), most = widths.reduce((s, w) => s + w + BOARD_GAP, -BOARD_GAP);
  const tries = new Set([least, most]);
  let run = -BOARD_GAP;
  for (const w of widths) { run += w + BOARD_GAP; if (run > least) tries.add(run); } // where the first shelf would end
  for (let k = 1; k < 64; k++) tries.add(least * (most / least) ** (k / 64));
  let best = null;
  for (const width of [...tries].sort((p, q) => p - q)) {
    const s = boardShelves(boxes, order, width, firstFit);
    s.score = Math.min(aspect / s.w, 1 / s.h);
    if (!best || s.score > best.score * (1 + 1e-9) || (s.score > best.score * (1 - 1e-9) && s.w * s.h < best.w * best.h)) best = s;
  }
  return best;
}
const boardByName = (a, b) => a.localeCompare(b, undefined, { numeric: true, sensitivity: "base" });
/** A seeded random order of 0..n-1 (mulberry32, Fisher-Yates). */
function boardShuffled(n, seed) {
  let a = seed >>> 0;
  const rnd = () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
  const order = Array.from({ length: n }, (_, i) => i);
  for (let i = n - 1; i > 0; i--) { const j = Math.floor(rnd() * (i + 1)); [order[i], order[j]] = [order[j], order[i]]; }
  return order;
}
/**
 * Arrange the boxes about the middle of where they are now, to fill a window of the shape `aspect`. `how`:
 * "optimal" (the tallest first), "name" (`boxes[i].name`, numbers by value), "added" (`boxes[i].added`), "random"
 * (`seed`). One without a name (a text) or a time goes last, in the order given. "name" and "added" done again on what
 * they made turn the order round (PureRef's toggle).
 */
function boardArrange(boxes, how, { aspect = 1, seed = 0 } = {}) {
  const u = boardUnion(boxes), all = boxes.map((_, i) => i);
  const lay = (order) => {
    const s = boardBestShelves(boxes, order, aspect, how === "optimal");
    const x = (u.x0 + u.x1 - s.w) / 2, y = (u.y0 + u.y1 - s.h) / 2;
    return boxes.map((b, i) => [x + s.at[i][0] - b.x0, y + s.at[i][1] - b.y0]);
  };
  if (how === "random") return lay(boardShuffled(boxes.length, seed));
  if (how === "optimal") {
    const h = (i) => boxes[i].y1 - boxes[i].y0, w = (i) => boxes[i].x1 - boxes[i].x0;
    return lay(all.sort((p, q) => h(q) - h(p) || w(q) - w(p) || p - q));
  }
  const key = how === "name" ? "name" : "added";
  const compare = how === "name" ? boardByName : (a, b) => a - b;
  const has = (i) => boxes[i][key] !== null && boxes[i][key] !== undefined && boxes[i][key] !== "";
  const keyed = all.filter(has).sort((p, q) => compare(boxes[p][key], boxes[q][key]) || p - q), rest = all.filter((i) => !has(i));
  const moves = lay([...keyed, ...rest]);
  return moves.every(([x, y]) => Math.abs(x) < 0.5 && Math.abs(y) < 0.5) ? lay([...keyed.reverse(), ...rest]) : moves;
}

// ================================================================ on the board
const boardGroupGet = (b) => (id) => boardElement(b, id);

/** The commands, in the menu's order: [what, words, icon, keys]; "-" is the line between align and arrange. */
const boardLayoutCommands = () => [
  ["left", t("왼쪽 정렬"), "alignLeft", "Ctrl+←"],
  ["right", t("오른쪽 정렬"), "alignRight", "Ctrl+→"],
  ["top", t("위쪽 정렬"), "alignTop", "Ctrl+↑"],
  ["bottom", t("아래쪽 정렬"), "alignBottom", "Ctrl+↓"],
  ["stack", t("겹쳐 쌓기"), "stack", "Ctrl+Alt+S"],
  ["row", t("가로 한 줄"), "lineRow", "Ctrl+Alt+Shift+↑"],
  ["column", t("세로 한 줄"), "lineColumn", "Ctrl+Alt+Shift+↓"],
  "-",
  ["optimal", t("최적 배치"), "arrange", "Ctrl+P"],
  ["name", t("이름순 배치"), "sort", "Ctrl+Alt+N"],
  ["added", t("추가순 배치"), "clock", "Ctrl+Alt+A"],
  ["random", t("무작위 배치"), "shuffle", "Ctrl+Alt+R"],
];
const BOARD_ARRANGE = ["optimal", "name", "added", "random"];

/** The command of a key press, or null. `is(c)`: the letter key `c` (boardKey). */
function boardLayoutKey(e, is) {
  if (!(e.ctrlKey || e.metaKey)) return null;
  const arrow = { ArrowLeft: "left", ArrowRight: "right", ArrowUp: "top", ArrowDown: "bottom" }[e.key];
  if (arrow) {
    if (!e.altKey && !e.shiftKey) return arrow;
    return e.altKey && e.shiftKey ? { top: "row", bottom: "column" }[arrow] || null : null;
  }
  if (e.shiftKey) return null;
  if (!e.altKey) return is("p") ? "optimal" : null;
  return is("s") ? "stack" : is("n") ? "name" : is("a") ? "added" : is("r") ? "random" : null;
}

/**
 * Align or arrange the selection; groups move as one (a single selected group: its parts). Arranging with nothing
 * selected takes the whole board, as PureRef does. `seed`: of "random".
 */
function boardLayout(b, how, seed = Math.floor(Math.random() * 4294967296)) {
  if (b.locked || boardDragging(b)) return; // (a locked canvas: arranging all of it has no selection to stop it)
  const arrange = BOARD_ARRANGE.includes(how), sel = boardSelected(b);
  const els = sel.length || !arrange ? sel : b.els;
  const units = boardUnits(els, boardGroupGet(b), true);
  if (units.length < 2) return;
  // A group sorts by the first name and the earliest time in it.
  const of = (unit, key) => unit.map((el) => el.item && el.item[key]).filter(Boolean);
  const boxes = units.map((unit) => ({
    ...boardUnion(unit.map((el) => el.g)),
    name: of(unit, "name").sort(boardByName)[0] || null,
    added: of(unit, "added").sort((p, q) => p - q)[0] || null,
  }));
  // The pile lands where the first one selected is.
  const first = [...b.sel][0], anchor = Math.max(0, units.findIndex((unit) => unit.some((el) => el.id === first)));
  const moves = arrange ? boardArrange(boxes, how, { aspect: b.vw / Math.max(1, b.vh), seed })
    : how === "stack" ? boardPile(boxes, anchor)
    : how === "row" || how === "column" ? boardLine(boxes, how === "column")
    : boardPush(boxes, how);
  const changes = new Map();
  units.forEach((unit, i) => {
    const dx = Math.round(moves[i][0] * BOARD_UNIT), dy = Math.round(moves[i][1] * BOARD_UNIT);
    if (dx || dy) for (const el of unit) changes.set(el.id, { ...el.e, x: boardCoord((el.e.x || 0) + dx), y: boardCoord((el.e.y || 0) + dy) });
  });
  if (changes.size) boardChange(b, changes);
}

/** Can the selection be grouped (two things or more)? Is there a group in it to take apart? */
const boardCanGroup = (b, sel = boardSelected(b)) => boardUnits(sel, boardGroupGet(b)).length > 1;
const boardHasGroup = (b, sel = boardSelected(b)) => sel.some((el) => boardGroupsOf(boardGroupGet(b), el.e).length);

/** Ctrl+G: the selection becomes one group; the groups in it stay inside it. */
function boardGroup(b) {
  const sel = boardSelected(b), get = boardGroupGet(b);
  if (boardDragging(b) || !boardCanGroup(b, sel)) return;
  const id = "g" + [...crypto.getRandomValues(new Uint8Array(8))].map((x) => x.toString(16).padStart(2, "0")).join("");
  const changes = new Map([[id, { t: "grp", z: sel[sel.length - 1].e.z || "a0" }]]);
  for (const el of sel) {
    const top = boardGroupsOf(get, el.e)[0];
    changes.set(top || el.id, { ...(top ? get(top) : el.e), g: id });
  }
  boardChange(b, changes);
}
/** Ctrl+Shift+G: the outermost groups of the selection are taken apart (what was inside one stays as it was). */
function boardUngroup(b) {
  const get = boardGroupGet(b);
  const tops = new Set(boardSelected(b).map((el) => boardGroupsOf(get, el.e)[0]).filter(Boolean));
  if (boardDragging(b) || !tops.size) return;
  const changes = new Map();
  for (const eid of new Set([...b.src.keys(), ...b.sent.keys(), ...b.pending.keys()])) {
    const e = get(eid);
    if (e && tops.has(e.g)) changes.set(eid, { ...e, g: "" });
  }
  for (const id of tops) changes.set(id, null);
  boardChange(b, changes);
}

/** The entries of the element's menu: align and arrange (their own menu: twelve rows), group, ungroup. */
function boardLayoutItems(b, x, y) {
  const sel = boardSelected(b);
  return [
    ...(sel.length > 1 ? [[t("정렬·배치…"), "arrange", () => boardLayoutMenu(b, x, y)]] : []),
    ...(boardCanGroup(b, sel) ? [[t("그룹으로 묶기"), "group", () => boardGroup(b), { key: "Ctrl+G" }]] : []),
    ...(boardHasGroup(b, sel) ? [[t("그룹 풀기"), "ungroup", () => boardUngroup(b), { key: "Ctrl+Shift+G" }]] : []),
  ];
}
function boardLayoutMenu(b, x, y) {
  if (BOARD !== b) return;
  const items = boardLayoutCommands().map((c) => (c === "-" ? c : [c[1], c[2], () => boardLayout(b, c[0]), { key: c[3] }]));
  if (DESK()) showMenu(x, y, items);
  else menuSheet(t("정렬·배치"), items);
}
