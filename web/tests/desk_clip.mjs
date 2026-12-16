// Clips and audio in the desktop's library: the desktop screens in headless Edge with a
// fake `window.__TAURI__` that answers the command surface from a made-up library (the screen code is the one the shell embeds).
//  1. the grid: the badges (the clip icon and 0:06 on a video clip, 0:04 on an audio clip, play mp4, music mp3)
//  2. the right-click menu: on a clip it names the whole original (원본 동영상/오디오를 기본 앱으로 열기, 원본 전체 복사,
//     원본 전체 내보내기…) and has 원본 열기; on a video / audio file the plain names; the commands that go out are the clip's ids
//  3. the inspector of a clip: the original line "dance_ref.mp4 (0:12–0:18)" with [원본 열기]; "원본이 삭제됨" when it is gone;
//     the open-with button says 원본 전체 열기, with a toast about the whole file
//  4. the filter popover has a 종류 section with 이미지 / 동영상 / 오디오 / 링크; a press sends `filters.kind`
//  5. delete for good in the trash: the box with the clip count (on); off sends only the original; empty trash asks the same
//  6. the clip moved out of the lock its original is in asks once; cancel sends nothing
//  Screenshots (the evidence of the task): `--shots=<dir>`.
//
//   node web/tests/desk_clip.mjs [browser.exe] [--shots=dir] [--port 8984]
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const arg = (k, d) => { const i = argv.indexOf("--" + k); return i >= 0 ? argv[i + 1] : d; };
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const SHOTS = (argv.find((a) => a.startsWith("--shots=")) || "").slice(8);
if (SHOTS) fs.mkdirSync(SHOTS, { recursive: true });
const PORT = +arg("port", 0);

