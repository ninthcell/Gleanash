// A library on a personal relay: the pairing link carries the relay, Go pairs there, and a code
// typed without the link still finds the offer (U5).
//
// The real desktop program (debug build, its own profile through GLEANASH_APPDATA, driven through
// its test-only control channel, as desktop_e2e.mjs), the real built web app in headless Edge, and
// two local relays: R1 is the build relay of the web app (and the desktop's startup relay), R2 is
// the "personal" relay the library moves to. The web build's CSP allows only R1 as `ws://`; the test
// adds R2 to its generated `_headers` (a deploy build allows any `wss:`, csp_relay.mjs).
//
//  1. a library on the build relay: the link is `<origin>/#j=<code>` and nothing else (byte for byte the old link)
//  2. the library moves to R2 (settings): the link now adds `&r=<R2>&m=<tag>`; a browser opens it, pairs on R2, the
//     password screen says which relay, and `meta.relay` is R2; the two sync through R2
//  3. a code typed without the link: the desktop's second room on R1 answers; the bundle's relay (R2) becomes meta.relay
//  4. one device in each room at the same time: exactly one is served
//  5. a link whose tag `m` is wrong: the room is found, the password is asked, and the join is refused (nothing stored);
//     a link with `r` but no `m` is read as the old link (R1, the second room)
//  6. the settings switch off: a typed code finds nobody on R1, the link still works
//  7. R1 dead: the offer is shown (R2's room is up) and says R1's room is down; a typed code ends in RelayDown in
//     about 10 s; a link pairs on R2; a new desktop's typed code ends in its own words, its link's relay pairs on R2
//
//   node web/tests/relay_qr_e2e.mjs [browser.exe] [--port 8921] [--desktop path\to\gleanash-desktop.exe]
// Without --desktop, `cargo build -p gleanash-desktop` (debug) is run first. DESK_LOG=1 prints the desktop's stderr.
import { spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import readline from "node:readline";
import { startRelay } from "../../relay/test/dev.mjs";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, killTree, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe") && !a.includes("gleanash")) || EDGE;
const arg = (k, d) => { const i = argv.indexOf("--" + k); return i >= 0 ? argv[i + 1] : d; };
const PORT = +arg("port", 8921);
const PW = "relay qr e2e password";
let fails = 0;
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 700))); if (!ok) fails++; return ok; };
const until = async (fn, ms = 30000, step = 150) => { const end = Date.now() + ms; for (;;) { let v; try { v = await fn(); } catch (_) { v = false; } if (v) return v; if (Date.now() > end) return false; await wait(step); } };

// ---------------------------------------------------------------- setup
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-relayqr-"));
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
console.log("  " + r.stdout.trim());
{
  const f = path.join(OUT, "_headers");
  const h = fs.readFileSync(f, "utf8");
  if (!h.includes(`ws://127.0.0.1:${PORT}`)) { console.error("the build's CSP does not name the local relay"); process.exit(1); }
  fs.writeFileSync(f, h.replace(`connect-src 'self' wss: ws://127.0.0.1:${PORT}`, `connect-src 'self' wss: ws://127.0.0.1:${PORT} ws://127.0.0.1:${PORT + 1}`));
}

