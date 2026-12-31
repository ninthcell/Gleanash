// The real desktop program and the real built web app, end to end: the
// desktop program (Windows or macOS; debug build of the Tauri app, its own profile through
// GLEANASH_APPDATA, driven through its test-only control channel,
// desktop-tauri/src/control_stdin.rs over the dispatcher src/control.rs,
// docs/DESKTOP_IPC.md), the web app as deployed (web/build.mjs, CSP from
// _headers) in headless Edge, and a local relay (relay/test/dev.mjs). No window is shown:
// the desktop runs with --background (tray only).
//
//  1. the desktop creates a library and offers a code; the browser opens the
//     pairing link, joins with the code and the password; both show the same
//     items (equal vectors and checksums)
//  2. a picture added on the desktop shows in the browser with its preview,
//     and its original opens there (same bytes)
//  3. a picture added in the browser is back-filled to the desktop (archive):
//     the browser's local-only count returns to 0, the desktop decrypts the
//     same bytes from its own library folder
//  4. edits both ways
//  5. a folder password set on the desktop hides the item in the browser
//     until the folder password is entered there
//  6. an address-only item added in the browser is filled by the desktop
//     (a local HTTP server stands in for the web address)
//  7. the library password changed in the browser: the desktop's next open
//     refuses the old password and takes the new one
//  8. the desktop restarted with --background (key remembered with DPAPI in
//     its profile; on a Mac with the password, as the Keychain is locked in an
//     ssh session) reconnects and gets an edit made while it was off
//  9. the reverse direction: a second browser creates a library and shows
//     "기기 추가"; a second desktop joins with --join and gets its picture
//
//   node web/tests/desktop_e2e.mjs [browser.exe] [--port 8891] [--desktop path\to\gleanash.exe] [--work DIR]
// Without --desktop, `cargo build -p gleanash-desktop` (debug) is run first. --work: where the desktop's folders and
// pictures go (default: the temp folder). The sandboxed bundle of packaging/mac-dev-sandbox.sh needs one inside its container.
// DESK_LOG=1 prints the desktop's stderr; E2E_VISIBLE=1 runs it with its window
// shown (no --background) to watch it.
import { spawn, spawnSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import readline from "node:readline";
import zlib from "node:zlib";
import { startRelay } from "../../relay/test/dev.mjs";
import { ROOT } from "../wasm.mjs";
import { browser, serveDist, wait, rmrf, killTree, EDGE } from "./cdp.mjs";

const argv = process.argv.slice(2);
const EXE = argv.find((a) => a.endsWith(".exe") && !a.includes("gleanash")) || EDGE;
const arg = (k, d) => { const i = argv.indexOf("--" + k); return i >= 0 ? argv[i + 1] : d; };
const PORT = +arg("port", 8891);
const PW1 = "desktop e2e password", PW2 = "changed in the browser", FPW = "folder secret", PWB = "browser made this one";
let fails = 0;
const T = {};
const check = (ok, what, got) => { console.log((ok ? "  ok   " : "  FAIL ") + what + (ok || got === undefined ? "" : "  — got " + JSON.stringify(got).slice(0, 700))); if (!ok) fails++; return ok; };
const until = async (fn, ms = 30000, step = 150) => { const end = Date.now() + ms; for (;;) { let v; try { v = await fn(); } catch (_) { v = false; } if (v) return v; if (Date.now() > end) return false; await wait(step); } };
const sha = (b) => crypto.createHash("sha256").update(b).digest("hex");

// ---------------------------------------------------------------- pictures (PNG, written here)
const CRC = new Int32Array(256).map((_, n) => { let c = n; for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1; return c; });
const crc32 = (b) => { let c = -1; for (const x of b) c = CRC[(c ^ x) & 255] ^ (c >>> 8); return (c ^ -1) >>> 0; };
function png(w, h, seed) {
  const raw = Buffer.alloc((w * 3 + 1) * h);
  for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) { const o = y * (w * 3 + 1) + 1 + x * 3; raw[o] = (x * 255 / w + seed * 40) & 255; raw[o + 1] = (y * 255 / h) & 255; raw[o + 2] = (seed * 90 + x + y) & 255; }
  const chunk = (t, d) => { const len = Buffer.alloc(4); len.writeUInt32BE(d.length); const td = Buffer.concat([Buffer.from(t), d]); const c = Buffer.alloc(4); c.writeUInt32BE(crc32(td)); return Buffer.concat([len, td, c]); };
  const ihdr = Buffer.alloc(13); ihdr.writeUInt32BE(w, 0); ihdr.writeUInt32BE(h, 4); ihdr[8] = 8; ihdr[9] = 2;
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk("IHDR", ihdr), chunk("IDAT", zlib.deflateSync(raw)), chunk("IEND", Buffer.alloc(0))]);
}

