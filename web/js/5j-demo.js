// The Go demo's content: `web/demo/demo.json` and the files it names, put into the demo scrapbook
// the way an added picture is (`uploadOne`: the browser makes the preview, the palette and the size). `fillDemo()` (1b-session.js)
// calls `demoFill()`. The build copies `web/demo/` to `/demo/`; the service worker does not pre-cache it (web/sw.js), so only
// a person who opens the demo downloads it.
//
//   demo.json: { v: 1, library?: TEXT, tags?: {key: TEXT}, folders: [{name: TEXT, key?, folders?: [...]}],
//                entries: [{file, name?: TEXT, folders?: [key], tags?: [key | text], star?, url?, note?: TEXT, trash?}],
//                boards: [{name: TEXT, folders?: [key], tags?, star?, items: ["f.jpg" | {file, x?, y?, w?}],
//                notes?: [{text: TEXT, x, y, w, size?}]}] }
//   TEXT is a string, or `{ko, en, ja, zh}`: the one of the language the demo is opened in (`LANG`; English, then Korean, when
//   that one is missing). That is how the scrapbook's name (`library`), folder names, tags, entry names and notes are in four
//   languages. A folder is named in `folders` by its `key` (default: its name when that is a string), keys are unique over the
//   whole tree. `tags` is a table of tag keys to TEXT; a tag of an entry or board that is a key of that table is that text, any
//   other string is the tag itself. A source's fields (title, artist, date, medium, class, address) have no places of their own:
//   the file that writes demo.json puts title in `name`, the address in `url`, artist, date and medium in `note`, the class in
//   `folders` and the century in `tags` (tools/demo-pack/pack.py does that for the NGA set).
//   Entries are added in this order and the first one is on top of the grid (each is "added" one second before the one after it).
//   A board's x, y, w and a note's size are pixels at 100%; items without a position stay where the core put them (a grid).
//   Entries first, then the boards (they name entries by file).
//
// The first entry is awaited (so the grid is not empty when the demo shows); the rest go on in the background, one `refreshLib`
// each, with a "n/N" pill (own element: `#demo-fill`). `DEMO.fill` records what happened (the test reads the time from it).

const DEMO_DIR = "/demo/";
const DEMO_MIME = { jpg: "image/jpeg", jpeg: "image/jpeg", png: "image/png", gif: "image/gif", webp: "image/webp", mp4: "video/mp4", m4v: "video/mp4", mov: "video/quicktime", webm: "video/webm" };

/** A TEXT of demo.json (see the top) in the language of this page. */
function demoText(v) {
  if (typeof v === "string") return v;
  return v[LANG] || v.en || v.ko || Object.values(v).find((x) => typeof x === "string") || "";
}
const demoIsText = (v) => (typeof v === "string" && v.trim() !== "") || (!!v && typeof v === "object" && !Array.isArray(v) && Object.values(v).length > 0 && Object.entries(v).every(([k, x]) => ["ko", "en", "ja", "zh"].includes(k) && typeof x === "string" && x.trim() !== ""));