const base = (o) => ({ ext: "", mime: "", size: 0, width: 0, height: 0, tags: [], folders: [], annotation: "", url: "", star: 0, palette: [], added: 1763000000000, modified: 1763000000000, deleted: false, has_thumb: false, members: [], file: true, ...o });
const ITEMS = [
  base({ id: "pic", name: "pic", ext: "png", mime: "image/png", size: 800000, width: 1600, height: 1000, added: 1763000010000 }),
  base({ id: "vid", name: "dance_ref", ext: "mp4", mime: "video/mp4", size: 52000000, width: 1920, height: 1080, added: 1763000020000, folders: ["L"], vault: "L" }),
  base({ id: "vclip", name: "dance_ref 0:12–0:18", ext: "mp4", mime: "video/mp4", width: 1920, height: 1080, added: 1763000030000, file: false, folders: ["L"], vault: "L", has_thumb: true, clip: { src: "vid", sch: "H1", a: 12000, b: 18400 } }),
  base({ id: "vclip2", name: "dance_ref 0:20–0:25", ext: "mp4", mime: "video/mp4", width: 1920, height: 1080, added: 1763000035000, file: false, folders: ["L"], vault: "L", clip: { src: "vid", sch: "H1", a: 20000, b: 25000 } }),
  base({ id: "aud", name: "theme", ext: "mp3", mime: "audio/mpeg", size: 4200000, added: 1763000040000 }),
  base({ id: "aclip", name: "theme 0:05–0:09", ext: "mp3", mime: "audio/mpeg", added: 1763000050000, file: false, clip: { src: "aud", sch: "H2", a: 5000, b: 9300 } }),
  base({ id: "wma", name: "old_song", ext: "wma", mime: "audio/x-ms-wma", size: 3000000, added: 1763000060000 }),
  base({ id: "orphan", name: "dance_ref 0:01–0:04", ext: "mp4", mime: "video/mp4", width: 1920, height: 1080, added: 1763000070000, file: false, clip: { src: "nobody", sch: "H9", a: 1000, b: 4000 } }),
];
const TRANSPORT = `
window.__cmds = [];
window.__listeners = {};
window.__items = ${JSON.stringify(ITEMS)};
window.__TAURI__ = {
  core: {
    invoke: async (cmd, payload) => {
      if (cmd !== "gl") return { maximized: false, on_top: false, focused: true, demo: false };
      const env = JSON.parse(new TextDecoder().decode(payload));
      const items = window.__items;
      const kindOf = (it, k) => { const link = it.ext === "url"; const v = it.mime.startsWith("video/"), a = it.mime.startsWith("audio/"); return k === "image" ? !link && !v && !a : k === "video" ? v : k === "audio" ? a : k === "link" ? link : true; };
      const counts = () => {
        const live = items.filter((x) => !x.deleted), exts = new Map();
        for (const it of live) exts.set(it.ext, (exts.get(it.ext) || 0) + 1);
        return { all: live.length, uncat: live.filter((x) => !x.folders.length).length, untagged: live.length, trash: items.length - live.length, tags: [], exts: [...exts], folders: { L: live.filter((x) => x.folders.includes("L")).length } };
      };
      const fire = () => setTimeout(() => (window.__listeners["gl:event"] || []).forEach((fn) => fn({ payload: { ev: "library", full: true, rev: 2 + window.__cmds.length, items: [] } })), 20);
      const answer = () => {
        if (!["list", "counts", "status", "folders", "info", "sync_status", "settings", "space", "devices", "members", "member_state", "backup", "recently_deleted", "missing_originals", "plain_copies"].includes(env.cmd)) window.__cmds.push(env);
        switch (env.cmd) {
          case "status": return { state: "open", name: "내 스크랩북", demo: false };
          case "folders": return [{ id: "L", name: "비공개", parent: null, color: "", locked: true, open: true }, { id: "S", name: "비공개 안쪽", parent: "L", color: "", locked: false, open: false }, { id: "P", name: "자세 참고", parent: null, color: "", locked: false, open: false }];
          case "counts": return counts();
          case "info": return { device: "DESKTOP", dir: "C:\\\\Pictures\\\\Gleanash", hidden: 0, broken: 0, needs_key: [] };
          case "sync_status": return { relay: true, running: true, role: "archive", local_only: 0, wanted: 0, parked: 0, error: "", diverged: false, transfers: [], peers: [] };
          case "settings": return { lang: "ko", relay: "", keep_running: true, dpapi: true, remember_key: true, direct: true };
          case "space": return { full: null, read_only: false, unsaved: false, text: "" };
          case "devices": return [];
          case "members": return [];
          case "member_state": return { me: "m1" };
          case "backup": return { dest: "", every: "off", last: null, archives_unseen: [] };
          case "recently_deleted": return [];
          case "missing_originals": return [];
          case "plain_copies": return { now: 0, idle_ms: 0, n: 0, pending: 0, foreign: 0, copies: [] };
          case "item": { const it = items.find((x) => x.id === env.id); return it ? { ...it, original_here: true, local_only: false } : null; }
          case "original_of": {
            const c = items.find((x) => x.id === env.id);
            return (c && c.clip && items.find((x) => x.id === c.clip.src)) || null;
          }
          case "clips_of": {
            const going = new Set(env.trash ? items.filter((x) => x.deleted).map((x) => x.id) : env.ids);
            const ids = items.filter((x) => x.clip && !going.has(x.id) && going.has(x.clip.src)).map((x) => x.id);
            return { count: ids.length, ids };
          }
          case "list": {
            const q = env.query || {}, f = q.filters || {};
            let sel = items.filter((x) => (q.view === "trash") === x.deleted);
            if (f.kind) sel = sel.filter((x) => kindOf(x, f.kind));
            sel = sel.slice().sort((a, b) => b.added - a.added);
            window.__lastList = q;
            return { rev: 1, total: sel.length, offset: env.offset || 0, items: sel.slice(env.offset || 0, (env.offset || 0) + env.limit) };
          }
          case "edit": {
            const set = new Set(env.ids);
            for (const it of items) if (set.has(it.id)) {
              if (env.edit.trash !== undefined) it.deleted = !!env.edit.trash;
              if (env.edit.move_folder !== undefined) it.folders = env.edit.move_folder ? [env.edit.move_folder] : [];
            }
            fire();
            return null;
          }
          case "batch": {
            if (env.req.action === "delete") { const set = new Set(env.req.ids); window.__items = window.__items.filter((x) => !set.has(x.id)); }
            fire();
            return { message: "ok" };
          }
          case "empty_trash": window.__items = window.__items.filter((x) => !x.deleted); fire(); return { message: "ok" };
          case "copy": case "export": case "open_external": return { message: "ok" };
          default: return null;
        }
      };
      return new TextEncoder().encode(JSON.stringify({ v: 1, id: env.id, ok: true, result: answer() }));
    },
  },
  event: { listen: async (name, fn) => { (window.__listeners[name] = window.__listeners[name] || []).push(fn); return () => {}; } },
};
`;

