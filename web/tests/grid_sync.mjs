// A change of the list on screen (an item from another device, an edit) keeps the grid and its cards:
// no flash, the cards travel to their new places, new ones come in with their picture. A resize, a view change
// and reduced motion place everything at once.
// Headless Edge, two runs: Gleanash Go (a real library; every library event there is `full`) and the desktop
// layout with a fake `window.__TAURI__` (incremental events, the "originals are coming" band).
//   node web/tests/grid_sync.mjs [path/to/msedge.exe] [--port N] [--dist dir]
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const arg = (k) => { const i = argv.indexOf("--" + k); return i >= 0 ? argv[i + 1] : ""; };
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const PORT = +arg("port") || 0;
let fails = 0;
const check = (ok, what, got) => {
  console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 600)));
  if (!ok) fails++;
  return ok;
};

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-gridsync-"));
const DIST = arg("dist") || path.join(tmp, "dist");
if (!arg("dist")) {
  const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${DIST}`], { encoding: "utf8" });
  if (r.status !== 0) { console.error(r.stderr || r.stdout); process.exit(1); }
}
const srv = await serveDist(DIST, PORT);

// In the page: watch what happens to the grid and its cards from now on. A class that came and went between two
// looks is still seen (the old value of every change).
const WATCH = `(() => {
  if (window.__mo) window.__mo.disconnect();
  const c = document.querySelector("#content"), g = document.querySelector("#grid");
  const cards = new Map([...(g ? g.querySelectorAll(".card") : [])].filter((x) => x.style.display !== "none").map((x) => [x.dataset.id, x]));
  const w = window.__w = { g, cards, gridGone: false, tween: false, ld: new Set(), mv: new Set(), coming: new Set(), going: new Set() };
  window.__mo = new MutationObserver((recs) => {
    for (const r of recs) {
      if (r.type === "childList") { if (g && [...r.removedNodes].includes(g)) w.gridGone = true; continue; }
      const t = r.target, was = (r.oldValue || "") + " " + t.className, has = (k) => was.split(/\\s+/).includes(k);
      if (t.id === "grid") { if (has("tween")) w.tween = true; continue; }
      if (!t.classList.contains("card")) continue;
      const id = t.dataset.id;
      if (has("ld") && cards.get(id) === t) w.ld.add(id);
      for (const k of ["mv", "coming", "going"]) if (has(k)) w[k].add(id);
    }
  });
  window.__mo.observe(c, { subtree: true, childList: true, attributes: true, attributeFilter: ["class"], attributeOldValue: true });
  return true;
})()`;
const SEEN = `(() => {
  const w = window.__w, g = document.querySelector("#grid");
  const now = new Map([...g.querySelectorAll(".card")].filter((x) => x.style.display !== "none").map((x) => [x.dataset.id, x]));
  let same = 0, other = 0;
  for (const [id, n] of w.cards) { if (!now.has(id)) continue; if (now.get(id) === n) same++; else other++; }
  return { sameGrid: g === w.g, gridGone: w.gridGone, same, other, tween: w.tween, ld: [...w.ld], mv: w.mv.size, coming: [...w.coming], going: [...w.going],
    left: g.querySelectorAll(".card.coming, .card.going, .card.mv").length + (g.classList.contains("tween") ? 1 : 0) };
})()`;
// Every card in view sits where the layout says (the tween ended where it should).
const IN_PLACE = `(() => [...document.querySelectorAll("#grid .card")].filter((c) => c.style.display !== "none").every((c) => {
  const i = S.list.findIndex((x) => x.id === c.dataset.id), p = pos[i];
  return !!p && Math.abs(c.offsetLeft - p.x) < 2 && Math.abs(c.offsetTop - p.y) < 2 && Math.abs(c.offsetHeight - p.h) < 2;
}))()`;

async function phone() {
  console.log("Gleanash Go (phone)");
  const br = await browser({ exe: EXE, profile: path.join(tmp, "phone"), base: srv.base });
  try {
    const t = await br.tab();
    await t.s("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
    await t.s("Page.bringToFront");
    await t.go("/");
    check(await t.until(`!!document.querySelector("#w-create")`, 20000), "the first screen is up");
    await t.js(`createLibrary("grid sync", "grid password 1")`);
    check(await t.until(`!!L.store && !!S.lib`, 40000), "the library is made");
    await t.js("enterLibrary()");
    check(await t.until(`!!document.querySelector("#fab")`, 20000), "the phone shell is up");
    await t.js(`window.__add = async (names) => {
      const files = [];
      for (const [k, name] of names.entries()) {
        const i = name.length * 7 + name.charCodeAt(name.length - 1) + k;
        const cv = document.createElement("canvas"); cv.width = 200; cv.height = 140 + (i % 5) * 50; const g = cv.getContext("2d");
        g.fillStyle = "hsl(" + (i * 53 % 360) + ",70%,45%)"; g.fillRect(0, 0, cv.width, cv.height); g.fillStyle = "#fff"; g.font = "30px sans-serif"; g.fillText(name, 10, 40);
        files.push(new File([await new Promise((r) => cv.toBlob(r, "image/png"))], name + ".png", { type: "image/png" }));
      }
      // The data source's add and reload, without the upload sheets: the screen hears it as it hears a sync.
      for (const f of files) await DS.addFile(f, { folders: [], tags: [] });
      await DS.reload();
      return S.lib.items.length;
    }`);
    const card = (id) => `document.querySelector('#grid .card[data-id="${id}"]')`;
    const newest = () => t.js(`S.list[0].id`);
    const settled = async () => {
      await t.until(`!document.querySelector("#grid.tween, #grid .card.coming, #grid .card.going, #grid .card.ld")`, 8000);
      await wait(400);
    };

    // The first picture of an empty library.
    await t.js(`(() => { window.__first = false; new MutationObserver(() => { if (document.querySelector("#grid .card.coming")) window.__first = true; }).observe(document.querySelector("#content"), { subtree: true, childList: true, attributes: true }); })()`);
    await t.js(`__add(["first"])`);
    await settled();
    check(await t.js(`__first`), "the first picture of an empty library comes in (not popped in as a grey box)");
    await t.js(`__add(Array.from({ length: 23 }, (_, i) => "pic" + i))`);
    await settled();

    // A new picture arrives while the grid is looked at.
    await t.js(WATCH);
    await t.js(`__add(["arrived"])`);
    const id = await newest();
    check(await t.until(`!!${card(id)} && !${card(id)}.classList.contains("coming") && ${card(id)}.querySelector("img").naturalWidth > 0`, 8000), "the new picture is on screen with its preview");
    await settled();
    let s = await t.js(SEEN);
    check(s.sameGrid && !s.gridGone, "the grid element is not drawn anew", s);
    check(s.same > 5 && s.other === 0, "the cards that were there are the same nodes", s);
    check(s.ld.length === 0, "no card that was there loses its picture (no flash)", s);
    check(s.tween && s.mv > 3, "the cards travel to their new places", s);
    check(s.coming.includes(id) && s.coming.length === 1, "only the new card comes in unseen first", s);
    check(s.left === 0 && (await t.js(IN_PLACE)), "after the tween every card is at its place, no class left", s);

    // Scrolled: the place stays.
    await t.js(`window.scrollTo(0, 300)`);
    await wait(500);
    const y = await t.js(`window.scrollY`);
    await t.js(WATCH);
    await t.js(`__add(["scrolled-add"])`);
    await settled();
    s = await t.js(SEEN);
    check(y === 300 && Math.abs((await t.js(`window.scrollY`)) - y) < 2 && s.sameGrid && s.ld.length === 0, "a scrolled grid keeps its scroll position", { y, now: await t.js(`window.scrollY`), s });
    await t.js(`window.scrollTo(0, 0)`);
    await wait(400);

    // A picture goes (trashed, or on another device): it fades out, the others close up.
    await t.js(WATCH);
    const gone = await newest();
    await t.js(`(() => { S.sel = new Set([${JSON.stringify(gone)}]); batch("trash", {}, "ok"); })()`);
    check(await t.until(`!S.list.some((x) => x.id === ${JSON.stringify(gone)})`, 8000), "the item left the list");
    await settled();
    s = await t.js(SEEN);
    check(s.sameGrid && s.going.includes(gone) && !(await t.js(`!!${card(gone)} && ${card(gone)}.style.display !== "none"`)), "a gone card fades out and is not left behind", s);
    check(s.mv > 3 && s.ld.length === 0 && s.left === 0 && (await t.js(IN_PLACE)), "the others move up without a flash", s);

    // The same entry's preview again (the desktop's "blob" event): the picture stays on.
    const again = await newest();
    await t.js(WATCH);
    await t.js(`reloadThumb(${JSON.stringify(again)})`);
    await wait(500);
    s = await t.js(SEEN);
    check(s.ld.length === 0, "reading a card's preview again does not blank it", s);

    // A card re-used for an entry whose preview is not on this device yet (it comes from a peer) shows no
    // other entry's picture: it stays empty until that preview is in.
    const reused = await t.js(`(async () => {
      const id = ${JSON.stringify(again)}, n = nodes.get(id), it = entryOf(id), img = n && n.querySelector("img");
      if (!img || !(img.naturalWidth > 0)) return "no picture on the card to start with";
      const was = DS.thumb;
      DS.thumb = () => Promise.resolve(null);
      try {
        fillCard(n, { ...it, id: "gl281-not-here" });
        await new Promise((r) => setTimeout(r, 300));
        return !img.hasAttribute("src") && img.naturalWidth === 0 && !n.classList.contains("ld") ? true : { src: img.getAttribute("src"), w: img.naturalWidth, ld: n.classList.contains("ld") };
      } finally { DS.thumb = was; fillCard(n, it); }
    })()`);
    check(reused === true, "a re-used card whose new entry has no preview here shows no other picture", reused);
    check(await t.until(`${card(again)}.querySelector("img").naturalWidth > 0 && !${card(again)}.classList.contains("ld")`, 8000), "and the card's own picture comes back");

    // A merged entry (shown under another id now): the card is kept for it.
    check(await t.js(`(() => { const n = ${card(again)}; rekeyCard(${JSON.stringify(again)}, "x-new"); const ok = nodes.get("x-new") === n && !nodes.has(${JSON.stringify(again)}) && n.dataset.id === "x-new"; rekeyCard("x-new", ${JSON.stringify(again)}); return ok; })()`), "an entry shown under another id keeps its card");

    // At once: another width, another view, the selection.
    await t.js(WATCH);
    await t.s("Emulation.setDeviceMetricsOverride", { width: 700, height: 844, deviceScaleFactor: 2, mobile: true });
    await wait(600);
    s = await t.js(SEEN);
    check(!s.tween && s.mv === 0 && s.coming.length === 0 && (await t.js(IN_PLACE)), "a resize places the cards at once", s);
    await t.s("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
    await wait(600);
    await t.js(WATCH);
    await t.js(`beginSelecting(); refresh()`);
    await wait(500);
    s = await t.js(SEEN);
    check(s.sameGrid && !s.tween && s.mv === 0 && s.ld.length === 0, "starting the selection keeps the grid and moves nothing", s);
    await t.js(`setSelecting(false)`);
    await wait(600);
    await t.js(`(() => { window.__old = document.querySelector("#grid"); setView("untagged"); })()`);
    await wait(100);
    check(await t.js(`document.querySelector("#grid") !== __old && !document.querySelector("#grid.tween, #grid .card.mv, #grid .card.coming")`), "another view is a new grid, placed at once");
    await settled();

    // Reduced motion: the same, without any movement.
    await t.s("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "reduce" }] });
    await t.js(WATCH);
    await t.js(`__add(["still"])`);
    const still = await newest();
    check(await t.until(`!!${card(still)} && ${card(still)}.querySelector("img").naturalWidth > 0`, 8000), "reduced motion: the new picture shows");
    await settled();
    s = await t.js(SEEN);
    check(s.sameGrid && !s.tween && s.mv === 0 && s.coming.length === 0 && s.going.length === 0 && s.ld.length === 0, "reduced motion: no movement and no fade, still no redraw", s);
    if (t.errors.length) check(false, "no page errors", t.errors.slice(0, 3));
  } finally {
    await br.close();
  }
}

// ---------------------------------------------------- the desktop layout over a fake shell
const ITEMS = Array.from({ length: 40 }, (_, i) => ({
  id: "demo" + String(i).padStart(2, "0"), name: "picture_" + i, ext: "jpg", mime: "image/jpeg", size: 400000, width: 1600, height: 900 + (i % 4) * 250,
  tags: [], folders: [], annotation: "", url: "", star: 0, palette: [],
  added: 1763000000000 - i * 1000, modified: 1763000000000 - i * 1000, deleted: false, has_thumb: true, members: [], file: true,
}));
const TRANSPORT = `
window.__items = ${JSON.stringify(ITEMS)};
const listeners = {};
window.__fire = (ev) => { for (const f of listeners["gl:event"] || []) f({ payload: ev }); };
window.__TAURI__ = {
  core: {
    invoke: async (cmd, payload) => {
      if (cmd !== "gl") return { maximized: false, on_top: false, focused: true, demo: false };
      const env = JSON.parse(new TextDecoder().decode(payload));
      const answer = () => {
        const n = window.__items.length;
        switch (env.cmd) {
          case "status": return { state: "open", name: "내 스크랩북", demo: false };
          case "folders": return [];
          case "counts": return { all: n, uncat: n, untagged: n, trash: 0, tags: [], exts: [["jpg", n]], folders: {} };
          case "info": return { device: "DESKTOP", dir: "C:\\\\Pictures\\\\Gleanash", hidden: 0, broken: 0, needs_key: [] };
          case "sync_status": return { relay: true, running: true, role: "archive", local_only: 0, wanted: 0, parked: 0, error: "", diverged: false, transfers: [], peers: [] };
          case "settings": return { lang: "ko", relay: "", keep_running: true, dpapi: true, remember_key: true, direct: true };
          case "space": return { full: null, read_only: false, unsaved: false, text: "" };
          case "devices": case "members": case "recently_deleted": case "missing_originals": return [];
          case "member_state": return { me: "m1" };
          case "backup": return { dest: "", every: "off", last: null, archives_unseen: [] };
          case "disk_free": return { free: 1e12 };
          case "list": return { rev: 1, total: n, offset: 0, items: window.__items };
          default: return null;
        }
      };
      return new TextEncoder().encode(JSON.stringify({ v: 1, id: env.id, ok: true, result: answer() }));
    },
  },
  event: { listen: async (name, fn) => { (listeners[name] = listeners[name] || []).push(fn); return () => {}; } },
};
`;

async function desktop() {
  console.log("desktop layout");
  const br = await browser({ exe: EXE, profile: path.join(tmp, "desk"), base: srv.base });
  try {
    const t = await br.tab();
    await t.s("Emulation.setDeviceMetricsOverride", { width: 1200, height: 700, deviceScaleFactor: 1, mobile: false });
    await t.s("Page.addScriptToEvaluateOnNewDocument", { source: TRANSPORT });
    await t.go("/");
    if (!check(await t.until(`document.querySelectorAll("#grid .card").length >= 8`, 30000), "the desktop grid is up", t.errors.concat(t.logs).slice(-4))) return;
    await wait(800);
    const settled = async () => { await t.until(`!document.querySelector("#grid.tween, #grid .card.coming, #grid .card.going")`, 8000); await wait(400); };
    await settled();
    const sc = `document.querySelector("#main")`;
    await t.js(`${sc}.scrollTop = 200`);
    await wait(400);

    // An item from another device: an incremental library event, then the list asked again.
    await t.js(WATCH);
    await t.js(`(() => { const x = { ...__items[0], id: "remote1", name: "from_the_phone", added: 1763000100000 }; __items = [x, ...__items]; __fire({ ev: "library", full: false, rev: 2, items: [x], removed: [] }); })()`);
    check(await t.until(`S.list.length === 41 && !!document.querySelector('#grid .card[data-id="remote1"]') || S.list[0].id === "remote1"`, 8000), "the item is in the list");
    await wait(300);
    await t.js(`${sc}.scrollTop = 200`);
    await settled();
    let s = await t.js(SEEN);
    check(s.sameGrid && !s.gridGone && s.same > 5 && s.other === 0 && s.ld.length === 0, "the grid and its cards stay", s);
    check(s.tween && s.mv > 3, "the cards travel", s);
    check((await t.js(`${sc}.scrollTop`)) === 200, "the scroll position stays");

    // At the top the new card waits for its preview (none comes here: shown as it is after a while).
    await t.js(`${sc}.scrollTop = 0`);
    await wait(400);
    await t.js(`(() => { const x = { ...__items[0], id: "remote2", name: "from_the_phone_2", added: 1763000200000 }; __items = [x, ...__items]; __fire({ ev: "library", full: false, rev: 3, items: [x], removed: [] }); })()`);
    check(await t.until(`!!document.querySelector('#grid .card.coming[data-id="remote2"]')`, 3000), "a new card is unseen while its preview is not there");
    check(await t.until(`!!document.querySelector('#grid .card[data-id="remote2"]:not(.coming)')`, 8000), "and is shown in the end");
    await settled();

    // The "originals are coming" band (the desktop's refresh()): the grid is not drawn anew, scrolled cards stay put.
    const status = (missing) => `__fire({ ev: "sync", status: { relay: true, running: true, role: "archive", local_only: 0, wanted: ${missing}, parked: 0, error: "", diverged: false, transfers: [], peers: [], originals_missing: { count: ${missing}, bytes: ${missing * 1000000} } } })`;
    await t.js(`${sc}.scrollTop = 200`);
    await wait(400);
    const where = `(() => { const c = [...document.querySelectorAll("#grid .card")].find((c) => c.dataset.id === window.__ref); return Math.round(c.getBoundingClientRect().top); })()`;
    await t.js(`window.__ref = [...document.querySelectorAll("#grid .card")].find((c) => c.style.display !== "none" && c.getBoundingClientRect().top > 100).dataset.id`);
    const top0 = await t.js(where);
    await t.js(WATCH);
    await t.js(status(1));
    check(await t.until(`!!document.querySelector("#d-orig")`, 8000), "the band is up");
    await wait(600);
    s = await t.js(SEEN);
    check(s.sameGrid && !s.gridGone && s.other === 0 && s.ld.length === 0, "the band does not redraw the grid", s);
    check(Math.abs((await t.js(where)) - top0) <= 1, "scrolled: the pictures stay where they are when the band comes", [top0, await t.js(where)]);
    await t.js(status(0));
    check(await t.until(`!document.querySelector("#d-orig")`, 8000), "the band goes");
    await wait(600);
    s = await t.js(SEEN);
    check(s.sameGrid && !s.gridGone && s.ld.length === 0 && Math.abs((await t.js(where)) - top0) <= 1, "and neither when it goes", [top0, await t.js(where), s]);

    // A full event (the model was read anew) keeps the grid too.
    await t.js(WATCH);
    await t.js(`__fire({ ev: "library", full: true, rev: 4, items: [], removed: [] })`);
    await wait(800);
    s = await t.js(SEEN);
    check(s.sameGrid && !s.gridGone && s.ld.length === 0 && s.mv === 0, "a full event with the same list moves and redraws nothing", s);

    // Another thumbnail size is placed at once.
    await t.js(WATCH);
    await t.js(`(() => { S.size = S.size === 2 ? 1 : 2; layoutGrid(); })()`);
    await wait(300);
    s = await t.js(SEEN);
    check(!s.tween && s.mv === 0 && s.coming.length === 0 && (await t.js(IN_PLACE)), "another thumbnail size places the cards at once", s);
    if (t.errors.length) check(false, "no page errors", t.errors.slice(0, 3));
  } finally {
    await br.close();
  }
}

try {
  await phone();
  await desktop();
} catch (e) {
  console.error(e);
  fails++;
} finally {
  srv.close();
  await wait(300);
  await rmrf(tmp);
}
console.log(fails ? `\n${fails} FAILED` : "\nall passed");
process.exit(fails ? 1 : 0);
