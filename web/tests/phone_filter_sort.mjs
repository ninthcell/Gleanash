// The phone's toolbar has the desktop's order: search, filter, view, then "more". The filter opens the
// desktop popover's panel as a sheet (applied at once, a count on the button); the view button opens a sheet
// of what the desktop's menu offers: the order's field and, apart, its direction (kept when the field changes),
// the thumbnail size, names and the rating/state marks.
// "More" has no view entry of its own.
//
//   node web/tests/phone_filter_sort.mjs [browser.exe] [--port 8853] [--dist <built web dir>]
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const arg = (k, d) => { const i = argv.indexOf("--" + k); return i >= 0 ? argv[i + 1] : d; };
let fails = 0;
const check = (ok, what, got) => {
  console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 500)));
  if (!ok) fails++;
  return ok;
};
const J = JSON.stringify;

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-phonefs-"));
let OUT = arg("dist", "");
if (!OUT) {
  OUT = path.join(tmp, "dist");
  const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${OUT}`], { encoding: "utf8" });
  if (r.status !== 0) { console.error(r.stderr || r.stdout); process.exit(1); }
}
const srv = await serveDist(OUT, +arg("port", 0) || 0);
let br = null;

const names = (tab) => tab.js(`S.list.map((i) => i.name)`);
const closeAllSheets = async (tab) => { await wait(500); await tab.js("closeAll()"); await wait(700); };

try {
  br = await browser({ exe: EXE, profile: path.join(tmp, "profile"), base: srv.base });
  const t = await br.tab();
  await t.s("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
  await t.s("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  await t.s("Page.bringToFront");
  await t.go("/");
  await t.js(`createLibrary("phone filter test", "phone filter password 1")`);
  check(await t.until(`!!L.store && !!S.lib`, 40000), "library created");
  await t.js(`enterLibrary()`);
  check(await t.until(`!!document.querySelector("#b-more")`, 20000), "the phone shell is up");
  await t.js(`(async () => {
    await DS.addAddress("https://example.com/b.png", { name: "Beta", tags: ["wild", "x"] });
    await DS.addAddress("https://example.com/a.png", { name: "Alpha", tags: ["wild"] });
    await DS.addAddress("https://example.com/c.png", { name: "Gamma", tags: [] });
    await DS.reload();
  })()`);
  check(await t.until(`S.lib.items.length === 3`, 10000), "three items", await t.js(`S.lib.items.length`));
  await t.js(`refresh()`);
  await wait(500);

  console.log("1: the toolbar");
  const order = await t.js(`[...document.querySelectorAll("#bar > button")].map((b) => [b.id, Math.round(b.getBoundingClientRect().x)])`);
  check(J(order.map((x) => x[0])) === J(["b-search", "b-filter", "b-sort", "b-more"]), "search, filter, view, more (in this order)", order);
  check(order.every((x, i) => i === 0 || x[1] > order[i - 1][1]), "left to right", order);
  check(await t.js(`document.querySelector("#b-filter").getBoundingClientRect().right <= innerWidth`), "all on screen");

  console.log("2: more has no view entry");
  await t.js(`document.querySelector("#b-more").click()`);
  check(await t.until(`!!document.querySelector("#more-sheet")`, 4000), "the more sheet opens");
  check(await t.js(`!document.querySelector("#v-view")`), "no view row in it (the toolbar button has it)");
  await closeAllSheets(t);

  console.log("3: view");
  const openView = async () => {
    await t.js(`document.querySelector("#b-sort").click()`);
    return t.until(`!!document.querySelector("[data-sort]")`, 4000);
  };
  const pick = async (sel) => {
    await t.js(`document.querySelector(${J(sel)}).click()`);
    const closed = await t.until(`!document.querySelector("[data-sort]")`, 4000);
    await wait(500);
    return closed;
  };
  check(await t.js(`document.querySelector("#b-sort").getAttribute("aria-label") === t("보기")`), "the button is named view");
  check(await openView(), "the view button opens a sheet");
  const keys = await t.js(`[...document.querySelectorAll("[data-sort]")].map((b) => b.dataset.sort)`);
  check(J(keys) === J(["added", "name", "size", "star", "modified", "pixels", "taken"]), "all seven fields (the desktop's)", keys);
  const dirs = await t.js(`[...document.querySelectorAll("[data-dir]")].map((b) => b.dataset.dir + (b.classList.contains("on") ? "*" : ""))`);
  check(J(dirs) === J(["asc", "desc*"]), "the direction apart, newest first at the start", dirs);
  check(await t.js(`document.querySelectorAll("[data-size]").length === 3 && !!document.querySelector("[data-names]") && !!document.querySelector("[data-badges]")`), "the sizes, names and marks (the desktop's)");
  check(await t.js(`document.querySelector('[data-sort="added"]').classList.contains("on")`), "the current one is marked");
  check(await pick('[data-sort="name"]'), "a pick applies and closes the sheet");
  check(await t.js(`S.sort === "name"`), "sorted by name");
  check(J(await names(t)) === J(["Gamma", "Beta", "Alpha"]), "the list follows, in the direction kept (descending)", await names(t));
  check(await t.js(`localStorage.getItem("sort") === "name"`), "remembered");
  await openView();
  check(await pick('[data-dir="asc"]'), "a direction applies and closes the sheet");
  check(await t.js(`S.sort === "name" && S.desc === false`), "the field stays, ascending");
  check(J(await names(t)) === J(["Alpha", "Beta", "Gamma"]), "the list follows", await names(t));
  check(await t.js(`localStorage.getItem("sortDir") === "asc"`), "the direction is remembered");
  await openView();
  check(await t.js(`document.querySelector('[data-sort="name"]').classList.contains("on") && document.querySelector('[data-dir="asc"]').classList.contains("on")`), "both marked");
  await pick('[data-sort="added"]');
  const addedAsc = await t.js(`S.list.map((i) => i.added)`);
  check(await t.js(`S.sort === "added" && S.desc === false`) && addedAsc.every((a, i) => i === 0 || a >= addedAsc[i - 1]), "another field keeps the direction: oldest first", addedAsc);
  await openView();
  await pick('[data-dir="desc"]');
  const addedDesc = await t.js(`S.list.map((i) => i.added)`);
  check(addedDesc.every((a, i) => i === 0 || a <= addedDesc[i - 1]), "descending: newest first", addedDesc);
  await openView();
  await pick('[data-sort="name"]');
  await openView();
  await pick('[data-dir="asc"]');

  const cardWidth = () => t.js(`Math.round(document.querySelector(".card").getBoundingClientRect().width)`);
  const medium = await cardWidth();
  await openView();
  await pick('[data-size="2"]');
  check((await cardWidth()) > medium, "larger thumbnails", [medium, await cardWidth()]);
  check(await t.js(`localStorage.getItem("size") === "2"`), "remembered");

  const namesHidden = () => t.js(`document.querySelector("#grid").classList.contains("no-names")`);
  const hidden = await namesHidden();
  await openView();
  await pick("[data-names]");
  check((await namesHidden()) === !hidden, "names toggle");

  check(await t.js(`!document.querySelector(".card .c-marks, .card .c-stars")`), "no marks by default");
  await t.js(`DS.edit([S.list[0].id], { star: 3 })`);
  await openView();
  await pick("[data-badges]");
  check(await t.until(`document.querySelector(".card .c-stars")?.querySelectorAll("svg").length === 3`, 4000), "the marks show the rating");
  const marks = await t.js(`[...document.querySelectorAll(".card .c-mark")].map((m) => m.title)`);
  const pending = await t.js(`t("주소만 저장됨")`);
  check(marks.filter((m) => m === pending).length === 3, "the address-only items are marked", marks);
  check(await t.js(`!document.querySelector('.card .c-mark[title="' + t("합쳐진 사진") + '"]')`), "an item with one version is not marked as merged", marks);
  check(await t.js(`localStorage.getItem("badges") === "1"`), "remembered");
  await openView();
  check(await t.js(`document.querySelector("[data-badges]").getAttribute("aria-pressed") === "true"`), "shown as on");
  await pick("[data-badges]");
  check(await t.js(`!document.querySelector(".card .c-marks, .card .c-stars")`), "and off again");

  console.log("4: filter");
  check(await t.js(`!document.querySelector("#b-filter .d-badge")`), "no count while no filter is on");
  await t.js(`document.querySelector("#b-filter").click()`);
  check(await t.until(`!!document.querySelector(".fsheet [data-ftag]")`, 4000), "the filter button opens a sheet with tags");
  check(await t.js(`!!document.querySelector(".fsheet [data-min]") && !!document.querySelector(".fsheet [data-shape]") && !!document.querySelector(".fsheet #fp-q")`), "stars, shapes and the tag/folder search are there");
  await t.js(`document.querySelector('.fsheet [data-ftag="x"]').click()`);
  check(await t.until(`LM.total === 1`, 4000), "a tag applies at once", await t.js(`LM.total`));
  check(J(await names(t)) === J(["Beta"]), "only the tagged item", await names(t));
  check(await t.until(`document.querySelector('.fsheet [data-ftag="x"]')?.getAttribute("aria-pressed") === "true"`, 4000), "the sheet stays open and shows the chip pressed");
  check(await t.js(`document.querySelector("#b-filter .d-badge")?.textContent === "1" && document.querySelector("#b-filter").classList.contains("on")`), "the button shows the count");
  await t.js(`document.querySelector('.fsheet [data-ftag="wild"]').click()`);
  check(await t.until(`LM.total === 1 && S.filters.tags.length === 2`, 4000), "tags combine (all of them)");
  await t.js(`document.querySelector(".fsheet #fp-clear").click()`);
  check(await t.until(`LM.total === 3 && S.filters.tags.length === 0`, 4000), "clear shows all again");
  check(await t.js(`!document.querySelector("#b-filter .d-badge")`), "and the count goes");
  await t.js(`document.querySelector('.fsheet [data-ftag="wild"]').click()`);
  check(await t.until(`LM.total === 2`, 4000), "a tag shared by two items");
  await closeAllSheets(t);
  check(await t.js(`!document.querySelector(".fsheet")`), "the sheet closes");
  check(await t.js(`S.filters.tags.join() === "wild" && JSON.parse(localStorage.getItem("filters")).tags[0] === "wild"`), "the filter stays and is remembered");
  await t.js(`setView("tags")`);
  await wait(600);
  check(await t.js(`!document.querySelector("#b-filter") && !!document.querySelector("#b-sort")`), "the tag list has no filter button (as on the desktop)");
  await t.js(`setView("all")`);
  console.log(t.errors.length ? "page errors:\n  " + t.errors.slice(0, 5).join("\n  ") : "no page errors");
  if (t.errors.length) fails++;
} catch (e) {
  console.error(e);
  fails++;
} finally {
  if (br) await br.close();
  srv.close();
  await rmrf(tmp);
}
console.log(fails ? `\n${fails} FAILED` : "\nall passed");
process.exit(fails ? 1 : 0);
