// "Erase Gleanash from this PC" in the desktop page (web/js/7-desktop.js `openEraseSheet`), in
// headless Edge. The Tauri shell opens no window on a machine without a display, so the page is driven with `window.__TAURI__`
// answering the command surface from a small mock (as desk_update.mjs does); the real flow is web/tests/erase_e2e.mjs.
//
//  - the settings has the danger row; it opens the sheet with `erase_info`'s facts (library folder and size, the exe)
//  - nothing known about other devices (library not open / no engine) or this PC the only archive or items only here:
//    deleting the library folder asks for its name first; a library that is safely elsewhere does not
//  - the answer: `erase` is sent with exactly the boxes that were ticked; an error stays in the sheet, the sheet can be tried again
//  - "close library" asks first; the "do not open automatically next time" box shows only while automatic
//    opening is on, is off by default, and sends `close` with `forget` when ticked
//
//   node web/tests/desk_erase.mjs [browser.exe] [--port 8978] [--shots] [--out target/shots-desktop]
// --shots writes screenshots of the settings row and of the sheet's states (git-ignored folder, as desk_shots.mjs).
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
const W = 1200, H = 900;
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 600))); if (!ok) fails++; return ok; };

// A small library so the window behind the band looks like one (previews are drawings, not gl.localhost).
const ITEMS = Array.from({ length: 12 }, (_, i) => ({
  id: "demo" + String(i).padStart(2, "0"), name: ["sunset_ridge", "harbor_morning", "night_sky", "pastel_hills", "lagoon", "desert_glow"][i % 6] + "_" + (i + 1), ext: "png", mime: "image/png",
  size: 900000, width: 1600, height: 1000 + (i % 3) * 200, tags: [], folders: [], annotation: "", url: "", star: 0, palette: [], added: 1763000000000 + i * 86400000, modified: 1763000000000 + i * 86400000,
  deleted: false, has_thumb: true, members: [], file: true,
}));
const THUMB = `(it) => { const i = +it.id.slice(4), hue = 20 + i * 23; const svg = '<svg xmlns="http://www.w3.org/2000/svg" width="320" height="240"><defs><linearGradient id="g" x1="0" y1="0" x2=".3" y2="1"><stop offset="0" stop-color="hsl(' + hue + ',55%,78%)"/><stop offset="1" stop-color="hsl(' + hue + ',35%,32%)"/></linearGradient></defs><rect width="320" height="240" fill="url(#g)"/></svg>'; return "data:image/svg+xml;charset=utf-8," + encodeURIComponent(svg); }`;

