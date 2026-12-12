// The desktop settings screens of the relay migration in headless
// Edge with a made-up library, screenshotted into target/shots-desktop/ (git-ignored) and checked
// against the DOM (so the end-to-end test can run it again):
//   a  the status line under the relay field after 30 minutes without a welcome (`relay_down_min`)
//   b  "What can I do?" opened (the three ways; the personal relay in five steps)
//   c  the toast "Can't reach the relay for 30 minutes" (a `notice` event)
//   d  a failed pre-check under the field: the three reasons (not a relay, origin refused, unreachable)
//   e  "devices on the new relay n/m" with the names still missing
//   f  the toast after following another device's change
//   g  the line is gone once the relay is back (`relay_down_min` null), and comes again
//   h  the relay QR with [Copy link] under the relay field (`relay_link`)
//   i  a link of another library pasted into the relay field: "This link is not from this library" (the backend's refusal)
// The Tauri shell opens no window without a display, so the page is driven as in
// desk_margins.mjs: `window.__TAURI__` answers the command surface; the screen code and the stylesheet are
// the shell's. The texts the backend (Rust) writes are taken from i18n/strings.json by their Korean key,
// so a key that went missing fails here.
//   node web/tests/relay_shots.mjs [--port 8982] [--out target/shots-desktop] [--langs ko,en]
// Prints one line per screen; exits non-zero when a check fails. Opens no window (headless).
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
const PORT = +arg("port", 8982);
const OUT = path.resolve(ROOT, arg("out", "target/shots-desktop"));
const LANGS = arg("langs", "ko,en").split(",");
const W = 1100, H = 900;

const STRINGS = JSON.parse(fs.readFileSync(path.join(ROOT, "i18n", "strings.json"), "utf8"));
/** A text of the backend (written in Korean there) in `lang`, `{n}` filled in. */
function say(lang, key, ...vals) {
  let s = key;
  if (lang !== "ko") {
    if (!STRINGS[key] || !STRINGS[key][lang]) throw new Error(`i18n/strings.json has no ${lang} text for: ${key}`);
    s = STRINGS[key][lang];
  }
  vals.forEach((v, i) => { s = s.split(`{${i}}`).join(v); });
  return s;
}

const TRANSPORT = `
window.__w = { L: {}, lang: "ko", down: null, move: null, saveError: null, opened: [], link: "https://go.example.app/#r=relay.example.workers.dev&m=lbeB5DKYLSVS", saved: [] };
window.__emit = (name, payload) => (window.__w.L[name] || []).forEach((f) => f({ payload }));
window.__TAURI__ = {
  core: {
    invoke: async (cmd, payload) => {
      if (cmd !== "gl") return { maximized: false, on_top: false, focused: true, demo: false };
      const env = JSON.parse(new TextDecoder().decode(payload));
      const w = window.__w;
      const settings = () => ({ lang: w.lang, relay: "wss://relay.example.workers.dev", web_origin: "https://go.example.app", keep_running: true, autostart: true, dpapi: true, remember_key: true, direct: true,
        relay_link: w.link, relay_move: w.move, relay_down_min: w.down ? w.down.min : null, relay_down_host: w.down ? w.down.host : null });
      let ok = true, error = "", code = "";
      const answer = () => {
        switch (env.cmd) {
          case "status": return { state: "open", name: "Cola", demo: false };
          case "folders": return [];
          case "counts": return { all: 0, uncat: 0, untagged: 0, trash: 0, tags: [], exts: [], folders: {} };
          case "info": return { device: "DESKTOP-8F3K", dir: "C:\\\\Users\\\\halla\\\\Pictures\\\\Cola", hidden: 0, broken: 0, needs_key: [] };
          case "sync_status": return { relay: true, running: true, role: "archive", local_only: 0, wanted: 0, parked: 0, error: "", diverged: false, transfers: [], peers: [] };
          case "settings": return settings();
          case "open_url": w.opened.push(env.url); return null;
          case "set_settings":
            w.saved.push(env.relay === undefined ? null : env.relay);
            if (w.saveError) { ok = false; error = w.saveError; code = "relay_check"; return null; }
            return settings();
          case "space": return { full: null, read_only: false, unsaved: false, text: "" };
          case "devices": return [];
          case "members": return [];
          case "member_state": return { me: "m1" };
          case "backup": return { dest: "", every: "off", last: null, archives_unseen: [] };
          case "list": return { rev: 1, total: 0, offset: 0, items: [] };
          default: return null;
        }
      };
      const result = answer();
      const env2 = ok ? { v: 1, id: env.id, ok: true, result } : { v: 1, id: env.id, ok: false, error, code };
      return new TextEncoder().encode(JSON.stringify(env2));
    },
  },
  event: { listen: async (name, fn) => { (window.__w.L[name] = window.__w.L[name] || []).push(fn); return () => {}; } },
};
`;

