// The app says why the relay does not let it in, with the relay's REAL close codes:
// a local relay (`relay/test/dev.mjs`) with MAX_PEERS=1 (4008 room full) or a small DAILY_MESSAGES (4030 daily limit).
//   web (phone size, headless Edge, the page's own transport): a raw WebSocket client holds the one place of the room (4008) or burns the
//     message count (4030); the page joins the library, is closed with the code, and at once (not after 30 s) the device sheet says why,
//     with no [QR scan] button and not the old "can't reach the relay" text. A `welcome` takes the 4008 text away (the holder leaves).
//   desktop (the settings screen and the toast): the Tauri shell opens no window without a display, so the page is driven as in relay_shots.mjs:
//     `window.__TAURI__` answers the command surface. The `relay_cap` it reports is the code and time a real client got from the same local
//     relay; the Rust side's own derivation of it from the relay's close is tested in `src/sync_tests.rs` `live_relay_cap` and
//     `net/tests/relay_cap.rs`. Checks: the status line says the reason at once, with no "What can I do?", the toast comes once per episode.
// Screenshots (ko and en) go to --out (default target/relay_cap_shots): web-4008-<lang>.png, web-4030-<lang>.png,
//   desktop-4008-<lang>.png, desktop-4030-<lang>.png, desktop-toast-<lang>.png.
//
//   node web/tests/relay_cap_shots.mjs [browser.exe] [--port 8921] [--out dir] [--langs ko,en]   (uses --port for the relay, --port+1 for the second relay of a scene)
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { createRequire } from "node:module";
import { startRelay } from "../../relay/test/dev.mjs";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, EDGE } from "./cdp.mjs";
import { loadCore, HCore, HCrypto } from "./core_harness.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe")) || EDGE;
const arg = (k, d) => { const i = argv.indexOf("--" + k); return i >= 0 ? argv[i + 1] : d; };
const PORT = +arg("port", 8921);
const LANGS = arg("langs", "ko,en").split(",");
const OUT = path.resolve(arg("out", path.join(ROOT, "target", "relay_cap_shots")));
fs.mkdirSync(OUT, { recursive: true });
const PW = "relay cap password";
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 600))); if (!ok) fails++; return ok; };
const STRINGS = JSON.parse(fs.readFileSync(path.join(ROOT, "i18n", "strings.json"), "utf8"));
/** A text in `lang`, `{n}` filled in; a key without a translation fails here. */
function say(lang, key, ...vals) {
  let s = key;
  if (lang !== "ko") {
    if (!STRINGS[key] || !STRINGS[key][lang]) throw new Error(`i18n/strings.json has no ${lang} text for: ${key}`);
    s = STRINGS[key][lang];
  }
  vals.forEach((v, i) => { s = s.split(`{${i}}`).join(v); });
  return s;
}
const K4008 = "이 스크랩북에 동시에 연결된 기기가 너무 많습니다(최대 16대). 다른 기기가 앱을 닫으면 자동으로 이어집니다. 쓰지 않는 기기는 '연결 끊기'로 정리하세요";
const K4030 = "오늘 이 스크랩북의 릴레이 사용량 한도에 닿았습니다. {0}에 다시 이어지고, 데이터는 잃지 않습니다";
const norm = (s) => String(s).replace(/[  ]/g, " ").trim();
/** The next 00:00 UTC after `at`, as the page words it (the same rule as `relayCapUntil` in 1d-syncapp.js, written out again here). */
const untilText = (lang, at) => {
  const d = new Date(at);
  const next = new Date(Date.UTC(d.getUTCFullYear(), d.getUTCMonth(), d.getUTCDate() + 1));
  return next.toLocaleTimeString(lang === "zh" ? "zh-CN" : lang, next.getMinutes() ? { hour: "numeric", minute: "2-digit" } : { hour: "numeric" });
};

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-relaycap-"));
const R = `ws://127.0.0.1:${PORT}`;
const HNet = createRequire(import.meta.url)(path.join(ROOT, "web", "js", "net.js"));
await loadCore();
globalThis.HCore = HCore; // net.js under Node gets the core this way (see net_unit.mjs)
const raw = HCrypto.random(32);
const LIB = HCore.call("member.bound_lib", { sign: Buffer.alloc(2592, 7).toString("base64") });
const BUNDLE = { lib: LIB, relay: R, ...(await HCrypto.newBundle(PW, raw.slice(), 2000)) };
const ROOM = (await HNet.secretsFromDk(raw.slice())).room;