// ---------------------------------------------------------------- setup
const MAC = process.platform === "darwin";
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "gleanash-e2e-"));
if (arg("work")) fs.mkdirSync(arg("work"), { recursive: true });
const work = arg("work") ? fs.mkdtempSync(path.join(arg("work"), "gleanash-e2e-")) : tmp;
const OUT = path.join(tmp, "dist");
const relayUrl = `ws://127.0.0.1:${PORT}`;
let DESK = arg("desktop", "");
if (!DESK) {
  const b = spawnSync("cargo", ["build", "-p", "gleanash-desktop"], { cwd: ROOT, encoding: "utf8" });
  if (b.status !== 0) { console.error(b.stderr); process.exit(1); }
  DESK = path.join(ROOT, "target", "debug", process.platform === "win32" ? "gleanash-desktop.exe" : "gleanash-desktop");
}
const r = spawnSync(process.execPath, [path.join(ROOT, "web", "build.mjs"), "--dev-create", `--out=${OUT}`, `--relay=${relayUrl}`], { encoding: "utf8" });
if (r.status !== 0) { console.error(r.stderr); process.exit(1); }
console.log("  " + r.stdout.trim());
const PICS = { d1: png(320, 240, 1), d2: png(240, 320, 2), d3: png(500, 300, 3), web: png(400, 300, 4), b1: png(260, 260, 5) };
for (const [k, b] of Object.entries(PICS)) fs.writeFileSync(path.join(work, k + ".png"), b);
// The "web address" of step 6. The desktop refuses local addresses; GLEANASH_TEST_FETCH_ALLOW lets this one through (src/fetch.rs).
const img = http.createServer((req, res) => { if (req.url === "/pic.png") { res.writeHead(200, { "Content-Type": "image/png" }); res.end(PICS.web); } else { res.statusCode = 404; res.end(); } });
await new Promise((ok) => img.listen(0, "127.0.0.1", ok));
const IMG_URL = `http://127.0.0.1:${img.address().port}/pic.png`;

// ---------------------------------------------------------------- the desktop program
const desktops = [];
/** Start the desktop program with its own profile; `cmd()` sends a control command, `ev()` waits for an event. */
function startDesktop(name, args) {
  const app = path.join(work, name + "-appdata");
  if (!fs.existsSync(app)) {
    fs.mkdirSync(app, { recursive: true });
    // No "still running in the tray" balloon on this machine's screen.
    fs.writeFileSync(path.join(app, "desktop-beta.json"), JSON.stringify({ tray_hint_shown: true }));
  }
  const p = spawn(DESK, [...args, "--relay", relayUrl, ...(process.env.E2E_VISIBLE ? [] : ["--background"])], { stdio: ["pipe", "pipe", "pipe"], windowsHide: true,
    env: { ...process.env, GLEANASH_APPDATA: app, GLEANASH_TEST_CONTROL: "1", GLEANASH_TEST_FETCH_ALLOW: `127.0.0.1:${img.address().port}` } });
  const d = { name, p, app, events: [], waiting: new Map(), seq: 0, log: [], exited: false };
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
  d.quit = async () => {
    const answer = await d.cmd({ cmd: "quit" }, 5000);
    const exited = await until(() => d.exited, 20000);
    if (!exited) killTree(p.pid);
    check(answer.ok && exited && p.exitCode === 0, `${name}: quit cleanly`, {
      answer, exited, code: p.exitCode, marks: d.events.filter((e) => e.mark).slice(-8), log: d.log.slice(-8),
    });
  };
  desktops.push(d);
  return d;
}
const loaded = (d, ms = 60000) => until(async () => { const s = await d.state(); return s && s.loaded && s.open; }, ms, 200);
const dItem = async (d, id) => ((await d.state()).items || []).find((i) => i.id === id);

