// Screenshots of the relay QR and link screens, for the task report.
// The real desktop program with its window in the screen's corner (own profile through GLEANASH_APPDATA; driven through its
// control channel and the WebView2 debugging port only, no keyboard or mouse input), the web app in headless Edge, two local relays.
//
//   a  Go, password screen: "이 스크랩북은 개인 릴레이 … 을(를) 씁니다"
//   b  desktop, 기기 추가: the code with "공식 릴레이에 연결할 수 없어 코드만으로는 연결되지 않습니다…" (build relay dead)
//   c  desktop, 기기 추가: the library's relay is not reachable either
//   d1 Go: a typed code, the official relay dead (RelayDown)
//   d2 Go: a link whose relay is dead (RelayDown with the relay)
//   e  desktop settings: the "코드만 입력하는 기기도 연결" switch
//
//   node web/tests/relay_qr_shots.mjs [--port 21490] [--cdp 21500] [--out <dir>] [--desktop gleanash-desktop.exe]
import { execFileSync, spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import readline from "node:readline";
import { startRelay } from "../../relay/test/dev.mjs";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, killTree, EDGE } from "./cdp.mjs";
import { connect } from "../../desktop-tauri/tools/cdp.mjs";

const argv = process.argv.slice(2);
const arg = (k, d) => { const i = argv.indexOf("--" + k); return i >= 0 ? argv[i + 1] : d; };
const PORT = +arg("port", 21490), CDP = +arg("cdp", 21500);
const OUTDIR = path.resolve(arg("out", path.join(os.tmpdir(), "gl62-shots")));
fs.mkdirSync(OUTDIR, { recursive: true });
const PW = "relay qr shots password";
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 500))); if (!ok) fails++; return ok; };
const until = async (fn, ms = 30000, step = 150) => { const end = Date.now() + ms; for (;;) { let v; try { v = await fn(); } catch (_) { v = false; } if (v) return v; if (Date.now() > end) return false; await wait(step); } };
const corner = () => {
  try {
    const o = execFileSync("powershell", ["-NoProfile", "-Command", "Add-Type -AssemblyName System.Windows.Forms; $a=[System.Windows.Forms.Screen]::PrimaryScreen.WorkingArea; \"$($a.Right),$($a.Bottom)\""], { encoding: "utf8" }).trim().split(",").map(Number);
    return `${o[0] - 1000},${o[1] - 660},980,640`;
  } catch { return "40,40,980,640"; }
};

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-relayqr-shots-"));
const OUT = path.join(tmp, "dist");
const R1 = `ws://127.0.0.1:${PORT}`, R2 = `ws://127.0.0.1:${PORT + 1}`;
let DESK = arg("desktop", "");
if (!DESK) {
  const b = spawnSync("cargo", ["build", "-p", "gleanash-desktop"], { cwd: ROOT, encoding: "utf8" });
  if (b.status !== 0) { console.error(b.stderr); process.exit(1); }
  DESK = path.join(ROOT, "target", "debug", process.platform === "win32" ? "gleanash-desktop.exe" : "gleanash-desktop");
}
const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), `--out=${OUT}`, `--relay=${R1}`], { encoding: "utf8" });
if (r.status !== 0) { console.error(r.stderr); process.exit(1); }
{
  const f = path.join(OUT, "_headers");
  fs.writeFileSync(f, fs.readFileSync(f, "utf8").replace(`connect-src 'self' wss: ws://127.0.0.1:${PORT}`, `connect-src 'self' wss: ws://127.0.0.1:${PORT} ws://127.0.0.1:${PORT + 1}`));
}
async function shotOf(send, name) {
  await wait(500);
  const res = await send("Page.captureScreenshot", { format: "png" });
  const data = res.result ? res.result.data : res.data;
  fs.writeFileSync(path.join(OUTDIR, name + ".png"), Buffer.from(data, "base64"));
  console.log("  " + name + ".png");
}