const SHEET = `(() => { const s = [...document.querySelectorAll(".sheet.open")].pop(); if (!s) return null; const r = s.getBoundingClientRect(); return [r.left, r.top, r.width, r.height]; })()`;

let failed = 0;
const check = (name, ok, detail = "") => {
  if (!ok) failed++;
  console.log(`${ok ? "ok  " : "FAIL"} ${name}${ok ? "" : ": " + detail}`);
};

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-relay-shots-"));
const DIST = path.join(tmp, "dist");
const built = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${DIST}`], { encoding: "utf8", env: process.env });
if (built.status !== 0) {
  console.error(built.stderr || built.stdout);
  process.exit(1);
}
const srv = await serveDist(DIST, PORT);
let br = null;
try {
  br = await browser({ exe: EDGE, profile: path.join(tmp, "profile"), base: srv.base });
  const t = await br.tab();
  await t.s("Emulation.setDeviceMetricsOverride", { width: W, height: H, deviceScaleFactor: 1, mobile: false });
  await t.s("Page.addScriptToEvaluateOnNewDocument", { source: TRANSPORT });
  fs.mkdirSync(OUT, { recursive: true });

  const shot = async (name, lang, clip) => {
    const r = await t.s("Page.captureScreenshot", { format: "png", ...(clip ? { clip: { ...clip, scale: 1 } } : {}) });
    if (!r.result) throw new Error("captureScreenshot: " + JSON.stringify(r.error));
    const file = path.join(OUT, `relay-${name}-${lang}.png`);
    fs.writeFileSync(file, Buffer.from(r.result.data, "base64"));
    return file;
  };
  const sheetClip = async (pad = 24) => {
    const [x, y, w, h] = await t.js(SHEET);
    return { x: Math.max(0, x - pad), y: Math.max(0, y - pad), width: Math.min(W, w + 2 * pad), height: Math.min(H, h + 2 * pad) };
  };
  const text = (sel) => t.js(`(document.querySelector(${JSON.stringify(sel)}) || {}).textContent || ""`);
  const visible = (sel) => t.js(`(() => { const e = document.querySelector(${JSON.stringify(sel)}); return !!e && !e.hidden && e.getBoundingClientRect().height > 0; })()`);
  // The settings sheet is taller than the window: the sync section ("동기화 설정") is scrolled to the top of it.
  const toSync = async () => { await t.js(`(() => { const g = document.querySelector("#s-relay").closest(".group"); g.previousElementSibling.scrollIntoView({ block: "start" }); })(); true`); await wait(250); };
  const openSettings = async () => { await t.js(`openDeskSettings(); true`); await t.until(`!!document.querySelector("#s-relay")`, 5000); await wait(500); await toSync(); };
  const closeAll = async () => { await t.js(`while (document.querySelector(".sheet.open")) closeTop(); document.querySelectorAll(".toast").forEach((e) => e.remove()); true`); await wait(300); };
  const toastText = () => t.js(`[...document.querySelectorAll(".toast")].map((e) => e.textContent).join("|")`);
  const files = [];

  for (const lang of LANGS) {
    console.log("== " + lang);
    await t.js(`localStorage.setItem("lang", ${JSON.stringify(lang)}); sessionStorage.setItem("langSynced", "1"); window.__w && (window.__w.lang = ${JSON.stringify(lang)}); true`);
    await t.go("/");
    if (!(await t.until(`!!document.querySelector("#d-side")`, 30000))) throw new Error("the desktop layout did not draw: " + JSON.stringify(t.errors.concat(t.logs).slice(-4)));
    await t.js(`window.__w.lang = ${JSON.stringify(lang)}; true`);
    const host = "relay.example.workers.dev";

    // ---- g (first): no outage: nothing shown
    await openSettings();
    check(`[${lang}] no status line while the relay is up`, !(await visible("#s-down")), "the line is visible");
    await closeAll();

    // ---- a: after 30 minutes
    await t.js(`window.__w.down = { min: 31, host: ${JSON.stringify(host)} }; true`);
    await openSettings();
    const line = await text("#s-down-n");
    check(`[${lang}] a: status line`, (await visible("#s-down")) && line === say(lang, "릴레이({0})에 {1}분째 연결할 수 없습니다", host, 31), JSON.stringify(line));
    check(`[${lang}] a: the fold-out is closed`, (await t.js(`document.querySelector("#s-how").open`)) === false);
    files.push(await shot("a-status", lang, await sheetClip()));

    // ---- b: What can I do?
    await t.js(`document.querySelector("#s-how summary").click(); true`);
    await wait(300);
    await toSync();
    const how = await text("#s-how");
    const want = [
      "다른 PC에서 이미 릴레이를 바꿨다면, 그 PC의 동기화 설정에서 링크를 복사해 이 칸에 붙여 넣으세요",
      "공식 릴레이가 멈췄다면 개인 릴레이를 만들 수 있습니다(무료)",
      "잠깐 멈춘 것일 수 있습니다(공식 릴레이의 하루 한도 등). 기다리면 다시 이어지고, 데이터는 잃지 않습니다",
    ].map((k) => say(lang, k).replace(/`/g, ""));
    check(`[${lang}] b: three ways, five steps`, want.every((x) => how.includes(x)) && (await t.js(`document.querySelectorAll("#s-how ol ol > li").length`)) === 5 && how.includes("https://go.example.app"), how.slice(0, 200));
    // The first step names the relay repository as a link; it opens in the default browser through `open_url` (the window never follows links).
    const REPO = "https://github.com/ninthcell/Gleanash-relay";
    check(`[${lang}] b: step 1 links the relay repository`, (await t.js(`document.querySelector("#s-how a[data-open-url]").getAttribute("href")`)) === REPO && (await text("#s-how")).includes(say(lang, "`wrangler.toml`의 `ALLOWED_ORIGINS`에 {0}을(를) 넣습니다", "https://go.example.app").replace(/`/g, "")) && !(await text("#s-how")).includes("relay/wrangler.toml"), how.slice(0, 300));
    await t.js(`document.querySelector("#s-how a[data-open-url]").click(); true`);
    await wait(300);
    check(`[${lang}] b: a click on it asks the shell to open the address (open_url), the window does not navigate`, (await t.js(`JSON.stringify(window.__w.opened)`)) === JSON.stringify([REPO]) && (await t.js(`location.pathname`)) === "/", await t.js(`JSON.stringify(window.__w.opened)`));
    await t.js(`window.__w.opened.length = 0; true`);
    await wait(200);
    files.push(await shot("b-howto", lang, await sheetClip()));

    // ---- c: the toast (the backend's notice, once per outage)
    const n30 = say(lang, "릴레이에 30분째 연결할 수 없습니다. 동기화 설정을 확인하세요");
    await t.js(`window.__emit("gl:event", { ev: "notice", text: ${JSON.stringify(n30)} }); true`);
    await wait(500);
    check(`[${lang}] c: toast`, (await toastText()).includes(n30), await toastText());
    files.push(await shot("c-toast", lang, { x: 0, y: 0, width: W, height: H }));
    await closeAll();

    // ---- g: the line goes when the relay is back, and comes again
    await t.js(`window.__w.down = null; true`);
    await openSettings();
    check(`[${lang}] g: gone once the relay is back`, !(await visible("#s-down")));
    await t.js(`window.__w.down = { min: 30, host: ${JSON.stringify(host)} }; true`);
    await closeAll();
    await openSettings();
    check(`[${lang}] g: shown again for the next outage`, (await visible("#s-down")) && (await text("#s-down-n")).includes("30"));
    await t.js(`window.__w.down = null; true`);
    await closeAll();

    // ---- d: the pre-check fails under the field (three reasons)
    await openSettings();
    const origin = "https://go.example.app";
    const reasons = {
      "d1-not-a-relay": say(lang, "Gleanash 릴레이가 아닙니다: {0}", "not-gleanash"),
      "d2-origin-refused": say(lang, "이 릴레이는 Gleanash Go({0})의 접속을 허용하지 않습니다. 릴레이의 ALLOWED_ORIGINS에 이 주소를 넣어 주세요", origin),
      "d3-unreachable": say(lang, "릴레이에 연결할 수 없습니다: {0}", "connect: tcp connect error"),
    };
    for (const [name, msg] of Object.entries(reasons)) {
      await t.js(`window.__w.saveError = ${JSON.stringify(msg)}; (() => { const r = document.querySelector("#s-relay"); r.focus(); r.value = "wss://my-relay.example.workers.dev"; document.querySelector("#s-save").click(); })(); true`);
      await wait(600);
      check(`[${lang}] ${name}: reason under the field`, (await text("#s-err")) === msg, await text("#s-err"));
      files.push(await shot(name, lang, await sheetClip()));
    }
    await t.js(`window.__w.saveError = null; true`);
    await closeAll();

    // ---- e: devices on the new relay n/m
    await t.js(`window.__w.move = { moved: 2, total: 4, left: ["MacBook Air", "Office PC"] }; true`);
    await openSettings();
    const mv = await text("#s-move");
    check(`[${lang}] e: n/m and the names left`, (await visible("#s-move")) && mv.includes(say(lang, "새 릴레이로 옮긴 기기 {0}/{1}", 2, 4)) && mv.includes("MacBook Air, Office PC"), mv);
    files.push(await shot("e-progress", lang, await sheetClip()));
    await t.js(`window.__w.move = null; true`);
    await closeAll();

    // ---- f: another device changed the relay and this one followed
    const nf = say(lang, "다른 기기에서 릴레이를 {0}(으)로 바꿔 이 기기도 옮겼습니다", host);
    await openSettings();
    await t.js(`window.__emit("gl:event", { ev: "notice", text: ${JSON.stringify(nf)} }); true`);
    await wait(500);
    check(`[${lang}] f: toast of a followed change`, (await toastText()).includes(nf), await toastText());
    files.push(await shot("f-followed", lang, { x: 0, y: 0, width: W, height: H }));
    await closeAll();

    // ---- h: the relay QR and [Copy link] (a phone that lost its relay scans it; another PC pastes the link)
    await openSettings();
    await t.js(`document.querySelector("#s-qr-row").scrollIntoView({ block: "center" }); true`);
    await wait(300);
    const link = await t.js(`window.__w.link`);
    check(`[${lang}] h: the relay QR is drawn from the link`, (await visible("#s-qr-row")) && (await t.js(`!!document.querySelector("#s-qr svg") && document.querySelectorAll("#s-qr svg rect, #s-qr svg path").length > 0`)), "no QR");
    check(`[${lang}] h: the link is shown and the explanations are there`, (await text("#s-qr-link")) === link && (await text("#s-qr-row")).includes(say(lang, "연결이 끊긴 Gleanash Go에서 이 QR을 스캔하면 릴레이 주소를 받습니다")) && (await text("#s-qr-row")).includes(say(lang, "다른 PC의 릴레이 주소 칸에 이 링크를 붙여 넣으면 같은 릴레이로 옮깁니다")), await text("#s-qr-row"));
    check(`[${lang}] h: the button says Copy link`, (await text("#s-copy-link")) === say(lang, "링크 복사"), await text("#s-copy-link"));
    await t.js(`document.querySelector("#s-copy-link").click(); true`);
    await wait(400);
    check(`[${lang}] h: Copy link answers with a toast`, (await toastText()) !== "", "no toast");
    await t.js(`document.querySelectorAll(".toast").forEach((e) => e.remove()); document.querySelector("#s-qr-row").scrollIntoView({ block: "center" }); true`);
    await wait(300);
    files.push(await shot("h-relay-qr", lang, await sheetClip()));
    // The QR follows the relay: no library relay, no QR.
    await t.js(`window.__w.link = null; true`);
    await closeAll();
    await openSettings();
    check(`[${lang}] h: no relay link, no QR`, !(await visible("#s-qr-row")));
    await t.js(`window.__w.link = ${JSON.stringify(link)}; true`);
    await closeAll();

    // ---- i: a link of another library in the relay field is refused (the backend checks `m`)
    await openSettings();
    const notOurs = say(lang, "이 스크랩북의 링크가 아닙니다");
    const foreign = "https://go.example.app/#r=other-relay.example.workers.dev&m=ZZZZZZZZZZZZ";
    await t.js(`window.__w.saveError = ${JSON.stringify(notOurs)}; window.__w.saved.length = 0; (() => { const r = document.querySelector("#s-relay"); r.focus(); r.value = ${JSON.stringify(foreign)}; document.querySelector("#s-save").click(); })(); true`);
    await wait(600);
    check(`[${lang}] i: the field's text goes to the backend as typed (a link is not cut up by the page)`, (await t.js(`JSON.stringify(window.__w.saved)`)) === JSON.stringify([foreign]), await t.js(`JSON.stringify(window.__w.saved)`));
    check(`[${lang}] i: "not from this library" under the field`, (await text("#s-err")) === notOurs, await text("#s-err"));
    check(`[${lang}] i: the field keeps the pasted link`, (await t.js(`document.querySelector("#s-relay").value`)) === foreign);
    files.push(await shot("i-wrong-library-link", lang, await sheetClip()));
    await t.js(`window.__w.saveError = null; true`);
    await closeAll();
  }
  check("no page errors", t.errors.length === 0, t.errors.join(" | "));
  console.log(files.map((f) => "  " + path.relative(ROOT, f)).join("\n"));
} finally {
  if (br) await br.close();
  srv.close();
  await wait(300);
  rmrf(tmp);
}
if (failed) console.error(`${failed} check(s) failed`);
process.exit(failed ? 1 : 0);