// The mock command surface. `window.__mock`: {st: the update status, calls: every command in order, shell: every shell op, push(st), settings}.
const TRANSPORT = `
(() => {
  const listeners = {};
  const base = { state: "idle", current: { version: "0.1.0", seq: 11 }, auto: true, last_check: null, last_ok: null, frozen: false, error: null, new: null, progress: null, skipped_seq: null, waiting: null, updated: null, rolled_back: null };
  const mock = window.__mock = { erased: [], erase_error: "", erase_info: null, st: { ...base, state: "off", current: { version: "0.1.0", seq: 0 } }, base, calls: [], shell: [], settings: { lang: "ko", relay: "wss://relay.example.workers.dev", web_origin: "https://gleanash.example", keep_running: true, dpapi: true, remember_key: true, direct: true, autostart: false, update_auto: true } };
  const emit = () => { for (const f of listeners["gl:event"] || []) f({ payload: { v: 1, ev: "update", status: mock.st } }); };
  mock.push = (st) => { mock.st = { ...base, ...st }; emit(); };
  mock.fire = (ev) => { for (const f of listeners["gl:event"] || []) f({ payload: ev }); };
  const items = ${JSON.stringify(ITEMS)};
  window.__TAURI__ = {
    core: {
      invoke: async (cmd, payload) => {
        if (cmd === "shell") { mock.shell.push({ op: payload.op, args: payload.args }); mock.calls.push({ cmd: "shell:" + payload.op }); if (payload.op === "window") return { maximized: false, on_top: false, focused: true }; return null; }
        const env = JSON.parse(new TextDecoder().decode(payload));
        mock.calls.push({ cmd: env.cmd, ...(env.cmd.startsWith("update_") ? { auto: env.auto, force: env.force } : env.cmd === "close" ? { forget: !!env.forget } : {}) });
        const answer = () => {
          switch (env.cmd) {
            case "status": return { state: "open", name: "내 스크랩북", demo: false };
            case "folders": return [];
            case "counts": return { all: items.length, uncat: items.length, untagged: items.length, trash: 0, tags: [], exts: [["png", items.length]], folders: {} };
            case "info": return { device: "DESKTOP-8F3K", dir: "C:\\\\Users\\\\me\\\\Pictures\\\\내 스크랩북", hidden: 0, broken: 0, needs_key: [] };
            case "sync_status": return { relay: true, running: true, role: "archive", local_only: 0, wanted: 0, parked: 0, error: "", diverged: false, transfers: [], peers: [] };
            case "settings": return mock.settings;
            case "space": return { full: null, read_only: false, unsaved: false, text: "" };
            case "devices": return [{ id: "dev-this", name: "DESKTOP-8F3K", kind: "desktop", role: "archive", this: true, member: "m1", connected: true, direct: false, sync: "in_sync" }];
            case "members": return [{ id: "m1", name: "내 PC" }];
            case "member_state": return { me: "m1" };
            case "backup": return { dest: "", every: "off", last: null, archives_unseen: [] };
            case "list": return { rev: 1, total: items.length, offset: 0, items };
            case "recently_deleted": case "missing_originals": return [];
            case "erase_info": return mock.erase_info;
            case "erase": mock.erased.push({ library: env.library, exe: env.exe }); if (mock.erase_error) return { __fail: mock.erase_error }; return { library_deleted: !!env.library, left: [], exe: null };
            case "update_status": return mock.st;
            case "update_check": mock.st = { ...mock.st, state: "checking" }; emit(); return mock.st;
            case "update_set_auto": mock.st = { ...mock.st, auto: !!env.auto }; mock.settings.update_auto = !!env.auto; emit(); return mock.st;
            case "update_apply": mock.st = { ...mock.st, state: mock.st.waiting && !env.force ? "waiting" : "applying" }; emit(); return mock.st;
            case "update_ack": mock.st = { ...mock.st, updated: null, rolled_back: null }; emit(); return mock.st;
            default: return null;
          }
        };
        const r = answer();
        return new TextEncoder().encode(JSON.stringify(r && r.__fail ? { v: 1, id: env.id, ok: false, code: "failed", error: r.__fail } : { v: 1, id: env.id, ok: true, result: r }));
      },
    },
    event: { listen: async (name, fn) => { (listeners[name] = listeners[name] || []).push(fn); return () => {}; } },
  };
})();
try { localStorage.setItem("lang", "ko"); } catch (_) {}
`;

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-desk-erase-"));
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
  if (!(await t.until(`!!document.querySelector("#d-side") && document.querySelectorAll(".card").length >= 12`, 30000))) throw new Error("the desktop layout did not draw: " + JSON.stringify(t.errors.c));
  const click = (sel) => t.js(`(() => { const e = document.querySelector(${JSON.stringify(sel)}); if (!e) return false; e.click(); return true; })()`);
  const sheet = () => t.js(`(() => { const s = document.querySelector("#erase-sheet"); if (!s) return null; const v = (q) => s.querySelector(q);
    return { lib: !!v("#er-lib"), exe: !!v("#er-exe"), libText: v("#er-lib") ? v("#er-lib").closest("label").innerText : "", exeText: v("#er-exe") ? v("#er-exe").closest("label").innerText : "",
      riskShown: !v("#er-risk").hidden, risk: v("#er-risk-t").innerText, confirmShown: !v("#er-confirm-row").hidden, yesDisabled: v("#er-yes").disabled, err: v("#er-err").textContent }; })()`);
  let opened = 0;
  const open = async (info) => {
    await t.js(`__mock.erase_info = ${JSON.stringify(info)}; __mock.erased.length = 0; __mock.erase_error = ""; closeAll(); true`);
    await t.until(`!document.querySelector("#erase-sheet") && !document.querySelector("#settings")`, 5000);
    await wait(350);
    await t.js(`openDeskSettings(); true`);
    await t.until(`!!document.querySelector("#settings #s-erase")`, 5000);
    if (!opened++) {
      await t.js(`(() => { const e = document.querySelector("#settings #s-erase"); e.scrollIntoView({ block: "center" }); return true; })()`);
      await shot("erase-1-settings-row");
    }
    await click("#s-erase");
    return t.until(`!!document.querySelector("#erase-sheet")`, 5000);
  };
  const tick = (id, on) => t.js(`(() => { const e = document.querySelector(${JSON.stringify(id)}); e.checked = ${on}; e.dispatchEvent(new Event("change", { bubbles: true })); return true; })()`);
  const type = (id, text) => t.js(`(() => { const e = document.querySelector(${JSON.stringify(id)}); e.value = ${JSON.stringify(text)}; e.dispatchEvent(new Event("input", { bubbles: true })); return true; })()`);
  const shot = async (name) => {
    if (!SHOTS) return;
    await wait(450);
    const r = await t.s("Page.captureScreenshot", { format: "png", clip: { x: 0, y: 0, width: W, height: H, scale: 1 } });
    fs.mkdirSync(OUT, { recursive: true });
    fs.writeFileSync(path.join(OUT, name + ".png"), Buffer.from(r.result.data, "base64"));
    console.log("  " + name + ".png");
  };
  const GB = 4.5 * 1073741824;
  const BASE = { library_dir: "C:\\Users\\me\\Pictures\\내 스크랩북", library_bytes: GB, library_bytes_complete: true, library_name: "내 스크랩북", items: 12, open: true, sole_archive: false, local_only: 0,
    app_dir: "C:\\Users\\me\\AppData\\Roaming\\Gleanash", exe: "C:\\Apps\\Gleanash\\gleanash.exe" };

  // ---------------------------------------------------------------- the library is safely elsewhere
  console.log("another archive holds everything: no warning, no typing");
  check(await open(BASE), "the settings has the row and it opens the sheet");
  let s = await sheet();
  check(s.lib && s.exe && /4\.50 GB/.test(s.libText) && s.libText.includes("Pictures") && s.exeText.includes("gleanash.exe"), "both boxes, the folder with its size, the exe path", s);
  check(!s.riskShown && !s.confirmShown && !s.yesDisabled, "nothing ticked and nothing to warn about: the button is ready", s);
  await shot("erase-2-sheet");
  await tick("#er-lib", true);
  s = await sheet();
  check(!s.riskShown && !s.confirmShown && !s.yesDisabled, "the library folder ticked while another archive holds everything: no warning, no typing", s);
  await tick("#er-exe", true);
  await click("#er-yes");
  await t.until(`__mock.erased.length === 1`, 5000);
  check(JSON.stringify(await t.js(`__mock.erased`)) === JSON.stringify([{ library: true, exe: true }]), "`erase` goes out with exactly the ticked boxes", await t.js(`__mock.erased`));
  check(/지웠습니다/.test((await sheet()).err), "the sheet says it is done", await sheet());

  // ---------------------------------------------------------------- only archive
  console.log("this PC is the only archive: the name must be typed");
  await open({ ...BASE, sole_archive: true, local_only: 3 });
  await tick("#er-lib", true);
  s = await sheet();
  check(s.riskShown && /유일한 보관 기기/.test(s.risk) && /3개/.test(s.risk) && s.confirmShown && s.yesDisabled, "the risk is said, the name is asked for, the button waits", s);
  await shot("erase-3-only-archive");
  await type("#er-confirm", "내 라이브러");
  check((await sheet()).yesDisabled, "a wrong name does not open the button");
  await type("#er-confirm", "내 스크랩북");
  check(!(await sheet()).yesDisabled, "the right name does");
  await tick("#er-lib", false);
  s = await sheet();
  check(!s.riskShown && !s.confirmShown && !s.yesDisabled, "un-ticking the library folder drops the warning and the question", s);

  // ---------------------------------------------------------------- unknown
  console.log("the library is not open: other devices are unknown, which is not safe");
  await open({ ...BASE, open: false, sole_archive: null, local_only: null, library_name: "" });
  await tick("#er-lib", true);
  s = await sheet();
  check(s.riskShown && /알 수 없습니다/.test(s.risk) && s.confirmShown && s.yesDisabled, "unknown asks for the typed word", s);
  await shot("erase-4-library-not-open");
  await type("#er-confirm", "지우기");
  check(!(await sheet()).yesDisabled, "with no name the word is 지우기");

  // ---------------------------------------------------------------- no folder, no exe: only the app's own data
  console.log("a library that is gone and an exe nobody knows: only the settings part");
  await open({ ...BASE, library_dir: null, library_bytes: 0, exe: null });
  s = await sheet();
  check(!s.lib && !s.exe && !s.yesDisabled, "no boxes: only what the app itself keeps", s);
  await click("#er-yes");
  await t.until(`__mock.erased.length === 1`, 5000);
  check(JSON.stringify(await t.js(`__mock.erased`)) === JSON.stringify([{ library: false, exe: false }]), "`erase` with nothing ticked", await t.js(`__mock.erased`));

  // ---------------------------------------------------------------- an error stays in the sheet
  console.log("an error: shown in the sheet, and the person can try again");
  await open(BASE);
  await t.js(`__mock.erase_error = "스크랩북 폴더를 지우지 못했습니다: locked"; true`);
  await tick("#er-lib", true);
  await click("#er-yes");
  await t.until(`/지우지 못했습니다/.test(document.querySelector("#er-err").textContent)`, 5000);
  s = await sheet();
  check(/지우지 못했습니다/.test(s.err) && !s.yesDisabled, "the message stays and the button is back", s);
  await shot("erase-5-error");
  await click("#er-no");
  await t.until(`!document.querySelector("#erase-sheet")`, 5000);
  check(true, "cancel closes the sheet");
  check((await t.js(`__mock.erased.length`)) === 1, "the failed try was the only call", await t.js(`__mock.erased`));

  // ---------------------------------------------------------------- close library
  console.log("close library: asked first; the box only while automatic opening is on, and off by default");
  const closes = () => t.js(`__mock.calls.filter((c) => c.cmd === "close").map((c) => c.forget)`);
  const ask = async () => {
    await t.js(`closeAll(); __mock.calls.length = 0; true`);
    await t.until(`!document.querySelector("#confirm-dialog") && !document.querySelector("#settings")`, 5000);
    await wait(350);
    await t.js(`openDeskSettings(); true`);
    await t.until(`!!document.querySelector("#settings #s-close")`, 5000);
    await click("#s-close");
    await t.until(`!!document.querySelector("#confirm-dialog")`, 5000);
    return t.js(`(() => { const d = document.querySelector("#confirm-dialog"), b = d.querySelector("#dlg-toggle");
      return { box: !!b, ticked: !!b && b.checked, label: b ? b.closest("label").innerText : "", no: d.querySelector("#dlg-no").textContent, ok: d.querySelector("#dlg-ok").textContent, over: !!document.querySelector("#settings") }; })()`);
  };
  const answered = async (button) => { await click(button); return t.until(`!document.querySelector("#confirm-dialog")`, 5000); };
  let c = await ask();
  check(c.box && !c.ticked && /자동으로 열지 않기/.test(c.label) && c.no === "취소" && c.ok === "스크랩북 닫기" && c.over, "a sheet over the settings: the box is there and off", c);
  await shot("close-1-confirm");
  await answered("#dlg-no");
  check((await closes()).length === 0 && (await t.js(`!!document.querySelector("#settings")`)), "cancel: nothing is closed and the settings stays", await closes());
  await ask();
  await answered("#dlg-ok");
  await t.until(`__mock.calls.some((c) => c.cmd === "close")`, 5000);
  check(JSON.stringify(await closes()) === "[false]", "box left off: a plain `close`", await closes());
  check(await t.until(`!document.querySelector("#settings")`, 5000), "every layer is closed");
  await ask();
  await tick("#dlg-toggle", true);
  await answered("#dlg-ok");
  await t.until(`__mock.calls.some((c) => c.cmd === "close")`, 5000);
  check(JSON.stringify(await closes()) === "[true]", "box ticked: `close` with `forget`", await closes());
  await t.js(`__mock.settings.remember_key = false; true`);
  c = await ask();
  check(!c.box, "automatic opening already off: no box", c);
  await answered("#dlg-ok");
  await t.until(`__mock.calls.some((c) => c.cmd === "close")`, 5000);
  check(JSON.stringify(await closes()) === "[false]", "...and a plain `close`", await closes());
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
