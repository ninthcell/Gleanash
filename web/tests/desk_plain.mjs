// "풀어 둔 원본" in the page (web/js/7f-plain.js): the first-time toast, the line at the bottom (not over the viewer),
// the sheet with a file another app saved (add, export, discard), "지금 모두 지우기", the "자세히" text, the toast after
// locking a folder again, and that Gleanash Go (no `caps.plainCopies`) shows nothing. Headless Edge with a fake `window.__TAURI__`
// that keeps the copies' list the backend would keep (as desk_update.mjs does); the real program: desktop-tauri/tools/e2e-plain.mjs.
//
//   node web/tests/desk_plain.mjs [browser.exe] [--port 8979] [--shots] [--out target/shots-desktop]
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
const SHOTS = argv.includes("--shots");
const OUT = path.resolve(ROOT, arg("out", "target/shots-desktop"));
const W = 1200, H = 760;
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 600))); if (!ok) fails++; return ok; };

// A small library so the window behind the band looks like one (previews are drawings, not gl.localhost).
const ITEMS = Array.from({ length: 12 }, (_, i) => ({
  id: "demo" + String(i).padStart(2, "0"), name: ["sunset_ridge", "harbor_morning", "night_sky", "pastel_hills", "lagoon", "desert_glow"][i % 6] + "_" + (i + 1), ext: "png", mime: "image/png",
  size: 900000, width: 1600, height: 1000 + (i % 3) * 200, tags: [], folders: [], annotation: "", url: "", star: 0, palette: [], added: 1763000000000 + i * 86400000, modified: 1763000000000 + i * 86400000,
  deleted: false, has_thumb: true, members: [], file: true,
}));
const THUMB = `(it) => { const i = +it.id.slice(4), hue = 20 + i * 23; const svg = '<svg xmlns="http://www.w3.org/2000/svg" width="320" height="240"><defs><linearGradient id="g" x1="0" y1="0" x2=".3" y2="1"><stop offset="0" stop-color="hsl(' + hue + ',55%,78%)"/><stop offset="1" stop-color="hsl(' + hue + ',35%,32%)"/></linearGradient></defs><rect width="320" height="240" fill="url(#g)"/></svg>'; return "data:image/svg+xml;charset=utf-8," + encodeURIComponent(svg); }`;


