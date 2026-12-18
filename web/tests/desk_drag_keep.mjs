// The desktop's "keep dragged-out files" setting and its drag-out notices (GL-442), in headless Edge
// with a fake `window.__TAURI__` that plays the shell and the dispatcher's settings:
//  1. the setting row shows only when `drag_keep_supported` is true (Windows); its switch saves
//     `drag_keep_default` or, without one, asks `pick_folder`; "폴더 바꾸기" saves the picked folder;
//     turning it off saves `null`; a refused folder says its error and keeps the switch in step
//  2. a drop on another app that kept nothing (`target: "app", kept: 0`) shows the notice once per run
//     with a button that opens Settings; `target: "shell"` shows none; `kept > 0` confirms once
//  3. our own drag coming back from the keep folder shows no drop hint and adds nothing while the drag
//     runs, and the same file dragged in from Explorer afterwards is a normal add
//  Screenshots: `--shots=<dir>`.
//
//   node web/tests/desk_drag_keep.mjs [browser.exe] [--shots=<dir>]
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const SHOTS = (argv.find((a) => a.startsWith("--shots=")) || "").slice(8);
if (SHOTS) fs.mkdirSync(SHOTS, { recursive: true });
const J = JSON.stringify;

const TRANSPORT = `
window.__mock = {
  supported: true,
  keep: null,
  def: "C:\\\\Users\\\\x\\\\Pictures\\\\Gleanash",
  pick: "C:\\\\Users\\\\x\\\\Pictures\\\\Custom",
  error: "",
  sets: [],
  picks: [],
  uploads: [],
  shell: [],
  listeners: {},
};
window.__emit = (name, payload) => (window.__mock.listeners[name] || []).forEach((fn) => fn({ payload }));
window.__TAURI__ = {
  core: { invoke: async (cmd, payload) => {
    const m = window.__mock;
    if (cmd !== "gl") {
      m.shell.push({ op: payload.op, args: payload.args || {} });
      if (payload.op === "pick_folder") { m.picks.push(payload.args || {}); return [m.pick]; }
      if (payload.op === "prepare_drag") return 1;
      return { maximized: false, on_top: false, focused: true, demo: false };
    }
    const env = JSON.parse(new TextDecoder().decode(payload));
    const settings = () => ({ lang: "ko", relay: "", web_origin: "", keep_running: true, autostart: true, dpapi: true, remember_key: true, direct: true,
      drag_keep_dir: m.keep, drag_keep_default: m.def, drag_keep_supported: m.supported });
    const answer = () => {
      switch (env.cmd) {
        case "status": return { state: "open", name: "내 스크랩북", demo: false };
        case "folders": return [];
        case "counts": return { all: 1, uncat: 1, untagged: 1, trash: 0, tags: [], exts: [], folders: {} };
        case "info": return { device: "DESKTOP", dir: "C:\\\\Pictures\\\\Gleanash", hidden: 0, broken: 0, needs_key: [] };
        case "sync_status": return { relay: true, running: true, role: "archive", local_only: 0, wanted: 0, parked: 0, error: "", diverged: false, transfers: [], peers: [] };
        case "settings": return settings();
        case "set_settings": {
          m.sets.push(Object.prototype.hasOwnProperty.call(env, "drag_keep_dir") ? { drag_keep_dir: env.drag_keep_dir } : { ...env });
          if (m.error) { return { __err: true, error: m.error, code: "bad_request" }; }
          if (Object.prototype.hasOwnProperty.call(env, "drag_keep_dir")) m.keep = env.drag_keep_dir;
          return settings();
        }
        case "space": return { full: null, read_only: false, unsaved: false, text: "" };
        case "devices": case "members": case "recently_deleted": case "missing_originals": case "clips_of": return [];
        case "member_state": return { me: "m1" };
        case "backup": return { dest: "", every: "off", last: null, archives_unseen: [] };
        case "plain_copies": return { now: 0, idle_ms: 0, n: 0, pending: 0, foreign: 0, copies: [] };
        case "upload": m.uploads.push(env.paths); return { message: env.paths.length + "개를 추가했습니다", ids: [] };
        case "list": return { rev: 1, total: 1, offset: 0, items: [{ id: "p0", name: "pose", ext: "jpg", mime: "image/jpeg", size: 900000, width: 2400, height: 1800, added: 1763000000000, modified: 1763000000000, deleted: false, has_thumb: false, members: [], file: true, tags: [], folders: [], annotation: "", url: "", star: 0, palette: [] }] };
        default: return null;
      }
    };
    const r = answer();
    const out = r && r.__err ? { v: 1, id: env.id, ok: false, error: r.error, code: r.code } : { v: 1, id: env.id, ok: true, result: r };
    return new TextEncoder().encode(JSON.stringify(out));
  } },
  event: { listen: async (name, fn) => { (window.__mock.listeners[name] = window.__mock.listeners[name] || []).push(fn); return () => {}; } },
};
`;