let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 700))); if (!ok) fails++; return ok; };
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-desk-clip-"));
const DIST = path.join(tmp, "dist");
const built = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${DIST}`], { encoding: "utf8" });
if (built.status !== 0) { console.error(built.stderr || built.stdout); process.exit(1); }
const srv = await serveDist(DIST, PORT);
let br = null;
try {
  br = await browser({ exe: EXE, profile: path.join(tmp, "profile"), base: srv.base });
  const t = await br.tab();
  const J = JSON.stringify;
  await t.s("Emulation.setDeviceMetricsOverride", { width: 1200, height: 760, deviceScaleFactor: 1, mobile: false });
  await t.s("Page.addScriptToEvaluateOnNewDocument", { source: TRANSPORT });
  await t.go("/");
  if (!(await t.until(`document.querySelectorAll(".card").length >= 8`, 30000))) throw new Error("the desktop layout did not draw: " + J(t.errors.concat(t.logs).slice(-4)));
  await wait(500);
  const shot = async (name) => {
    if (!SHOTS) return;
    // For the picture only: no toast of an earlier step over it, and a drawn frame where the shell's preview would be (there is no shell here).
    await t.js(`(() => {
      const el = document.querySelector("#toast"); if (el) el.classList.remove("show");
      const svg = "data:image/svg+xml;charset=utf-8," + encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" width="640" height="360"><defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#614385"/><stop offset="1" stop-color="#516395"/></linearGradient></defs><rect width="640" height="360" fill="url(#g)"/></svg>');
      document.querySelectorAll(".card img, #d-insp-panel .i-prev img").forEach((i) => { i.src = svg; const c = i.closest(".card"); if (c) c.classList.remove("ld"); });
      return true;
    })()`);
    await wait(400);
    const r = await t.s("Page.captureScreenshot", { format: "png" });
    fs.writeFileSync(path.join(SHOTS, name + ".png"), Buffer.from(r.result.data, "base64"));
  };
  const cmds = () => t.js(`window.__cmds.map((c) => ({ cmd: c.cmd, ids: c.ids, id: c.id, req: c.req, edit: c.edit }))`);
  const clear = () => t.js(`window.__cmds.length = 0; true`);
  const rightClick = (id) => t.js(`(() => { const n = document.querySelector('.card[data-id="${id}"]'), r = n.getBoundingClientRect(); return n.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, button: 2, clientX: r.left + 20, clientY: r.top + 20 })); })()`);
  const menu = () => t.js(`[...document.querySelectorAll(".d-menu .mi .lbl")].map((x) => x.textContent)`);
  const pressMenu = (label) => t.js(`(() => { const b = [...document.querySelectorAll(".d-menu .mi")].find((x) => x.textContent.trim() === ${J(label)}); if (!b) return false; b.click(); return true; })()`);
  const closeMenu = () => t.js(`document.querySelector(".d-menu") && document.querySelector(".d-menu").remove(); true`);
  const select = (id) => t.js(`S.sel = new Set([${J(id)}]); S.focus = ${J(id)}; updateSel(); true`);
  const dialog = () => t.js(`(() => { const d = document.querySelector("#confirm-dialog"); return d ? { title: d.querySelector("h3").textContent, body: (d.querySelector(".body-text") || { textContent: "" }).textContent, toggle: d.querySelector("#dlg-toggle") ? { checked: d.querySelector("#dlg-toggle").checked, label: d.querySelector(".dlg-toggle span").textContent } : null } : null; })()`);
  const press = async (sel) => { await t.js(`document.querySelector("#confirm-dialog ${sel}").click(); true`); await wait(500); };

  // ---------------------------------------------------------------- 1. badges
  console.log("1: badges");
  const badges = await t.js(`Object.fromEntries([...document.querySelectorAll(".card")].map((n) => [n.dataset.id, ((b) => b ? (b.querySelector("svg") ? b.querySelector("svg").dataset.i + " " : "") + b.textContent : "")(n.querySelector(".badge"))]))`);
  check(badges.vclip === "clip 0:06" && badges.aclip === "clip 0:04" && badges.vid === "play mp4" && badges.aud === "music mp3" && badges.wma === "music wma" && badges.pic === "", "the clip icon with the length on both clips, play mp4, music mp3, music wma, none on a picture", badges);
  await wait(900);
  await shot("1-desktop-grid-badges");

  // ---------------------------------------------------------------- 2. the right-click menu
  console.log("2: the menu");
  await select("vclip");
  await rightClick("vclip");
  const mv = await menu();
  check(mv.includes("원본 열기") && mv.includes("원본 동영상을 기본 앱으로 열기") && mv.includes("원본 전체 복사") && mv.includes("원본 전체 내보내기…"), "a video clip: 원본 열기, and the open / copy / export names say the whole original", mv);
  check(!mv.includes("기본 앱으로 열기") && !mv.includes("복사") && !mv.includes("내보내기…"), "…and not the plain names", mv);
  await wait(900);
  await shot("2-desktop-clip-menu");
  await clear();
  await pressMenu("원본 동영상을 기본 앱으로 열기");
  await wait(400);
  let c = await cmds();
  check(c.some((x) => x.cmd === "open_external" && x.id === "vclip"), "…opening sends the clip's id (the core opens its original)", c);
  check(await t.js(`/클립 구간\\(0:12–0:18\\)이 아니라 원본 전체가 열립니다/.test((document.querySelector("#toast") || {}).textContent || "")`), "…and the toast says the whole file opens, not the span");
  await rightClick("vclip");
  await clear();
  await pressMenu("원본 전체 내보내기…");
  await wait(300);
  await closeMenu();
  await select("aclip");
  await rightClick("aclip");
  const ma = await menu();
  check(ma.includes("원본 오디오를 기본 앱으로 열기") && ma.includes("원본 전체 복사"), "an audio clip: 원본 오디오를 기본 앱으로 열기", ma);
  await closeMenu();
  await select("vid");
  await rightClick("vid");
  const mp = await menu();
  check(mp.includes("기본 앱으로 열기") && mp.includes("복사") && mp.includes("내보내기…") && !mp.includes("원본 열기"), "a video: the plain names, no 원본 열기", mp);
  await closeMenu();
  // copy of a clip goes out by the clip's id
  await select("vclip");
  await clear();
  await t.js(`copySelection(); true`);
  await wait(400);
  c = await cmds();
  check(c.some((x) => x.cmd === "copy" && J(x.ids) === J(["vclip"])), "Ctrl+C on a clip sends its id (the core copies the original, once)", c);
  check(await t.js(`/원본 전체를 복사했습니다/.test((document.querySelector("#toast") || {}).textContent || "")`), "…and the toast says the whole original");
  // the drag ghost
  await t.js(`startItemDrag({ clientX: 300, clientY: 200 }, ["vclip"]); true`);
  check(await t.js(`/클립은 원본 전체/.test(document.querySelector("#d-ghost").textContent)`), "the drag's ghost says a clip goes out as its whole original", await t.js(`document.querySelector("#d-ghost").textContent`));
  await t.js(`document.dispatchEvent(new PointerEvent("pointerup", { clientX: 5, clientY: 5 })); true`);

  // ---------------------------------------------------------------- 3. the inspector
  console.log("3: the inspector");
  if (!(await t.js(`!!document.querySelector("#d-insp-panel") && DK.inspector`))) await t.js(`setInspector(true); true`);
  await select("vclip");
  check(await t.until(`!!document.querySelector("#d-insp-panel #i-orig") && document.querySelector("#d-insp-panel #i-orig").textContent !== "…"`, 8000), "the inspector shows the clip");
  check(await t.js(`document.querySelector("#d-insp-panel #i-orig").textContent`) === "dance_ref.mp4 (0:12–0:18)", "the original line: name, type and span", await t.js(`document.querySelector("#d-insp-panel #i-orig").textContent`));
  check(await t.js(`!document.querySelector("#d-insp-panel #i-origopen").hidden`), "…with [원본 열기]");
  check(await t.js(`document.querySelector("#d-insp-panel #i-open").textContent.trim()`) === "원본 전체 열기", "the open-with button: 원본 전체 열기", await t.js(`document.querySelector("#d-insp-panel #i-open").textContent`));
  const fileLine = await t.js(`(() => { const f = document.querySelector("#d-insp-panel #i-file"); return (f.querySelector("svg") || { dataset: {} }).dataset.i + " " + f.textContent; })()`);
  check(/^clip 클립 · 0:06 · MP4 · 1920 × 1080/.test(fileLine), "the line under the name: the clip icon, 클립 · length · type · size of the picture", fileLine);
  await wait(900);
  await shot("2-desktop-clip-inspector");
  await select("orphan");
  await t.until(`document.querySelector("#d-insp-panel #i-orig") && document.querySelector("#d-insp-panel #i-orig").textContent !== "…"`, 8000);
  check(await t.js(`document.querySelector("#d-insp-panel #i-orig").textContent`) === "원본이 삭제됨" && await t.js(`document.querySelector("#d-insp-panel #i-origopen").hidden`), "a clip whose original is gone: '원본이 삭제됨', no button", await t.js(`document.querySelector("#d-insp-panel #i-orig").textContent`));
  await wait(900);
  await shot("2-desktop-clip-original-deleted");
  await clear();
  await t.js(`document.querySelector("#d-insp-panel #i-open").click(); true`);
  await wait(400);
  check(!(await cmds()).some((x) => x.cmd === "open_external") && await t.js(`/원본이 삭제됨/.test((document.querySelector("#toast") || {}).textContent || "")`), "원본 전체 열기 on it: nothing is sent, it says the original is deleted", await cmds());

  // ---------------------------------------------------------------- 4. the filter popover
  console.log("4: the kind filter");
  await t.js(`document.querySelector("#d-filter").click(); true`);
  check(await t.until(`!!document.querySelector("#fp-body [data-kind]")`, 5000), "the filter popover has a 종류 section");
  const chips = await t.js(`[...document.querySelectorAll("#fp-body [data-kind]")].map((b) => b.dataset.kind + ":" + b.textContent.trim())`);
  check(J(chips) === J(["image:이미지", "video:동영상", "audio:오디오", "link:링크"]), "…이미지, 동영상, 오디오, 링크", chips);
  await t.js(`document.querySelector('#fp-body [data-kind="audio"]').click(); true`);
  check(await t.until(`window.__lastList && window.__lastList.filters && window.__lastList.filters.kind === "audio"`, 5000), "오디오 sends filters.kind = audio");
  await t.until(`document.querySelectorAll(".card").length === 3`, 8000);
  const audioCards = await t.js(`[...document.querySelectorAll(".card")].map((n) => n.dataset.id).sort()`);
  check(J(audioCards) === J(["aclip", "aud", "wma"]), "…and the grid has the audio files and the audio clip", audioCards);
  await wait(900);
  await shot("6-desktop-audio-filter");
  // Remembered: a reload (a new start of the window) asks its first list with the kind.
  await t.js(`window.__lastList = null; true`);
  await t.s("Page.reload");
  check(await t.until(`!!window.__lastList && document.querySelectorAll(".card").length === 3 && !!document.querySelector("#d-filter")`, 30000) && await t.js(`S.filters.kind === "audio"`), "after a reload the kind is still on", await t.js(`[S.filters.kind, window.__lastList]`));
  await t.js(`document.querySelector("#d-filter").click(); true`);
  await t.until(`!!document.querySelector("#fp-body [data-kind]")`, 5000);
  await t.js(`document.querySelector('#fp-body [data-kind="image"]').click(); true`);
  await t.until(`window.__lastList.filters.kind === "image"`, 5000);
  await t.until(`document.querySelectorAll(".card").length === 1`, 8000);
  check(J(await t.js(`[...document.querySelectorAll(".card")].map((n) => n.dataset.id)`)) === J(["pic"]), "이미지: the picture only (no audio)");
  await t.js(`document.querySelector('#fp-body [data-kind="image"]').click(); true`);
  await t.until(`document.querySelectorAll(".card").length === 8`, 8000);
  check(await t.js(`!(window.__lastList.filters || {}).kind`), "pressed again: the kind is off");
  await t.js(`closeFilterPop && closeFilterPop(); setFilters(noFilters()); true`);
  await wait(300);

  // ---------------------------------------------------------------- 5. delete for good
  console.log("5: delete for good");
  await t.js(`DS.edit(["vid"], { trash: true }); true`);
  await wait(500);
  await t.js(`setView("trash"); true`);
  await t.until(`document.querySelectorAll(".card").length === 1`, 8000);
  await select("vid");
  await clear();
  await t.js(`window.__p = trashSelection(); true`);
  check(await t.until(`!!document.querySelector("#confirm-dialog #dlg-toggle")`, 8000), "영구 삭제… in the trash: the question has a box");
  let d = await dialog();
  check(d.toggle.checked && d.toggle.label === "이 원본으로 만든 클립 2개도 함께 삭제", "…'이 원본으로 만든 클립 2개도 함께 삭제' (2: the clip and the one whose original is gone is not its)", d);
  await wait(800);
  await shot("4-desktop-delete-original-clip-box");
  await press("#dlg-ok");
  await t.js(`window.__p`);
  await wait(400);
  c = await cmds();
  const del = c.find((x) => x.cmd === "batch" && x.req.action === "delete");
  check(del && J(del.req.ids.slice().sort()) === J(["vclip", "vclip2", "vid"]), "box on: one delete with the original and both its clips", del);
  await t.js(`setView("all"); true`);
  await wait(500);
  // box off: only the original
  const again = async () => { await t.js(`window.__items = ${J(ITEMS)}; DS.edit(["vid"], { trash: true }); true`); await wait(600); await t.js(`setView("trash"); true`); await wait(500); };
  await again();
  await t.until(`document.querySelectorAll(".card").length === 1`, 8000);
  await select("vid");
  await clear();
  await t.js(`window.__p = trashSelection(); true`);
  await t.until(`!!document.querySelector("#confirm-dialog #dlg-toggle")`, 8000);
  await t.js(`document.querySelector("#dlg-toggle").click(); true`);
  await press("#dlg-ok");
  await t.js(`window.__p`);
  await wait(400);
  c = await cmds();
  const del2 = c.find((x) => x.cmd === "batch" && x.req.action === "delete");
  check(del2 && J(del2.req.ids) === J(["vid"]), "box off: only the original is deleted", del2);
  // empty trash: the same question
  await t.js(`setView("all"); true`);
  await wait(400);
  await again();
  await clear();
  await t.js(`window.__p = emptyTrashAsk(); true`);
  await t.until(`!!document.querySelector("#confirm-dialog")`, 8000);
  d = await dialog();
  check(d.toggle && d.toggle.checked && /클립 2개/.test(d.toggle.label), "빈 휴지통: the same box", d);
  await press("#dlg-ok");
  await t.js(`window.__p`);
  await wait(500);
  c = await cmds();
  check(c.some((x) => x.cmd === "empty_trash") && c.some((x) => x.cmd === "batch" && x.req.action === "delete" && x.req.ids.includes("vclip")), "…the trash is emptied, then the clip goes", c);
  await t.js(`setView("all"); true`);

  // ---------------------------------------------------------------- 6. out of the lock
  console.log("6: out of a locked folder");
  await t.js(`window.__items = ${J(ITEMS)}; refresh(); true`);
  await wait(600);
  await select("vclip");
  await clear();
  await t.js(`window.__p = batch("move_folder", { folder: "S" }, ""); true`);
  await wait(500);
  check(!(await dialog()), "to a folder under the same lock: no question");
  await t.js(`window.__items.find((x) => x.id === "vclip").folders = ["L"]; refresh(); true`);
  await wait(500);
  await select("vclip");
  await clear();
  await t.js(`window.__p = batch("move_folder", { folder: "P" }, ""); true`);
  check(await t.until(`!!document.querySelector("#confirm-dialog")`, 8000), "to a folder outside the lock: it asks");
  d = await dialog();
  check(d.title === "클립을 잠금 밖으로 옮길까요?" && /미리보기 한 장이 잠금 밖에 보입니다/.test(d.body), "…'미리보기 한 장이 잠금 밖에 보입니다'", d);
  await wait(800);
  await shot("5-desktop-clip-out-of-lock-confirm");
  await press("#dlg-no");
  await t.js(`window.__p`);
  c = await cmds();
  check(!c.some((x) => x.cmd === "edit" && x.edit.move_folder === "P"), "cancel: nothing is sent", c);
  await t.js(`window.__p = batch("move_folder", { folder: "P" }, ""); true`);
  await t.until(`!!document.querySelector("#confirm-dialog")`, 8000);
  await press("#dlg-ok");
  await t.js(`window.__p`);
  await wait(300);
  c = await cmds();
  check(c.some((x) => x.cmd === "edit" && x.edit.move_folder === "P" && J(x.ids) === J(["vclip"])), "[옮기기]: the edit is sent", c);

  check(!t.errors.length, "no page errors", t.errors.slice(0, 3));
} catch (e) {
  console.log("  FAIL", e && e.stack);
  fails++;
} finally {
  if (br) await br.close();
  srv.close();
  await wait(300);
  rmrf(tmp);
}
console.log(fails ? `${fails} failed` : "desk_clip: all passed");
process.exit(fails ? 1 : 0);