const OUTW = path.join(tmp, "dist");
const built = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${OUTW}`, `--relay=${R}`], { encoding: "utf8" });
if (built.status !== 0) { console.error(built.stderr || built.stdout); process.exit(1); }
const srv = await serveDist(OUTW);

/** A raw client in the library's room: `{ ws, closed: Promise<{code, at}> }`. */
function client(id, burn = 0) {
  const ws = new WebSocket(`${R}/v1/room/${ROOM}?id=${id}&inst=${id}`);
  ws.binaryType = "arraybuffer";
  const c = { ws, got: [] };
  c.closed = new Promise((res) => { ws.onclose = (e) => res({ code: e.code, at: Date.now() }); });
  c.welcome = new Promise((res) => { ws.onmessage = (e) => { if (typeof e.data === "string") { c.got.push(e.data); if (e.data.includes('"welcome"')) res(true); } }; });
  c.burn = async () => { for (let i = 0; i < burn; i++) ws.send(new Uint8Array([1, 120, 1])); };
  return c;
}
/** What a real client gets from the relay in `vars`' state: its close code and time. */
async function realClose(kind) {
  const relay = await startRelay({ port: PORT + 1, vars: kind === 4008 ? { MAX_PEERS: "1" } : { DAILY_MESSAGES: "3" } });
  try {
    const url = `ws://127.0.0.1:${PORT + 1}/v1/room/${ROOM}?id=`;
    const mk = (id) => { const ws = new WebSocket(url + id + "&inst=" + id); const closed = new Promise((res) => { ws.onclose = (e) => res({ code: e.code, at: Date.now() }); }); const open = new Promise((res) => { ws.onmessage = () => res(true); }); return { ws, closed, open }; };
    const a = mk("a");
    await a.open;
    if (kind === 4008) { const b = mk("b"); return await b.closed; }
    for (let i = 0; i < 4; i++) a.ws.send(new Uint8Array([1, 98, 1]));
    return await a.closed;
  } finally { await relay.stop(); }
}

const profiles = [];
const TRANSPORT = fs.readFileSync(path.join(ROOT, "web", "tests", "relay_shots.mjs"), "utf8").match(/const TRANSPORT = `([\s\S]*?)\n`;/)[1];