let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + J(got).slice(0, 700))); if (!ok) fails++; return ok; };
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-desk-dragkeep-"));
const DIST = path.join(tmp, "dist");
const built = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${DIST}`], { encoding: "utf8" });
if (built.status !== 0) { console.error(built.stderr || built.stdout); process.exit(1); }
const srv = await serveDist(DIST);
let br = null;
const KEEP = "C:\\Users\\x\\Pictures\\Gleanash";
const SHOT_FILES = [];
try {
  br = await browser({ exe: EXE, profile: path.join(tmp, "profile"), base: srv.base });
  const t = await br.tab();
  const W = 1280, H = 860;
  await t.s("Emulation.setDeviceMetricsOverride", { width: W, height: H, deviceScaleFactor: 1, mobile: false });
  await t.s("Page.addScriptToEvaluateOnNewDocument", { source: TRANSPORT });
  await t.go("/");
  if (!(await t.until(`!!document.querySelector("#d-side")`, 30000))) throw new Error("the desktop layout did not draw: " + J(t.errors.concat(t.logs).slice(-4)));
  await wait(400);
  const shot = async (name, clip) => {
    if (!SHOTS) return;
    await wait(250);
    const r = await t.s("Page.captureScreenshot", { format: "png", ...(clip ? { clip: { ...clip, scale: 1 } } : {}) });
    const file = path.join(SHOTS, name + ".png");
    fs.writeFileSync(file, Buffer.from(r.result.data, "base64"));
    SHOT_FILES.push(file);
  };
  const sheet = async () => {
    await t.js(`openDeskSettings(); true`);
    await t.until(`!!document.querySelector("#settings #s-keep")`, 5000);
    await wait(350);
  };
  const closeSheets = async () => { await t.js(`while (document.querySelector(".sheet.open")) closeTop(); true`); await wait(250); };
  const shell = (payload) => t.js(`__emit("gl:shell", ${J(payload)}); true`);
  const hint = () => t.js(`(() => { const h = document.querySelector("#drop-hint"); return h && h.classList.contains("on") ? h.textContent : null; })()`);
  const toastText = () => t.js(`(document.querySelector("#toast.show") || {}).textContent || ""`);
  const toastKind = () => t.js(`(document.querySelector("#toast.show") || { className: "" }).className`);
  const toastAction = () => t.js(`(() => { const b = document.querySelector("#toast.show .tact"); return b ? b.textContent : null; })()`);
  const clearToast = () => t.js(`(() => { const e = document.querySelector("#toast"); if (e) { e.classList.remove("show"); e.textContent = ""; } return true; })()`);
  const sets = () => t.js(`__mock.sets`);
  const uploads = () => t.js(`__mock.uploads`);
  const onState = () => t.js(`({ present: !!document.querySelector("#s-dragkeep-on"), checked: !!document.querySelector("#s-dragkeep-on")?.checked, cur: (() => { const c = document.querySelector("#s-dragkeep-cur"); return !!c && !c.hidden; })(), path: (document.querySelector("#s-dragkeep-path") || {}).textContent || "" })`);
  const label = (sel) => t.js(`(document.querySelector(${J(sel)}) || {}).textContent || ""`);

  // ---------------------------------------------------------------- 1. settings
  console.log("1: the keep-folder setting");
  await sheet();
  let st = await onState();
  check(st.present && !st.checked && !st.cur, "Windows: the row shows, off, no folder row", st);
  const keepLabel = await t.js(`(document.querySelector("#s-dragkeep-on").closest("label") || {}).textContent || ""`);
  check(keepLabel.includes("끌어낸 파일 보관") && keepLabel.includes("암호화되지 않은 사본"), "the label and the one-line explanation", keepLabel);
  await t.js(`document.querySelector("#s-dragkeep-on").scrollIntoView({ block: "center" }); true`);
  await wait(200);
  await shot("1-settings-off");
  await t.js(`document.querySelector("#s-dragkeep-on").click(); true`);
  check(await t.until(`__mock.sets.length === 1`, 4000), "turning it on calls set_settings");
  let s = await sets();
  check(s.length === 1 && s[0].drag_keep_dir === KEEP, "…with drag_keep_default", s);
  check(await t.until(`!!document.querySelector("#s-dragkeep-cur") && !document.querySelector("#s-dragkeep-cur").hidden`, 3000), "the folder row shows");
  st = await onState();
  check(st.checked && st.cur && st.path === KEEP, "the current folder and the switch are drawn", st);
  check((await t.js(`(document.querySelector("#s-dragkeep-pick") || {}).textContent || ""`)).trim() === "폴더 바꾸기", "the button says 폴더 바꾸기", await t.js(`(document.querySelector("#s-dragkeep-pick") || {}).textContent`));
  await t.js(`document.querySelector("#s-dragkeep-cur").scrollIntoView({ block: "center" }); true`);
  await wait(200);
  await shot("2-settings-on");
  await t.js(`document.querySelector("#s-dragkeep-pick").click(); true`);
  check(await t.until(`__mock.sets.length === 2`, 4000), "폴더 바꾸기 asks the folder dialog and saves");
  s = await sets();
  check(s.length === 2 && s[1].drag_keep_dir === "C:\\Users\\x\\Pictures\\Custom" && (await t.js(`__mock.picks.length`)) === 1 && (await t.js(`__mock.picks[0].title`)) === "끌어낸 파일 보관 폴더", "…with pick_folder's answer", [s, await t.js(`__mock.picks`)]);
  check((await onState()).path === "C:\\Users\\x\\Pictures\\Custom", "the row shows the picked folder", await onState());
  await t.js(`document.querySelector("#s-dragkeep-on").click(); true`);
  check(await t.until(`__mock.sets.length === 3`, 4000), "turning it off saves null");
  s = await sets();
  check(s[2].drag_keep_dir === null && !(await onState()).cur && !(await onState()).checked, "…and hides the folder row", [s[2], await onState()]);
  // A refused folder: the error toast, the switch back in step.
  await t.js(`__mock.error = "폴더를 만들 수 없습니다"; __mock.pick = "C:\\\\Users\\\\x\\\\Pictures\\\\Bad"; document.querySelector("#s-dragkeep-on").click(); true`);
  check(await t.until(`(document.querySelector("#toast.show") || {}).textContent === "폴더를 만들 수 없습니다"`, 4000), "a refusal says its error in a toast", await toastText());
  st = await onState();
  check(!st.checked && !st.cur, "the switch stays off after the refusal", st);
  await t.js(`__mock.error = ""; __mock.pick = "C:\\\\Users\\\\x\\\\Pictures\\\\Custom"; true`);
  await clearToast();
  await closeSheets();
  // No default folder: turning it on asks the folder dialog.
  await t.js(`__mock.def = null; __mock.pick = "C:\\\\Users\\\\x\\\\Pictures\\\\Picked"; true`);
  await sheet();
  await t.js(`document.querySelector("#s-dragkeep-on").click(); true`);
  check(await t.until(`__mock.sets.length === 5`, 4000), "without a default folder, turning it on asks pick_folder");
  s = await sets();
  check(s[4].drag_keep_dir === "C:\\Users\\x\\Pictures\\Picked" && (await t.js(`__mock.picks.length`)) === 2, "…and saves the answer", [s, await t.js(`__mock.picks.length`)]);
  await closeSheets();
  // macOS: no row at all.
  await t.js(`__mock.supported = false; __mock.keep = null; true`);
  await sheet();
  check((await onState()).present === false, "macOS (drag_keep_supported false): no row", await onState());
  await closeSheets();
  // Back on Windows with the keep folder set: the page knows it for own drags.
  await t.js(`__mock.supported = true; __mock.keep = ${J(KEEP)}; __mock.def = ${J(KEEP)}; true`);
  await sheet();
  check((await onState()).checked && (await onState()).path === KEEP, "the saved keep folder shows when the settings opens", await onState());
  await closeSheets();
  check((await t.js(`DRAG_KEEP_DIR`)) === KEEP, "the page kept drag_keep_dir", await t.js(`DRAG_KEEP_DIR`));

  // ---------------------------------------------------------------- 2. drag-out notices
  console.log("2: the drag-out notices");
  await clearToast();
  await shell({ kind: "drag_out", state: "end", result: "copy", n: 1, target: "shell", kept: 0 });
  await wait(250);
  check((await toastText()) === "1개를 내보냈습니다", "target shell: the usual exported toast, no notice", await toastText());
  await clearToast();
  const WARN = "이 프로그램은 파일을 복사하지 않고 위치만 기억할 수 있습니다. 끌어낸 파일은 잠시 뒤 지워집니다. 계속 쓸 파일은 내보내기를 쓰거나 설정에서 보관 폴더를 켜세요.";
  await shell({ kind: "drag_out", state: "end", result: "copy", n: 2, target: "app", kept: 0 });
  await wait(250);
  check((await toastText()).startsWith(WARN), "target app, kept 0: the notice", await toastText());
  check((await toastAction()) === "설정 열기" && (await toastKind()).includes("act"), "…with a button to open Settings", [await toastAction(), await toastKind()]);
  await shot("3-toast-notice", { x: 0, y: 0, width: W, height: H });
  await t.js(`document.querySelector("#toast.show .tact").click(); true`);
  check(await t.until(`!!document.querySelector("#settings #s-dragkeep-on")`, 5000), "the toast's button opens Settings", await t.js(`!!document.querySelector("#settings")`));
  await closeSheets();
  await clearToast();
  await shell({ kind: "drag_out", state: "end", result: "copy", n: 2, target: "app", kept: 0 });
  await wait(250);
  check((await toastText()) === "2개를 내보냈습니다", "the notice is shown once per run; then the exported toast", await toastText());
  await clearToast();
  await shell({ kind: "drag_out", state: "end", result: "copy", n: 3, target: "app", kept: 3 });
  await wait(250);
  check((await toastText()) === "보관 폴더에 3개를 남겼습니다" && (await toastKind()).includes("ok"), "kept > 0: the keep-folder confirmation", [await toastText(), await toastKind()]);
  await shot("4-toast-kept", { x: 0, y: 0, width: W, height: H });
  await clearToast();
  await shell({ kind: "drag_out", state: "end", result: "copy", n: 3, target: "app", kept: 3 });
  await wait(250);
  check((await toastText()) === "3개를 내보냈습니다", "the confirmation is once per run too", await toastText());

  // ---------------------------------------------------------------- 3. own drag coming back
  console.log("3: our own drag returning from the keep folder");
  const keptFile = KEEP + "\\pose.jpg";
  const keptSlash = "C:/Users/x/Pictures/Gleanash/pose.jpg";
  await shell({ kind: "drag_out", state: "started" });
  await shell({ kind: "drag", on: true, paths: [keptFile] });
  await wait(150);
  check((await hint()) === null, "during our drag: the keep folder's file shows no drop hint", await hint());
  await shell({ kind: "drag", on: true, paths: [keptSlash] });
  await wait(150);
  check((await hint()) === null, "…also with forward slashes or another case", await hint());
  await shell({ kind: "drop", paths: [keptFile], files: [keptFile], x: 400, y: 300 });
  await wait(300);
  check((await uploads()).length === 0, "…and dropped back on the window it is not added", await uploads());
  await shell({ kind: "drag_out", state: "end", result: "inside", n: 1, target: null, kept: 0 });
  await wait(150);
  // A file dragged by hand from the keep folder in Explorer is a normal add.
  await shell({ kind: "drag", on: true, paths: [keptFile] });
  await wait(150);
  check((await hint()) !== null, "from Explorer after the drag: the drop hint shows", await hint());
  await shell({ kind: "drop", paths: [keptFile], files: [keptFile], x: 400, y: 300 });
  await wait(400);
  check(J(await uploads()) === J([[keptFile]]), "…and its drop adds the file", await uploads());

  check(!t.errors.length, "no page errors", t.errors.slice(0, 3));
  if (SHOT_FILES.length) console.log(SHOT_FILES.map((f) => "  " + f).join("\n"));
} catch (e) {
  console.log("  FAIL", e && e.stack);
  fails++;
} finally {
  if (br) await br.close();
  srv.close();
  await wait(300);
  rmrf(tmp);
}
console.log(fails ? `${fails} failed` : "desk_drag_keep: all passed");
process.exit(fails ? 1 : 0);