// ---------------------------------------------------------------- the desktop program
const desktops = [];
function startDesktop(name, args) {
  const app = path.join(tmp, name + "-appdata");
  fs.mkdirSync(app, { recursive: true });
  fs.writeFileSync(path.join(app, "desktop-beta.json"), JSON.stringify({ tray_hint_shown: true }));
  const p = spawn(DESK, [...args, "--relay", R1, "--background"], { stdio: ["pipe", "pipe", "pipe"], windowsHide: true, env: { ...process.env, GLEANASH_APPDATA: app, GLEANASH_TEST_CONTROL: "1" } });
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

// ---------------------------------------------------------------- browsers
const relay1 = await startRelay({ port: PORT });
const relay2 = await startRelay({ port: PORT + 1 });
const srv = await serveDist(OUT);
const browsers = [];
const newBrowser = async () => { const b = await browser({ exe: EXE, profile: fs.mkdtempSync(path.join(tmp, "profile-")), base: srv.base }); browsers.push(b); return { b, tab: await b.tab() }; };
const joinScreen = (tab) => tab.until(`document.querySelector("#lf") && document.querySelector("#lf").dataset.mode === "join"`, 15000);
const pressConnect = (tab) => tab.js(`document.querySelector("#lb").click()`);
/** The state of the join screen after "연결": the password asked, or an error shown. */
const outcome = (tab, ms = 90000) => until(async () => tab.js(`!document.querySelector("#pw").hidden ? "pw" : (document.querySelector("#err").textContent ? "err" : "")`), ms, 200);
const typePw = (tab) => tab.js(`document.querySelector("#pw").value = ${JSON.stringify(PW)}; document.querySelector("#lb").click()`);
const libRelay = (tab) => tab.js(`L.relay`);
const hashOf = (link) => "#" + link.split("#")[1];
// A real page load every time (a changed fragment alone would not run the start-up again): the query makes the address new.
let nav = 0;
const open = (tab, hash = "") => tab.go(`/?n=${++nav}${hash}`);
/** The first screen's "join" form, as a person gets it by tapping "스크랩북에 연결하기", with `code` typed in. */
async function typedCode(tab, code) {
  await open(tab);
  await tab.until(`!!document.querySelector("#w-join")`, 15000);
  await tab.js(`showWelcome({ mode: "join" }); true`);
  await tab.until(`!!document.querySelector("#code")`, 10000);
  await tab.js(`document.querySelector("#code").value = ${JSON.stringify(code)}`);
}
const withTag = (link, m) => link.replace(/&m=[^&]*/, "&m=" + m);

let D;
try {
  // ---------------------------------------------------------------- 1. on the build relay: the old link
  console.log("1: a library on the build relay: the link is the old one");
  D = startDesktop("desk", ["--library", path.join(tmp, "desk-lib"), "--password", PW, "--create", "Relay QR"]);
  check(await until(async () => { const s = await D.state(); return s && s.loaded && s.open; }, 60000, 200), "desktop: library created and open");
  const o1 = await D.offer();
  check(/^https:\/\/gleanash\.pages\.dev\/#j=[0-9A-Z]{12}$/.test(o1.link), "the link is `<origin>/#j=<code>` and nothing else", o1.link);
  await D.run({ cmd: "pair_cancel" });

  // ---------------------------------------------------------------- 2. moved to R2: the link carries R2
  console.log("2: the library moves to R2: the link carries it, the browser pairs on R2");
  await D.run({ cmd: "set_settings", relay: R2 }, 120000);
  let o2;
  check(await until(async () => {
    if (o2) await D.run({ cmd: "pair_cancel" });
    o2 = await D.offer();
    return o2.link.includes("&r=");
  }, 60000, 500), "after the move the link has `&r=`", o2 && o2.link);
  const enc = encodeURIComponent(R2).replace(/%3A/g, ":");
  check(o2.link.startsWith(`https://gleanash.pages.dev/#j=${o2.code.replace(/-/g, "")}&r=${enc}&m=`) && /&m=[A-Za-z0-9_-]{12}$/.test(o2.link), "the link is `…#j=<code>&r=<R2>&m=<12 characters>`", o2.link);
  const A = await newBrowser();
  await open(A.tab, hashOf(o2.link));
  check(await joinScreen(A.tab), "browser A: the link opens 'join'");
  await pressConnect(A.tab);
  check(await outcome(A.tab) === "pw", "browser A: found the desktop on R2 and got the bundle", await A.tab.js(`document.querySelector("#err").textContent`));
  const note = await A.tab.js(`(() => { const e = document.querySelector("#join-relay"); return e.hidden ? "" : e.textContent; })()`);
  check(note.includes(`127.0.0.1:${PORT + 1}`) && !note.includes("ws://"), "browser A: the password screen names the personal relay (host only)", note);
  await typePw(A.tab);
  check(await A.tab.until(`!!document.querySelector("#fab")`, 40000), "browser A: joined");
  check(await libRelay(A.tab) === R2, "browser A: meta.relay is R2", await libRelay(A.tab));
  check(!!(await until(() => D.events.slice(o2.from).find((e) => e.ev === "pair_done"), 15000, 100)), "desktop: pairing confirmed");
  check(await until(async () => { const s = await D.state(); return s.sync && s.sync.peers.length === 1 && s.sync.peers[0].kind === "web"; }, 60000), "desktop and browser A are connected through R2", (await D.state()).sync);
  check(await A.tab.until(`SYNC.st && SYNC.st.relayUp && SYNC.st.peers.some((p) => p.kind === "desktop")`, 60000), "browser A: sees the desktop (relay up)");

  // ---------------------------------------------------------------- 3. only the code: the room on the build relay
  console.log("3: a code typed without the link finds the room on the build relay");
  await D.run({ cmd: "pair_cancel" });
  const o3 = await D.offer();
  check(o3.link.includes("&r="), "the link of this offer still has the relay (the second room is extra)");
  const B = await newBrowser();
  await typedCode(B.tab, o3.code);
  await pressConnect(B.tab);
  check(await outcome(B.tab) === "pw", "browser B: the typed code finds the desktop (its room on R1)", await B.tab.js(`document.querySelector("#err").textContent`));
  const noteB = await B.tab.js(`(() => { const e = document.querySelector("#join-relay"); return e.hidden ? "" : e.textContent; })()`);
  check(noteB.includes(`127.0.0.1:${PORT + 1}`), "browser B: the password screen names the library's relay (from the bundle)", noteB);
  await typePw(B.tab);
  check(await B.tab.until(`!!document.querySelector("#fab")`, 40000), "browser B: joined");
  check(await libRelay(B.tab) === R2, "browser B: meta.relay is the bundle's relay, R2", await libRelay(B.tab));

  // ---------------------------------------------------------------- 4. one device per room at the same time
  console.log("4: a device in each room at the same time: one is served");
  await D.run({ cmd: "pair_cancel" });
  const o4 = await D.offer();
  const C = await newBrowser(), E = await newBrowser();
  await open(C.tab, hashOf(o4.link));
  await typedCode(E.tab, o4.code);
  check(await joinScreen(C.tab) && await joinScreen(E.tab), "browsers C (link, R2) and E (typed code, R1) are on the join screen");
  await Promise.all([pressConnect(C.tab), pressConnect(E.tab)]);
  const [oc, oe] = await Promise.all([outcome(C.tab), outcome(E.tab)]);
  check([oc, oe].filter((x) => x === "pw").length === 1 && [oc, oe].filter((x) => x === "err").length === 1, "exactly one of the two is served, the other is told so", { C: oc, E: oe });
  const loser = oc === "pw" ? E : C, winner = oc === "pw" ? C : E;
  // Which message depends on the timing (the code is used / nobody offers it any more / the offer left before answering).
  check(!!(await loser.tab.js(`document.querySelector("#err").textContent`)) && !(await loser.tab.js(`document.querySelector("#pw").hidden === false`)), "the other device is told the join did not happen", await loser.tab.js(`document.querySelector("#err").textContent`));
  await typePw(winner.tab);
  check(await winner.tab.until(`!!document.querySelector("#fab")`, 40000), "the served device joined");
  check(await libRelay(winner.tab) === R2, "…and its meta.relay is R2");

  // ---------------------------------------------------------------- 5. a wrong tag, and `r` without `m`
  console.log("5: a link with a wrong tag is refused; `r` without `m` is read as the old link");
  await D.run({ cmd: "pair_cancel" });
  const o5 = await D.offer();
  await open(loser.tab, hashOf(withTag(o5.link, "AAAAAAAAAAAA")));
  check(await joinScreen(loser.tab), "browser: the link with a wrong tag opens 'join'");
  await pressConnect(loser.tab);
  check(await outcome(loser.tab) === "pw", "…the room on R2 is found (the tag cannot be checked before the password)", await loser.tab.js(`document.querySelector("#err").textContent`));
  await typePw(loser.tab);
  check(await loser.tab.until(`document.querySelector("#err").textContent.includes("인증값")`, 60000), "…and after the password the join is refused for the tag", await loser.tab.js(`document.querySelector("#err").textContent`));
  check(!(await loser.tab.js(`!!document.querySelector("#fab")`)) && !(await loser.tab.js(`HStore.exists()`)), "…nothing was stored on this device");
  await D.run({ cmd: "pair_cancel" });
  const o5b = await D.offer();
  await open(loser.tab, hashOf(o5b.link).replace(/&m=[^&]*/, ""));
  check(await joinScreen(loser.tab), "browser: the link with `r` and without `m` opens 'join'");
  await pressConnect(loser.tab);
  check(await outcome(loser.tab) === "pw", "…the old link's way: the room on R1 is found (the second room)", await loser.tab.js(`document.querySelector("#err").textContent`));

  // ---------------------------------------------------------------- 6. the switch off
  console.log("6: the settings switch off: a typed code finds nobody on the build relay, the link still works");
  await D.run({ cmd: "pair_cancel" });
  const set = await D.run({ cmd: "set_settings", pair_build_relay: false });
  check(set.pair_build_relay === false && set.build_relay === R1 && set.relay === R2, "settings: pair_build_relay off, build_relay R1, library relay R2", set);
  const o6 = await D.offer();
  await typedCode(loser.tab, o6.code);
  await pressConnect(loser.tab);
  check(await outcome(loser.tab, 30000) === "err" && /기다리는 기기가 없습니다/.test(await loser.tab.js(`document.querySelector("#err").textContent`)), "a typed code: nobody offers it on the build relay", await loser.tab.js(`document.querySelector("#err").textContent`));
  await open(loser.tab, hashOf(o6.link));
  await joinScreen(loser.tab);
  await pressConnect(loser.tab);
  check(await outcome(loser.tab) === "pw", "the link (room on R2) still works with the switch off", await loser.tab.js(`document.querySelector("#err").textContent`));

  // ---------------------------------------------------------------- 7. the build relay is dead
  console.log("7: the build relay (R1) is dead: the offer still works on R2, a typed code ends in RelayDown, a link and a new desktop pair on R2");
  await D.run({ cmd: "pair_cancel" });
  await D.run({ cmd: "set_settings", pair_build_relay: true });
  await relay1.stop();
  const o7 = await D.offer();
  check(o7.link.includes("&r="), "the offer is shown although the room on R1 cannot open (the library's room on R2 is up)");
  const o7ev = (pred) => until(() => D.events.slice(o7.from).filter((e) => e.ev === "pair_code").find(pred), 40000, 200);
  check(!!(await o7ev((e) => e.build_down === true)), "desktop: the code event says the build relay's room is down (the note under the code)");
  await typedCode(loser.tab, o7.code);
  let t0 = Date.now();
  await pressConnect(loser.tab);
  check(await outcome(loser.tab, 40000) === "err", "Go: a typed code ends with an error", await loser.tab.js(`document.querySelector("#err").textContent`));
  const sec = (Date.now() - t0) / 1000;
  check(sec < 25 && (await loser.tab.js(`document.querySelector("#err").textContent`)).startsWith("공식 릴레이에 연결할 수 없습니다"), `Go: …in ${sec.toFixed(1)} s (not 60 s), saying the official relay cannot be reached and to scan the QR`, await loser.tab.js(`document.querySelector("#err").textContent`));
  await open(loser.tab, hashOf(o7.link));
  await joinScreen(loser.tab);
  await pressConnect(loser.tab);
  check(await outcome(loser.tab) === "pw", "Go: the link pairs on R2 although R1 is dead", await loser.tab.js(`document.querySelector("#err").textContent`));
  check(!!(await until(() => D.events.slice(o7.from).find((e) => e.ev === "pair_done"), 15000, 100)), "desktop: that pairing completed");
  // A new desktop: a typed code ends in the words for a desktop; a link's relay pairs on R2.
  await D.run({ cmd: "pair_cancel" });
  const o8 = await D.offer();
  const D2 = startDesktop("desk2", []);
  await until(async () => (await D2.state()) !== undefined, 30000, 200);
  const dir2 = path.join(tmp, "desk2-lib");
  t0 = Date.now();
  const bad = await D2.cmd({ cmd: "join", dir: dir2, code: o8.code, password: PW }, 60000);
  const sec2 = (Date.now() - t0) / 1000;
  check(!bad.ok && sec2 < 25 && String(bad.error).startsWith("공식 릴레이에 연결할 수 없습니다") && String(bad.error).includes("링크"), `new desktop: a typed code ends in ${sec2.toFixed(1)} s, saying to paste the link`, bad);
  const good = await D2.cmd({ cmd: "join", dir: dir2, code: o8.code, relay: R2, password: PW }, 120000);
  check(good.ok, "new desktop: the link's relay (R2) pairs", good);
  check(await until(async () => { const s = await D2.state(); return s && s.open; }, 60000, 200), "new desktop: the library is open");
  check(!!(await until(() => D.events.slice(o8.from).find((e) => e.ev === "pair_done"), 15000, 100)), "desktop: that pairing completed");
  check(await until(async () => { const a = await D.state(), b = await D2.state(); return a.sync.peers.some((p) => p.kind === "desktop") && b.sync.peers.some((p) => p.kind === "desktop"); }, 60000, 300), "the two desktops are connected through R2");
  await D2.quit();
  await D.quit();
} catch (e) {
  console.log("  FAIL exception: " + (e.stack || e));
  fails++;
} finally {
  for (const d of desktops) if (!d.exited) killTree(d.p.pid);
  for (const b of browsers) await b.close();
  srv.close();
  await relay1.stop();
  await relay2.stop();
  await rmrf(tmp);
}
console.log(fails ? `${fails} FAILED` : "all checks passed");
process.exit(fails ? 1 : 0);