// ---------------------------------------------------------------- the desktop program
const desktops = [];
function startDesktop(name, args) {
  const app = path.join(tmp, name + "-appdata");
  fs.mkdirSync(app, { recursive: true });
  fs.writeFileSync(path.join(app, "desktop-beta.json"), JSON.stringify({ tray_hint_shown: true }));
  const p = spawn(DESK, [...args, "--relay", R1, "--cdp", String(CDP), "--pos", corner()], { stdio: ["pipe", "pipe", "pipe"], windowsHide: true, env: { ...process.env, GLEANASH_APPDATA: app, GLEANASH_TEST_CONTROL: "1" } });
  const d = { name, p, events: [], waiting: new Map(), seq: 0, log: [], exited: false };
  p.on("exit", () => { d.exited = true; });
  readline.createInterface({ input: p.stdout }).on("line", (l) => {
    if (!l.startsWith("@")) return d.log.push(l);
    let m; try { m = JSON.parse(l.slice(1)); } catch (_) { return; }
    if (m.id != null && d.waiting.has(m.id)) { d.waiting.get(m.id)(m); d.waiting.delete(m.id); } else d.events.push(m);
  });
  readline.createInterface({ input: p.stderr }).on("line", (l) => { d.log.push(l); if (process.env.DESK_LOG) console.log(`    [${name}] ${l}`); });
  d.cmd = (c, ms = 60000) => new Promise((ok) => {
    const id = ++d.seq;
    const t = setTimeout(() => { d.waiting.delete(id); ok({ ok: false, error: "timeout: " + c.cmd }); }, ms);
    d.waiting.set(id, (m) => { clearTimeout(t); ok(m); });
    try { p.stdin.write(JSON.stringify({ v: 1, id, ...c }) + "\n"); } catch (e) { clearTimeout(t); ok({ ok: false, error: String(e) }); }
  });
  d.run = async (c, ms) => { const m = await d.cmd(c, ms); if (!m.ok) throw new Error(`${name} ${c.cmd}: ${m.error}`); return m.result; };
  d.state = async () => (await d.cmd({ cmd: "state" }, 10000)).result;
  d.ev = (pred, ms = 30000) => until(() => d.events.find(pred), ms, 100);
  /** Offer a device and wait for the code; returns { code, link }. */
  d.offer = async () => {
    const from = d.events.length;
    await d.run({ cmd: "pair_offer" });
    const ev = await until(() => d.events.slice(from).find((e) => e.ev === "pair_code" || e.ev === "pair_failed"), 30000, 100);
    if (!ev || ev.ev !== "pair_code") throw new Error("no pair_code: " + JSON.stringify(ev));
    return { code: ev.code, link: ev.link, from };
  };
  d.quit = async () => {
    const answer = await d.cmd({ cmd: "quit" }, 5000);
    const exited = await until(() => d.exited, 20000);
    if (!exited) killTree(p.pid);
    check(answer.ok && exited && p.exitCode === 0, `${name}: quit cleanly`, { answer, exited, code: p.exitCode, log: d.log.slice(-8) });
  };
  desktops.push(d);
  return d;
}

