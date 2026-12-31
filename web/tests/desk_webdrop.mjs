// A browser's picture dropped on the desktop's library window (docs/DESKTOP_IPC.md §11.5): the
// desktop screens in headless Edge with a fake `window.__TAURI__` that plays the shell (its `gl:shell` events and its `shell` ops).
//  1. the hint "스크랩북에 추가" over the window for a browser's drag (`web: true`, no paths; Firefox's one temp file too), in a folder
//     "'…' 폴더에 추가", none in the trash; gone when the drag leaves
//  2. the drop asks the shell for the picture by its token (`web_drop {token, folder}`: the open folder, none in all), the answer's
//     message is the toast; an address alone (`count: 0`) goes the same way; a failure says its error
//  3. as for files: the trash refuses; a closed locked folder asks for its password (cancelled: nothing is added), and so
//     does the grid's selection dropped on it in the sidebar
//  4. a drag out of our own playing video frame (a link item's embedded player) is not added; another video's picture is
//  5. a file drop (paths) goes on as before: `upload`
//
//   node web/tests/desk_webdrop.mjs [browser.exe] [--port 8984]
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const arg = (k, d) => { const i = argv.indexOf("--" + k); return i >= 0 ? argv[i + 1] : d; };
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const PORT = +arg("port", 0);
const J = JSON.stringify;

