// Mood board thumbnails (web/js/8c-board-thumb.js), in real headless Edge at a
// phone's width, the app as deployed (core.wasm in the page, a real library).
//  1. a board's card shows its bounding box drawn from the items' previews (long side 640 px); the picture is kept
//     sealed in this device's store with the previews, and the sync engine is not told of it
//  2. nothing is drawn again while `rev` and what the elements show are the same: another item's change, a reload
//  3. an edit here, and an edit of another session (a second tab) once it arrived, draw the card again (not while the
//     board screen covers it); the info sheet
//     has the same picture
//  4. an element under 24 px takes no preview (a cell of its first colour); so does one whose preview is not here, and
//     it is drawn again when the preview comes (as the sync engine reports it), also when it came while the
//     card was being brought up to date
//  5. a locked item with the lock closed is a grey cell: at once when the lock closes, after a reload, and the picture
//     drawn while it was open does not open any more
//  Screenshots: `--shots=<dir>`.
//
//   node web/tests/board_thumb.mjs [browser.exe] [--shots=dir]
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const SHOTS = (argv.find((a) => a.startsWith("--shots=")) || "").slice(8);
if (SHOTS) fs.mkdirSync(SHOTS, { recursive: true });
const PW = "board thumb password";
const J = JSON.stringify;
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 700))); if (!ok) fails++; return ok; };

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-bthumb-"));
const OUT = path.join(tmp, "dist");
const built = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${OUT}`], { encoding: "utf8" });
if (built.status !== 0) { console.error(built.stderr); process.exit(1); }

/** Helpers in the page: a flat picture with a white square in the middle; the colour of a board point in a card's picture. */
const HELPERS = `
window.__draw = async (colour, w, h) => {
  const cv = document.createElement("canvas"); cv.width = w; cv.height = h;
  const g = cv.getContext("2d");
  g.fillStyle = colour; g.fillRect(0, 0, w, h);
  g.fillStyle = "#fff"; g.fillRect(w * .4, h * .4, w * .2, h * .2);
  return new Promise((r) => cv.toBlob(r, "image/jpeg", .92));
};
window.__img = (id) => document.querySelector('#content .card[data-id="' + id + '"] .bthumb img');
/** The colour at the world point (x, y) px (board units / 10) of board \`id\`'s card picture, whose box is bw x bh from (0,0). */
window.__at = async (id, x, y, bw, bh) => {
  const img = __img(id);
  if (!img) return null;
  await img.decode();
  const cv = document.createElement("canvas"); cv.width = img.naturalWidth; cv.height = img.naturalHeight;
  const g = cv.getContext("2d"); g.drawImage(img, 0, 0);
  const s = (BT_SIDE - 2 * BT_PAD) / Math.max(bw, bh);
  const [r, gr, b] = g.getImageData(Math.round(cv.width / 2 + (x - bw / 2) * s), Math.round(cv.height / 2 + (y - bh / 2) * s), 1, 1).data;
  const is = (R, G, B) => Math.abs(r - R) < 28 && Math.abs(gr - G) < 28 && Math.abs(b - B) < 28;
  for (const [name, R, G, B] of [["red", 200, 30, 30], ["green", 30, 160, 40], ["blue", 30, 60, 210], ["yellow", 230, 200, 20], ["pink", 210, 40, 160], ["white", 255, 255, 255], ["cell", 43, 46, 52], ["ground", 20, 22, 26]]) if (is(R, G, B)) return name;
  return r + "," + gr + "," + b;
};
window.__quiet = async () => { do { await new Promise((r) => setTimeout(r, 400)); } while (BT.running || BT.queue.length); return true; };
true`;
const COLOURS = { red: "rgb(200,30,30)", green: "rgb(30,160,40)", blue: "rgb(30,60,210)", yellow: "rgb(230,200,20)", pink: "rgb(210,40,160)" };

const srv = await serveDist(OUT);
const profile = fs.mkdtempSync(path.join(tmp, "profile-"));
const br = await browser({ exe: EXE, profile, base: srv.base });

try {
  const a = await br.tab();
  const shot = async (name) => {
    if (!SHOTS) return;
    await a.js(`(() => { const t = document.querySelector("#toast"); if (t) t.classList.remove("show"); return true; })()`);
    await wait(450);
    const r = await a.s("Page.captureScreenshot", { format: "png" });
    fs.writeFileSync(path.join(SHOTS, name + ".png"), Buffer.from(r.result.data, "base64"));
  };
  await a.s("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 1, mobile: false });
  await a.go("/");
  check(await a.until(`!!document.querySelector("#w-create")`), "first screen");
  await a.js(`document.querySelector("#w-create").click()`);
  await a.js(`document.querySelector("#lib-name").value = "보드"; document.querySelector("#pw").value = ${J(PW)}; document.querySelector("#pw2").value = ${J(PW)}; document.querySelector("#lb").click()`);
  check(await a.until(`!!document.querySelector("#fab")`, 60000), "library created");
  await a.js(HELPERS);

  const ids = await a.js(`(async () => {
    const out = {};
    for (const [name, colour] of Object.entries(${J(COLOURS)})) {
      const file = new File([await __draw(colour, 800, 600)], name + ".jpg", { type: "image/jpeg" });
      out[name] = await addLocalFile(file, {}, await makePreview(file));
    }
    await refreshLib();
    out.board = await DS.boardNew("색 보드", null, []);
    // Two pictures side by side: a box of 800 x 300 world px.
    await DS.boardEdit(out.board, { left: { t: "img", src: out.red, x: 0, y: 0, w: 4000, ar: 7500, z: "a1" }, right: { t: "img", src: out.green, x: 4000, y: 0, w: 4000, ar: 7500, z: "a2" } }, []);
    await refreshLib();
    return out;
  })()`);
  check(ids && ids.board, "five pictures and a board of two", ids);
  const B = J(ids.board);
  /** The colours at the two pictures (beside their white squares). */
  const two = () => a.js(`(async () => [await __at(${B}, 60, 60, 800, 300), await __at(${B}, 460, 60, 800, 300)])()`);
  const shows = async (want, what, ms = 20000) => {
    const ok = await a.until(`(async () => (await __at(${B}, 60, 60, 800, 300)) === ${J(want[0])} && (await __at(${B}, 460, 60, 800, 300)) === ${J(want[1])})()`, ms);
    return check(ok, what, ok ? undefined : await two());
  };

  // ---------------------------------------------------------------- 1. drawn and kept
  console.log("1: the card's picture");
  await a.js(`S.view = "all"; S.sort = "added"; refresh(); true`);
  await shows(["red", "green"], "the card shows the board: the left picture, the right one");
  const size = await a.js(`({ w: __img(${B}).naturalWidth, h: __img(${B}).naturalHeight, badge: ((b) => b.querySelector("svg").dataset.i + " " + b.textContent)(__img(${B}).closest(".card").querySelector(".badge")), ph: !!__img(${B}).closest(".card").querySelector(".ph"), drawn: BT.drawn })`);
  check(size.w === 640 && size.h === 250 && size.badge === "board 보드 · 2" && !size.ph && size.drawn === 1, "long side 640, the badge over it, drawn once", size);
  await a.js(`__quiet()`);
  const kept = await a.js(`(async () => {
    const m = (await L.store.blobs.all()).filter((x) => x.kind === "board");
    const raw = await L.store.blobs.read(${B}, "board");
    let told = null;
    await syncLoadIndex(false, { closed: false, o: { cfg: { room: curEpoch() } }, blobs: (list) => { told = list.map((x) => x.kind); } });
    const u = await DS.storageUsage();
    const thumbs = (await L.store.blobs.all()).filter((x) => x.kind === "thumb").reduce((n, x) => n + x.size, 0);
    return { n: m.length, id: m[0] && m[0].id, jpeg: !!raw && raw.indexOf(0xff) === 0 && raw[1] === 0xd8, told: told && [...new Set(told)].sort(), counted: u.thumb - thumbs, size: m[0] && m[0].size };
  })()`);
  check(kept.n === 1 && kept.id === ids.board && !kept.jpeg, "one sealed file in this device's store", kept);
  check(J(kept.told) === J(["original", "thumb"]), "the sync engine hears of previews and originals only", kept.told);
  check(kept.counted === kept.size && kept.size > 1000, "it counts with the previews", kept);
  await shot("grid-1-board");

  // ---------------------------------------------------------------- 2. nothing drawn again
  console.log("2: the same rev");
  const src0 = await a.js(`__img(${B}).src`);
  await a.js(`DS.edit([${J(ids.blue)}], { star: 3 }).then(() => __quiet())`);
  await a.js(`DS.edit([${B}], { name: "색 보드 2" }).then(() => __quiet())`);
  check(await a.js(`BT.drawn === 1 && __img(${B}).src === ${J(src0)}`), "another item's change and the board's new name: not drawn again", await a.js(`BT.drawn`));
  await a.go("/");
  await a.until(`!!document.querySelector("#fab")`, 30000);
  await a.js(HELPERS);
  await shows(["red", "green"], "after a reload the card shows it");
  await a.js(`__quiet()`);
  check(await a.js(`BT.drawn === 0`), "…read from this device's store, not drawn", await a.js(`BT.drawn`));

  // ---------------------------------------------------------------- 3. edits
  console.log("3: edits");
  await a.js(`DS.boardEdit(${B}, { right: { t: "img", src: ${J(ids.blue)}, x: 4000, y: 0, w: 4000, ar: 7500, z: "a2" } }, []).then(() => true)`);
  await shows(["red", "blue"], "an edit here draws the card again");
  await a.js(`__quiet()`);
  check(await a.js(`BT.drawn === 1`), "…once", await a.js(`BT.drawn`));
  await a.js(`openBoard(${B}); true`);
  await a.until(`!!BOARD && BOARD.root.dataset.state === "ready"`, 10000);
  await a.js(`DS.boardEdit(${B}, { right: { t: "img", src: ${J(ids.pink)}, x: 4000, y: 0, w: 4000, ar: 7500, z: "a2" } }, []).then(() => new Promise((r) => setTimeout(r, 900)))`);
  check(await a.js(`BT.drawn === 1`), "while the board screen covers the card nothing is drawn", await a.js(`BT.drawn`));
  await a.js(`closeLayer(BOARD.root); true`);
  await shows(["red", "pink"], "…it is when the board closes");
  await a.js(`DS.boardEdit(${B}, { right: { t: "img", src: ${J(ids.blue)}, x: 4000, y: 0, w: 4000, ar: 7500, z: "a2" } }, []).then(() => true)`);
  await shows(["red", "blue"], "and back");
  const b = await br.tab();
  await b.go("/");
  check(await b.until(`!!document.querySelector("#fab")`, 30000), "a second session on the same library");
  await b.js(`DS.boardEdit(${B}, { left: { t: "img", src: ${J(ids.green)}, x: 0, y: 0, w: 4000, ar: 7500, z: "a1" } }, []).then(() => true)`);
  await a.s("Page.bringToFront");
  await shows(["green", "blue"], "its edit, once arrived, draws the card here again");
  await b.close();
  await a.js(`__quiet()`);
  await a.js(`openInfo(entryOf(${B})); true`);
  check(await a.until(`!!document.querySelector(".sheet .i-board img")`, 8000), "the info sheet has a picture");
  check(await a.js(`document.querySelector(".sheet .i-board img").src === __img(${B}).src`), "…the same one as the card");
  check(await a.js(`!document.querySelector(".sheet #i-orig")`), "…and no row about an original");
  await shot("sheet-info");
  await a.js(`history.back(); true`);
  await a.until(`!document.querySelector(".sheet")`, 8000);

  // ---------------------------------------------------------------- 4. small, and not here yet
  console.log("4: cells");
  await a.js(`(() => { window.__asked = []; const real = DS.thumb; DS.thumb = (it, tag) => { if (/^bt/.test(tag || "")) __asked.push(it.id); return real(it, tag); }; /* (the grid's own cards ask too) */ return true; })()`);
  // A third element 10 world px wide: about 8 px in the picture.
  await a.js(`DS.boardEdit(${B}, { dot: { t: "img", src: ${J(ids.yellow)}, x: 3950, y: 2900, w: 100, ar: 10000, z: "a3" } }, []).then(() => __quiet())`);
  const dot = await a.js(`(async () => ({ at: await __at(${B}, 400, 295, 800, 300), asked: __asked.includes(${J(ids.yellow)}), red: __asked.includes(${J(ids.green)}) }))()`);
  check(dot.at === "yellow" && !dot.asked && dot.red, "an element under 24 px: its first colour, no preview asked", dot);
  await a.js(`(async () => {
    window.__pink = await L.store.blobs.read(${J(ids.pink)}, "thumb");
    await L.store.blobs.remove(${J(ids.pink)}, "thumb");
    thumbCache.delete(${J(ids.pink)});
    await DS.boardEdit(${B}, { right: { t: "img", src: ${J(ids.pink)}, x: 4000, y: 0, w: 4000, ar: 7500, z: "a2" } }, ["dot"]);
    return __quiet();
  })()`);
  const away = await a.js(`(async () => ({ at: await __at(${B}, 600, 150, 800, 300), wait: [...BT.cache.get(${B}).wait] }))()`);
  check(away.at === "pink" && away.wait.includes(ids.pink), "a preview not on this device: a cell of its first colour", away);
  // The preview comes while the card is being brought up to date, before the drawing, and the drawing still
  // misses it (a request answered just before it arrived): drawn again all the same, not left a cell.
  await a.js(`(() => {
    const realGet = DS.boardGet, realThumb = DS.thumb;
    window.__race = { emitted: false, stale: false };
    DS.boardGet = async (id) => {
      const c = await realGet(id);
      if (id === ${B} && !__race.emitted) {
        __race.emitted = __race.stale = true;
        await L.store.blobs.put(${J(ids.pink)}, "thumb", __pink);
        syncNoteUi({ note: "blob_ready", id: ${J(ids.pink)}, kind: "thumb" }); // (what the sync engine reports)
      }
      return c;
    };
    DS.thumb = (it, tag) => { if (__race.stale && it.id === ${J(ids.pink)} && /^bt/.test(tag || "")) { __race.stale = false; return null; } return realThumb(it, tag); };
    window.__unrace = () => { DS.boardGet = realGet; DS.thumb = realThumb; return true; };
    return true;
  })()`);
  await a.js(`(() => { BT.cache.get(${B}).again = true; boardThumbSoon(); return true; })()`); // (looked at again, as a preview event does)
  const raced = await a.until(`(async () => (await __at(${B}, 600, 150, 800, 300)) === "white")()`, 15000);
  check(raced && (await a.js(`__race.emitted && !__race.stale`)), "a preview that came during the update before the drawing: drawn again with it", await a.js(`(async () => ({ race: __race, at: await __at(${B}, 600, 150, 800, 300), wait: [...BT.cache.get(${B}).wait], again: BT.cache.get(${B}).again }))()`));
  await a.js(`__unrace()`);
  await a.js(`(async () => {
    await L.store.blobs.remove(${J(ids.pink)}, "thumb");
    thumbCache.delete(${J(ids.pink)});
    BT.cache.get(${B}).again = true;
    boardThumbSoon();
    return __quiet();
  })()`);
  check(await a.js(`(async () => (await __at(${B}, 600, 150, 800, 300)) === "pink" && BT.cache.get(${B}).wait.has(${J(ids.pink)}))()`), "…gone again: a cell");
  await a.js(`(async () => { await L.store.blobs.put(${J(ids.pink)}, "thumb", __pink); syncNoteUi({ note: "blob_ready", id: ${J(ids.pink)}, kind: "thumb" }); return true; })()`); // (what the sync engine reports)
  check(await a.until(`(async () => (await __at(${B}, 600, 150, 800, 300)) === "white")()`, 15000), "the preview arrives: drawn again with it");

  // ---------------------------------------------------------------- 5. a locked item
  console.log("5: locks");
  await a.js(`DS.boardEdit(${B}, { right: { t: "img", src: ${J(ids.blue)}, x: 4000, y: 0, w: 4000, ar: 7500, z: "a2" } }, []).then(() => true)`);
  await shows(["green", "blue"], "the board again");
  await a.js(`(async () => {
    const f = await createFolder("비공개", null);
    window.__locked = f.id;
    await DS.lockFolder(f.id, "lock pw");
    await DS.edit([${J(ids.blue)}], { add_folders: [f.id] }); // (the board stays outside the lock: its element keeps the ref)
    return __quiet();
  })()`);
  const fid = await a.js(`__locked`);
  await shows(["green", "blue"], "the lock open: the locked item is drawn");
  await a.js(`__quiet()`);
  await a.js(`(async () => { window.__open = await L.store.blobs.read(${B}, "board"); await DS.relockFolder(${J(fid)}); return true; })()`);
  await shows(["green", "cell"], "the lock closed: a grey cell where it was");
  await a.js(`__quiet()`);
  check(await a.js(`(async () => (await __at(${B}, 600, 150, 800, 300)) === "cell")()`), "…all of it, no first colour either");
  await shot("grid-2-locked");
  // The picture drawn while the lock was open, put back where it was: it must not open without that item's key.
  await a.js(`(async () => { await L.store.blobs.put(${B}, "board", __open); return true; })()`);
  await a.go("/");
  await a.until(`!!document.querySelector("#fab")`, 30000);
  await a.js(HELPERS);
  await shows(["green", "cell"], "after a reload, even with the open picture put back: grey");
  await a.js(`__quiet()`);
  check(await a.js(`BT.drawn === 1`), "…the old one did not open: drawn", await a.js(`BT.drawn`));
  await a.js(`DS.unlockFolder(${J(fid)}, "lock pw").then(() => true)`);
  await shows(["green", "blue"], "unlocked: drawn with it again");

  check((await a.js(`__csp`)).length === 0, "no CSP violations", await a.js(`__csp`));
  check(a.errors.length === 0, "no page errors", a.errors);
} catch (e) {
  console.error(e);
  fails++;
} finally {
  await br.close();
  srv.close();
  await rmrf(tmp);
}
console.log(fails ? `FAILED: ${fails}` : "all ok");
process.exit(fails ? 1 : 0);
