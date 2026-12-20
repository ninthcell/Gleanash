// The desktop sidebar's tag menu: a right-click on a tag opens "이름 바꾸기" and
// "태그 삭제"; both go through one `edit` over every entry that carries the tag (also the ones in
// the trash), a rename onto a tag that exists asks before it merges, and the open view follows.
// Also the toolbar's view and add buttons, which open and close the same kind of menu, and the view menu's
// sections.
//   node web/tests/desk_tag_menu.mjs [--port 8983]
// Like desk_drag.mjs the page runs with `window.__TAURI__` answering from a small made-up
// library (which applies `edit` to its items); the screen code is the one the shell embeds.
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const arg = (k, d) => {
  const i = argv.indexOf("--" + k);
  return i >= 0 ? argv[i + 1] : d;
};
const PORT = +arg("port", 8983);

// 1100 items carry "풍경" (more than one list page), two of them in the trash; "바다" has one.
const ITEMS = Array.from({ length: 1110 }, (_, i) => ({
  id: "it" + String(i).padStart(4, "0"), name: "picture_" + i, ext: "jpg", mime: "image/jpeg", size: 400000, width: 1600, height: 1000,
  tags: i < 1100 ? ["풍경"] : i === 1100 ? ["바다"] : [], folders: [], annotation: "", url: "", star: 0, palette: [],
  added: 1763000000000 + i * 60000, modified: 1763000000000 + i * 60000, deleted: i === 3 || i === 1099, has_thumb: true, members: [], file: true,
}));
const TRANSPORT = `
window.__edits = [];
window.__listeners = {};
window.__items = ${JSON.stringify(ITEMS)};
window.__TAURI__ = {
  core: {
    invoke: async (cmd, payload) => {
      if (cmd !== "gl") return { maximized: false, on_top: false, focused: true, demo: false };
      const env = JSON.parse(new TextDecoder().decode(payload));
      const items = window.__items;
      const counts = () => {
        const live = items.filter((x) => !x.deleted), tags = new Map();
        for (const it of live) for (const tg of it.tags) tags.set(tg, (tags.get(tg) || 0) + 1);
        return { all: live.length, uncat: live.length, untagged: live.filter((x) => !x.tags.length).length, trash: items.length - live.length,
          tags: [...tags].sort((a, b) => a[0].localeCompare(b[0], "ko")), exts: [["jpg", live.length]], folders: {} };
      };
      const answer = () => {
        switch (env.cmd) {
          case "status": return { state: "open", name: "내 스크랩북", demo: false };
          case "folders": return [];
          case "counts": return counts();
          case "info": return { device: "DESKTOP", dir: "C:\\\\Pictures\\\\Gleanash", hidden: 0, broken: 0, needs_key: [] };
          case "sync_status": return { relay: true, running: true, role: "archive", local_only: 0, wanted: 0, parked: 0, error: "", diverged: false, transfers: [], peers: [] };
          case "settings": return { lang: "ko", relay: "", keep_running: true, dpapi: true, remember_key: true, direct: true };
          case "space": return { full: null, read_only: false, unsaved: false, text: "" };
          case "devices": return [];
          case "members": return [];
          case "member_state": return { me: "m1" };
          case "backup": return { dest: "", every: "off", last: null, archives_unseen: [] };
          case "item": return { id: env.id, original_here: true, local_only: false };
          case "recently_deleted": return [];
          case "missing_originals": return [];
          case "list": {
            const q = env.query || {}, f = q.filters || {};
            let sel = items.filter((x) => (q.view === "trash") === x.deleted);
            if (q.view === "tag") sel = sel.filter((x) => x.tags.includes(q.arg));
            if ((f.tags || []).length) sel = sel.filter((x) => f.tags.every((tg) => x.tags.includes(tg)));
            return { rev: 1, total: sel.length, offset: env.offset || 0, items: sel.slice(env.offset || 0, (env.offset || 0) + env.limit) };
          }
          case "edit": {
            window.__edits.push({ ids: env.ids, edit: env.edit });
            const set = new Set(env.ids);
            for (const it of items) if (set.has(it.id)) {
              for (const tg of env.edit.add_tags || []) if (!it.tags.includes(tg)) it.tags.push(tg);
              it.tags = it.tags.filter((tg) => !(env.edit.remove_tags || []).includes(tg));
            }
            setTimeout(() => (window.__listeners["gl:event"] || []).forEach((fn) => fn({ payload: { ev: "library", full: true, rev: 2 + window.__edits.length, items: [] } })), 20);
            return { ok: true };
          }
          default: return null;
        }
      };
      return new TextEncoder().encode(JSON.stringify({ v: 1, id: env.id, ok: true, result: answer() }));
    },
  },
  event: { listen: async (name, fn) => { (window.__listeners[name] = window.__listeners[name] || []).push(fn); return () => {}; } },
};
`;

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-desk-tagmenu-"));
const DIST = path.join(tmp, "dist");
const built = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${DIST}`], { encoding: "utf8" });
if (built.status !== 0) {
  console.error(built.stderr || built.stdout);
  process.exit(1);
}
const srv = await serveDist(DIST, PORT);
let br = null, failed = 0;
const check = (ok, what, detail) => {
  failed += ok ? 0 : 1;
  console.log(`${ok ? "ok  " : "FAIL"} ${what}`, detail === undefined ? "" : JSON.stringify(detail));
};
try {
  br = await browser({ exe: EDGE, profile: path.join(tmp, "profile"), base: srv.base });
  const t = await br.tab();
  await t.s("Emulation.setDeviceMetricsOverride", { width: 1200, height: 760, deviceScaleFactor: 1, mobile: false });
  await t.s("Page.addScriptToEvaluateOnNewDocument", { source: TRANSPORT });
  await t.go("/");
  if (!(await t.until(`!!document.querySelector('#d-side [data-v="tag:풍경"]') && document.querySelectorAll(".card").length >= 8`, 30000))) {
    throw new Error("the desktop layout did not draw: " + JSON.stringify(t.errors.concat(t.logs).slice(-4)));
  }
  await wait(300);
  // A closed dialog stays in the DOM (without its id) for its exit animation: wait for it before the next one is driven.
  const rightClick = async (tag) => { await t.until(`!document.querySelector("#dlg-in, #dlg-ok, #dlg-no")`, 5000); return rightClick0(tag); };
  const rightClick0 = (tag) => t.js(`(() => {
    const b = document.querySelector('#d-side [data-v="tag:${tag}"]'), r = b.getBoundingClientRect();
    return b.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, button: 2, clientX: r.left + 20, clientY: r.top + 8 }));
  })()`);
  const menuItems = () => t.js(`[...document.querySelectorAll(".d-menu .mi .lbl")].map((x) => x.textContent)`);
  const pressMenu = (label) => t.js(`(() => { const b = [...document.querySelectorAll(".d-menu .mi")].find((x) => x.textContent.trim() === ${JSON.stringify(label)}); if (!b) return false; b.click(); return true; })()`);
  const dialog = (ok) => t.until(`!!document.querySelector("${ok}")`, 5000);

  // 1. the menu: a right-click on a tag (default prevented) lists the two actions.
  const prevented = !(await rightClick("풍경"));
  check(prevented, "right-click on a tag is handled (default prevented)");
  check(JSON.stringify(await menuItems()) === JSON.stringify(["이름 바꾸기", "태그 삭제"]), "the tag menu has 이름 바꾸기 and 태그 삭제", await menuItems());
  await t.js(`document.querySelector(".d-menu")?.remove()`);

  // 2. rename to a new name: one edit over every entry with the tag (1100 over two pages, the trash ones too).
  await rightClick("풍경");
  await pressMenu("이름 바꾸기");
  check(await dialog("#text-dialog #dlg-in"), "rename asks for the new name");
  const dlgValue = await t.js(`document.querySelector("#dlg-in").value`);
  check(dlgValue === "풍경", "the field starts with the current name", dlgValue);
  await t.js(`(() => { const i = document.querySelector("#dlg-in"); i.value = "#  풍경 사진 "; document.querySelector("#dlg-form").requestSubmit(); })()`);
  check(await t.until(`window.__edits.length === 1`, 8000), "one edit was sent");
  const e1 = await t.js(`window.__edits[0]`);
  check(e1.ids.length === 1100, "the edit names all 1100 entries (live and trashed, both pages)", e1.ids.length);
  check(e1.ids.includes("it0003") && e1.ids.includes("it1099"), "entries in the trash are included");
  check(JSON.stringify(e1.edit) === JSON.stringify({ add_tags: ["풍경 사진"], remove_tags: ["풍경"] }), "the edit adds the cleaned new name and removes the old", e1.edit);

  // 3. rename onto a name that exists: it asks first; cancel sends nothing.
  await t.until(`!!document.querySelector('#d-side [data-v="tag:풍경 사진"]')`, 8000);
  await rightClick("풍경 사진");
  await pressMenu("이름 바꾸기");
  await dialog("#text-dialog #dlg-in");
  await t.js(`(() => { document.querySelector("#dlg-in").value = "바다"; document.querySelector("#dlg-form").requestSubmit(); })()`);
  check(await dialog("#confirm-dialog #dlg-ok"), "a name in use asks before merging");
  const mergeTitle = await t.js(`document.querySelector("#confirm-dialog h3").textContent`);
  check(mergeTitle.includes("바다"), "the question names the tag", mergeTitle);
  await t.js(`document.querySelector("#confirm-dialog #dlg-no").click()`);
  await wait(300);
  check((await t.js(`window.__edits.length`)) === 1, "cancelling the merge sends no edit");
  await rightClick("풍경 사진");
  await pressMenu("이름 바꾸기");
  await dialog("#text-dialog #dlg-in");
  await t.js(`(() => { document.querySelector("#dlg-in").value = "바다"; document.querySelector("#dlg-form").requestSubmit(); })()`);
  await dialog("#confirm-dialog #dlg-ok");
  await t.js(`document.querySelector("#confirm-dialog #dlg-ok").click()`);
  check(await t.until(`window.__edits.length === 2`, 8000), "confirming the merge sends the edit");
  check(JSON.stringify((await t.js(`window.__edits[1].edit`))) === JSON.stringify({ add_tags: ["바다"], remove_tags: ["풍경 사진"] }), "the merge adds the existing name and removes the old");

  // 4. the same name changes nothing.
  await t.until(`!document.querySelector('#d-side [data-v="tag:풍경 사진"]')`, 8000);
  await rightClick("바다");
  await pressMenu("이름 바꾸기");
  await dialog("#text-dialog #dlg-in");
  await t.js(`(() => { document.querySelector("#dlg-in").value = " #바다 "; document.querySelector("#dlg-form").requestSubmit(); })()`);
  await wait(400);
  check((await t.js(`window.__edits.length`)) === 2, "the same name (after cleaning) sends nothing");

  // 5. delete: confirm, one edit that only removes; the view that showed the tag falls back to all.
  await t.js(`document.querySelector('#d-side [data-v="tag:바다"]').click()`);
  await t.until(`document.querySelector('#d-side [data-v="tag:바다"]').classList.contains("on")`, 5000);
  await rightClick("바다");
  await pressMenu("태그 삭제");
  check(await dialog("#confirm-dialog #dlg-ok"), "delete asks first");
  const delOk = await t.js(`document.querySelector("#confirm-dialog #dlg-ok").classList.contains("danger")`);
  check(delOk, "the delete button is the danger one");
  await t.js(`document.querySelector("#confirm-dialog #dlg-ok").click()`);
  check(await t.until(`window.__edits.length === 3`, 8000), "deleting sends one edit");
  const e3 = await t.js(`window.__edits[2]`);
  check(JSON.stringify(e3.edit) === JSON.stringify({ remove_tags: ["바다"] }) && e3.ids.length === 1101, "it only removes the tag, on every entry that carries it", { n: e3.ids.length, edit: e3.edit });
  check(await t.until(`!document.querySelector('#d-side [data-v="tag:바다"]') && S.view === "all"`, 8000), "the open tag view falls back to all");

  // 6. the toolbar's view and add buttons: a press opens the menu, a second press closes it. A real mouse (CDP), since the
  // outside-press handler listens on pointerdown, which element.click() does not send.
  await t.until(`!document.querySelector("#dlg-in, #dlg-ok, #dlg-no")`, 5000);
  await wait(300);
  const press = async (sel) => {
    const [x, y] = await t.js(`(() => { const r = document.querySelector("${sel}").getBoundingClientRect(); return [r.left + r.width / 2, r.top + r.height / 2]; })()`);
    for (const type of ["mousePressed", "mouseReleased"]) await t.s("Input.dispatchMouseEvent", { type, x, y, button: "left", clickCount: 1 });
    await wait(100);
  };
  const menus = () => t.js(`document.querySelectorAll(".d-menu").length`);
  for (const [sel, name] of [["#d-sort", "view"], ["#d-add", "add"]]) {
    for (const round of [1, 2]) {
      await press(sel);
      check((await menus()) === 1, `${name} button, round ${round}: a press opens the menu`);
      await press(sel);
      check((await menus()) === 0, `${name} button, round ${round}: a second press closes it`);
    }
    await press(sel);
    await press("#d-title");
    check((await menus()) === 0, `a press elsewhere closes the ${name} menu`);
  }
  await press("#d-sort");
  await press("#d-add");
  const other = await menuItems();
  check((await menus()) === 1 && other.includes("파일 추가…"), "another toolbar button replaces the view menu with its own", other);
  await press("#d-sort");
  check((await menus()) === 1 && (await menuItems()).includes("이름"), "and back to the view menu", await menuItems());

  // 7. the view menu has the sections of the phone's sheet: the order's field, its direction, the titled size chips, the two card options.
  const names = await t.js(`(() => { const b = document.querySelector("#d-sort"); return [b.title, b.getAttribute("aria-label")]; })()`);
  check(names[0] === "보기" && names[1] === "보기", "the button is called 보기", names);
  const shape = await t.js(`[...document.querySelector(".d-menu").children].map((c) => c.matches(".sep") ? "-" : c.matches(".mchips") ? [...c.children].map((b) => (b.classList.contains("on") ? "*" : "") + b.textContent).join("|") : c.textContent)`);
  const want = ["추가한 날짜", "이름", "파일 크기", "별점", "수정한 날짜", "해상도", "찍은 날짜", "-", "오름차순", "내림차순", "-", "썸네일 크기", "작게|*보통|크게", "-", "이름 표시", "별점과 상태 표시"];
  check(JSON.stringify(shape) === JSON.stringify(want), "fields, then the direction, then the titled size row, then the card options", shape);
  const marked = await t.js(`[...document.querySelectorAll(".d-menu > .mi")].filter((c) => c.querySelector("svg")).map((c) => c.textContent)`);
  const fieldLabel = await t.js(`sortOptions().find(([k]) => k === S.sort)[1]`), dirLabel = await t.js(`S.desc ? "내림차순" : "오름차순"`);
  check(JSON.stringify(marked) === JSON.stringify([fieldLabel, dirLabel]), "one field and one direction are marked: the current ones", marked);
  const tops = await t.js(`[...document.querySelectorAll(".d-menu .chip")].map((b) => Math.round(b.getBoundingClientRect().top))`);
  check(tops.length === 3 && new Set(tops).size === 1, "the three sizes sit side by side", tops);
  await press(".d-menu .chip:last-child");
  const big = await t.js(`[S.size, localStorage.getItem("size")]`);
  check(big[0] === 2 && big[1] === "2" && (await menus()) === 0, "a press on a size applies it and closes the menu", big);
  // The arrow keys reach the chips, in the menu's order.
  const key = async (k, code, text) => {
    await t.s("Input.dispatchKeyEvent", { type: text ? "keyDown" : "rawKeyDown", key: k, code: k, windowsVirtualKeyCode: code, text });
    await t.s("Input.dispatchKeyEvent", { type: "keyUp", key: k, code: k, windowsVirtualKeyCode: code });
  };
  const walk = [];
  const step = async (k, code, n = 1) => {
    for (let i = 0; i < n; i++) await key(k, code);
    walk.push(await t.js(`document.activeElement.textContent`));
  };
  await press("#d-sort");
  await step("ArrowDown", 40, 9);
  await step("ArrowRight", 39);
  await step("ArrowLeft", 37);
  await step("ArrowDown", 40, 3);
  await step("ArrowUp", 38, 2);
  check(JSON.stringify(walk) === JSON.stringify(["작게", "보통", "작게", "이름 표시", "보통"]), "the arrow keys walk through the chips to the rows below and back", walk);
  await key("Enter", 13, "\r");
  await wait(100);
  const mid = await t.js(`S.size`);
  check(mid === 1 && (await menus()) === 0, "Enter on a chip picks it", mid);
  if (t.errors.length) { check(false, "no page errors", t.errors.slice(0, 3)); }
} finally {
  if (br) await br.close();
  srv.close();
  await wait(300);
  rmrf(tmp);
}
process.exit(failed ? 1 : 0);