/** demo.json checked for its shape; the first thing wrong is thrown as an Error (this is data the repository ships, so a developer reads it). */
function demoSpec(raw) {
  const bad = (what) => { throw new Error("demo.json: " + what); };
  if (!raw || raw.v !== 1) bad("v must be 1");
  if (raw.library != null && !demoIsText(raw.library)) bad("library is a text");
  const tagTable = raw.tags || {};
  for (const [k, v] of Object.entries(tagTable)) if (!demoIsText(v)) bad("tag " + k + " is a text");
  const keys = new Set();
  const walk = (list) => {
    for (const f of list || []) {
      if (!f || !demoIsText(f.name)) bad("a folder needs a name (a text)");
      const k = f.key || (typeof f.name === "string" ? f.name : "");
      if (!k) bad("a folder with a name in several languages needs a key");
      if (keys.has(k)) bad("folder key " + k + " twice");
      keys.add(k);
      walk(f.folders);
    }
  };
  walk(raw.folders);
  const tagsOk = (who, tags) => { for (const g of tags || []) if (typeof g !== "string" || !g.trim()) bad(who + ": a tag is a string"); };
  const files = new Set();
  if (!Array.isArray(raw.entries) || !raw.entries.length) bad("entries must be a list");
  for (const e of raw.entries) {
    if (!e || typeof e.file !== "string" || !e.file || e.file.includes("/")) bad("an entry needs a file name");
    if (files.has(e.file)) bad("entry " + e.file + " twice");
    files.add(e.file);
    if (e.name != null && !demoIsText(e.name)) bad(e.file + ": name is a text");
    if (e.note != null && !demoIsText(e.note)) bad(e.file + ": note is a text");
    for (const k of e.folders || []) if (!keys.has(k)) bad(e.file + ": no folder " + k);
    tagsOk(e.file, e.tags);
    if (e.star != null && !(e.star >= 0 && e.star <= 5)) bad(e.file + ": star is 0-5");
  }
  for (const b of raw.boards || []) {
    if (!b || !demoIsText(b.name)) bad("a board needs a name (a text)");
    const who = demoText(b.name);
    for (const k of b.folders || []) if (!keys.has(k)) bad(who + ": no folder " + k);
    tagsOk(who, b.tags);
    const live = (b.items || []).map((i) => (typeof i === "string" ? i : i && i.file));
    if (!live.length) bad(who + ": no items");
    for (const f of live) if (!files.has(f)) bad(who + ": no entry " + f);
    for (const f of live) if ((raw.entries.find((e) => e.file === f) || {}).trash) bad(who + ": " + f + " is in the trash");
    for (const n of b.notes || []) if (!demoIsText(n.text)) bad(who + ": a note's text is a text");
  }
  return raw;
}

/** Create the folder tree; the folder ids by key. */
async function demoFolders(list, parent, out) {
  for (const f of list || []) {
    const k = f.key || f.name;
    out.set(k, (await createFolder(demoText(f.name), parent)).id);
    await demoFolders(f.folders, out.get(k), out);
  }
  return out;
}

/** The pill "데모 준비 중… n/N" (own element: the screen's files are not touched). */
function demoProgress(total) {
  const el = document.createElement("div");
  el.id = "demo-fill";
  el.className = "demo-fill";
  el.setAttribute("role", "status");
  el.innerHTML = `<span></span><div class="progress"><div></div></div>`;
  document.body.append(el);
  const paint = (n) => {
    el.firstChild.textContent = t("데모 준비 중… {0}/{1}", n, total);
    el.lastChild.firstChild.style.width = (total ? (n / total) * 100 : 0) + "%";
  };
  paint(0);
  return { step: paint, close() { el.classList.add("done"); setTimeout(() => el.remove(), 400); } };
}

/** One board: its entries (ids by file), the placed ones and the notes. */
async function demoBoard(b, idOf, folderOf, tagOf) {
  const items = b.items.map((i) => (typeof i === "string" ? { file: i } : i));
  const id = await newBoard(demoText(b.name), b.folders && b.folders.length ? folderOf.get(b.folders[0]) : null, items.map((i) => idOf.get(i.file)));
  const rest = (b.folders || []).slice(1).map((p) => folderOf.get(p));
  const patch = {};
  if (rest.length) patch.add_folders = rest;
  if (b.tags && b.tags.length) patch.add_tags = b.tags.map(tagOf);
  if (b.star) patch.star = b.star;
  if (Object.keys(patch).length) await editItems([id], patch);
  const put = {};
  const c = await boardContentOf(id);
  const at = new Map(items.map((i) => [idOf.get(i.file), i]));
  for (const [eid, e] of Object.entries(c.elements)) {
    const want = at.get(e.src);
    if (!want || want.x == null || want.y == null) continue;
    put[eid] = { ...e, x: boardCoord(want.x * BOARD_UNIT), y: boardCoord(want.y * BOARD_UNIT), ...(want.w ? { w: want.w * BOARD_UNIT } : {}) };
  }
  let z = boardAddTop(Object.values(c.elements));
  for (const n of b.notes || []) {
    z = z ? boardZAbove(z) : "a0";
    put[boardAddId()] = { t: "txt", text: demoText(n.text), x: boardCoord(n.x * BOARD_UNIT), y: boardCoord(n.y * BOARD_UNIT), w: n.w * BOARD_UNIT, size: Math.round((n.size || 28) * BOARD_UNIT), z };
  }
  if (Object.keys(put).length) await editBoard(id, put, []);
  return id;
}