try {
  // ------------------------------------------------------------------ web: the page's own transport against the real relay
  for (const lang of LANGS) {
    for (const code of [4008, 4030]) {
      console.log(`web ${code} [${lang}]`);
      const relay = await startRelay({ port: PORT, vars: code === 4008 ? { MAX_PEERS: "1" } : { DAILY_MESSAGES: "3" } });
      const holder = client("holder", code === 4030 ? 3 : 0);
      let B, awake = 0, wakes = 0;
      try {
        await holder.welcome;
        await holder.burn();
        // The relay counts a day's messages in the room's memory only, so they start again from nothing when the room
        // hibernates (about 10 s without an event; relay/src/index.js). A busy machine takes longer than that to bring
        // the page up, and the page was then let in. Until this scene ends the room is kept awake by what counts no
        // message: another instance under the holder's id, refused as a duplicate (the pings keep the holder fresh).
        if (code === 4030) awake = setInterval(() => {
          if (holder.ws.readyState === WebSocket.OPEN) holder.ws.send("ping");
          new WebSocket(`${R}/v1/room/${ROOM}?id=holder&inst=wake${++wakes}`).onerror = () => {};
        }, 3000);
        const pr = fs.mkdtempSync(path.join(tmp, "profile-"));
        profiles.push(pr);
        B = await browser({ exe: EXE, profile: pr, base: srv.base });
        const a = await B.tab();
        await a.s("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
        await a.s("Emulation.setDeviceMetricsOverride", { width: 420, height: 860, deviceScaleFactor: 2, mobile: true });
        await a.s("Page.addScriptToEvaluateOnNewDocument", { source: `localStorage.setItem("lang", ${JSON.stringify(lang)});` });
        await a.go("/");
        const t0 = Date.now();
        const joined = await a.js(`(async () => { if (!(await joinLibrary(${JSON.stringify(BUNDLE)}, ${JSON.stringify(PW)}))) return "wrong password"; enterLibrary(); return true; })()`);
        check(joined === true && (await a.until(`!!S.lib && !!SYNC.engine && !!L.view`, 30000)), "the page joined the library, engine running", joined);
        const want = code === 4008 ? say(lang, K4008) : null;
        const ok = await a.until(`DS.sync().help && DS.sync().help.kind === ${JSON.stringify(code === 4008 ? "full" : "daily")}`, 20000);
        const secs = (Date.now() - t0) / 1000;
        check(ok, `the notice is there (the relay closed the page with ${code})`, await a.js(`JSON.stringify({ help: DS.sync().help, close: SYNC.relayClose, up: SYNC.relayUp })`));
        check(secs < 25, `…without waiting for the 30 s of "cannot reach the relay": ${secs.toFixed(1)} s from the page's start`);
        await a.js(`closeAll(); openDevices(); true`);
        check(await a.until(`!!document.querySelector("#relay-help")`, 10000), "the device sheet shows it");
        const text = norm(await a.js(`document.querySelector("#relay-help").textContent`));
        const at = await a.js(`SYNC.relayClose && SYNC.relayClose.at`);
        const wantText = norm(code === 4008 ? want : say(lang, K4030, untilText(lang, at)));
        check(text === wantText, `the words: ${wantText.slice(0, 60)}…`, text);
        check(!text.includes("127.0.0.1") && !(await a.js(`!!document.querySelector("#relay-scan")`)), "not the old 'cannot reach the relay' text (it names the relay's address), no [QR scan]", text);
        if (code === 4030) check(text.includes(norm(untilText(lang, at))), `the time is the next 00:00 UTC in this machine's zone (${norm(untilText(lang, at))})`);
        await wait(500);
        const shot = await a.s("Page.captureScreenshot", { format: "png" });
        fs.writeFileSync(path.join(OUT, `web-${code}-${lang}.png`), Buffer.from(shot.result.data, "base64"));
        console.log(`  shot ${path.join(OUT, `web-${code}-${lang}.png`)}`);
        if (code === 4008) {
          // The holder leaves: the next try is welcomed and the notice goes (a fresh page with a short first wait would be faster; the wait is 10 s ±25 %).
          holder.ws.close();
          check(await a.until(`!SYNC.relayClose && DS.sync().help === null`, 40000), "the holder left: the page is let in (a welcome) and the notice is gone", await a.js(`JSON.stringify({ close: SYNC.relayClose, help: DS.sync().help })`));
        }
        check(a.errors.length === 0, "no script errors in the page", a.errors);
      } finally {
        clearInterval(awake);
        try { holder.ws.close(); } catch (_) { /* closed */ }
        if (B) await B.close();
        await relay.stop().catch(() => {});
      }
    }
  }

  // ------------------------------------------------------------------ desktop: the settings screen and the toast
  const real = { 4008: await realClose(4008), 4030: await realClose(4030) };
  check(real[4008].code === 4008 && real[4030].code === 4030, "the relay's real close codes: 4008 (MAX_PEERS=1) and 4030 (DAILY_MESSAGES=3)", real);
  const B = await browser({ exe: EXE, profile: fs.mkdtempSync(path.join(tmp, "profile-")), base: srv.base });
  try {
    const t = await B.tab();
    await t.s("Emulation.setDeviceMetricsOverride", { width: 1100, height: 900, deviceScaleFactor: 1, mobile: false });
    const extra = `window.__w.cap = null; (() => { const o = window.__TAURI__.core.invoke; window.__TAURI__.core.invoke = async (cmd, payload) => {
      const r = await o(cmd, payload);
      if (cmd !== "gl") return r;
      const env = JSON.parse(new TextDecoder().decode(payload));
      if (env.cmd !== "settings" && env.cmd !== "sync_status") return r;
      const j = JSON.parse(new TextDecoder().decode(r));
      if (j.ok) j.result = { ...j.result, relay_cap: window.__w.cap };
      return new TextEncoder().encode(JSON.stringify(j));
    }; })();`;
    await t.s("Page.addScriptToEvaluateOnNewDocument", { source: TRANSPORT + extra });
    const visible = (sel) => t.js(`(() => { const e = document.querySelector(${JSON.stringify(sel)}); return !!e && !e.hidden && e.getBoundingClientRect().height > 0; })()`);
    const text = (sel) => t.js(`(document.querySelector(${JSON.stringify(sel)}) || {}).textContent || ""`);
    const toSync = async () => { await t.js(`(() => { const g = document.querySelector("#s-relay").closest(".group"); g.previousElementSibling.scrollIntoView({ block: "start" }); })(); true`); await wait(250); };
    const openSettings = async () => { await t.js(`openDeskSettings(); true`); await t.until(`!!document.querySelector("#s-relay")`, 5000); await wait(500); await toSync(); };
    const closeAll = async () => { await t.js(`while (document.querySelector(".sheet.open")) closeTop(); document.querySelectorAll(".toast").forEach((e) => e.remove()); true`); await wait(300); };
    const toastText = () => t.js(`[...document.querySelectorAll(".toast")].map((e) => e.textContent).join("|")`);
    const shot = async (name, clip) => {
      const r = await t.s("Page.captureScreenshot", { format: "png", ...(clip ? { clip: { ...clip, scale: 1 } } : {}) });
      fs.writeFileSync(path.join(OUT, name), Buffer.from(r.result.data, "base64"));
      console.log(`  shot ${path.join(OUT, name)}`);
    };
    const sheetClip = async (pad = 24) => {
      const [x, y, w, h] = await t.js(`(() => { const s = [...document.querySelectorAll(".sheet.open")].pop(); const r = s.getBoundingClientRect(); return [r.left, r.top, r.width, r.height]; })()`);
      return { x: Math.max(0, x - pad), y: Math.max(0, y - pad), width: Math.min(1100, w + 2 * pad), height: Math.min(900, h + 2 * pad) };
    };
    for (const lang of LANGS) {
      console.log("desktop [" + lang + "]");
      await t.js(`localStorage.setItem("lang", ${JSON.stringify(lang)}); sessionStorage.setItem("langSynced", "1"); true`);
      await t.go("/");
      if (!(await t.until(`!!document.querySelector("#d-side")`, 30000))) throw new Error("the desktop layout did not draw");
      await t.js(`window.__w.lang = ${JSON.stringify(lang)}; true`);
      for (const code of [4008, 4030]) {
        const cap = { code, at: real[code].at };
        const want = norm(code === 4008 ? say(lang, K4008) : say(lang, K4030, untilText(lang, cap.at)));
        await t.js(`window.__w.cap = ${JSON.stringify(cap)}; window.__w.down = null; true`);
        await openSettings();
        check((await visible("#s-down")) && norm(await text("#s-down-n")) === want, `${code}: the settings line says why at once`, norm(await text("#s-down-n")));
        check(!(await visible("#s-how")), `${code}: no "What can I do?" fold-out (that is for the 30-minute outage)`);
        await shot(`desktop-${code}-${lang}.png`, await sheetClip());
        await closeAll();
        // The same event as a `sync` status: one toast, not again for the same episode, again after it ended.
        if (code === 4008) {
          const status = (c) => ({ relay: true, running: true, role: "archive", local_only: 0, wanted: 0, parked: 0, error: "", diverged: false, transfers: [], peers: [], relay_cap: c });
          await t.js(`window.__emit("gl:event", { ev: "sync", status: ${JSON.stringify(status(null))} }); true`);
          await wait(300);
          await t.js(`window.__emit("gl:event", { ev: "sync", status: ${JSON.stringify(status(cap))} }); true`);
          await wait(500);
          check(norm(await toastText()) === norm(say(lang, K4008)), "the toast with the same reason", await toastText());
          await shot(`desktop-toast-${lang}.png`, { x: 0, y: 0, width: 1100, height: 900 });
          await t.js(`document.querySelectorAll(".toast").forEach((e) => e.remove()); window.__emit("gl:event", { ev: "sync", status: ${JSON.stringify(status(cap))} }); true`);
          await wait(500);
          check((await toastText()) === "", "…and not again while the same episode lasts", await toastText());
          await t.js(`window.__emit("gl:event", { ev: "sync", status: ${JSON.stringify(status(null))} }); window.__emit("gl:event", { ev: "sync", status: ${JSON.stringify(status(cap))} }); true`);
          await wait(500);
          check((await toastText()) !== "", "…but again for the next one", await toastText());
          await closeAll();
        }
      }
      // Both gone (a welcome): the line goes.
      await t.js(`window.__w.cap = null; true`);
      await openSettings();
      check(!(await visible("#s-down")), "no line once the relay let the device in");
      await closeAll();
      check(t.errors.length === 0, "no script errors in the page", t.errors);
    }
  } finally { await B.close(); }
} catch (e) {
  console.log("  FAIL  " + (e && e.stack || e));
  fails++;
} finally {
  srv.close();
  await rmrf(tmp);
}
console.log(fails ? `\n${fails} FAILED` : "\nall ok");
process.exit(fails ? 1 : 0);
