// The desktop data source (web/js/1g-tauri.js) against a fake transport that
// answers with request/answer pairs and events recorded from the real
// dispatcher (web/tests/fixtures/dispatcher.json; made again with
//   GLEANASH_RECORD=web/tests/fixtures/dispatcher.json cargo test -p gleanash --lib records_a_session
// ). Runs under Node, no browser: the adapter, the shared list model (LM in
// 1-core.js) and the query mapping are loaded into a VM context with the few
// browser globals they touch stubbed.
//   node web/tests/tauri_adapter.mjs
import fs from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { fileURLToPath } from "node:url";

// The date vectors are local days in America/New_York (a 23-hour and a 25-hour DST day) and
// UTC days for floating `taken` times; set before any Date call so `dateBounds` and `dayKey`
// build the ms the fixed vectors expect.
process.env.TZ = "America/New_York";

const ROOT = path.join(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const REC = JSON.parse(fs.readFileSync(path.join(ROOT, "web/tests/fixtures/dispatcher.json"), "utf8"));
let failed = 0;
const check = (name, ok, detail) => { if (!ok) failed++; console.log(`${ok ? "ok  " : "FAIL"} ${name}${!ok && detail !== undefined ? "  " + JSON.stringify(detail).slice(0, 400) : ""}`); };

// ---- the fake transport: answers by request (cmd and fields, in order; the last answer again when used up)
const stable = (v) => (Array.isArray(v) ? `[${v.map(stable).join(",")}]` : v && typeof v === "object" ? `{${Object.keys(v).sort().map((k) => JSON.stringify(k) + ":" + stable(v[k])).join(",")}}` : JSON.stringify(v));
const keyOf = (env) => { const { v, id, ...rest } = env; return stable(rest); };
const answers = new Map();
for (const p of REC.pairs) { const k = keyOf(p.req); if (!answers.has(k)) answers.set(k, []); answers.get(k).push(p.ans); }
const sent = [], shellOps = [], listeners = new Map();
const transport = {
  async call(env) {
    sent.push(env);
    if (env.v !== 1 || env.id === undefined) return { v: 1, id: env.id, ok: false, code: "version", error: "bad envelope" };
    const q = answers.get(keyOf(env));
    if (!q) return { v: 1, id: env.id, ok: true, result: null, unrecorded: true };
    const a = q.length > 1 ? q.shift() : q[0];
    return { ...a, id: env.id };
  },
  listen(name, fn) { listeners.set(name, fn); return Promise.resolve(() => {}); },
  shell(op, args) {
    shellOps.push({ op, args });
    // `web_drop` answers an envelope's shape (docs/DESKTOP_IPC.md §11.1).
    if (op === "web_drop") return Promise.resolve(args.token === "gone" ? { v: 1, id: null, ok: false, code: "not_found", error: "not held" } : { v: 1, id: null, ok: true, result: { message: "added", ids: ["w1", "w2"] } });
    return Promise.resolve(op === "pick_folder" ? ["C:\\picked"] : null);
  },
};
const emit = (name, payload) => listeners.get(name)(payload);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// ---- the page's scripts in a context (no DOM: the adapter and the list model need none)
const store = new Map();
const ctx = vm.createContext({
  console, setTimeout, clearTimeout, setInterval, clearInterval, Promise, JSON, Map, Set, Math, Date, Error, Object, Array, String, Number,
  TextEncoder, TextDecoder, encodeURIComponent,
  localStorage: { getItem: (k) => (store.has(k) ? store.get(k) : null), setItem: (k, v) => store.set(k, String(v)) },
  document: { documentElement: { dataset: {} }, querySelectorAll: () => [], querySelector: () => null },
  window: {},
  // The page's platform probes (1-core.js: the drawer presentation); no user agent here.
  navigator: { userAgent: "", platform: "", maxTouchPoints: 0, connection: null },
  location: { search: "" },
  t: (ko, ...a) => (a.length ? ko.replace(/\{(\d+)\}/g, (m, i) => String(a[+i])) : ko),
});
ctx.globalThis = ctx;
for (const f of ["1-core.js", "1f-devices.js", "1f-source.js", "1g-tauri.js"]) vm.runInContext(fs.readFileSync(path.join(ROOT, "web/js", f), "utf8"), ctx, { filename: f });
const run = (code) => vm.runInContext(code, ctx);
ctx.__transport = transport;
run(`var src = makeTauriSource(__transport); DS = src;`);
const src = ctx.src;

// ---------------------------------------------------------------- lifecycle and refusals
check("before a library: status closed", (await src.status()).state === "closed");
const refused = await src.list({ view: "all", search: "", sort: "added" }).then(() => "accepted", (e) => e.code);
check("before a library: list refused with no_library", refused === "no_library", refused);
const created = REC.pairs.find((p) => p.req.cmd === "create").req;
await src.createLib({ dir: created.dir, name: created.name, password: created.password });
check("create, then everything loaded (status, folders, counts, info, sync, settings)", src.ready() && src.name() === "Recorded" && src.folders().length === 1 && src.counts().all === 2);
check("settings as the dispatcher answers them", src.call && typeof (await src.settings()).keep_running === "boolean");
check("no envelope without v: 1 and an id", sent.every((e) => e.v === 1 && e.id !== undefined));

// ---------------------------------------------------------------- the query in the surface's form
const W = (q) => JSON.parse(JSON.stringify(src.wireQuery(q)));
check("query: all, newest first", stable(W({ view: "all", search: "", sort: "added" })) === stable({ search: "", filters: {}, sort: "Added", desc: true, view: "all" }));
check("query: a folder by its id", stable(W({ view: "folder:F1", search: "", sort: "added" })) === stable({ search: "", filters: {}, sort: "Added", desc: true, view: "folder", arg: "F1" }));
check("query: a tag, by name", stable(W({ view: "tag:sea", search: "x", sort: "name" })) === stable({ search: "x", filters: {}, sort: "Name", desc: false, view: "tag", arg: "sea" }));
check("query: oldest first, random with a seed", W({ view: "all", sort: "old" }).desc === false && W({ view: "random", seed: 0.5 }).arg === 2147483647);
check("query: date taken is the field Taken, newest first by default, both directions", W({ view: "all", sort: "taken" }).sort === "Taken" && W({ view: "all", sort: "taken" }).desc === true && W({ view: "all", sort: "taken", desc: false }).desc === false);
check("query: the direction apart from the field", ["added", "name", "size", "star", "modified", "pixels", "taken"].every((k) => W({ view: "all", sort: k, desc: false }).desc === false && W({ view: "all", sort: k, desc: true }).desc === true)
  && W({ view: "all", sort: "name", desc: true }).sort === "Name" && W({ view: "all", sort: "size", desc: false }).sort === "Size");
check("query: an unknown field is the date added", W({ view: "all", sort: "nope" }).sort === "Added" && W({ view: "all", sort: "nope" }).desc === true);
check("remembered order: the field's own direction until one is chosen", run(`[sortField("old"), sortDesc("old", null), sortDesc("name", null), sortDesc("size", null), sortDesc("name", "desc"), sortDesc("added", "asc")]`).join() === "added,false,false,true,true,false");

// ---------------------------------------------------------------- the list model (shared with the phone) over pages
run(`S.view = "all"; S.sort = "added"; S.search = "";`);
await new Promise((res) => run(`LM.load`)(res));
const page = REC.pairs.find((p) => p.req.cmd === "list" && p.req.query.view === "all" && p.ans.ok && p.ans.result.total === 2).ans.result;
check("LM: the list as the dispatcher ordered it", stable(run("S").list.map((i) => i.id)) === stable(page.items.map((i) => i.id)), run("S").list.map((i) => i.id));
const it0 = run("S").list[0];
check("items normalized: every shared field present, defaults filled", ["tags", "folders", "palette", "palette_w", "members"].every((k) => Array.isArray(it0[k])) && typeof it0.annotation === "string" && it0.cite === null && it0.file === true && typeof it0.star === "number" && typeof it0.taken === "number" && it0.taken_off === null);
check("no key material in what the screens get", !JSON.stringify(run("S").list).includes('"fk"'));
check("get(id) is the last seen entry", src.get(it0.id) === it0);
run(`S.view = "trash";`);
await new Promise((res) => run(`LM.load`)(res));
check("LM: the trash view", run("S").list.length === 1 && run("S").list[0].id === REC.ids[2]);
run(`S.sort = "added"; S.view = "folder:${REC.folder}";`);
await new Promise((res) => run(`LM.load`)(res));
check("LM: a folder view", run("S").list.length === 2 && LMtotal() === 2);
function LMtotal() { return run(`LM.total`); }

// ---------------------------------------------------------------- the filter popover: the query on both data sources
const noF = { tags: [], folders: [], shapes: [], min_star: 0, exts: [] };
const fq = (f) => ({ view: "all", search: "", sort: "added", filters: { ...noF, ...f } });
check("query: empty filters add nothing", stable(W(fq({}))) === stable({ search: "", filters: {}, sort: "Added", desc: true, view: "all" }));
check("query: the filters in listing::Filters' form", stable(W(fq({ tags: ["sea"], shapes: ["landscape", "square"], min_star: 3, exts: ["png"] }))) === stable({ search: "", filters: { tags: ["sea"], shapes: ["landscape", "square"], min_star: 3, exts: ["png"] }, sort: "Added", desc: true, view: "all" }));
const recFilters = REC.pairs.filter((p) => p.req.cmd === "list" && p.ans.ok && p.req.query.view === "all" && Object.keys(p.req.query.filters).some((k) => k !== "kind"));
check("recorded: five filtered queries", recFilters.length === 5, recFilters.length);
for (const p of recFilters) {
  const r = await src.list(fq(p.req.query.filters), 0, 1000);
  check(`dispatcher: filters ${JSON.stringify(p.req.query.filters)} → ${p.ans.result.total}`, r.total === p.ans.result.total && stable(r.items.map((i) => i.id)) === stable(p.ans.result.items.map((i) => i.id)));
}
// The phone's in-memory selection (HWasmSource, 1f-source.js) over the same items gives the same lists.
const allItems = [...REC.pairs.find((p) => p.req.cmd === "list" && p.ans.ok && p.req.query.view === "all" && p.ans.result.total === 2).ans.result.items, ...REC.pairs.find((p) => p.req.cmd === "list" && p.ans.ok && p.req.query.view === "trash").ans.result.items];
ctx.__lib = { items: allItems.map((x) => ({ tags: [], folders: [], annotation: "", url: "", star: 0, deleted: false, ...x })), folders: REC.pairs.find((p) => p.req.cmd === "folders" && p.ans.ok).ans.result };
run(`S.lib = __lib;`);
for (const p of recFilters) {
  const r = run("HWasmSource").list(fq(p.req.query.filters), 0, 1000);
  check(`phone (WASM source): filters ${JSON.stringify(p.req.query.filters)} → the dispatcher's list`, stable(r.items.map((i) => i.id)) === stable(p.ans.result.items.map((i) => i.id)), r.items.map((i) => i.id));
}
check("phone: counts by file type for the popover", stable(run("HWasmSource").counts().exts) === stable([["png", 2]]), run("HWasmSource").counts().exts);
// Search reads `cite`: title, author family or literal, container, doi, arxiv and abstract.
{
  const it = ctx.__lib.items.find((x) => !x.deleted);
  it.cite = { type: "article-journal", title: "Attention Paper", author: [{ family: "Vaswani" }, { literal: "OpenAI" }], container: "NeurIPS", doi: "10.1234/abc", arxiv: "1706.03762", abstract: "sequence transduction" };
  const hits = (q) => run(`HWasmSource.list(${JSON.stringify({ view: "all", search: q, filters: {}, sort: "added", desc: true })}, 0, 1000)`).items.map((x) => x.id);
  check("phone: search reads cite fields", ["Attention", "Vaswani", "OpenAI", "NeurIPS", "10.1234/abc", "1706.03762", "transduction"].every((q) => hits(q).includes(it.id)) && hits("not-in-any-cite").length === 0, it.cite);
}
run(`S.lib = null;`);

// ---------------------------------------------------------------- the colour filter: the same fixed vectors as src/listing.rs `color_vectors`
const CV = JSON.parse(fs.readFileSync(path.join(ROOT, "web/tests/fixtures/color_vectors.json"), "utf8"));
ctx.__cv = CV;
const bad = run(`__cv.cases.filter((c) => colorMatches(cleanColor(c.color), c.palette, c.weights) !== c.match).map((c) => c.note)`);
check(`colour filter: ${CV.cases.length} fixed vectors agree with listing::ColorFilter`, bad.length === 0 && CV.cases.length >= 10, bad);
// The shares of a sample (`palette_w`): the same vectors as src/demo.rs `palette_weights_vectors`.
const badShares = CV.shares.filter((c) => stable(run(`paletteWeights(new Uint8ClampedArray(${JSON.stringify(c.px.flatMap(([r, g, b, a, n]) => Array(n).fill([r, g, b, a]).flat()))}), ${JSON.stringify(c.palette)})`)) !== stable(c.weights)).map((c) => c.note);
check(`palette shares: ${CV.shares.length} fixed vectors agree with demo::palette_weights`, badShares.length === 0 && CV.shares.length >= 5, badShares);
// What is read (the old {rgb, acc} too) and the value it becomes.
const cc = (x) => stable(run(`cleanColor(${JSON.stringify(x)})`));
const badValues = CV.values.filter((v) => cc(v.in) !== stable(v.out)).map((v) => [v.in, cc(v.in)]);
check(`cleanColor: ${CV.values.length} values, old and new, as listing::ColorFilter reads them`, badValues.length === 0 && CV.values.length >= 5, badValues);
check("cleanColor: broken values are no filter", ["null", "{}", '{"h":1}', '{"h":1,"s":2,"v":"3"}', '{"rgb":[1,2]}', '{"rgb":[1,2,300]}', '{"rgb":["a",2,3]}', '{"rgb":"red"}'].every((x) => cc(JSON.parse(x)) === "null"));
// The cusp table: the same numbers as Rust's, to four places; and back from (h, s, v) to the colour.
const close = (a, b) => Math.abs(a - b) < 5e-5;
const badPure = CV.pure.filter((p) => { const x = run(`rgbToOkHsv(${JSON.stringify(p.rgb)})`), c = run(`okCusp(${x.h})`); return !(close(x.h, p.h) && close(x.v, p.l) && close(x.c, p.c) && x.s > 0.9999 && close(c.L, p.l) && close(c.C, p.c)); });
check("OKLCH: pure red, yellow and blue (hue, L, chroma, the cusp)", badPure.length === 0 && CV.pure.length === 3, badPure);
const badCusp = CV.cusp.filter((p) => { const c = run(`okCusp(${p.h})`); return !(close(c.L, p.l) && close(c.C, p.c)); });
check("OKLCH: points of the cusp table", badCusp.length === 0 && CV.cusp.length >= 5, badCusp);
check("(h, s, v) gives the colour back, and stays in gamut", run(`(() => {
  for (let r = 0; r < 256; r += 17) for (let g = 0; g < 256; g += 17) for (let b = 0; b < 256; b += 17) {
    const x = rgbToOkHsv([r, g, b]);
    if (okHsvToRgb(x.h, x.s, x.v).some((v, i) => Math.abs(v - [r, g, b][i]) > 1)) return false;
  }
  for (let h = 0; h < 360; h += 3) for (let s = 0; s <= 1; s += 0.25) for (let v = 0; v <= 1; v += 0.125) if (okHsvToRgbF(h, s, v).some((c) => !(c >= 0 && c <= 1))) return false;
  return true;
})()`));
check("(h, s, v) next to blue: the top saturations stay apart", run(`okHsvToRgb(264, 0.95, 0.45).join() !== okHsvToRgb(264, 1, 0.45).join()`));
// What is stored and what is sent.
const old = { rgb: [255, 0, 0], acc: 80 }, red = { h: 29.233885, s: 100, v: 62.796, dh: 30, ds: 35, dv: 35 };
store.set("filters", JSON.stringify({ tags: ["a"], min_star: 2, color: old }));
check("remembered filters: an old colour value comes back as the new one", stable(run(`loadFilters().color`)) === stable(red) && run(`filterCount(loadFilters())`) === 3, run(`loadFilters().color`));
store.set("filters", JSON.stringify({ color: { h: 120, s: 40, v: 50, dh: 180, ds: 100, dv: 5 } }));
check("remembered filters: a colour value comes back", stable(run(`loadFilters().color`)) === stable({ h: 120, s: 40, v: 50, dh: 180, ds: 100, dv: 5 }));
store.set("filters", JSON.stringify({ color: { rgb: [10, 20, 999] } }));
check("remembered filters: a broken colour is dropped", run(`loadFilters().color`) === null);
check("a colour counts as one filter", run(`filterCount({ ...noFilters(), color: ${JSON.stringify(red)} })`) === 1 && run(`filterCount(noFilters())`) === 0);
check("query: a colour goes to the dispatcher as listing::ColorFilter", [old, red].every((color) => stable(W(fq({ color }))) === stable({ search: "", filters: { color: red }, sort: "Added", desc: true, view: "all" })) && stable(W(fq({ color: null }))) === stable({ search: "", filters: {}, sort: "Added", desc: true, view: "all" }));
// The phone's in-memory selection with palettes: enough of the picture in range stays; too little, a far one and one without a palette go.
const BLUE = [0, 0, 255], RED = [250, 10, 10];
ctx.__lib = { items: [["red", [RED]], ["blue", [BLUE, [20, 20, 20]]], ["speck", [BLUE, BLUE, BLUE, RED]], ["none", []], ["gone", [RED], true]].map(([name, palette, deleted]) => ({ id: name, name, ext: "png", tags: [], folders: [], annotation: "", url: "", star: 0, deleted: !!deleted, palette, added: 1, modified: 1, size: 1, width: 1, height: 1 })), folders: [] };
run(`S.lib = __lib;`);
const phoneIds = (color) => run("HWasmSource").list(fq({ color }), 0, 100).items.map((i) => i.id).sort().join();
const blue = { rgb: BLUE };
check("phone: the colour filter keeps what has enough of the colour", phoneIds(old) === "red" && phoneIds(blue) === "blue,speck" && phoneIds(null) === "blue,none,red,speck", [phoneIds(old), phoneIds(blue), phoneIds(null)]);
check("phone: the widest ranges never bring back an item without a palette", phoneIds({ h: 0, s: 0, v: 0, dh: 180, ds: 100, dv: 100 }) === "blue,red,speck");
// Recorded shares (`palette_w`) decide where they are there: "speck" is mostly red after all.
ctx.__lib.items[2].palette_w = [10, 10, 10, 70];
check("phone: recorded shares, not the rank, where the item has them", phoneIds(old) === "red,speck" && phoneIds(blue) === "blue,speck", [phoneIds(old), phoneIds(blue)]);
run(`S.lib = null;`);

// ---------------------------------------------------------------- the date filter and date_hist: the same fixed vectors as src/listing.rs `date_vectors`
const DV = JSON.parse(fs.readFileSync(path.join(ROOT, "web/tests/fixtures/date_vectors.json"), "utf8"));
ctx.__dv = DV;
// dateBounds: local days -> [from 00:00, the day after to 00:00) ms (DST days, open ends).
const db = (x) => stable(run(`dateBounds(${JSON.stringify(x)})`));
const badBounds = DV.cases.filter((c) => db(c.date) !== stable(c.wire)).map((c) => [c.note, run(`dateBounds(${JSON.stringify(c.date)})`), c.wire]);
check(`dateBounds: ${DV.cases.length} fixed days agree with listing::DateFilter (DST, open ranges, included end day)`, badBounds.length === 0 && DV.cases.length >= 8, badBounds);
check("dateBounds: broken or empty values are no date filter", [null, { by: "created", from: "2026-12-01" }, { by: "added", from: "2026-02-30" }, { by: "taken", from: "2026-02-30" }, { by: "added", from: "", to: "" }, { by: "added", from: "2026-12-1" }, { by: "added", from: 5 }].every((x) => db(x) === "null"));
const aTaken = DV.items.find((i) => i.id === "a").taken;
check("dayKey: taken reads UTC getters (a at 01:30Z is Mar 7 locally in New York, Mar 8 for taken)", run(`dayKey(${aTaken}, "taken")`) === "2026-03-08" && run(`dayKey(${aTaken})`) === "2026-03-07");
const dItems = DV.items.map((x) => ({ name: x.id, ext: "png", tags: [], folders: [], annotation: "", url: "", star: 0, deleted: false, ...x }));
ctx.__lib = { items: dItems, folders: [] };
run(`S.lib = __lib;`);
const dq = (filters) => ({ view: "all", search: "", sort: "added", filters });
const badSelect = DV.cases.filter((c) => {
  const r = run("HWasmSource").list(dq({ date: c.date }), 0, 100).items.map((i) => i.id).sort();
  return stable(r) !== stable(c.ids);
});
check(`date filter: ${DV.cases.length} fixed vectors agree with listing::select (added/modified/taken, open ends, end included, zero stamp, UTC taken days)`, badSelect.length === 0 && DV.cases.length >= 12, badSelect);
const badWire = DV.cases.filter((c) => stable(W(dq({ date: c.date })).filters.date) !== stable(c.wire));
check("query: the date filter goes to the dispatcher as listing::DateFilter {by, from, to} ms (null = open)", badWire.length === 0, badWire);
check("query: an empty date filter adds nothing", stable(W(dq({ date: { by: "added", from: "", to: "" } }))) === stable({ search: "", filters: {}, sort: "Added", desc: true, view: "all" }));
const badSort = DV.sorts.filter((c) => {
  const q = { ...dq({}), sort: c.sort, desc: c.desc };
  const ids = run("HWasmSource").list(q, 0, 100).items.map((i) => i.id);
  const w = W(q);
  return stable(ids) !== stable(c.ids) || w.sort !== c.wire.sort || w.desc !== c.wire.desc;
});
check(`taken sort: ${DV.sorts.length} fixed vectors agree with listing::select (no-date last, ties by added then id) and the dispatcher query`, badSort.length === 0 && DV.sorts.length >= 2, badSort);
const badHist = DV.hist.filter((c) => {
  const r = run("HWasmSource").date_hist(dq(c.filters), c.by, c.bounds);
  return stable({ min: r.min, max: r.max, none: r.none, counts: r.counts }) !== stable({ min: c.min, max: c.max, none: c.none, counts: c.counts });
});
check(`phone date_hist: ${DV.hist.length} fixed vectors agree with listing::date_hist (min/max/counts and none)`, badHist.length === 0 && DV.hist.length >= 10, badHist);
// date_hist leaves the date filter in its query out (the calendar counts without its own filter).
const dhIgnore = run("HWasmSource").date_hist(dq({ ...DV.hist[0].filters, date: { by: "added", from: "2099-01-01", to: "" } }), "added", DV.hist[0].bounds);
check("phone date_hist: the date filter in the query is left out", stable({ min: dhIgnore.min, max: dhIgnore.max, none: dhIgnore.none, counts: dhIgnore.counts }) === stable({ min: DV.hist[0].min, max: DV.hist[0].max, none: DV.hist[0].none, counts: DV.hist[0].counts }));
// Remembered date filter: kept when valid, dropped when broken, counted as one filter.
store.set("filters", JSON.stringify({ date: { by: "modified", from: "2026-12-01", to: "" } }));
check("remembered filters: a date filter comes back and counts as one", stable(run(`loadFilters().date`)) === stable({ by: "modified", from: "2026-12-01", to: "" }) && run(`filterCount(loadFilters())`) === 1 && run(`loadFilters().date`) !== undefined);
store.set("filters", JSON.stringify({ date: { by: "created", from: "2026-12-01", to: "" } }));
check("remembered filters: a broken date filter is dropped", run(`loadFilters().date`) === null);
store.set("filters", JSON.stringify({ date: { by: "added", from: "2026-02-30", to: "" } }));
check("remembered filters: a date that is not a day is dropped", run(`loadFilters().date`) === null);
check("noFilters has date: null", run(`noFilters().date`) === null && run(`filterCount(noFilters())`) === 0);
// The whole-period histogram (DS.dateHist): {from, to, days, none}; the phone and the desktop give the same.
run(`var __dhOrig = HWasmSource.date_hist, __dhCalls = 0; HWasmSource.date_hist = function(q, by, bounds) { __dhCalls++; return __dhOrig.call(HWasmSource, q, by, bounds); };`);
const wantDay = (day) => Math.round((Date.UTC(+day.slice(0, 4), +day.slice(5, 7) - 1, +day.slice(8, 10)) - Date.UTC(2026, 2, 8)) / 86400000);
const ph = await run(`HWasmSource.dateHist(${JSON.stringify(dq({}))}, "added")`);
const phCalls = run("__dhCalls");
check("phone dateHist: {from, to, days, none} from the earliest to the latest item day, zero stamps left out (none 3)", ph.from === "2026-03-08" && ph.to === "2026-12-18" && ph.days.length === wantDay("2026-12-18") + 1 && ph.days[wantDay("2026-03-08")] === 2 && ph.days[wantDay("2026-03-09")] === 1 && ph.days[wantDay("2026-11-01")] === 1 && ph.days[wantDay("2026-12-17")] === 2 && ph.days[wantDay("2026-12-18")] === 1 && ph.days.reduce((a, b) => a + b, 0) === 7 && ph.none === 3, ph);
const ph2 = await run(`HWasmSource.dateHist(${JSON.stringify(dq({ date: { by: "modified", from: "2026-12-01", to: "" } }))}, "added")`);
check("phone dateHist: cached by (query without date, rev, by); the date filter is left out", phCalls === 2 && run("__dhCalls") === 2 && stable(ph2) === stable(ph), [phCalls, run("__dhCalls")]);
const phMod = await run(`HWasmSource.dateHist(${JSON.stringify(dq({}))}, "modified")`);
check("phone dateHist: another mode is another key (modified: a..e, f, m, z — z's added 0 does not matter)", phMod.from === "2026-03-07" && phMod.to === "2026-12-17" && phMod.days.reduce((a, b) => a + b, 0) === 8 && run("__dhCalls") === 4, phMod.from + ".." + phMod.to);
const phTaken = await run(`HWasmSource.dateHist(${JSON.stringify(dq({}))}, "taken")`);
check("phone dateHist: taken uses UTC days (Mar 8 .. Dec 17), 0 stamps left out (none 3), a/e/c on Mar 8, b on Mar 9, m Dec 16, n1/n2 Dec 17", phTaken.from === "2026-03-08" && phTaken.to === "2026-12-17" && phTaken.days.length === wantDay("2026-12-17") - wantDay("2026-03-08") + 1 && phTaken.days[wantDay("2026-03-08")] === 3 && phTaken.days[wantDay("2026-03-09")] === 1 && phTaken.days[wantDay("2026-12-16")] === 1 && phTaken.days[wantDay("2026-12-17")] === 2 && phTaken.days.reduce((a, b) => a + b, 0) === 7 && phTaken.none === 3 && run("__dhCalls") === 6, phTaken);
// No items: an empty histogram (opening or changing a library drops the cache).
ctx.__emptyLib = { items: [], folders: [] };
run(`var __savedLib = S.lib; S.lib = __emptyLib; clearDateHist();`);
const phEmpty = await run(`HWasmSource.dateHist(${JSON.stringify(dq({}))}, "added")`);
check("phone dateHist: no items gives an empty histogram (none 0)", stable(phEmpty) === stable({ from: "", to: "", days: [], none: 0 }), phEmpty);
run(`S.lib = __savedLib; clearDateHist(); HWasmSource.date_hist = __dhOrig;`);
// Desktop: first without bounds (min/max), then with the day bounds (counts); same answer as the phone.
emit("gl:event", { v: 1, ev: "library", rev: 42, full: false, items: [], removed: [], replaced: [], folders: src.folders() });
{
  const real = transport.call;
  const dhistCalls = [];
  const stampsFor = (by) => DV.items.map((i) => (by === "taken" ? i.taken : by === "modified" ? i.modified : i.added) || 0);
  transport.call = async (env) => {
    if (env.cmd === "date_hist") {
      dhistCalls.push(env);
      sent.push(env);
      const all = stampsFor(env.by), none = all.filter((t) => t === 0).length;
      const stamps = all.filter((t) => t !== 0).sort((a, b) => a - b);
      const min = stamps.length ? stamps[0] : null, max = stamps.length ? stamps[stamps.length - 1] : null;
      let counts = null;
      if (env.bounds) {
        counts = new Array(Math.max(0, env.bounds.length - 1)).fill(0);
        if (env.bounds.length >= 2 && stamps.length) {
          let k = 0;
          const last = env.bounds[env.bounds.length - 1];
          for (const ts of stamps) { if (ts < env.bounds[0]) continue; if (ts >= last) break; while (ts >= env.bounds[k + 1]) k++; counts[k]++; }
        }
      }
      return { v: 1, id: env.id, ok: true, result: { rev: 42, min, max, none, counts } };
    }
    return real(env);
  };
  const tq = dq({ date: { by: "added", from: "", to: "2026-03-08" } });
  const dh = await src.dateHist(tq, "added");
  check("desktop dateHist: first without bounds for min/max, then with the local day bounds; the date filter is left out", dhistCalls.length === 2 && !("bounds" in dhistCalls[0]) && Array.isArray(dhistCalls[1].bounds) && dhistCalls[1].bounds.length === dh.days.length + 1 && dhistCalls.every((e) => !e.query.filters.date) && dhistCalls[1].bounds[0] === Date.UTC(2026, 2, 8, 5) && dhistCalls[1].bounds[1] === Date.UTC(2026, 2, 9, 4), dhistCalls.map((e) => [Object.keys(e), e.bounds && e.bounds.length]));
  check("desktop dateHist: the same {from, to, days, none} as the phone", stable(dh) === stable(ph), [dh.from, dh.to, dh.days.length, ph.days.length]);
  const again = await src.dateHist(tq, "added");
  check("desktop dateHist: cached by (query without date, rev, by), no call at the same rev", stable(again) === stable(dh) && dhistCalls.length === 2, dhistCalls.length);
  await src.dateHist(dq({}), "modified");
  check("desktop dateHist: another mode asks again", dhistCalls.length === 4, dhistCalls.length);
  const dht = await src.dateHist(dq({}), "taken");
  check("desktop dateHist: taken asks with UTC day bounds, gives the phone's answer", stable(dht) === stable(phTaken) && dhistCalls.length === 6 && dhistCalls[4].by === "taken" && dhistCalls[4].bounds === undefined && dhistCalls[5].bounds[0] === Date.UTC(2026, 2, 8) && dhistCalls[5].bounds[1] === Date.UTC(2026, 2, 9), dhistCalls.map((e) => [e.by, e.bounds && e.bounds.slice(0, 2)]));
  const rawTaken = await src.date_hist(dq({}), "taken");
  check("desktop date_hist: by taken, none passed through", rawTaken.none === 3 && rawTaken.min === DV.hist.find((c) => c.by === "taken").min, rawTaken);
  transport.call = real;
}
run(`S.lib = null;`);

// ---------------------------------------------------------------- change events: applied in place, then the pages again
// (the recording's later "all" page is after the folder was locked: queue the two-item page again)
for (const [k, q] of answers) if (k.includes('"cmd":"list"') && k.includes('"view":"all"') && !k.includes("kind")) q.unshift(REC.pairs.find((p) => p.ans.ok && p.ans.result && p.ans.result.total === 2 && p.req.query.view === "all" && !p.req.query.filters.kind).ans, REC.pairs.find((p) => p.ans.ok && p.ans.result && p.ans.result.total === 2 && p.req.query.view === "all" && !p.req.query.filters.kind).ans);
run(`S.view = "all";`);
await new Promise((res) => run(`LM.load`)(res));
let redraws = [];
ctx.__redraw = (keep) => redraws.push(keep);
const changed = { ...run("S").list[1], id: run("S").list[1].id, name: "renamed by an event", star: 5 };
let heard = [];
src.on((e) => heard.push(e));
emit("gl:event", { v: 1, ev: "library", rev: 999, full: false, items: [changed], removed: [], replaced: [], name: "Recorded", folders: src.folders() });
const ev = heard.find((e) => e.t === "library");
check("library event reaches the screens with normalized items", ev && ev.items[0].name === "renamed by an event" && Array.isArray(ev.items[0].tags));
run(`LM.onLibrary(${JSON.stringify(ev)}, __redraw)`);
check("…the entry changed in the list at once (no wait for the pages)", run("S").list[1].name === "renamed by an event" && redraws[0] === true);
await sleep(400);
check("…then the pages asked again (membership and order)", redraws.length >= 2 && sent.filter((e) => e.cmd === "list").length >= 7);
check("…and the counts and info after the change", sent.filter((e) => e.cmd === "counts").length >= 2);
emit("gl:event", { v: 1, ev: "library", rev: 1000, full: false, items: [], removed: [REC.ids[0]], replaced: [], name: "Recorded", folders: src.folders() });
const ev2 = heard.filter((e) => e.t === "library").pop();
run(`LM.onLibrary(${JSON.stringify(ev2)}, __redraw)`);
check("a removal leaves the list at once", !run("S").list.some((i) => i.id === REC.ids[0]) && !src.get(REC.ids[0]));
emit("gl:event", { v: 1, ev: "library", rev: 1001, full: false, items: [], removed: [], replaced: [["old-id", REC.ids[1]]], name: "Recorded", folders: src.folders() });
check("replaced: follow(old) gives the entry's id now", src.follow("old-id") === REC.ids[1]);
// The recorded events of the real session, as the shell forwards them.
const before = heard.length;
for (const e of REC.events) emit("gl:event", e);
check("recorded events: library, sync, progress reach the screens", ["library", "sync", "progress"].every((k) => heard.slice(before).some((x) => x.t === k)));

// ---------------------------------------------------------------- media, originals
const th = src.thumb(run("S").list[0], "g7");
check("preview URL on the shell's protocol with its cancellation tag", th === `http://gl.localhost/p/${encodeURIComponent(run("S").list[0].id)}?c=g7`, th);
src.cancelThumbs(["g7", "g8"]);
check("scrolled away: the tags go to shell cancel", shellOps.some((o) => o.op === "cancel" && o.args.tags.join() === "g7,g8"));
emit("gl:event", { v: 1, ev: "blob", id: run("S").list[0].id });
check("a preview arrived again: a new URL (read again)", src.thumb(run("S").list[0], "g9").endsWith("&v=1") && heard.some((e) => e.t === "blob"));
const o = await src.original({ ...src.get(REC.ids[0]) || { id: REC.ids[0] }, id: REC.ids[0] });
check("original: streamed from /o/<id> when it is here", o.url === `http://gl.localhost/o/${REC.ids[0]}`);
{
  const real = transport.call;
  transport.call = async (env) => { if (env.cmd !== "video_track") return real(env); sent.push(env); return { v: 1, id: env.id, ok: true, result: { video: true } }; };
  const has = await o.videoTrack(), env = sent.filter((e) => e.cmd === "video_track").pop();
  check("videoTrack: the shell reads the original's moov (`video_track` by the item's id)", has === true && !!env && env.id === REC.ids[0], env);
  const part = await src.streamPartial({ id: REC.ids[0], mime: "video/mp4" });
  check("videoTrack: an original still arriving has it too", (await part.videoTrack()) === true);
  transport.call = real;
}
check("the inspector's original line", (await src.originalState({ id: REC.ids[0], ext: "png" })) === "이 기기에만 있음" || (await src.originalState({ id: REC.ids[0], ext: "png" })) === "이 기기에 있음");
// Video previews (5h-video.js): a ranged stream of a held original, and the frame sent back to be sealed.
const so = await src.streamOriginal({ id: REC.ids[0], ext: "mp4", mime: "video/mp4" });
check("streamOriginal: the shell's ranged URL when the original is here", !!so && so.url === `http://gl.localhost/o/${REC.ids[0]}`, so);
check("streamOriginal: null for an address-only item (nothing is decrypted for a preview)", (await src.streamOriginal({ id: REC.ids[0], pending: true })) === null);
await src.setPreview({ id: REC.ids[0] }, { thumb: new Blob([new Uint8Array([1, 2, 3])]), width: 10, height: 8, palette: [[1, 2, 3]], palette_w: [100] });
const sp = sent[sent.length - 1];
check("setPreview: the frame as base64 with its size and shares (the shell seals it)", sp.cmd === "set_preview" && sp.data === "AQID" && sp.width === 10 && sp.height === 8 && sp.palette.length === 1 && JSON.stringify(sp.palette_w) === "[100]", sp);
// A picture the shell's decoder does not read (an AVIF): the page reads the held original from /o/<id> and decodes it.
{
  const asked = [];
  ctx.fetch = async (url, init) => { asked.push({ url, init }); return { ok: true, blob: async () => new Blob([new Uint8Array([9, 9])]) }; };
  const pic = await src.heldPicture({ id: REC.ids[0], ext: "avif", mime: "image/avif" });
  check("heldPicture: the original from /o/<id>, without credentials", pic instanceof Blob && pic.size === 2 && asked.length === 1 && asked[0].url === `http://gl.localhost/o/${REC.ids[0]}` && asked[0].init.credentials === "omit", asked);
  const doc = await src.heldPicture({ id: REC.ids[0], ext: "pdf", mime: "application/pdf" });
  check("heldPicture: a PDF's original too (the page renders its first page from it)", doc instanceof Blob && doc.size === 2 && asked.length === 2 && asked[1].url === `http://gl.localhost/o/${REC.ids[0]}`, asked);
  check("heldPicture: null for a video or an address-only item, nothing fetched",
    (await src.heldPicture({ id: REC.ids[0], mime: "video/mp4" })) === null && (await src.heldPicture({ id: REC.ids[0], mime: "image/avif", pending: true })) === null && asked.length === 2);
  ctx.fetch = async () => ({ ok: false, status: 404 });
  check("heldPicture: null when the shell does not serve it", (await src.heldPicture({ id: REC.ids[0], mime: "image/avif" })) === null);
  delete ctx.fetch;
}

// ---------------------------------------------------------------- folders, passwords, membership
check("a wrong folder password: false, not an error", (await src.unlockFolder(REC.folder, "wrong")) === false);
const tg = await src.removalTargets(REC.pairs.find((p) => p.req.cmd === "removal_targets").req.member, true);
check("removal targets: never this device", Array.isArray(tg) && tg.length === 0);
await sleep(400);
const devs = src.devices();
check("devices: this device, a member, no 연결 끊기 on itself", devs.length === 1 && devs[0].this && devs[0].member && !devs[0].canDisconnect, devs);
check("membership: nothing pending", src.member().state === "" && src.memberName(devs[0].member) === devs[0].name);
check("sync summary without an engine: off", src.sync().s === "off" && Array.isArray(src.sync().peers));
emit("gl:event", { v: 1, ev: "sync", status: { running: true, relay: "wss://r", role: "archive", peers: [{ device: "D2", name: "Phone", kind: "web", role: "cache", direct: true, sync: "in_sync" }], transfers: [{ id: "x", name: "a.jpg", original: true, out: true, device: "D2", done: 5, total: 10 }], local_only: 0, wanted: 0, parked: 0, error: "", diverged: false, removed_by: "PC", waiting: false, rekeying: null } });
const sy = src.sync();
check("sync event: peers in the screens' form (path, transfers per device)", sy.s === "busy" && sy.peers[0].path === "direct" && sy.peers[0].transfers[0].kind === "original" && sy.peers[0].transfers[0].out === true, sy);
check("removed by another device: the removed state, by its name", src.member().state === "removed" && src.member().by[0] === "PC");
emit("gl:event", { v: 1, ev: "sync", status: { running: true, relay: "wss://r", peers: [], transfers: [], removed_by: null, rekeying: [30, 120] } });
check("following a rekey: its progress", src.member().state === "following" && src.member().progress === 25, src.member());
emit("gl:event", { v: 1, ev: "sync", status: { running: true, relay: "wss://r", peers: [], transfers: [], removed_by: null, waiting: true, unknown: true, rekeying: null } });
check("unknown to the others (a restored backup): waiting to re-pair, not removed", src.member().state === "waiting" && src.member().unknown && !src.member().lostBranch && !src.member().outsider, src.member());

// ---------------------------------------------------------------- writing: element operations, envelopes as the surface defines them
sent.length = 0;
await src.edit([REC.ids[0]], { add_tags: ["x"], remove_folders: [REC.folder] });
await src.deleteForever([REC.ids[2]]);
await src.createFolder(" New ", null);
await src.upload(["C:\\in\\a.jpg"], REC.folder);
await src.disconnect(["M2", "M3"], true);
const by = (c) => sent.find((e) => e.cmd === c);
check("edit: {ids, edit} with element operations", stable(by("edit").edit) === stable({ add_tags: ["x"], remove_folders: [REC.folder] }) && by("edit").ids[0] === REC.ids[0]);
check("delete for good: batch delete", by("batch").req.action === "delete");
check("new folder: trimmed name, top level", by("folder").name === "New" && by("folder").parent === undefined);
check("upload: the dropped paths and the folder", by("upload").paths[0] === "C:\\in\\a.jpg" && by("upload").folder === REC.folder);
{
  const r = await src.webDrop("tok", REC.folder), r0 = await src.webDrop("tok2", "");
  const ops = shellOps.filter((o) => o.op === "web_drop");
  check("webDrop: the shell op with the token and the folder, {message, ids} back", r.message === "added" && stable(r.ids) === '["w1","w2"]' && ops[0].args.token === "tok" && ops[0].args.folder === REC.folder, [r, ops[0]]);
  check("webDrop: no folder is left out", ops[1].args.folder === undefined && r0.ids.length === 2);
  const bad = await src.webDrop("gone", "").then(() => null, (e) => e);
  check("webDrop: a refusal rejects with its code and error", bad && bad.code === "not_found" && bad.message === "not held", bad);
}
check("disconnect: one call (one rekey) for exactly the confirmed members", sent.filter((e) => /^disconnect/.test(e.cmd)).length === 1 && JSON.stringify(by("disconnect_members").members) === '["M2","M3"]', sent.filter((e) => /^disconnect/.test(e.cmd)));
check("no secret asked for: no command that returns keys", !sent.some((e) => /key|bundle/.test(e.cmd) && e.cmd !== "old_key"));
// Pairing: the code and the end arrive as events.
let code = null, done = null;
await src.pairOffer({ onCode: (c) => (code = c), onDone: (j) => (done = j), onFail: () => {} });
emit("gl:event", { v: 1, ev: "pair_code", code: "K7QM-2XPA-9RTD", link: "https://app/#j=K7QM2XPA9RTD", seconds: 600 });
emit("gl:event", { v: 1, ev: "pair_done", name: "Phone" });
check("add device: code, link and the end by events", code && code.code === "K7QM-2XPA-9RTD" && done && done.name === "Phone");
// ---------------------------------------------------------------- data safety: space, 최근 삭제, backup
const recAns = (id) => REC.pairs.find((p) => p.req.id === id).ans;
check("space: all well after opening (asked with the library)", src.space().full === null && src.space().read_only === false && src.space().text === "", src.space());
const spaceQ = answers.get(keyOf({ cmd: "space" }));
spaceQ.unshift({ v: 1, ok: true, result: { full: { drive: "D:", what: "journal", need: 1048576, free: 0 }, read_only: false, unsaved: true, text: "D: full" } });
const nSpace = heard.filter((e) => e.t === "space").length;
emit("gl:event", { v: 1, ev: "notice", text: "D: full" });
await sleep(400);
check("a notice: space asked again, {t: space} to the screens, the drive and the unsaved change", heard.filter((e) => e.t === "space").length === nSpace + 1 && src.space().full.drive === "D:" && src.space().unsaved === true, src.space());
const rows = await src.recentlyDeleted();
check("최근 삭제: the dispatcher's rows (the picture deleted for good, 30 days left)", rows.length === 1 && rows[0].id === REC.ids[2] && rows[0].kind === "item" && rows[0].days_left === 30 && !rows[0].locked && rows[0].name, rows);
check("되살리기: the ids brought back", stable(await src.restoreDeleted([REC.ids[2]])) === stable([REC.ids[2]]));
check("지금 지우기: how many left this device's list", (await src.forgetDeleted([REC.ids[2]])) === 1);
check("by the surface's commands", ["recently_deleted", "restore_deleted", "forget_deleted"].every((c) => sent.some((e) => e.cmd === c)) && sent.find((e) => e.cmd === "restore_deleted").ids[0] === REC.ids[2]);
const b0 = recAns(46).result, b1 = recAns(49).result;
check("recorded backup: not set up, one archive and no backup → the warning, no archive unseen", b0.every === "off" && b0.last === null && typeof b0.archive_warning === "string" && b0.archive_warning && stable(b0.archives_unseen) === "[]", b0);
check("recorded backup: weekly, backed up and checked → no warning any more", b1.every === "weekly" && b1.last.ok && b1.last.checked >= 1 && b1.archive_warning === null, b1);
const setReq = REC.pairs.find((p) => p.req.cmd === "set_backup").req;
check("setBackup: {dest, every}", (await src.setBackup(setReq.dest, "weekly")).every === "weekly" && sent.some((e) => e.cmd === "set_backup" && e.dest === setReq.dest));
check("backupNow: the last result", (await src.backupNow()).ok === true);
const b = await src.backup();
check("backup(): the settings and the last result; backupState() keeps it", b && ["dest", "every", "last", "due", "archive_warning", "archives_unseen"].every((k) => k in b) && src.backupState() === b);
check("archives: this device, the archive; none unseen", src.archives().length === 1 && src.archives()[0].id === src.me().device && stable(src.unseenArchives()) === "[]");
check("missing originals: none", stable(await src.missingOriginals()) === "[]");
const dfReq = REC.pairs.find((p) => p.req.cmd === "disk_free").req;
const df = await src.call("disk_free", { dir: dfReq.dir });
check("disk_free: {dir} → {free} bytes; no set_role command any more", typeof df.free === "number" && sent.some((e) => e.cmd === "disk_free" && e.dir === dfReq.dir) && !REC.pairs.some((p) => p.req.cmd === "set_role"), df);
check("sync_status carries originals_missing {count, bytes, partial, locked, locked_receiving}", stable(recAns(28).result.originals_missing) === stable({ bytes: 0, count: 0, locked: 0, locked_receiving: false, partial: 0 }));
check("a member of its library (not a restored outsider)", src.member().outsider === false);
check("caps: backup on the desktop", src.caps.backup === true);
const unk = await src.call("nope").then(() => "ok", (e) => e.code);
check("an unknown command keeps its stable code", unk === "unknown_command", unk);
// Device list: one row per logical device, offline kept, only a user's
// 연결 끊기 hidden (a restored PC waiting to be admitted stays).
const putAnswer = (cmd, result) => answers.get(keyOf({ cmd })).unshift({ v: 1, ok: true, result });
putAnswer("devices", [
  { id: "desk-new", name: "Chrome · Windows", kind: "web", role: "cache", this: true, member: "me", connected: false, direct: null, sync: null, removed: false },
  { id: "desk-old", name: "My PC", kind: "desktop", role: "archive", this: false, member: "me", connected: false, direct: null, sync: null, removed: false },
  { id: "ph-old", name: "Phone", kind: "web", role: "cache", this: false, member: "phone", connected: false, direct: null, sync: null, removed: false },
  { id: "ph-new", name: "Phone", kind: "web", role: "cache", this: false, member: "phone", connected: true, direct: true, sync: "in_sync", removed: false },
  { id: "gone", name: "Lost PC", kind: "desktop", role: "archive", this: false, member: "gone", connected: false, direct: null, sync: null, removed: true },
  { id: "restored", name: "Restored PC", kind: "desktop", role: "archive", this: false, member: "outsider", connected: false, direct: null, sync: null, removed: false },
  { id: "pub", name: "Chrome · Windows", kind: "web", role: "cache", temp: 5, this: false, member: "pub", connected: false, direct: null, sync: null, removed: false },
]);
putAnswer("members", [
  { id: "me", name: "My PC", this: true },
  { id: "phone", name: "Phone", this: false },
  { id: "pub", name: "Chrome · Windows", this: false },
]);
putAnswer("member_state", { me: "me", following: false, waiting: false, removed_by: null, rekeying: null });
emit("gl:event", { v: 1, ev: "sync", status: { running: true, relay: "wss://r", peers: [], transfers: [] } });
await sleep(500);
const drows = src.devices();
check("device list: one self row, desktop despite the stale web record", drows.filter((d) => d.this).length === 1 && drows.find((d) => d.this).kind === "desktop" && drows.find((d) => d.this).name === "My PC", drows);
check("device list: a rotated member is one row and offline members stay", drows.filter((d) => d.member === "phone").length === 1 && drows.find((d) => d.member === "phone").connected, drows);
check("device list: only the disconnected member is hidden", !drows.some((d) => d.member === "gone") && drows.some((d) => d.member === "outsider"), drows);
check("device list: `temp` of the dispatcher's rows (0 without it)", drows.find((d) => d.member === "pub").temp === 5 && drows.find((d) => d.member === "phone").temp === 0, drows);
// Clips: `addClip` sends `add_clip` with the frame as base64 and gives back the item; `originalOf` follows `src`.
{
  const real = transport.call;
  const wireItem = (id, extra = {}) => ({ id, name: id, ext: "mp4", mime: "video/mp4", size: 5, tags: [], folders: [], file: true, has_thumb: true, ...extra });
  transport.call = async (env) => {
    sent.push(env);
    const ok = (result) => ({ v: 1, id: env.id, ok: true, result });
    if (env.cmd === "add_clip") return ok({ id: "clip1", existed: !!env.src.startsWith("again") });
    if (env.cmd === "item" && env.id === "clip1") return ok(wireItem("clip1", { file: false, clip: { src: "vid1", sch: "h", a: 3000, b: 8000 } }));
    if (env.cmd === "add_frame") return ok({ id: "frame1", existed: false });
    if (env.cmd === "item" && env.id === "frame1") return ok(wireItem("frame1", { ext: "png", mime: "image/png" }));
    if (env.cmd === "item" && env.id === "vid1") return ok(wireItem("vid1"));
    if (env.cmd === "original_of") return ok(env.id === "clip1" ? wireItem("vid1") : null);
    if (env.cmd === "clips_of") return ok({ count: 1, ids: ["clipX"] });
    if (env.cmd === "item" && env.id === "gone") return { v: 1, id: env.id, ok: false, code: "not_found", error: "no such item" };
    return real(env);
  };
  const frame = { thumb: { arrayBuffer: async () => new Uint8Array([1, 2, 3, 4]).buffer }, width: 160, height: 90, palette: [[1, 2, 3]], palette_w: [100] };
  const r = await src.addClip("vid1", 3000, 8000, frame);
  const env = sent.filter((e) => e.cmd === "add_clip").pop();
  check("addClip: the command carries the span and the frame as base64", env && env.src === "vid1" && env.a === 3000 && env.b === 8000 && env.preview.width === 160 && env.preview.data === "AQIDBA==" && JSON.stringify(env.preview.palette) === "[[1,2,3]]" && JSON.stringify(env.preview.palette_w) === "[100]", env);
  check("addClip: the answer has the new item (a clip, no original of its own)", r.id === "clip1" && r.existed === false && r.item && r.item.clip.a === 3000 && r.item.file === false && src.get("clip1") === r.item, r);
  await src.addClip("vid1", 3000, 8000, null);
  check("addClip: no frame, no `preview` field", !("preview" in sent.filter((e) => e.cmd === "add_clip").pop()));
  check("addClip: `existed` comes through", (await src.addClip("again1", 3000, 8000, null)).existed === true);
  const f = await src.addFrame("vid1", "vid1 0:03.2", new Blob([new Uint8Array([1, 2, 3, 4])]));
  const fenv = sent.filter((e) => e.cmd === "add_frame").pop();
  check("addFrame: the command carries the video, the name and the picture as base64; the answer has the new item", fenv && fenv.src === "vid1" && fenv.name === "vid1 0:03.2" && fenv.data === "AQIDBA==" && f.id === "frame1" && !f.existed && f.item && f.item.file && !f.item.clip, { fenv, f });
  const o = await src.originalOf(r.item);
  check("originalOf: the entry the core finds (`original_of`, by `src`, then by the content hash)", o && o.id === "vid1" && !o.clip && sent.some((e) => e.cmd === "original_of" && e.id === "clip1"), o);
  check("originalOf: null when it is gone", (await src.originalOf({ id: "orphan", clip: { src: "gone", a: 0, b: 1000 } })) === null);
  check("clipsOf: ids go as `ids`, null means the trash", JSON.stringify(await src.clipsOf(["vid1"])) === '["clipX"]' && sent.filter((e) => e.cmd === "clips_of").pop().ids[0] === "vid1" && (await src.clipsOf(null)) && sent.filter((e) => e.cmd === "clips_of").pop().trash === true);
  transport.call = real;
}
// What an event brings while everything is being asked for is newer than the answers that are on their way.
{
  const real = transport.call, before = src.folders().map((f) => f.id), n = sent.length;
  let answer = null;
  const held = new Promise((r) => { answer = r; });
  transport.call = async (env) => { const a = await real(env); if (env.cmd !== "status") await held; return a; };
  const loaded = src.loadAll();
  for (let i = 0; i < 200 && !sent.slice(n).some((e) => e.cmd === "folders"); i++) await sleep(5);
  emit("gl:event", { v: 1, ev: "library", rev: 99, items: [], folders: [{ id: "newer", name: "newer", parent: null, locked: false, open: false }] });
  answer();
  await loaded;
  transport.call = real;
  check("loading: folders that came meanwhile stay, the rest is as answered", !before.includes("newer") && stable(src.folders().map((f) => f.id)) === '["newer"]' && src.name() === "Recorded" && typeof src.counts().all === "number", src.folders());
}
emit("gl:event", { v: 1, ev: "closed" });
check("closed: not ready, the cache dropped", !src.ready() && !src.get(REC.ids[1]));

console.log(failed ? `\n${failed} FAILED` : "\nall passed");
process.exit(failed ? 1 : 0);