// ---------------------------------------------------------------- browsers
const relay = await startRelay({ port: PORT });
const srv = await serveDist(OUT);
const browsers = [];
const newBrowser = async () => { const pr = fs.mkdtempSync(path.join(tmp, "profile-")); const b = await browser({ exe: EXE, profile: pr, base: srv.base }); browsers.push(b); return b; };
const norm = (v) => JSON.stringify(Object.fromEntries(Object.entries(v || {}).sort()));
async function converged(tab, d, ms = 60000) {
  return until(async () => {
    const [b, s] = [await tab.js(`(() => { const i = L.store.info(); return { v: i.v, digest: i.digest }; })()`), await d.state()];
    return b && s && s.v && norm(b.v) === norm(s.v) && b.digest === s.digest;
  }, ms, 200);
}
const syncSt = (tab) => tab.js(`SYNC.st && { relayUp: SYNC.st.relayUp, peers: SYNC.st.peers.map((p) => ({ kind: p.kind, sync: p.sync, path: p.path, transfers: p.transfers.length })), local: SYNC.st.local_only.length, err: SYNC.st.lastError }`);
const bSha = (tab, id) => tab.js(`(async () => { const b = await originalBlob(itemById(${JSON.stringify(id)})); const d = await crypto.subtle.digest("SHA-256", await b.arrayBuffer()); return [...new Uint8Array(d)].map((x) => x.toString(16).padStart(2, "0")).join(""); })()`);
const cardShown = (tab, id) => tab.until(`(() => { renderVisible(); const c = [...document.querySelectorAll(".card")].find((c) => c.dataset.id === ${JSON.stringify(id)}); return !!(c && c.querySelector("img") && c.querySelector("img").naturalWidth > 0); })()`, 30000);
const noProblems = async (t, what) => {
  const csp = await t.js("JSON.stringify(window.__csp || [])");
  check(csp === "[]" && !t.errors.length, `${what}: no script errors or CSP violations`, { csp, errors: t.errors });
};