/**
 * Fill the demo scrapbook from demo.json. Returns when the folders and the first entry are in; the rest is added in the
 * background (`DEMO.fill.finished` resolves when it is all done: entries, then boards). A demo.json that cannot be had leaves
 * the demo empty, with a notice: a person can still add pictures of their own.
 */
async function demoFill() {
  const store = L.store, t0 = performance.now();
  let spec;
  try {
    const res = await fetch(DEMO_DIR + "demo.json", { cache: "no-cache" });
    if (!res.ok) throw new Error("HTTP " + res.status);
    spec = demoSpec(await res.json());
  } catch (e) {
    console.warn("demo content", e);
    sessionNotice(t("데모 내용을 받지 못했습니다"));
    DEMO.fill = { total: 0, n: 0, failed: 0, first: 0, ms: 0, done: true, finished: Promise.resolve(), error: String(e && e.message || e) };
    return;
  }
  const total = spec.entries.length;
  const fill = DEMO.fill = { total, n: 0, failed: 0, first: 0, ms: 0, done: false, finished: null };
  const alive = () => L.demo && L.store === store; // the demo ended while this ran: stop
  const folderOf = await demoFolders(spec.folders, null, new Map());
  const tagOf = (g) => (spec.tags && spec.tags[g] != null ? demoText(spec.tags[g]) : g);
  if (spec.library) await renameLibrary(demoText(spec.library));
  const bar = demoProgress(total);
  const idOf = new Map();
  const fetchFile = (e) => fetch(DEMO_DIR + e.file).then((r) => { if (!r.ok) throw new Error(e.file + ": HTTP " + r.status); return r.blob(); });
  const base = Date.now();
  const run = async (first) => {
    let next = fetchFile(spec.entries[0]);
    next.catch(() => {}); // (handled where it is awaited)
    for (let i = 0; i < total && alive(); i++) {
      const e = spec.entries[i];
      const pending = next;
      next = i + 1 < total ? fetchFile(spec.entries[i + 1]) : null;
      if (next) next.catch(() => {});
      try {
        const blob = await pending;
        const ext = e.file.slice(e.file.lastIndexOf(".") + 1).toLowerCase();
        const file = new File([blob], e.file, { type: DEMO_MIME[ext] || blob.type });
        const id = await uploadOne(file, { name: e.name == null ? undefined : demoText(e.name), folders: (e.folders || []).map((k) => folderOf.get(k)), tags: (e.tags || []).map(tagOf), url: e.url || "", annotation: e.note == null ? "" : demoText(e.note), added: base - i * 1000 });
        idOf.set(e.file, id);
        const patch = {};
        if (e.star) patch.star = e.star;
        if (e.trash) patch.trash = true;
        if (Object.keys(patch).length) await editItems([id], patch);
      } catch (err) {
        console.warn("demo entry", e.file, err);
        fill.failed++;
      }
      fill.n = i + 1;
      bar.step(fill.n);
      await refreshLib();
      if (i === 0) { fill.first = Math.round(performance.now() - t0); first(); }
    }
    if (alive()) {
      for (const b of spec.boards || []) {
        try { if (b.items.every((i) => idOf.has(typeof i === "string" ? i : i.file))) await demoBoard(b, idOf, folderOf, tagOf); else fill.failed++; }
        catch (err) { console.warn("demo board", b.name, err); fill.failed++; }
      }
    }
    fill.ms = Math.round(performance.now() - t0);
    fill.done = true;
    bar.close();
    if (fill.failed && alive()) toast(t("{0}개는 올리지 못했습니다", fill.failed), "err");
  };
  // The caller waits for the first entry (`first()`); the rest runs on its own.
  const firstIn = new Promise((first) => {
    fill.finished = run(first).catch((err) => { console.warn("demo fill", err); fill.done = true; bar.close(); }).finally(first);
  });
  await firstIn;
}
