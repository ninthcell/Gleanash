// The pure half of the mood board's align, arrange and group (web/js/8b-board-layout.js):
// the seven aligns, the four arranges (random with a seed), overlapping and turned elements, group bounds.
//   node web/tests/board_layout.mjs
import fs from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { fileURLToPath } from "node:url";

const ROOT = path.join(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const ctx = vm.createContext({ console, Map, Set, Array, Object, String, Number, Math, JSON, Uint8Array });
vm.runInContext(fs.readFileSync(path.join(ROOT, "web/js/8b-board-layout.js"), "utf8") + "\n;this.__GAP = BOARD_GAP;", ctx, { filename: "8b-board-layout.js" });
const GAP = ctx.__GAP;
const J = JSON.stringify;
let failed = 0;
const check = (name, ok, detail) => { if (!ok) failed++; console.log(`${ok ? "ok  " : "FAIL"} ${name}${!ok && detail !== undefined ? "  " + J(detail).slice(0, 600) : ""}`); };
const plain = (x) => JSON.parse(J(x));
const near = (a, b, e = 1e-6) => Math.abs(a - b) <= e;

const box = (x, y, w, h, more) => ({ x0: x, y0: y, x1: x + w, y1: y + h, ...more });
/** The upright box of a w × h rectangle at (x, y) turned `deg` about its middle (as boardGeometry makes it). */
const turned = (x, y, w, h, deg, more) => {
  const c = Math.abs(Math.cos((deg * Math.PI) / 180)), s = Math.abs(Math.sin((deg * Math.PI) / 180));
  const bw = w * c + h * s, bh = w * s + h * c;
  return box(x + w / 2 - bw / 2, y + h / 2 - bh / 2, bw, bh, more);
};
const moved = (boxes, moves) => boxes.map((b, i) => ({ ...b, x0: b.x0 + moves[i][0], x1: b.x1 + moves[i][0], y0: b.y0 + moves[i][1], y1: b.y1 + moves[i][1] }));
const union = (boxes) => plain(ctx.boardUnion(boxes));
/** No two closer than the gap in both directions at once. */
const apart = (boxes) => boxes.every((a, i) => boxes.every((b, j) => i >= j || a.x1 + GAP <= b.x0 + 0.1 || b.x1 + GAP <= a.x0 + 0.1 || a.y1 + GAP <= b.y0 + 0.1 || b.y1 + GAP <= a.y0 + 0.1));
const still = (moves) => plain(moves).every(([x, y]) => Math.abs(x) < 0.05 && Math.abs(y) < 0.05);

// ---------------------------------------------------------------- align
// 0 and 1 are beside each other (they share a height), 2 is below both, 3 is far right and lower still.
const A = [box(0, 0, 100, 80), box(200, 20, 100, 80), box(50, 200, 60, 40), box(400, 300, 50, 50)];
let out = moved(A, ctx.boardPush(A, "left"));
check("left: to the farthest left edge, one in the way stops it a gap before", out[0].x0 === 0 && out[1].x0 === 100 + GAP && out[2].x0 === 0 && out[3].x0 === 0, out);
check("left: nothing moves up or down", out.every((b, i) => b.y0 === A[i].y0), out);
check("left: again, nothing moves", still(ctx.boardPush(out, "left")), plain(ctx.boardPush(out, "left")));
out = moved(A, ctx.boardPush(A, "right"));
check("right: the mirror of it", out[3].x1 === 450 && out[2].x1 === 450 && out[1].x1 === 450 && out[0].x1 === 450 - 100 - GAP && out.every((b, i) => b.y0 === A[i].y0), out);
out = moved(A, ctx.boardPush(A, "top"));
check("top: up to the highest edge or the one in the way", out[0].y0 === 0 && out[1].y0 === 0 && out[2].y0 === 80 + GAP && out[3].y0 === 0 && out.every((b, i) => b.x0 === A[i].x0), out);
out = moved(A, ctx.boardPush(A, "bottom"));
check("bottom: the mirror of it", out[3].y1 === 350 && out[2].y1 === 350 && out[1].y1 === 350 && out[0].y1 === 350 - 40 - GAP, out);

// Pictures lying on each other are pushed apart, in the order they stood.
const pile = [box(10, 10, 100, 100), box(30, 20, 100, 100), box(20, 30, 100, 100)];
for (const dir of ["left", "right", "top", "bottom"]) check(`${dir}: overlapping ones end up apart`, apart(moved(pile, ctx.boardPush(pile, dir))), moved(pile, ctx.boardPush(pile, dir)));
out = moved(pile, ctx.boardPush(pile, "left"));
check("left: …in the order they stood", out[0].x0 === 10 && out[2].x0 === 10 + 100 + GAP && out[1].x0 === 10 + 2 * (100 + GAP), out);
// Touching sides are not in each other's way.
const touch = [box(0, 0, 100, 100), box(300, 100, 100, 100)];
check("left: one that only touches the height is not in the way", moved(touch, ctx.boardPush(touch, "left"))[1].x0 === 0);

// Turned elements count with the box they cover on screen.
const T = [box(0, 0, 100, 100), turned(300, 0, 200, 100, 90), turned(0, 400, 100, 100, 45)];
check("a quarter turn covers 100 × 200", near(T[1].x1 - T[1].x0, 100) && near(T[1].y1 - T[1].y0, 200), T[1]);
out = moved(T, ctx.boardPush(T, "left"));
check("left: the turned boxes' edges line up", near(out[2].x0, Math.min(0, T[2].x0)) && near(out[0].x0, out[2].x0) && near(out[1].x0, out[0].x1 + GAP), out);
out = moved(T, ctx.boardPush(T, "top"));
check("top: …and their tops", near(out[0].y0, -50) && near(out[1].y0, -50) && near(out[2].y0, out[0].y1 + GAP), out);

out = moved(A, ctx.boardPile(A, 1));
check("stack: every middle on the anchor's", out.every((b) => near((b.x0 + b.x1) / 2, 250) && near((b.y0 + b.y1) / 2, 60)) && still([ctx.boardPile(A, 1)[1]]), out);

out = moved(A, ctx.boardLine(A, false));
let line = [...out].sort((p, q) => p.x0 - q.x0);
check("a row: left to right as they stood, a gap between, tops level at the top of them all", J(line.map((b) => out.indexOf(b))) === J([0, 2, 1, 3]) && out.every((b) => b.y0 === 0) && line.every((b, i) => !i || near(b.x0, line[i - 1].x1 + GAP)) && line[0].x0 === 0, out);
check("a row: again, nothing moves", still(ctx.boardLine(out, false)));
out = moved(T, ctx.boardLine(T, true));
line = [...out].sort((p, q) => p.y0 - q.y0);
check("a column of turned ones: left sides level, a gap between", out.every((b) => near(b.x0, union(T).x0)) && line.every((b, i) => !i || near(b.y0, line[i - 1].y1 + GAP)) && near(line[0].y0, union(T).y0), out);

// ---------------------------------------------------------------- arrange
const names = ["img10", "img2", "Img1", null, "img3", "b", "a", null];
const B = names.map((name, i) => box((i % 3) * 37, (i % 2) * 53, 100 + (i % 4) * 40, 60 + ((i * 7) % 5) * 30, { name, added: name === null ? null : 1000 - i }));
B[5] = turned(B[5].x0, B[5].y0, 200, 60, 30, { name: "b", added: 995 });
const centre = (u) => [(u.x0 + u.x1) / 2, (u.y0 + u.y1) / 2];
for (const how of ["optimal", "name", "added", "random"]) {
  out = moved(B, ctx.boardArrange(B, how, { aspect: 1.6, seed: 7 }));
  const c = centre(union(out)), c0 = centre(union(B));
  check(`${how}: no two overlap, a gap or more between (turned ones too)`, apart(out), out);
  check(`${how}: about the middle of where they were`, near(c[0], c0[0], 0.01) && near(c[1], c0[1], 0.01), [c, c0]);
  check(`${how}: sizes kept`, out.every((b, i) => near(b.x1 - b.x0, B[i].x1 - B[i].x0) && near(b.y1 - b.y0, B[i].y1 - B[i].y0)));
}
/** The boxes' indices read like text: shelf by shelf, left to right. */
const reading = (boxes) => boxes.map((b, i) => [b, i]).sort(([p], [q]) => p.y0 - q.y0 || p.x0 - q.x0).map(([, i]) => i);
out = moved(B, ctx.boardArrange(B, "name", { aspect: 1.6 }));
check("name: numbers by value, no case; one without a name last", J(reading(out)) === J([6, 5, 2, 1, 4, 0, 3, 7]), reading(out));
const again = moved(out, ctx.boardArrange(out, "name", { aspect: 1.6 }));
check("name: done again, the other way round (the nameless still last)", J(reading(again)) === J([0, 4, 1, 2, 5, 6, 3, 7]), reading(again));
check("name: and a third time as at first", J(reading(moved(again, ctx.boardArrange(again, "name", { aspect: 1.6 })))) === J(reading(out)));
out = moved(B, ctx.boardArrange(B, "added", { aspect: 1.6 }));
check("added: the earliest first", J(reading(out)) === J([6, 5, 4, 2, 1, 0, 3, 7]), reading(out));
const r1 = plain(ctx.boardArrange(B, "random", { aspect: 1.6, seed: 1 }));
check("random: the same seed, the same layout", J(r1) === J(plain(ctx.boardArrange(B, "random", { aspect: 1.6, seed: 1 }))));
const orders = new Set(Array.from({ length: 20 }, (_, s) => J(plain(ctx.boardShuffled(8, s)))));
check("random: other seeds, other orders; each a permutation", orders.size > 15 && [...orders].every((o) => J(JSON.parse(o).sort((a, b) => a - b)) === "[0,1,2,3,4,5,6,7]"), orders.size);

// The window's shape: wide windows get wide layouts.
const same = Array.from({ length: 12 }, (_, i) => box(i * 5, i * 5, 100, 100));
const shape = (aspect) => { const u = union(moved(same, ctx.boardArrange(same, "optimal", { aspect }))); return [u.x1 - u.x0, u.y1 - u.y0]; };
const cell = (n) => n * 100 + (n - 1) * GAP;
check("optimal: 12 squares in a 16:10 window are 4 × 3", J(shape(1.6)) === J([cell(4), cell(3)]), shape(1.6));
check("optimal: …in a phone's they stand 2 × 6", J(shape(0.46)) === J([cell(2), cell(6)]), shape(0.46));
check("optimal: …in a very wide one in one row", J(shape(20)) === J([cell(12), cell(1)]), shape(20));
const mixed = [box(0, 0, 100, 40), box(0, 0, 100, 200), box(0, 0, 100, 40), box(0, 0, 100, 200)];
out = moved(mixed, ctx.boardArrange(mixed, "optimal", { aspect: 1 }));
check("optimal: the tall ones on the first shelf", out[1].y0 === out[3].y0 && out[1].y0 < out[0].y0 && apart(out), out);
const many = Array.from({ length: 500 }, (_, i) => box(i, i, 40 + ((i * 53) % 300), 30 + ((i * 31) % 260)));
const t0 = Date.now();
out = moved(many, ctx.boardArrange(many, "optimal", { aspect: 1.6 }));
const u = union(out), filled = many.reduce((s, b) => s + (b.x1 - b.x0) * (b.y1 - b.y0), 0) / ((u.x1 - u.x0) * (u.y1 - u.y0));
check("optimal: 500 elements, apart, near the window's shape, most of it filled, within a second", apart(out) && Math.abs((u.x1 - u.x0) / (u.y1 - u.y0) - 1.6) < 0.25 && filled > 0.75 && Date.now() - t0 < 3000, { filled, shape: (u.x1 - u.x0) / (u.y1 - u.y0), ms: Date.now() - t0 });

// ---------------------------------------------------------------- groups
const els = {
  a: { t: "img", g: "G1" }, b: { t: "img", g: "G1" }, c: { t: "img", g: "G2" }, d: { t: "img" }, e: { t: "txt", g: "gone" }, f: { t: "img", g: "a" },
  G1: { t: "grp", g: "G2" }, G2: { t: "grp" },
};
const get = (id) => els[id] || null;
const list = (...ids) => ids.map((id) => ({ id, e: els[id] }));
const all = list("a", "b", "c", "d", "e", "f");
check("a nested group: outermost first", J(plain(ctx.boardGroupsOf(get, els.a))) === J(["G2", "G1"]));
check("a group that is gone, or an id that is no group, is none", ctx.boardGroupsOf(get, els.e).length === 0 && ctx.boardGroupsOf(get, els.f).length === 0 && ctx.boardGroupsOf(get, els.d).length === 0);
check("one member selects the whole outermost group, the pressed one first", J(plain(ctx.boardWholeGroups(all, get, ["b"]))) === J(["b", "a", "c"]));
check("one in no group stays alone", J(plain(ctx.boardWholeGroups(all, get, ["d", "e"]))) === J(["d", "e"]));
const ids = (units) => plain(units).map((u) => u.map((x) => x.id));
check("units: a group is one, the others each", J(ids(ctx.boardUnits(list("a", "b", "c", "d", "e"), get))) === J([["a", "b", "c"], ["d"], ["e"]]));
check("units inside: one group alone is its parts (the inner group one of them)", J(ids(ctx.boardUnits(list("a", "b", "c"), get, true))) === J([["a", "b"], ["c"]]));
check("units inside: …and an inner group alone is its elements", J(ids(ctx.boardUnits(list("a", "b"), get, true))) === J([["a"], ["b"]]));
check("units inside: not when something else is selected too", J(ids(ctx.boardUnits(list("a", "b", "c", "d"), get, true))) === J([["a", "b", "c"], ["d"]]));
els.L1 = { t: "grp", g: "L2" }; els.L2 = { t: "grp", g: "L1" }; els.p = { t: "img", g: "L1" }; els.q = { t: "img", g: "L2" };
check("two groups put into each other by two devices are one group", J(ids(ctx.boardUnits(list("p", "q"), get))) === J([["p", "q"]]) && J(plain(ctx.boardWholeGroups(list("p", "q"), get, ["q"]))) === J(["q", "p"]));
check("group bounds: the box around its members, turned ones by what they cover", J(union([box(0, 0, 10, 10), turned(100, 0, 20, 60, 90)])) === J({ x0: 0, y0: 0, x1: 140, y1: 40 }), union([box(0, 0, 10, 10), turned(100, 0, 20, 60, 90)]));
check("…and none of nothing", ctx.boardUnion([]) === null);

// ---------------------------------------------------------------- keys
const key = (k, mods = "") => ctx.boardLayoutKey({ key: k, ctrlKey: mods.includes("c"), altKey: mods.includes("a"), shiftKey: mods.includes("s"), metaKey: mods.includes("m") }, (c) => k.toLowerCase() === c);
const table = [["ArrowLeft", "c", "left"], ["ArrowRight", "c", "right"], ["ArrowUp", "c", "top"], ["ArrowDown", "c", "bottom"], ["s", "ca", "stack"], ["ArrowUp", "cas", "row"], ["ArrowDown", "cas", "column"], ["p", "c", "optimal"], ["n", "ca", "name"], ["a", "ca", "added"], ["r", "ca", "random"], ["p", "m", "optimal"]];
check("the keys of §5.2", table.every(([k, m, want]) => key(k, m) === want), table.map(([k, m]) => key(k, m)));
const not = [["ArrowLeft", ""], ["ArrowLeft", "a"], ["ArrowLeft", "cas"], ["ArrowUp", "ca"], ["a", "c"], ["r", "c"], ["s", "c"], ["a", "cas"], ["p", ""]];
check("…and nothing else", not.every(([k, m]) => key(k, m) === null), not.map(([k, m]) => key(k, m)));

console.log(failed ? `FAILED: ${failed}` : "all ok");
process.exit(failed ? 1 : 0);