const LIB = path.join(work, "desk-lib");
let D, A, a;
try {
  // ---------------------------------------------------------------- 1. desktop creates, browser joins
  console.log("1: the desktop creates a library and offers a code; the browser joins");
  let t0 = Date.now();
  D = startDesktop("desk", ["--library", LIB, "--password", PW1, "--create", "E2E 스크랩북"]);
  check(await loaded(D), "desktop: library created and open (hidden in the tray, no window)", D.log.slice(-5));
  T["desktop: start + create (key derivation)"] = Date.now() - t0;
  const D1 = await D.run({ cmd: "add", path: path.join(work, "d1.png") });
  const D2 = await D.run({ cmd: "add", path: path.join(work, "d2.png") });
  check(D1 && D2, "desktop: two pictures added");
  await D.run({ cmd: "pair_offer" });
  const code = (await D.ev((e) => e.ev === "pair_code" || e.ev === "pair_failed", 30000)) || {};
  check(/^[0-9A-Z]{4}-[0-9A-Z]{4}-[0-9A-Z]{4}$/.test(code.code || ""), "desktop: '기기 추가' shows a code", code);
  A = await newBrowser();
  a = await A.tab();
  t0 = Date.now();
  await a.go("/#j=" + (code.code || "").replace(/-/g, ""));
  check(await a.until(`document.querySelector("#lf") && document.querySelector("#lf").dataset.mode === "join"`), "browser: the pairing link opens 'join' with the code");
  await a.js(`document.querySelector("#lb").click()`);
  check(await a.until(`!document.querySelector("#pw").hidden`, 60000), "browser: found the desktop through the relay, got the bundle", await a.js(`document.querySelector("#err").textContent`));
  await a.js(`document.querySelector("#pw").value = ${JSON.stringify(PW1)}; document.querySelector("#lb").click()`);
  check(await a.until(`!!document.querySelector("#fab")`, 40000), "browser: joined with the desktop's library password");
  check(!!(await D.ev((e) => e.ev === "pair_done", 15000)), "desktop: pairing confirmed");
  await D.run({ cmd: "pair_cancel" });
  check(await converged(a, D, 90000), "first sync: equal vectors and checksums", { b: await syncSt(a), d: (await D.state()).sync });
  T["pairing + first sync"] = Date.now() - t0;
  const names = async () => [(await a.js(`S.lib.items.map((i) => i.name).sort().join()`)), (await D.state()).items.map((i) => i.name).sort().join()];
  check(await until(async () => { const [x, y] = await names(); return x === y && x === "d1,d2"; }, 15000), "both show the same items", await names());
  check(await a.until(`S.lib.name === "E2E 스크랩북"`, 10000), "browser shows the library's name");
  check(await a.until(`(() => { const p = SYNC.st && SYNC.st.peers[0]; return p && p.kind === "desktop" && p.role === "archive" && p.sync === "in_sync"; })()`, 20000), "browser status: the desktop, archive, in sync", await syncSt(a));
  const ds = await D.state();
  check(ds.sync.peers.length === 1 && ds.sync.peers[0].kind === "web", "desktop status: one web peer", ds.sync);

  // ---------------------------------------------------------------- 2. desktop → browser
  console.log("2: a picture added on the desktop");
  t0 = Date.now();
  const D3 = await D.run({ cmd: "add", path: path.join(work, "d3.png") });
  check(await a.until(`!!itemById(${JSON.stringify(D3)})`, 30000), "browser: the item arrived");
  T["desktop add → item in the browser"] = Date.now() - t0;
  check(await cardShown(a, D3), "browser: its preview shows in the grid (fetched from the desktop)");
  check(!(await a.js(`L.store.blobs.has(${JSON.stringify(D3)}, "original")`)), "browser: the original is not here yet (cache)");
  t0 = Date.now();
  await a.js(`openViewer(S.list.findIndex((i) => i.id === ${JSON.stringify(D3)}))`);
  check(await a.until(`(() => { const e = document.querySelector(".viewer .slide:nth-child(2) [data-orig]"); return e && e.dataset.full === "1"; })()`, 30000), "browser: the original opens in the viewer", await a.js(`(document.querySelector(".viewer .vstate") || {}).textContent`));
  T["original opened in the browser"] = Date.now() - t0;
  check(await bSha(a, D3) === sha(PICS.d3), "browser: the same bytes as the file added on the desktop");
  await a.js(`closeAll()`); await wait(400);

  // ---------------------------------------------------------------- 3. browser → desktop (back-fill)
  console.log("3: a picture added in the browser is back-filled to the desktop");
  t0 = Date.now();
  const W1 = await a.js(`(async () => { const f = new File([Uint8Array.from(atob(${JSON.stringify(PICS.b1.toString("base64"))}), (c) => c.charCodeAt(0))], "from-phone.png", { type: "image/png" });
    const before = new Set(S.lib.items.map((i) => i.id)); await uploadFiles([f], { folders: [], tags: [] }); await new Promise((r) => setTimeout(r, 800)); closeAll(); await new Promise((r) => setTimeout(r, 400)); return S.lib.items.find((i) => !before.has(i.id)).id; })()`);
  check(typeof W1 === "string" && W1.length > 4, "browser: picture added", W1);
  check(await until(async () => !!(await dItem(D, W1)), 30000), "desktop: the item arrived");
  check(await a.until(`L.localOnly.size === 0 && syncLocalOnly().total === 0`, 60000), "browser: the local-only count returned to 0 (the desktop acknowledged the original)", await a.js(`({ lo: syncLocalOnly(), set: L.localOnly.size })`));
  T["browser add → acknowledged by the desktop"] = Date.now() - t0;
  const rd = await D.cmd({ cmd: "read", item: W1, which: "original" });
  check(rd.ok && rd.result.sha256 === sha(PICS.b1), "desktop: the original is in its library folder and decrypts to the same bytes", rd);
  const rt = await D.cmd({ cmd: "read", item: W1, which: "thumb" });
  check(rt.ok && rt.result.len > 100, "desktop: and its preview", rt);

  // ---------------------------------------------------------------- 4. edits both ways
  console.log("4: edits both ways");
  t0 = Date.now();
  await D.run({ cmd: "edit", ids: [D1], edit: { name: "from the desktop", add_tags: ["데스크톱", "e2e"], star: 5 } });
  await a.js(`patchItem(${JSON.stringify(D2)}, { annotation: "브라우저 메모", star: 2 })`);
  check(await a.until(`(() => { const x = itemById(${JSON.stringify(D1)}); return x && x.name === "from the desktop" && [...x.tags].sort().join() === ["데스크톱", "e2e"].sort().join() && x.star === 5; })()`, 30000), "browser: the desktop's edit", await a.js(`itemById(${JSON.stringify(D1)})`));
  check(await until(async () => { const x = await dItem(D, D2); return x && x.annotation === "브라우저 메모" && x.star === 2; }, 30000), "desktop: the browser's edit");
  check(await converged(a, D, 30000), "converged");
  T["edits both ways"] = Date.now() - t0;
  // A memo and a folder edited in the browser reach the desktop (archive): nothing of them is "only on this
  // device" any more (count, card marks, the engine's own writes), and the info sheet's original line follows the
  // acknowledgment while it stays open (it was painted once, when the sheet opened).
  await a.js(`(async () => { const f = await createFolder("memo folder"); await patchItem(${JSON.stringify(W1)}, { annotation: "폰 메모" }); await DS.edit([${JSON.stringify(W1)}], { add_folders: [f.id] }); await updateFolder(f.id, { name: "memo folder renamed" }); return f.id; })()`);
  check(await until(async () => { const x = await dItem(D, W1); return x && x.annotation === "폰 메모"; }, 30000), "desktop: the browser's memo on its own picture");
  check(await converged(a, D, 30000), "converged after the memo and folder edits");
  const loState = `(() => ({ lo: syncLocalOnly(), set: [...L.localOnly], here: [...L.onlyHere], st: SYNC.st && { local_only: SYNC.st.local_only, local_records: SYNC.st.local_records, local_writes: SYNC.st.local_writes } }))()`;
  check(await a.until(`syncLocalOnly().total === 0 && L.onlyHere.size === 0 && SYNC.st && SYNC.st.local_writes === 0 && SYNC.st.local_only.length === 0`, 30000), "browser: after the memo and folder edits reached the desktop, nothing is only on this device", await a.js(loState));
  const origLine = `(document.querySelector("#info-sheet #i-orig") || {}).textContent`;
  // The sheet opened while the original was not acknowledged yet (as right after adding it): the line says so ...
  await a.js(`(() => { L.localOnly.add(${JSON.stringify(W1)}); openInfo(itemById(${JSON.stringify(W1)})); return true; })()`);
  check(await a.until(`${origLine} === t("이 기기에만 있음")`, 5000), "info sheet: the original line says only on this device while it is not acknowledged", await a.js(origLine));
  // ... and once the acknowledgment is in (the next status), the open sheet says so too.
  await a.js(`(() => { L.localOnly.delete(${JSON.stringify(W1)}); syncStatusChanged(); return true; })()`);
  check(await a.until(`${origLine} === t("이 기기에 있음")`, 5000), "info sheet: the open sheet's original line follows the acknowledgment", await a.js(origLine));
  await a.js(`closeAll()`); await wait(300);

  // ---------------------------------------------------------------- 5. folder password set on the desktop
  console.log("5: a folder password set on the desktop");
  const F = await D.run({ cmd: "folder", name: "비밀" });
  await D.run({ cmd: "batch", req: { ids: [D1], action: "add_folder", folder: F } });
  await D.run({ cmd: "lock", folder: F, pw: FPW });
  check((await D.state()).folders.some((f) => f.id === F && f.locked), "desktop: folder locked");
  check(await a.until(`!itemById(${JSON.stringify(D1)}) && L.view.hidden.includes(${JSON.stringify(D1)}) && !!folderById(${JSON.stringify(F)}) && !!folderById(${JSON.stringify(F)}).lock`, 30000), "browser: the item is hidden, the folder shows as locked", await a.js(`({ hidden: L.view.hidden, f: folderById(${JSON.stringify(F)}) })`));
  check(await a.js(`unlockFolderKey(${JSON.stringify(F)}, "wrong")`) === false, "browser: a wrong folder password is refused");
  check(await a.js(`unlockFolderKey(${JSON.stringify(F)}, ${JSON.stringify(FPW)})`) === true, "browser: the folder password opens it");
  check(await a.until(`(() => { const x = itemById(${JSON.stringify(D1)}); return x && x.vault === ${JSON.stringify(F)} && x.name === "from the desktop"; })()`, 10000), "browser: the item is back, in the locked folder");
  // As reported: a picture added on the desktop, in a locked folder the desktop has closed, its original opened
  // in the browser, its memo edited there. The desktop cannot check the browser's copy (no acknowledgment: the engine
  // lists the item for its original), but the edit is on the desktop: nothing is "only on this device" (logout warning,
  // card mark).
  await D.run({ cmd: "relock", folder: F });
  await a.js(`syncFetchOriginal(itemById(${JSON.stringify(D1)}))`);
  check(await a.until(`L.store.blobs.has(${JSON.stringify(D1)}, "original")`, 30000), "browser: the locked picture's original came from the desktop");
  await a.js(`patchItem(${JSON.stringify(D1)}, { annotation: "잠긴 폴더 메모" })`);
  check(await converged(a, D, 30000), "converged after the memo edit in the locked folder");
  check(await a.until(`!!SYNC.st && SYNC.st.local_only.includes(${JSON.stringify(D1)}) && !SYNC.st.local_records.includes(${JSON.stringify(D1)})`, 30000), "browser engine: the item is listed for its unchecked original only (its record is on the desktop)", await a.js(loState));
  check(await a.until(`syncLocalOnly().total === 0 && !L.onlyHere.has(${JSON.stringify(D1)}) && SYNC.st.local_writes === 0`, 15000), "browser: the edit is not counted as only on this device (logout warning, card mark)", await a.js(loState));
  check(await a.js(`(() => { const lo = syncLocalOnly(); return lo.edits === 0 && lo.pictures === 0; })()`), "logout warning: no edits, no pictures only here");
  await D.run({ cmd: "unlock", folder: F, pw: FPW }).catch(() => null);

  // ---------------------------------------------------------------- 6. address-only item filled by the desktop
  console.log("6: an address-only item added in the browser is filled by the desktop");
  t0 = Date.now();
  const U = await a.js(`(async () => { const id = await addAddress(${JSON.stringify(IMG_URL)}); await refreshLib(); return id; })()`);
  check(await a.js(`(itemById(${JSON.stringify(U)}) || {}).pending`) === true, "browser: saved as address-only (pending)");
  check(await a.until(`(() => { const x = itemById(${JSON.stringify(U)}); return x && !x.pending && x.has_thumb && x.width === 400 && x.height === 300; })()`, 60000), "browser: filled by the desktop (file record arrived)", await a.js(`itemById(${JSON.stringify(U)})`));
  T["address item filled by the desktop"] = Date.now() - t0;
  check(await cardShown(a, U), "browser: its preview shows", await a.js(`({ it: itemById(${JSON.stringify(U)}), d: [...document.querySelectorAll(".card")].map((c) => c.dataset.id) })`));
  const ru = await D.cmd({ cmd: "read", item: U, which: "original" });
  check(ru.ok && ru.result.sha256 === sha(PICS.web), "desktop: holds the downloaded original", ru);

  // ---------------------------------------------------------------- 7. password changed in the browser
  console.log("7: the library password changed in the browser");
  const keysFile = path.join(LIB, "keys.json");
  const keysBefore = fs.readFileSync(keysFile, "utf8");
  await a.js(`changePassword(${JSON.stringify(PW1)}, ${JSON.stringify(PW2)})`);
  check(await converged(a, D, 30000), "the change reached the desktop");
  // `converged` compares items and clocks, not the library record that carries the new password bundle, so it can
  // hold before the bundle has arrived. A desktop that is quit before it has adopted the bundle (keys.json, §5.4)
  // still opens with the old password, by design: wait for the adoption itself.
  check(await until(() => fs.readFileSync(keysFile, "utf8") !== keysBefore, 30000, 100), "desktop: adopted the new password bundle (keys.json)");
  const deviceBeforeQuit = (await D.state()).device;
  await D.quit();
  // An edit while the desktop is off (for step 8).
  await a.js(`patchItem(${JSON.stringify(D2)}, { name: "edited while the desktop was off" })`);
  D = startDesktop("desk", ["--library", LIB, "--password", PW1]);
  check(await until(async () => { const s = await D.state(); return s && !s.start.busy && s.start.locked && !s.open && s.start.error; }, 60000), "desktop: the old password is refused at the next open", await D.state());
  await D.run({ cmd: "open", password: PW2 });
  check(await loaded(D), "desktop: the new password opens it", (await D.state()).start);
  await D.quit();

  // ---------------------------------------------------------------- 8. --background restart
  console.log("8: the desktop restarted with --background");
  t0 = Date.now();
  D = startDesktop("desk", ["--library", LIB, ...(MAC ? ["--password", PW2] : [])]);
  check(await loaded(D), MAC ? "desktop: opened again" : "desktop: opened without a password (key remembered with DPAPI in its profile)", (await D.state()).start);
  check(deviceBeforeQuit && (await D.state()).device === deviceBeforeQuit, "desktop: a clean restart keeps the device id");
  check(await until(async () => (await dItem(D, D2) || {}).name === "edited while the desktop was off", 60000), "desktop: reconnected and got the edit made while it was off", (await D.state()).sync);
  check(await converged(a, D, 30000), "converged again");
  T["background restart → in sync"] = Date.now() - t0;
  await noProblems(a, "browser A");

  // ---------------------------------------------------------------- 9. reverse: browser creates, desktop joins
  console.log("9: a browser creates a library; a second desktop joins with --join");
  const B = await newBrowser();
  const b = await B.tab();
  await b.go("/");
  await b.until(`!!document.querySelector("#w-create")`);
  await b.js(`document.querySelector("#w-create").click()`);
  await b.js(`document.querySelector("#lib-name").value = "폰 스크랩북"; document.querySelector("#pw").value = ${JSON.stringify(PWB)}; document.querySelector("#pw2").value = ${JSON.stringify(PWB)}; document.querySelector("#lb").click()`);
  check(await b.until(`!!document.querySelector("#fab")`, 40000), "browser B: library created");
  const BW = await b.js(`(async () => { const f = new File([Uint8Array.from(atob(${JSON.stringify(PICS.b1.toString("base64"))}), (c) => c.charCodeAt(0))], "phone.png", { type: "image/png" });
    await uploadFiles([f], { folders: [], tags: ["폰"] }); await new Promise((r) => setTimeout(r, 800)); closeAll(); await new Promise((r) => setTimeout(r, 400)); return S.lib.items[0].id; })()`);
  await b.js(`openAddDevice()`);
  check(await b.until(`!!document.querySelector("#pair-code") && document.querySelector("#add-device h3").textContent === "기기 추가"`, 30000), "browser B: '기기 추가' shows a code");
  const bcode = await b.js(`document.querySelector("#pair-code").textContent`);
  t0 = Date.now();
  const E = startDesktop("desk2", ["--library", path.join(work, "desk2-lib"), "--password", PWB, "--join", bcode]);
  check(await loaded(E, 90000), "desktop 2: joined with --join and the password", (await E.state() || {}).start);
  check(await b.until(`!!document.querySelector("#pair-ok")`, 15000), "browser B: the offer was used and confirmed");
  check(await converged(b, E, 90000), "desktop 2 and browser B converged", await syncSt(b));
  // Convergence reads the durable store. The desktop presentation updates asynchronously.
  let projection;
  check(await until(async () => {
    const s = await E.state();
    const item = s?.items?.find((i) => i.id === BW);
    projection = { name: s?.name, tags: item?.tags };
    return projection.name === "폰 스크랩북" && projection.tags?.join() === "폰";
  }), "desktop 2: the browser's library and picture", projection);
  check(await until(async () => { const x = await E.cmd({ cmd: "read", item: BW, which: "original" }); return x.ok && x.result.sha256 === sha(PICS.b1); }, 60000), "desktop 2 (archive) back-filled the original");
  check(await b.until(`syncLocalOnly().total === 0`, 60000), "browser B: nothing only on this device any more", await b.js(`syncLocalOnly()`));
  await noProblems(b, "browser B");
  await E.quit();
  await D.quit();
} catch (e) {
  console.log("  FAIL exception: " + (e.stack || e));
  fails++;
} finally {
  for (const d of desktops) if (!d.exited) killTree(d.p.pid);
  for (const b of browsers) await b.close();
  srv.close();
  img.close();
  await relay.stop();
  await rmrf(tmp);
  if (work !== tmp) await rmrf(work);
}
console.log("timings (ms): " + JSON.stringify(T));
console.log(fails ? `${fails} FAILED` : "all checks passed");
process.exit(fails ? 1 : 0);