const base = (o) => ({ ext: "", mime: "", size: 0, width: 0, height: 0, tags: [], folders: [], annotation: "", url: "", star: 0, palette: [], added: 1763000000000, modified: 1763000000000, deleted: false, has_thumb: false, members: [], file: true, ...o });
const ITEMS = [
  base({ id: "a", name: "a", ext: "png", mime: "image/png", size: 800000, width: 1600, height: 1000, added: 1763000010000 }),
  base({ id: "b", name: "b", ext: "png", mime: "image/png", size: 800000, width: 1000, height: 1000, added: 1763000020000 }),
];
const TRANSPORT = `
window.__cmds = []; window.__shell = []; window.__listeners = {}; window.__open = false;
window.__items = ${J(ITEMS)};
window.__TAURI__ = {
  core: {
    invoke: async (cmd, payload) => {
      if (cmd !== "gl") {
        window.__shell.push(payload);
        if (payload && payload.op === "web_drop") {
          if (payload.args.token === "gone") return { v: 1, id: null, ok: false, code: "not_found", error: "this dropped picture is not held any more" };
          return { v: 1, id: null, ok: true, result: { message: "'web.png'을(를) 추가했습니다", ids: ["w1"] } };
        }
        return { maximized: false, on_top: false, focused: true, demo: false };
      }
      const env = JSON.parse(new TextDecoder().decode(payload));
      const items = window.__items;
      if (env.cmd === "unlock") {
        if (env.pw !== "folder pw") return new TextEncoder().encode(JSON.stringify({ v: 1, id: env.id, ok: false, code: "wrong_password", error: "wrong" }));
        window.__open = true;
      }
      const answer = () => {
        if (!["list", "counts", "status", "folders", "info", "sync_status", "settings", "space", "devices", "members", "member_state", "backup", "recently_deleted", "missing_originals", "plain_copies"].includes(env.cmd)) window.__cmds.push(env);
        switch (env.cmd) {
          case "status": return { state: "open", name: "내 스크랩북", demo: false };
          case "folders": return [{ id: "L", name: "비공개", parent: null, color: "", locked: true, open: window.__open }, { id: "P", name: "자세 참고", parent: null, color: "", locked: false, open: false }];
          case "counts": return { all: items.length, uncat: items.length, untagged: items.length, trash: 0, tags: [], exts: [], folders: {} };
          case "info": return { device: "DESKTOP", dir: "C:\\\\Pictures\\\\Gleanash", hidden: 0, broken: 0, needs_key: [] };
          case "sync_status": return { relay: true, running: true, role: "archive", local_only: 0, wanted: 0, parked: 0, error: "", diverged: false, transfers: [], peers: [] };
          case "settings": return { lang: "ko", relay: "", keep_running: true, dpapi: true, remember_key: true, direct: true };
          case "space": return { full: null, read_only: false, unsaved: false, text: "" };
          case "devices": case "members": case "recently_deleted": case "missing_originals": return [];
          case "member_state": return { me: "m1" };
          case "backup": return { dest: "", every: "off", last: null, archives_unseen: [] };
          case "plain_copies": return { now: 0, idle_ms: 0, n: 0, pending: 0, foreign: 0, copies: [] };
          case "upload": return { message: env.paths.length + "개를 추가했습니다", ids: [] };
          case "list": return { rev: 1, total: items.length, offset: 0, items: items.slice() };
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
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + J(got).slice(0, 700))); if (!ok) fails++; return ok; };
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-desk-webdrop-"));
const DIST = path.join(tmp, "dist");
const built = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${DIST}`], { encoding: "utf8" });
if (built.status !== 0) { console.error(built.stderr || built.stdout); process.exit(1); }
const srv = await serveDist(DIST, PORT);
let br = null;
try {
  br = await browser({ exe: EXE, profile: path.join(tmp, "profile"), base: srv.base });
  const t = await br.tab();
  await t.s("Emulation.setDeviceMetricsOverride", { width: 1200, height: 760, deviceScaleFactor: 1, mobile: false });
  await t.s("Page.addScriptToEvaluateOnNewDocument", { source: TRANSPORT });
  await t.go("/");
  if (!(await t.until(`document.querySelectorAll(".card").length >= 2`, 30000))) throw new Error("the desktop layout did not draw: " + J(t.errors.concat(t.logs).slice(-4)));
  await wait(500);
  const shell = (payload) => t.js(`(window.__listeners["gl:shell"] || []).forEach((fn) => fn({ payload: ${J(payload)} })); true`);
  const hint = () => t.js(`(() => { const h = document.querySelector("#drop-hint"); return h.classList.contains("on") ? h.textContent : null; })()`);
  const drops = () => t.js(`window.__shell.filter((s) => s.op === "web_drop").map((s) => s.args)`);
  const toast = () => t.js(`(document.querySelector("#toast.show") || {}).textContent || ""`);
  const clearToast = () => t.js(`(() => { const e = document.querySelector("#toast"); e.classList.remove("show"); e.textContent = ""; return true; })()`);
  const web = (o) => ({ token: "t1", count: 1, names: ["x.png"], url: null, src: "https://example.com/x.png", ...o });

  // ---------------------------------------------------------------- 1. the hint
  console.log("1: the hint");
  await shell({ kind: "drag", on: true, paths: [], web: true });
  check((await hint()) === "스크랩북에 추가", "a browser's drag (no paths): 스크랩북에 추가", await hint());
  await shell({ kind: "drag", on: false });
  check((await hint()) === null, "...gone when it leaves", await hint());
  await shell({ kind: "drag", on: true, paths: ["C:\\Users\\x\\AppData\\Local\\Temp\\firefox\\x.png"], web: true });
  check((await hint()) === "스크랩북에 추가", "Firefox's temp file with it: the hint too", await hint());
  await shell({ kind: "drag", on: false });
  await shell({ kind: "drag", on: true, paths: ["C:\\Users\\x\\AppData\\Local\\Temp\\gleanash-plain\\0123456789\\drag\\abc\\a.jpg"] });
  check((await hint()) === null, "our own drag out coming back: none", await hint());
  await shell({ kind: "drag", on: false });
  await t.js(`setView("folder:P"); true`);
  await shell({ kind: "drag", on: true, paths: [], web: true });
  check((await hint()) === "'자세 참고' 폴더에 추가", "in a folder: its name", await hint());
  await shell({ kind: "drag", on: false });
  await t.js(`setView("trash"); true`);
  await shell({ kind: "drag", on: true, paths: [], web: true });
  check((await hint()) === null, "in the trash: none", await hint());
  await shell({ kind: "drag", on: false });

  // ---------------------------------------------------------------- 2. the drop asks the shell for the picture
  console.log("2: web_drop");
  await t.js(`setView("all"); true`);
  await clearToast();
  await shell({ kind: "drop", web: web(), x: 400, y: 300 });
  await wait(400);
  let d = await drops();
  check(d.length === 1 && d[0].token === "t1" && !d[0].folder, "web_drop {token}, no folder in all", d);
  check((await toast()).includes("'web.png'을(를) 추가했습니다"), "the answer's message is the toast", await toast());
  check((await hint()) === null, "no hint after the drop");
  await t.js(`setView("folder:P"); true`);
  await clearToast();
  await shell({ kind: "drop", web: web({ token: "t2" }), x: 400, y: 300 });
  await wait(400);
  d = await drops();
  check(d.length === 2 && d[1].token === "t2" && d[1].folder === "P", "in a folder: its id goes with it", d);
  await t.js(`setView("all"); true`);
  await shell({ kind: "drop", web: web({ token: "t3", count: 0, names: [], src: null, url: "https://example.com/page" }), x: 400, y: 300 });
  await wait(400);
  d = await drops();
  check(d.length === 3 && d[2].token === "t3", "an address alone (count 0) goes the same way", d);
  await clearToast();
  await shell({ kind: "drop", web: web({ token: "gone" }), x: 400, y: 300 });
  await wait(400);
  check((await toast()).includes("not held any more") && (await t.js(`document.querySelector("#toast").classList.contains("err")`)), "a refusal says its error", await toast());

  // ---------------------------------------------------------------- 3. the trash refuses, a closed locked folder asks
  console.log("3: the trash, a closed locked folder");
  await t.js(`setView("trash"); true`);
  await clearToast();
  await shell({ kind: "drop", web: web({ token: "t4" }), x: 400, y: 300 });
  await wait(400);
  check((await drops()).length === 4 && (await toast()).includes("휴지통에는 붙여넣을 수 없습니다"), "the trash: refused, said, the shell not asked", [await drops(), await toast()]);
  await t.js(`setView("folder:L"); true`);
  await clearToast();
  await shell({ kind: "drop", web: web({ token: "t5" }), x: 400, y: 300 });
  await wait(400);
  const asked = () => t.until(`!!document.querySelector("#text-dialog.open") && document.querySelector("#text-dialog h3").textContent.includes("비공개")`, 4000);
  const answer = (pw) => t.js(`(() => { const d = document.querySelector("#text-dialog.open"); d.querySelector("#dlg-in").value = ${J(pw)}; d.querySelector("#dlg-form").requestSubmit(); return true; })()`);
  check(await asked() && (await drops()).length === 4, "a closed locked folder: its password is asked, the shell not yet", await drops());
  await t.js(`document.querySelector("#dlg-no").click(); true`);
  await wait(500);
  check((await drops()).length === 4 && !(await t.js(`!!document.querySelector("#text-dialog")`)), "...cancelled: nothing is added", await drops());
  await t.js(`setView("all"); true`);
  await t.js(`(() => { const el = document.querySelector('#d-side [data-folder="L"]'), r = el.getBoundingClientRect(), at = { clientX: r.x + 40, clientY: r.y + r.height / 2, bubbles: true };
    startItemDrag(new PointerEvent("pointermove", at), ["a"]); document.dispatchEvent(new PointerEvent("pointerup", at)); return true; })()`);
  check(await asked() && !(await t.js(`__cmds.some((c) => c.cmd === "edit")`)), "an item dropped on it in the sidebar: asked too");
  await answer("nope");
  check(await t.until(`document.querySelector("#dlg-err").textContent === "폴더 비밀번호가 틀렸습니다"`, 4000), "...a wrong password is said in place");
  await answer("folder pw");
  check(await t.until(`__cmds.some((c) => c.cmd === "edit" && JSON.stringify(c).includes('"L"'))`, 4000), "...the right one: the item goes in", await t.js(`__cmds`));
  await t.js(`(async () => { window.__open = false; await DS.loadAll(); setView("folder:L"); return true; })()`);
  await shell({ kind: "drop", paths: ["C:\\in\\l.jpg"], files: ["C:\\in\\l.jpg"], x: 400, y: 300 });
  await asked();
  await answer("folder pw");
  check(await t.until(`__cmds.some((c) => c.cmd === "upload" && c.folder === "L")`, 4000), "a file dropped on the closed folder's view: uploaded into it after the password", await t.js(`__cmds`));
  await t.js(`__cmds.length = 0; setView("all"); true`);
  await wait(400);

  // ---------------------------------------------------------------- 4. our own player
  console.log("4: our own player");
  await t.js(`document.body.insertAdjacentHTML("beforeend", '<div class="lk-media playing" id="fake-player"><iframe data-canon="youtube:dQw4w9WgXcQ" data-vid="dQw4w9WgXcQ"></iframe></div>'); true`);
  await clearToast();
  await shell({ kind: "drop", web: web({ token: "t6", src: "https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg", url: "https://www.youtube.com/watch?v=dQw4w9WgXcQ" }), x: 400, y: 300 });
  await wait(400);
  check((await drops()).length === 4 && (await toast()) === "", "the playing video's own thumbnail or link: ignored, nothing said", [await drops(), await toast()]);
  await shell({ kind: "drop", web: web({ token: "t7", src: "https://i.ytimg.com/vi/OTHERVIDEO1/hqdefault.jpg", url: "https://www.youtube.com/watch?v=OTHERVIDEO1" }), x: 400, y: 300 });
  await wait(400);
  check((await drops()).length === 5, "another video's picture: added", await drops());
  await t.js(`document.querySelector("#fake-player").remove(); true`);
  await shell({ kind: "drop", web: web({ token: "t8", src: "https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg" }), x: 400, y: 300 });
  await wait(400);
  check((await drops()).length === 6, "with no player on screen the same picture is added", await drops());

  // ---------------------------------------------------------------- 5. files go on as before
  console.log("5: files");
  await shell({ kind: "drop", paths: ["C:\\in\\a.jpg"], files: ["C:\\in\\a.jpg"], x: 400, y: 300 });
  await wait(400);
  check((await t.js(`__cmds.filter((c) => c.cmd === "upload").length`)) === 1 && (await drops()).length === 6, "a file drop is an upload still", await t.js(`__cmds`));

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
console.log(fails ? `${fails} failed` : "desk_webdrop: all passed");
process.exit(fails ? 1 : 0);