// ---------------------------------------------------------------- the run
const relay1 = await startRelay({ port: PORT });
const relay2 = await startRelay({ port: PORT + 1 });
const srv = await serveDist(OUT);
let D, B, win;
const until2 = (tab, expr, ms) => tab.until(expr, ms);
try {
  D = startDesktop("desk", ["--library", path.join(tmp, "lib"), "--password", PW, "--create", "Relay QR"]);
  check(await until(async () => { const s = await D.state(); return s && s.loaded && s.open; }, 90000, 200), "desktop: library open");
  win = await connect(CDP, { timeout: 60000 });
  await win.send("Page.enable");
  // The library moves to R2 (the build relay stays R1).
  await D.run({ cmd: "set_settings", relay: R2 }, 120000);
  await wait(1500);

  // e: the settings switch
  await win.evaluate(`openDeskSettings()`);
  await win.evaluate(`new Promise((res) => { const t = setInterval(() => { const x = document.querySelector("#s-pairbuild"); if (x) { clearInterval(t); x.closest(".row").scrollIntoView({ block: "center" }); res(true); } }, 100); })`);
  check(await win.evaluate(`!document.querySelector("#s-pairbuild").closest(".row").hidden`), "settings: the switch is shown for a library on another relay");
  await shotOf(win.send, "e-settings-switch");
  await win.evaluate(`closeAll()`);

  // a: Go's password screen on the personal relay (both relays up)
  const b = await browser({ exe: EDGE, profile: fs.mkdtempSync(path.join(tmp, "profile-")), base: srv.base });
  B = b;
  const tab = await b.tab();
  const open = (t, hash = "") => t.go(`/?n=${Math.random().toString(36).slice(2)}${hash}`);
  const o1 = await D.offer();
  await open(tab, "#" + o1.link.split("#")[1]);
  await tab.until(`document.querySelector("#lf") && document.querySelector("#lf").dataset.mode === "join"`, 15000);
  await tab.js(`document.querySelector("#lb").click()`);
  check(await tab.until(`!document.querySelector("#pw").hidden`, 90000), "Go: password screen reached");
  await shotOf((m, p) => tab.s(m, p), "a-go-password-screen-private-relay");
  await D.run({ cmd: "pair_cancel" });

  // b: the build relay (R1) is dead: the note under the code
  await relay1.stop();
  const o2 = await D.offer();
  await win.evaluate(`openAddDevice(); true`);
  check(await until(() => win.evaluate(`(() => { const n = document.querySelector("#pair-note"); return !!n && !n.hidden; })()`), 60000, 300), "desktop: the note about the official relay shows under the code");
  await shotOf(win.send, "b-desktop-add-device-official-relay-down");
  await win.evaluate(`closeAll()`);
  await D.run({ cmd: "pair_cancel" });

  // d1: a typed code with the official relay dead
  const tab2 = await b.tab();
  await open(tab2);
  await tab2.until(`!!document.querySelector("#w-join")`, 15000);
  await tab2.js(`showWelcome({ mode: "join" }); true`);
  await tab2.until(`!!document.querySelector("#code")`, 10000);
  await tab2.js(`document.querySelector("#code").value = "K7QM-2XPA-9RTD"; document.querySelector("#lb").click()`);
  check(await tab2.until(`document.querySelector("#err").textContent.startsWith("공식 릴레이")`, 40000), "Go: a typed code ends with the official-relay message");
  await shotOf((m, p) => tab2.s(m, p), "d1-go-relaydown-typed-code");

  // c: the library's relay (R2) is dead too; d2: Go opens the link of the earlier offer
  await relay2.stop();
  await win.evaluate(`openAddDevice(); true`);
  check(await until(() => win.evaluate(`(document.querySelector("#pair-err") || {}).textContent || ""`), 60000, 300), "desktop: the sheet says the library's relay cannot be reached");
  check(await win.evaluate(`(() => { const sh = document.querySelector("#add-device"); return sh.querySelector("#pair-box").hidden && sh.querySelector(".gate-body").hidden && !!sh.querySelector("#pair-err").textContent; })()`), "desktop: with no code to show, only the error stays (no code box, no 'type this code or scan' text)");
  await shotOf(win.send, "c-desktop-add-device-library-relay-down");
  await win.evaluate(`closeAll()`);
  const tab3 = await b.tab();
  await open(tab3, "#" + o2.link.split("#")[1]);
  await tab3.until(`document.querySelector("#lf") && document.querySelector("#lf").dataset.mode === "join"`, 15000);
  await tab3.js(`document.querySelector("#lb").click()`);
  check(await tab3.until(`document.querySelector("#err").textContent.startsWith("릴레이(")`, 40000), "Go: a link whose relay is dead ends with the relay's name in the message", await tab3.js(`document.querySelector("#err").textContent`));
  await shotOf((m, p) => tab3.s(m, p), "d2-go-relaydown-link");
  try { await D.quit(); } catch (_) { /* below */ }
} catch (e) {
  console.log("  FAIL exception: " + (e.stack || e));
  fails++;
} finally {
  try { if (win) win.close(); } catch (_) { /* gone */ }
  for (const d of desktops) if (!d.exited) killTree(d.p.pid);
  if (B) await B.close();
  srv.close();
  await relay1.stop();
  await relay2.stop();
  await rmrf(tmp);
}
console.log(`screenshots in ${OUTDIR}`);
console.log(fails ? `${fails} FAILED` : "all checks passed");
process.exit(fails ? 1 : 0);