// The mock command surface. `window.__mock`: {copies, calls, fire(ev), plain(n)}.
const TRANSPORT = `
(() => {
  const listeners = {};
  const mock = window.__mock = { copies: [], calls: [], shell: [], now: 1796428800000, pick: "C:/Users/me/Out", left: 0 };
  const items = ${JSON.stringify(ITEMS)};
  mock.fire = (ev) => { for (const f of listeners["gl:event"] || []) f({ payload: ev }); };
  mock.event = () => { const c = mock.copies; mock.fire({ v: 1, ev: "plain_copies", n: c.filter((x) => !x.foreign && !x.prepared).length, pending: c.filter((x) => x.pending).length, foreign: c.filter((x) => x.foreign).length }); };
  const list = () => ({ now: mock.now, idle_ms: 900000, n: mock.copies.filter((x) => !x.foreign && !x.prepared).length, pending: mock.copies.filter((x) => x.pending).length, foreign: mock.copies.filter((x) => x.foreign).length, copies: mock.copies });
  window.__TAURI__ = {
    core: {
      invoke: async (cmd, payload) => {
        if (cmd === "shell") { mock.shell.push({ op: payload.op, args: payload.args }); if (payload.op === "window") return { maximized: false, on_top: false, focused: true }; if (payload.op === "pick_folder") return [mock.pick]; if (payload.op === "close") return { plain_left: mock.left }; return null; }
        const env = JSON.parse(new TextDecoder().decode(payload));
        mock.calls.push({ cmd: env.cmd, id: env.id, action: env.action, dir: env.dir });
        const answer = () => {
          switch (env.cmd) {
            case "status": return { state: "open", name: "내 스크랩북", demo: false };
            case "folders": return [{ id: "f1", name: "비밀", parent: null, color: "", created: 1, locked: true, open: true }];
            case "counts": return { all: items.length, uncat: items.length, untagged: items.length, trash: 0, tags: [], exts: [["png", items.length]], folders: {} };
            case "info": return { device: "DESKTOP-8F3K", dir: "C:/Users/me/Pictures/내 스크랩북", hidden: 0, broken: 0, needs_key: [] };
            case "sync_status": return { relay: true, running: true, role: "archive", local_only: 0, wanted: 0, parked: 0, error: "", diverged: false, transfers: [], peers: [] };
            case "settings": return { lang: "ko", relay: "wss://relay.example.workers.dev", web_origin: "https://gleanash.example", keep_running: true, dpapi: true, remember_key: true, direct: true, autostart: false, update_auto: true };
            case "space": return { full: null, read_only: false, unsaved: false, text: "" };
            case "devices": return [{ id: "dev-this", name: "DESKTOP-8F3K", kind: "desktop", role: "archive", this: true, member: "m1", connected: true, direct: false, sync: "in_sync" }];
            case "members": return [{ id: "m1", name: "내 PC" }];
            case "member_state": return { me: "m1" };
            case "backup": return { dest: "", every: "off", last: null, archives_unseen: [] };
            case "list": return { rev: 1, total: items.length, offset: 0, items };
            case "recently_deleted": case "missing_originals": return [];
            case "update_status": return { state: "off", current: { version: "0.1.0", seq: 0 }, auto: true };
            case "plain_copies": return list();
            case "plain_copies_clear": { const before = mock.copies.length; mock.copies = mock.copies.filter((c) => c.foreign || c.pending); mock.event(); return { deleted: before - mock.copies.length, left: mock.copies.filter((c) => c.pending).length, foreign: mock.copies.filter((c) => c.foreign).length }; }
            case "plain_copy_keep": mock.copies = mock.copies.filter((c) => c.id !== env.id); mock.event(); return { message: env.action === "add" ? "스크랩북에 추가했습니다" : env.action === "export" ? "내보냈습니다" : "버렸습니다" };
            case "relock": return { message: "", plain_left: mock.left, plain_foreign: 0 };
            default: return null;
          }
        };
        return new TextEncoder().encode(JSON.stringify({ v: 1, id: env.id, ok: true, result: answer() }));
      },
    },
    event: { listen: async (name, fn) => { (listeners[name] = listeners[name] || []).push(fn); return () => {}; } },
  };
})();
try { localStorage.setItem("lang", "ko"); } catch (_) {}
`;

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-desk-plain-"));
const DIST = path.join(tmp, "dist");
const built = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${DIST}`], { encoding: "utf8" });
if (built.status !== 0) { console.error(built.stderr || built.stdout); process.exit(1); }
const srv = await serveDist(DIST, PORT);
let br = null;
try {
  br = await browser({ exe: EXE, profile: path.join(tmp, "profile"), base: srv.base });
  const t = await br.tab();
  await t.s("Emulation.setDeviceMetricsOverride", { width: W, height: H, deviceScaleFactor: 1, mobile: false });
  await t.s("Page.addScriptToEvaluateOnNewDocument", { source: TRANSPORT });
  await t.go("/");
  if (!(await t.until(`!!document.querySelector("#d-side") && document.querySelectorAll(".card").length >= 12`, 30000))) throw new Error("the desktop layout did not draw: " + JSON.stringify(t.errors.concat(t.logs).slice(-4)));
  await t.js(`DS.thumb = ${THUMB}; HMUI.refresh(); true`);
  await wait(500);

  const calls = (name) => t.js(`__mock.calls.filter((c) => c.cmd === ${JSON.stringify(name)})`);
  const shot = async (name) => {
    if (!SHOTS) return;
    await wait(450);
    const r = await t.s("Page.captureScreenshot", { format: "png", clip: { x: 0, y: 0, width: W, height: H, scale: 1 } });
    fs.mkdirSync(OUT, { recursive: true });
    fs.writeFileSync(path.join(OUT, name + ".png"), Buffer.from(r.result.data, "base64"));
    console.log("  " + name + ".png");
  };
  const click = (sel) => t.js(`(() => { const e = document.querySelector(${JSON.stringify(sel)}); if (!e) return false; e.click(); return true; })()`);
  const text = (sel) => t.js(`(() => { const e = document.querySelector(${JSON.stringify(sel)}); return e ? e.innerText.replace(/\\s+/g, " ").trim() : null; })()`);
  const toastText = () => t.js(`(() => { const e = document.querySelector("#toast.show"); return e ? e.textContent : null; })()`);
  const pill = () => t.js(`(() => { const e = document.querySelector("#d-plain"); return e && !e.hidden && getComputedStyle(e).display !== "none" ? e.textContent.trim() : null; })()`);
  const T = 1796428800000;
  const copy = (o) => ({ id: "c" + Math.random().toString(16).slice(2, 18).padEnd(15, "0"), item: "demo00", name: "sunset_ridge_1.png", purpose: "open", created: T - 3 * 60000, used: T - 3 * 60000, expires: T + 12 * 60000, size: 3407872, pending: false, foreign: false, locked: false, ...o });

  // ---------------------------------------------------------------- nothing: no line
  console.log("no copy: nothing to see");
  check((await pill()) === null, "no line at the bottom without a copy");
  check(await t.js(`DS.caps.plainCopies === true && HWasmSource.caps.plainCopies === undefined`), "caps.plainCopies: the Tauri source only (Gleanash Go has none)");

  // ---------------------------------------------------------------- a copy only made ahead of a drag
  console.log("a pointer-down on a picture: nothing to tell");
  await t.js(`__mock.copies = [${JSON.stringify(copy({ item: "demo05", name: "desert_glow_6.png", purpose: "drag", prepared: true }))}]; __mock.event(); true`);
  await wait(600);
  check((await pill()) === null && (await toastText()) === null, "a prepared copy: no line, no toast", { p: await pill(), t: await toastText() });
  await t.js(`__mock.copies = []; __mock.event(); true`);
  await wait(200);

  // ---------------------------------------------------------------- the first copy
  console.log("the first copy: the toast, the line");
  await t.js(`__mock.copies = [__mock.copy = ${JSON.stringify(copy({}))}]; __mock.event(); true`);
  check(await t.until(`document.querySelector("#d-plain") && !document.querySelector("#d-plain").hidden`, 5000), "the line shows up");
  check((await pill()) === "풀어 둔 원본 1개", "it says 풀어 둔 원본 1개", await pill());
  check(await t.until(`document.querySelector("#toast.show")`, 5000) && (await toastText()) === "원본을 이 PC에 임시로 풀었습니다. 15분 동안 쓰지 않거나 창을 닫으면 지웁니다.", "the toast says it, once", await toastText());
  await shot("plain-pill");
  await t.js(`document.querySelector("#toast").classList.remove("show"); __mock.copies.push(${JSON.stringify(copy({ item: "demo01", name: "harbor_morning_2.png", purpose: "drag", expires: T + 9 * 60000, size: 912000 }))}); __mock.event(); true`);
  await wait(500);
  check((await pill()) === "풀어 둔 원본 2개" && (await toastText()) === null, "a second copy: the count moves, no second toast", { p: await pill(), t: await toastText() });

  // ---------------------------------------------------------------- the viewer: no line over the item
  console.log("the viewer");
  await t.js(`openViewer(0); true`);
  await t.until(`document.querySelector(".viewer")`, 5000);
  check((await pill()) === null, "an item on screen: no line", await pill());
  await t.js(`__mock.event(); true`);
  await wait(300);
  check((await pill()) === null, "…and a change of the copies does not bring it back", await pill());
  await click("#v-back");
  check(await t.until(`!document.querySelector(".viewer")`, 5000) && (await pill()) === "풀어 둔 원본 2개", "back in the grid: the line is there again", await pill());

  // ---------------------------------------------------------------- the sheet
  console.log("the sheet");
  await click("#d-plain");
  check(await t.until(`document.querySelector("#plain #pl-copies .pl-row")`, 5000), "the line opens the sheet 풀어 둔 원본");
  const rows = await t.js(`[...document.querySelectorAll("#plain #pl-copies .pl-row")].map((r) => r.innerText.replace(/\\s+/g, " ").trim())`);
  check(rows.length === 2 && rows[0].includes("sunset_ridge_1.png") && rows[0].includes("열기") && rows[0].includes("쓰이지 않으면 12분 뒤") && rows[1].includes("끌어내기") && rows[1].includes("쓰이지 않으면 9분 뒤"), "rows: name, use, when it goes", rows);
  const html = await t.js(`document.documentElement.outerHTML`);
  check(!/gleanash-plain|[A-Za-z]:\\|%TEMP%/i.test(html), "no path anywhere in the page");
  check(!(await t.js(`document.body.innerText`)).includes("완전 삭제"), "never 완전 삭제");
  check(!(await t.js(`document.querySelector("#pl-more").open`)), "자세히 is folded");
  await t.js(`document.querySelector("#pl-more").open = true; true`);
  check((await text("#pl-more p")).startsWith("사본은 지우지만, 지운 파일의 흔적이 디스크에 한동안 남을 수 있습니다. 복사한 그림은 Windows 클립보드 기록(Win+V)에 남을 수 있습니다."), "자세히: the three sentences", await text("#pl-more p"));
  await shot("plain-sheet");
  await t.js(`document.querySelector("#pl-more").open = false; true`);

  // a copy another app has open, and one that is a clipboard copy
  await t.js(`__mock.copies.push(${JSON.stringify(copy({ item: "demo02", name: "night_sky_3.png", purpose: "copy", expires: null, size: 100000 }))}, ${JSON.stringify(copy({ item: "demo03", name: "pastel_hills_4.png", pending: true, size: 2000000 }))}); __mock.event(); true`);
  await t.until(`document.querySelectorAll("#plain #pl-copies .pl-row").length === 4`, 5000);
  const rows2 = await t.js(`[...document.querySelectorAll("#plain #pl-copies .pl-row")].map((r) => r.innerText.replace(/\\s+/g, " ").trim())`);
  check(rows2[2].includes("복사") && rows2[2].includes("다른 것을 복사하면 지움") && rows2[3].includes("다른 앱이 열고 있음"), "a clipboard copy: 다른 것을 복사하면 지움; one in use: 다른 앱이 열고 있음", rows2);

  // ---------------------------------------------------------------- a file another app saved
  console.log("a file another app saved: 추가 / 내보내기 / 버리기");
  const fo = [copy({ id: "f00000000000000a", name: "sunset_ridge_1.png", foreign: true, expires: null, size: 5100000 }), copy({ id: "f00000000000000b", name: "harbor_morning_2.png", foreign: true, expires: null, size: 800000 }), copy({ id: "f00000000000000c", name: "", foreign: true, expires: null, size: 1000 })];
  await t.js(`__mock.copies.push(...${JSON.stringify(fo)}); __mock.event(); true`);
  check(await t.until(`document.querySelectorAll("#plain #pl-foreign .pl-row").length === 3`, 5000), "the sheet lists them first, apart: 다른 앱이 저장한 파일");
  check((await t.js(`document.querySelector("#pl-body .caption span").textContent`)) === "다른 앱이 저장한 파일" && (await t.js(`(document.querySelector("#pl-foreign").compareDocumentPosition(document.querySelector("#pl-copies")) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0`)), "above the copies");
  check(JSON.stringify(await t.js(`[...document.querySelectorAll("#pl-foreign .pl-row")[0].querySelectorAll("button")].map((b) => b.textContent)`)) === JSON.stringify(["스크랩북에 추가", "내보내기…", "버리기"]), "buttons: 스크랩북에 추가 / 내보내기… / 버리기");
  check((await pill()) === "풀어 둔 원본 7개", "the line counts them too", await pill());
  await shot("plain-foreign");
  await t.js(`document.querySelector('#pl-foreign [data-id="f00000000000000a"] [data-act=add]').click(); true`);
  await t.until(`__mock.calls.some((c) => c.cmd === "plain_copy_keep")`, 5000);
  let k = await calls("plain_copy_keep");
  check(k.length === 1 && k[0].id === "f00000000000000a" && k[0].action === "add" && k[0].dir === undefined, "추가 → plain_copy_keep {id, action: add}", k);
  check(await t.until(`document.querySelectorAll("#pl-foreign .pl-row").length === 2 && (document.querySelector("#toast.show") || {}).textContent === "스크랩북에 추가했습니다"`, 5000), "…it is gone from the sheet, the toast says so", await toastText());
  await t.js(`document.querySelector('#pl-foreign [data-id="f00000000000000b"] [data-act=export]').click(); true`);
  await t.until(`__mock.calls.filter((c) => c.cmd === "plain_copy_keep").length === 2`, 5000);
  k = await calls("plain_copy_keep");
  check(k[1].id === "f00000000000000b" && k[1].action === "export" && k[1].dir === "C:/Users/me/Out", "내보내기… → the folder picker, then {action: export, dir}", k[1]);
  check((await t.js(`__mock.shell.some((s) => s.op === "pick_folder")`)), "the shell's own folder dialog was used");
  await t.until(`document.querySelectorAll("#pl-foreign .pl-row").length === 1`, 5000);
  await t.js(`document.querySelector('#pl-foreign [data-id="f00000000000000c"] [data-act=discard]').click(); true`);
  check(await t.until(`document.querySelector("#confirm-dialog #dlg-ok")`, 5000), "버리기 asks once (it cannot be undone)");
  check(!(await calls("plain_copy_keep")).some((c) => c.action === "discard"), "nothing was thrown away before the answer");
  await shot("plain-discard-ask");
  await click("#confirm-dialog #dlg-ok");
  await t.until(`__mock.calls.some((c) => c.cmd === "plain_copy_keep" && c.action === "discard")`, 5000);
  check(await t.until(`!document.querySelector("#pl-foreign")`, 5000), "discarded: the foreign part is gone");

  // ---------------------------------------------------------------- 지금 모두 지우기
  console.log("지금 모두 지우기");
  await click("#pl-clear");
  check(await t.until(`document.querySelector("#pl-note")`, 5000), "one copy is open in another app: the sheet says it stays");
  check((await text("#pl-note")) === "다른 앱이 열고 있는 원본 1개는 남겨 두었습니다. 그 앱을 닫으면 지웁니다.", "the words", await text("#pl-note"));
  check((await t.js(`document.querySelectorAll("#pl-copies .pl-row").length`)) === 1 && (await pill()) === "풀어 둔 원본 1개", "only that one is left, the line says 1");
  await shot("plain-clear-left");
  await t.js(`__mock.copies = []; __mock.event(); true`);
  check(await t.until(`document.querySelector("#pl-none")`, 5000) && (await pill()) === null, "the other app lets go: nothing left, the line is gone");
  await t.js(`closeAll(); true`);
  await wait(300);

  // ---------------------------------------------------------------- clear with nothing open
  await t.js(`__mock.copies = [${JSON.stringify(copy({}))}]; __mock.event(); true`);
  await t.until(`document.querySelector("#d-plain") && !document.querySelector("#d-plain").hidden`, 5000);
  await click("#d-plain");
  await t.until(`document.querySelector("#pl-clear")`, 5000);
  await click("#pl-clear");
  check(await t.until(`!document.querySelector("#plain") && !document.querySelector("#d-plain:not([hidden])")`, 5000), "all removed: the sheet closes and the line goes");
  check((await toastText()) === "풀어 둔 원본을 지웠습니다", "toast: 풀어 둔 원본을 지웠습니다", await toastText());

  // ---------------------------------------------------------------- locking again, closing the window
  console.log("locking again / closing the window: what could not be removed");
  await t.js(`__mock.left = 2; DS.relockFolder("f1").then(relockToast); true`);
  await t.until(`document.querySelector("#toast.show")`, 5000);
  check((await toastText()) === "잠금 폴더를 다시 잠갔습니다 다른 앱이 열고 있는 원본 2개는 그 앱을 닫은 뒤 지웁니다.", "다시 잠그기: plain_left 2 is said", await toastText());
  await t.js(`document.querySelector("#toast").classList.remove("show"); __mock.left = 0; DS.relockFolder("f1").then(relockToast); true`);
  await t.until(`document.querySelector("#toast.show")`, 5000);
  check((await toastText()) === "잠금 폴더를 다시 잠갔습니다", "plain_left 0: the usual toast only", await toastText());
  await t.js(`document.querySelector("#toast").classList.remove("show"); __mock.left = 3; closeWindow(); true`);
  await t.until(`document.querySelector("#toast.show")`, 5000);
  check((await toastText()) === "다른 앱이 열고 있는 원본 3개는 그 앱을 닫은 뒤 지웁니다.", "창 닫기: plain_left 3 is said", await toastText());

  // ---------------------------------------------------------------- a copy copied: its own words
  console.log("a clipboard copy first: its own toast words");
  await t.js(`window.location.reload()`);
  await t.until(`!!document.querySelector("#d-side") && document.querySelectorAll(".card").length >= 12`, 30000);
  await t.js(`__mock.copies = [${JSON.stringify(copy({ purpose: "copy", expires: null }))}]; __mock.event(); true`);
  check(await t.until(`(document.querySelector("#toast.show") || {}).textContent === "원본을 이 PC에 임시로 풀었습니다. 다른 것을 복사하면 1분 뒤 지웁니다."`, 5000), "copy: 다른 것을 복사하면 1분 뒤 지웁니다", await toastText());

  check(!t.errors.length, "no script errors", t.errors);
  const csp = await t.js(`JSON.stringify((window.__csp || []).filter((v) => !String(v).includes("gl.localhost")))`);
  check(csp === "[]", "no CSP violations", csp);
} catch (e) {
  console.log("  FAIL exception: " + (e.stack || e));
  fails++;
} finally {
  if (br) await br.close();
  srv.close();
  await rmrf(tmp);
}
console.log(fails ? `${fails} FAILED` : "all checks passed");
process.exit(fails ? 1 : 0);
