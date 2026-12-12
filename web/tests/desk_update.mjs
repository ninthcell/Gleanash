// The desktop app's own update in the page (docs/DESKTOP_UPDATE.md §4-3..4-6, web/js/7e-update.js): the band under the window,
// the menu row, the settings group, the version line, the notes dialog, in headless Edge. The Tauri shell opens no window on a machine
// without a display, so the desktop page is driven with `window.__TAURI__` answering the command surface from a small mock
// (as desk_shots.mjs does); the mock keeps the update status the backend would keep, answers the five `update_*` commands
// (docs/DESKTOP_IPC.md "The app's own update") and sends `update` events on request. The real program is driven in
// desktop-tauri/tools/update-swap.mjs (the swap with a window).
//
//   node web/tests/desk_update.mjs [browser.exe] [--port 8978] [--shots] [--out target/shots-desktop]
// --shots writes screenshots of the band's states and of the settings group (git-ignored folder, as desk_shots.mjs).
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

// No version is typed in this file: the web build's number is the root Cargo.toml `[package]` version (the same read web/build.mjs does),
// and every other version the mock offers is that number with the minor moved up by an offset, so a release bump cannot break the test.
const CUR = (fs.readFileSync(path.join(ROOT, "Cargo.toml"), "utf8").match(/^\[package\][^[]*?^\s*version\s*=\s*"([^"]+)"/m) || [])[1];
if (!/^\d+\.\d+\.\d+$/.test(CUR || "")) { console.error("cannot read the program version from Cargo.toml: " + CUR); process.exit(2); }
const [CUR_MAJOR, CUR_MINOR] = CUR.split(".").map(Number);
const ver = (offset) => `${CUR_MAJOR}.${CUR_MINOR + offset}.0`; // a release `offset` minors above the current one
const reEsc = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
const V_NEW = ver(10), V_NEWER = ver(11), V_NEW2 = ver(15), V_ROLLED = ver(14), V_PUSHED = ver(1);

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
  const base = { state: "idle", current: { version: ${JSON.stringify(CUR)}, seq: 11 }, auto: true, last_check: null, last_ok: null, frozen: false, error: null, new: null, progress: null, skipped_seq: null, waiting: null, updated: null, rolled_back: null };
  const mock = window.__mock = { st: { ...base, state: "off", current: { version: ${JSON.stringify(CUR)}, seq: 0 } }, base, calls: [], shell: [], settings: { lang: "ko", relay: "wss://relay.example.workers.dev", web_origin: "https://gleanash.example", keep_running: true, dpapi: true, remember_key: true, direct: true, autostart: false, update_auto: true } };
  const emit = () => { for (const f of listeners["gl:event"] || []) f({ payload: { v: 1, ev: "update", status: mock.st } }); };
  mock.push = (st) => { mock.st = { ...base, ...st }; emit(); };
  mock.fire = (ev) => { for (const f of listeners["gl:event"] || []) f({ payload: ev }); };
  const items = ${JSON.stringify(ITEMS)};
  window.__TAURI__ = {
    core: {
      invoke: async (cmd, payload) => {
        if (cmd === "shell") { mock.shell.push({ op: payload.op, args: payload.args }); mock.calls.push({ cmd: "shell:" + payload.op }); if (payload.op === "window") return { maximized: false, on_top: false, focused: true }; return null; }
        const env = JSON.parse(new TextDecoder().decode(payload));
        mock.calls.push({ cmd: env.cmd, ...(env.cmd.startsWith("update_") ? { auto: env.auto, force: env.force } : {}), ...(env.cmd === "open_url" ? { url: env.url } : {}) });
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
            case "update_status": return mock.st;
            case "update_check": mock.st = { ...mock.st, state: "checking" }; emit(); return mock.st;
            case "update_set_auto": mock.st = { ...mock.st, auto: !!env.auto }; mock.settings.update_auto = !!env.auto; emit(); return mock.st;
            case "update_apply": mock.st = { ...mock.st, state: mock.st.waiting && !env.force ? "waiting" : "applying" }; emit(); return mock.st;
            case "update_ack": mock.st = { ...mock.st, updated: null, rolled_back: null }; emit(); return mock.st;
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

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-desk-update-"));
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

  const push = (st) => t.js(`__mock.push(${JSON.stringify(st)}); true`);
  const barText = () => t.js(`(() => { const b = document.getElementById("update-bar"); return b ? b.innerText.replace(/\\s+/g, " ").trim() : null; })()`);
  const barBtns = () => t.js(`[...document.querySelectorAll("#update-bar button")].map((b) => b.id)`);
  const bar = async (key) => { await t.until(`(() => { const b = document.getElementById("update-bar"); return ${key === null ? "!b" : `!!b && b.dataset.state === ${JSON.stringify(key)}`}; })()`, 5000); };
  const calls = (name) => t.js(`__mock.calls.filter((c) => c.cmd === ${JSON.stringify(name)})`);
  const shot = async (name) => {
    if (!SHOTS) return;
    // The settings dialog is taller than the window: bring the update group (and what follows) into view.
    await t.js(`(() => { const g = document.querySelector("#settings #s-upd"); if (g) g.scrollIntoView({ block: "center" }); return true; })()`);
    await wait(350);
    const r = await t.s("Page.captureScreenshot", { format: "png", clip: { x: 0, y: 0, width: W, height: H, scale: 1 } });
    fs.mkdirSync(OUT, { recursive: true });
    fs.writeFileSync(path.join(OUT, name + ".png"), Buffer.from(r.result.data, "base64"));
    console.log("  " + name + ".png");
  };
  const click = (sel) => t.js(`(() => { const e = document.querySelector(${JSON.stringify(sel)}); if (!e) return false; e.click(); return true; })()`);
  const stamp = (ts) => { const d = new Date(ts * 1000), p = (n) => String(n).padStart(2, "0"); return `${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`; };

  // ---------------------------------------------------------------- the first paint is not held back
  console.log("start: `ready` goes to the shell first, then the status is asked once");
  const order = await t.js(`__mock.calls.map((c) => c.cmd)`);
  const iReady = order.indexOf("shell:ready"), iUpd = order.indexOf("update_status");
  check(iReady >= 0 && iUpd > iReady, "the page calls shell `ready` before `update_status`", order.slice(0, 8));
  check(order.filter((c) => c === "update_status").length === 1, "`update_status` is asked once", order);
  check((await barText()) === null, "state `off`: no band");

  // ---------------------------------------------------------------- off
  console.log("off: a build without update values");
  await t.js(`openDeskSettings(); true`);
  await t.until(`!!document.querySelector("#settings #s-upd")`, 5000);
  check(await t.js(`document.querySelector("#s-upd-off").textContent`) === "이 빌드는 자동 업데이트를 쓰지 않습니다", "the group is one line: this build does not update", await t.js(`document.querySelector("#s-upd").textContent`));
  check(!(await t.js(`!!document.querySelector("#s-upd-auto, #s-upd-check")`)), "no switch and no button in an `off` build");
  check((await t.js(`document.querySelector("#s-build").textContent`)).startsWith(`Gleanash ${CUR} · 웹 ${CUR}-`), "version line without a release number when off", await t.js(`document.querySelector("#s-build").textContent`));
  check(!(await t.js(`!!document.querySelector("#d-update")`)), "no menu row");
  await shot("update-settings-off");
  // The settings end with the Discord feedback row; the window never follows it, the default browser opens it.
  check(await t.js(`(() => { const a = document.querySelector("#settings #feedback"); return !!a && a.dataset.openUrl === "https://discord.gg/ys4zSmkFGK" && !a.closest(".list").nextElementSibling && /디스코드에서 전달하기/.test(a.textContent); })()`), "the settings end with [피드백이 있나요? 디스코드에서 전달하기]");
  await click("#feedback");
  await t.until(`__mock.calls.some((c) => c.cmd === "open_url")`, 5000);
  check((await calls("open_url")).map((c) => c.url).join() === "https://discord.gg/ys4zSmkFGK", "it sends open_url with the invite", await calls("open_url"));
  check(await t.js(`location.href.startsWith("http") && !location.href.includes("discord")`), "the window itself stays on the app");
  // The build line links the privacy policy and the terms of use (Korean UI: the Korean pages), in the default browser too.
  await click("#legal-terms");
  await t.until(`__mock.calls.filter((c) => c.cmd === "open_url").length >= 2`, 5000);
  check((await calls("open_url")).map((c) => c.url).join() === "https://discord.gg/ys4zSmkFGK,https://gleanash.ninthcellstudio.com/ko/terms/", "[이용약관] sends open_url with the Korean terms page", await calls("open_url"));
  check(await t.js(`document.querySelector("#settings #legal-privacy").dataset.openUrl`) === "https://gleanash.ninthcellstudio.com/ko/privacy/", "[개인정보처리방침] opens the Korean privacy page");
  await t.js(`closeAll(); true`);
  await wait(350);

  // ---------------------------------------------------------------- ready (the offer)
  console.log("ready: the offer");
  const NEW = { version: V_NEW, seq: 12, notes: { ko: "- 그리드 속도 개선\n- 오류 수정", en: "- Faster grid", default: "Fixes" }, size: 21000000, urgent: false };
  await push({ state: "ready", new: NEW, last_check: 1796428800, last_ok: 1796428800 });
  await bar("ready");
  check((await barText()) === `새 버전이 있습니다 ${V_NEW} 업데이트`, "band: `새 버전이 있습니다 <new>` + [업데이트]", await barText());
  check(JSON.stringify(await barBtns()) === JSON.stringify(["update-go", "update-x"]), "buttons: [업데이트] and a close", await barBtns());
  await shot("update-band-ready");
  await t.js(`openDeskSettings(); true`);
  await t.until(`!!document.querySelector("#settings #d-update")`, 5000);
  check((await t.js(`document.querySelector("#d-update").textContent`)).replace(/\s+/g, "") === "새버전이있습니다업데이트", "menu row `#d-update` in the settings: 새 버전이 있습니다 · 업데이트", await t.js(`document.querySelector("#d-update").textContent`));
  check(await t.js(`!!document.querySelector("#settings #s-upd-auto") && !!document.querySelector("#s-upd-check")`), "the settings group has the switch and [지금 확인]");
  check(await t.js(`document.querySelector("#s-upd-line").textContent`) === `새 버전이 있습니다 ${V_NEW}`, "status line: the version waits", await t.js(`document.querySelector("#s-upd-line").textContent`));
  const vline = await t.js(`document.querySelector("#s-build").textContent`);
  check(new RegExp(`^Gleanash ${reEsc(CUR)} \\(11\\) · 웹 ${reEsc(CUR)}-[0-9a-f]+ · `).test(vline), "version line with the release number", vline);
  await click("#d-update");
  await t.until(`__mock.calls.some((c) => c.cmd === "update_apply")`, 5000);
  check((await calls("update_apply")).length === 1 && !(await calls("update_apply"))[0].force, "the row applies (no force)");
  await t.js(`closeAll(); true`);
  await wait(350);

  console.log("ready, closing the band and the urgent band");
  await push({ state: "ready", new: NEW, last_ok: 1796428800 });
  await bar("ready");
  await click("#update-x");
  await bar(null);
  check((await barText()) === null, "× closes the band for this window");
  await push({ state: "ready", new: NEW, last_ok: 1796428801 });
  await wait(200);
  check((await barText()) === null, "the same release stays closed on later status events");
  await push({ state: "ready", new: { ...NEW, seq: 13, version: V_NEWER } });
  await bar("ready");
  check((await barText()) === `새 버전이 있습니다 ${V_NEWER} 업데이트`, "a newer release brings the band back", await barText());
  await push({ state: "ready", new: { ...NEW, urgent: true } });
  await bar("ready");
  check(JSON.stringify(await barBtns()) === JSON.stringify(["update-go"]), "urgent: no way to close the band", await barBtns());

  // ---------------------------------------------------------------- the click
  console.log("[업데이트]: waiting, then applying");
  await t.js(`__mock.calls.length = 0; true`);
  await click("#update-go");
  await bar("applying");
  check((await calls("update_apply")).length === 1 && (await calls("update_apply"))[0].force === undefined, "[업데이트] sends update_apply without force", await calls("update_apply"));
  check((await barText()) === "업데이트하는 중… 창이 잠깐 닫혔다가 다시 열립니다", "applying: 업데이트하는 중… + the window closes and opens again", await barText());
  check(JSON.stringify(await barBtns()) === "[]", "applying: no buttons");
  await shot("update-band-applying");
  // The library closes under the page while the exe is swapped.
  await t.js(`__mock.fire({ v: 1, ev: "closed" }); true`);
  await wait(400);
  check(await t.js(`!!document.querySelector("#d-side") && !document.querySelector("#lf")`), "`closed` while applying: the screen stays, no start screen");
  check((await barText()) === "업데이트하는 중… 창이 잠깐 닫혔다가 다시 열립니다", "and the band still says 업데이트하는 중…", await barText());
  check(await t.js(`document.documentElement.classList.contains("upd-applying")`), "the page below is marked inert while it runs");

  // ---------------------------------------------------------------- waiting
  console.log("waiting: something the person started still runs");
  await push({ state: "waiting", new: NEW, waiting: { cancellable: true } });
  await bar("waiting-c");
  check(!(await t.js(`document.documentElement.classList.contains("upd-applying")`)), "not inert while only waiting");
  check((await barText()) === "작업이 끝나면 업데이트합니다 지금 업데이트", "waiting + cancellable: 작업이 끝나면 업데이트합니다 + [지금 업데이트]", await barText());
  await shot("update-band-waiting");
  await t.js(`__mock.calls.length = 0; true`);
  await click("#update-force");
  await t.until(`__mock.calls.some((c) => c.cmd === "update_apply")`, 5000);
  check((await calls("update_apply"))[0].force === true, "[지금 업데이트] sends update_apply {force: true}", await calls("update_apply"));
  await push({ state: "waiting", new: NEW, waiting: { cancellable: false } });
  await bar("waiting");
  check((await barText()) === "백업이나 복원이 끝나면 업데이트합니다" && JSON.stringify(await barBtns()) === "[]", "waiting, not cancellable: a note only, no button", await barText());
  await shot("update-band-waiting-backup");

  // ---------------------------------------------------------------- a swap that failed
  console.log("error + swap_failed");
  await push({ state: "error", error: "swap_failed", new: NEW });
  await bar("swap_failed");
  check((await barText()) === `업데이트하지 못했습니다 ${V_NEW} 다시 시도`, "band: 업데이트하지 못했습니다 + [다시 시도]", await barText());
  await shot("update-band-swap-failed");
  await t.js(`__mock.calls.length = 0; true`);
  await click("#update-go");
  await t.until(`__mock.calls.some((c) => c.cmd === "update_apply")`, 5000);
  check((await calls("update_apply")).length === 1 && (await calls("update_apply"))[0].force === undefined, "[다시 시도] sends update_apply");
  await push({ state: "error", error: "network", last_check: 1796428800 });
  await bar(null);
  check((await barText()) === null, "a failed check is not a band (it is a line in the settings)");

  // ---------------------------------------------------------------- download page
  console.log("download_page");
  const NEW2 = { ...NEW, seq: 15, version: V_NEW2 }; // (seq 12 and 13 were closed above)
  await push({ state: "download_page", new: NEW2 });
  await bar("download_page");
  check((await barText()) === `새 버전이 있습니다 ${V_NEW2} 내려받기 페이지 열기`, "band: 새 버전이 있습니다 + [내려받기 페이지 열기]", await barText());
  await shot("update-band-download-page");
  await t.js(`__mock.shell.length = 0; true`);
  await click("#update-page");
  await t.until(`__mock.shell.some((s) => s.op === "open_url")`, 5000);
  check((await t.js(`__mock.shell.find((s) => s.op === "open_url").args.url`)) === "https://gleanash.ninthcellstudio.com/ko/#get", "opens the build's Windows link: the landing page's download section", await t.js(`__mock.shell`));
  await t.js(`APP_LINKS.windows = ""; __mock.shell.length = 0; true`);
  await click("#update-page");
  await t.until(`__mock.shell.some((s) => s.op === "open_url")`, 5000);
  check((await t.js(`__mock.shell.find((s) => s.op === "open_url").args.url`)) === "https://gleanash.example/", "with no Windows link: the web app's first screen https://gleanash.example/", await t.js(`__mock.shell`));
  await t.js(`APP_LINKS.windows = "https://gleanash.example/windows"; __mock.shell.length = 0; true`);
  await click("#update-page");
  await t.until(`__mock.shell.some((s) => s.op === "open_url")`, 5000);
  check((await t.js(`__mock.shell.find((s) => s.op === "open_url").args.url`)) === "https://gleanash.example/windows", "with a Windows link set in APP_LINKS the page goes there", await t.js(`__mock.shell`));
  await t.js(`APP_LINKS.windows = ""; true`);

  // ---------------------------------------------------------------- updated / rolled back (once)
  console.log("updated: once, with the notes");
  await t.js(`__mock.calls.length = 0; true`);
  await push({ state: "idle", updated: { from: CUR, to: V_NEW, notes: { en: "- Faster grid", ko: "- 그리드 속도 개선\n- 오류 수정" } } });
  await bar("updated");
  check((await barText()) === `${V_NEW} 버전으로 업데이트했습니다 바뀐 점`, "band: <new> 버전으로 업데이트했습니다 + [바뀐 점]", await barText());
  await t.until(`__mock.calls.some((c) => c.cmd === "update_ack")`, 5000);
  check((await calls("update_ack")).length === 1, "update_ack is sent once, as it is drawn", await calls("update_ack"));
  check((await t.js(`__mock.st.updated`)) === null, "the backend forgot the notice");
  await push({ state: "up_to_date", last_ok: 1796428800, last_check: 1796428800 });
  await wait(200);
  check((await barText()) === `${V_NEW} 버전으로 업데이트했습니다 바뀐 점`, "the page keeps showing it until it is closed", await barText());
  await shot("update-band-updated");
  await click("#update-notes-open");
  await t.until(`!!document.querySelector("#update-notes")`, 5000);
  check((await t.js(`document.querySelector("#upd-notes").textContent`)) === "- 그리드 속도 개선\n- 오류 수정", "the notes dialog shows the text in the current language", await t.js(`document.querySelector("#upd-notes").textContent`));
  await shot("update-notes");
  await click("#upd-notes-ok");
  await wait(350);
  await click("#update-x");
  await bar(null);
  check((await barText()) === null, "× closes the notice");
  check((await calls("update_ack")).length === 1, "and no second ack");

  console.log("updated without notes, and rolled_back");
  await t.js(`__mock.calls.length = 0; true`);
  await push({ state: "idle", updated: { from: V_NEW, to: V_NEWER, notes: {} } });
  await bar("updated");
  check((await barText()) === `${V_NEWER} 버전으로 업데이트했습니다`, "no notes: no [바뀐 점]", await barText());
  await click("#update-x");
  await bar(null);
  await push({ state: "idle", rolled_back: { version: V_ROLLED, seq: 14, reason: "timeout" } });
  await bar("rolled_back");
  check((await barText()) === `업데이트하지 못해 이전 버전으로 돌아왔습니다 ${V_ROLLED}`, "band: 업데이트하지 못해 이전 버전으로 돌아왔습니다", await barText());
  await t.until(`__mock.calls.some((c) => c.cmd === "update_ack")`, 5000);
  check((await calls("update_ack")).length === 2, "acked (once per notice)", await calls("update_ack"));
  await shot("update-band-rolled-back");
  await click("#update-x");
  await bar(null);

  // ---------------------------------------------------------------- the settings group
  console.log("settings: the status line");
  await push({ state: "up_to_date", last_ok: 1796428800, last_check: 1796428800 });
  await t.js(`openDeskSettings(); true`);
  await t.until(`!!document.querySelector("#s-upd-line")`, 5000);
  // [업데이트] beside [지금 확인]: follows the status while the dialog stays open.
  const go = () => t.js(`(() => { const b = document.querySelector("#s-upd-go"); return [b.textContent, b.disabled, b.classList.contains("primary"), b.previousElementSibling.id]; })()`);
  const goIs = async (what, label, on) => { await wait(120); const got = await go(); check(JSON.stringify(got) === JSON.stringify([label, !on, on, "s-upd-check"]), what, got); };
  await goIs("up to date: [업데이트] is beside [지금 확인] and off", "업데이트", false);
  await push({ state: "downloading", new: NEW, progress: { done: 1, total: 2 } });
  await goIs("downloading: still off", "업데이트", false);
  await push({ state: "ready", new: NEW });
  await goIs("ready: [업데이트] is on", "업데이트", true);
  await shot("update-settings-ready");
  await t.js(`__mock.calls.length = 0; true`);
  await click("#s-upd-go");
  await t.until(`__mock.calls.some((c) => c.cmd === "update_apply")`, 5000);
  check((await calls("update_apply")).length === 1 && (await calls("update_apply"))[0].force === undefined, "[업데이트] in the settings sends update_apply without force", await calls("update_apply"));
  await goIs("applying: off again", "업데이트", false);
  await push({ state: "waiting", new: NEW, waiting: { cancellable: true } });
  await goIs("waiting: off (a second click must not cancel the running work)", "업데이트", false);
  await push({ state: "error", error: "swap_failed", new: NEW });
  await goIs("swap failed: on, to try again", "업데이트", true);
  await t.js(`__mock.calls.length = 0; true`);
  await click("#s-upd-go");
  await t.until(`__mock.calls.some((c) => c.cmd === "update_apply")`, 5000);
  check((await calls("update_apply")).length === 1, "and it sends update_apply");
  await push({ state: "download_page", new: NEW });
  await goIs("download page: the button opens it", "내려받기 페이지 열기", true);
  await shot("update-settings-download-page");
  await t.js(`__mock.shell.length = 0; true`);
  await click("#s-upd-go");
  await t.until(`__mock.shell.some((s) => s.op === "open_url")`, 5000);
  check(await t.js(`__mock.shell.some((s) => s.op === "open_url")`), "and sends open_url", await t.js(`__mock.shell`));
  await push({ state: "up_to_date", last_ok: 1796428800, last_check: 1796428800 });
  const line = () => t.js(`document.querySelector("#s-upd-line").innerText.replace(/\\s+/g, " ").trim()`);
  const lineIs = async (what, want) => { await wait(120); const got = await line(); check(got === want, what, got); };
  await lineIs("up to date: 최신 버전입니다 · 마지막 확인 MM-DD HH:MM", `최신 버전입니다 · 마지막 확인 ${stamp(1796428800)}`);
  await shot("update-settings-up-to-date");
  await push({ state: "checking" });
  await lineIs("checking", "확인 중…");
  check(await t.js(`document.querySelector("#s-upd-check").disabled`), "[지금 확인] is off while a check runs");
  await push({ state: "downloading", new: NEW, progress: { done: 9450000, total: 21000000 } });
  await lineIs("downloading: 받는 중 45%", "받는 중 45%");
  await shot("update-settings-downloading");
  await push({ state: "error", error: "network", last_check: 1796432400 });
  await lineIs("network: 마지막 확인: 실패 (시각)", `마지막 확인: 실패 (${stamp(1796432400)})`);
  for (const code of ["bad_signature", "malformed", "unsupported_format", "key_revoked", "stale_replay", "wrong_platform", "wrong_channel", "host_not_allowed"]) {
    await push({ state: "error", error: code });
    await wait(60);
    const got = await line();
    check(got === "업데이트 정보를 확인하지 못했습니다", `${code}: one sentence for every signature or format problem`, got);
  }
  await push({ state: "error", error: "download_failed" });
  await lineIs("download_failed: 새 버전을 받지 못했습니다", "새 버전을 받지 못했습니다");
  await push({ state: "error", error: "io" });
  await lineIs("io: 업데이트 파일을 저장하지 못했습니다", "업데이트 파일을 저장하지 못했습니다");
  await push({ state: "up_to_date", last_ok: 1796428800, last_check: 1796428800, frozen: true });
  await lineIs("frozen: a second line", `최신 버전입니다 · 마지막 확인 ${stamp(1796428800)} 업데이트 정보가 오래되었습니다`);
  await shot("update-settings-frozen");
  await push({ state: "idle", frozen: false });
  await lineIs("idle: 아직 확인하지 않았습니다", "아직 확인하지 않았습니다");
  await push({ state: "up_to_date", last_ok: 1796428800, last_check: 1796428800 });
  await wait(150);
  await t.js(`__mock.calls.length = 0; true`);
  await click("#s-upd-check");
  await t.until(`__mock.calls.some((c) => c.cmd === "update_check")`, 5000);
  check((await calls("update_check")).length === 1, "[지금 확인] sends update_check");
  await lineIs("and the line follows the event it causes", "확인 중…");
  await push({ state: "up_to_date", last_ok: 1796428800, last_check: 1796428800 });
  await t.js(`(() => { const x = document.querySelector("#s-upd-auto"); x.checked = false; x.dispatchEvent(new Event("change", { bubbles: true })); return true; })()`);
  await t.until(`__mock.calls.some((c) => c.cmd === "update_set_auto")`, 5000);
  check((await calls("update_set_auto"))[0].auto === false, "the switch sends update_set_auto {auto: false}", await calls("update_set_auto"));
  check(await t.js(`document.querySelector("#s-upd-auto").checked === false && __mock.st.auto === false`), "and it stays off");
  await t.js(`closeAll(); true`);
  await wait(350);

  // ---------------------------------------------------------------- the version line
  console.log("version line");
  await push({ state: "idle", current: { version: V_PUSHED, seq: 12 } });
  await t.js(`openDeskSettings(); true`);
  await t.until(`!!document.querySelector("#s-build")`, 5000);
  const vl = await t.js(`document.querySelector("#s-build").textContent`);
  check(new RegExp(`^Gleanash ${reEsc(V_PUSHED)} \\(12\\) · 웹 ${reEsc(CUR)}-[0-9a-f]+ · `).test(vl), "Gleanash <version> (<seq>) · 웹 <web build>", vl);
  await shot("update-settings-version");
  await t.js(`closeAll(); true`);

  check(!t.errors.length, "no script errors", t.errors);
  // (the library's previews first ask gl.localhost, which this mock does not serve; the page then draws its own)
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
