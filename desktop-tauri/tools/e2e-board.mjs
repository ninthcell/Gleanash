// End-to-end run of the mood board's window features in the real Tauri shell, driven
// only through WebView2 remote debugging (CDP) and the program's own ways in (command line, the shell's test ops). No
// keyboard or mouse input goes to the desktop: keys are CDP key events into the page. The window opens unfocused in the
// bottom-right corner. What the window really is comes from outside, through Win32 reads: its extended styles, which window
// a hit test at its middle finds, whether it still draws (a screen capture of its own rectangle while it is topmost), and
// where the keyboard focus is after the window is activated (SetForegroundWindow; Windows may refuse, then "skip").
//
//   node desktop-tauri/tools/e2e-board.mjs      (GL_EXE: another gleanash-desktop.exe)
//
// library "always on top" on → the board opens with its own (off) → Ctrl+Shift+A, remembered apart → Ctrl+T: click-through
// (styles, hit test passes through, still drawn, the tray item enabled, keyboard focus) → off by Ctrl+T, by the tray item,
// by closing the board, by closing the window to the tray, by a restart. The opacity slider: the window's layered
// alpha, kept through tao's style changes (always on top, click-through on and off), opaque again at 100 % and when the
// board closes, the remembered value at the next opening. F5 / Ctrl+R do not reload on a board.
// Results: desktop-tauri/results/e2e-board-<time>.json.
import { spawn, execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import zlib from "node:zlib";
import { fileURLToPath } from "node:url";
import { connect } from "./cdp.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const CRATE = path.dirname(HERE), ROOT = path.dirname(CRATE);
const EXE = process.env.GL_EXE || path.join(ROOT, "target", "release", "gleanash-desktop.exe");
const TMP = path.join(os.tmpdir(), `gl-board-e2e-${process.pid}`);
const PROFILE = path.join(TMP, "app"), LIB = path.join(TMP, "lib"), IN = path.join(TMP, "in");
const PW = "board-e2e-password";
const PORT = 9660 + (process.pid % 100);
const R = { exe: EXE, checks: [], skipped: [], page_errors: [] };
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const J = JSON.stringify;
function check(name, ok, detail) { R.checks.push({ name, ok: !!ok, detail }); console.log(`${ok ? "ok  " : "FAIL"} ${name}${!ok && detail !== undefined ? "  " + J(detail).slice(0, 2500) : ""}`); }
function skip(name, why) { R.skipped.push({ name, why }); console.log(`skip ${name}  (${why})`); }

/** Win32 reads of one window (written to the temp folder and run there by Windows PowerShell). */
const PROBE = String.raw`
param([long]$Hwnd, [string]$Op = "state")
Add-Type -AssemblyName System.Drawing
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class W {
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
  [StructLayout(LayoutKind.Sequential)] public struct GUI { public int cbSize, flags; public IntPtr active, focus, capture, menuOwner, moveSize, caret; public RECT rc; }
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll", EntryPoint="GetWindowLongPtrW")] public static extern IntPtr GetWindowLongPtr(IntPtr h, int i);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(POINT p);
  [DllImport("user32.dll")] public static extern IntPtr GetAncestor(IntPtr h, uint f);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool GetGUIThreadInfo(uint t, ref GUI g);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern bool AttachThreadInput(uint a, uint b, bool on);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
  [DllImport("kernel32.dll")] public static extern uint GetCurrentThreadId();
  [StructLayout(LayoutKind.Sequential)] public struct LASTINPUT { public uint cbSize, dwTime; }
  [DllImport("user32.dll")] public static extern bool GetLastInputInfo(ref LASTINPUT l);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool GetLayeredWindowAttributes(IntPtr h, out uint key, out byte alpha, out uint flags);
}
"@
[void][W]::SetProcessDPIAware()
$h = [IntPtr]$Hwnd
# Bring the window to the front as Alt+Tab or the taskbar would, without any input: with the foreground thread's input
# state borrowed Windows lets a background process do it; if not, minimize and restore (a restore activates).
# Never while somebody is using the machine (input in the last minute): their typing would land in the test window.
$last = New-Object W+LASTINPUT
$last.cbSize = 8
[void][W]::GetLastInputInfo([ref]$last)
$idle = [int](([uint32][Environment]::TickCount - $last.dwTime) / 1000)
if ($Op -eq "focus" -and $idle -ge 60) {
  $other = 0
  $fg = [W]::GetWindowThreadProcessId([W]::GetForegroundWindow(), [ref]$other)
  $me = [W]::GetCurrentThreadId()
  [void][W]::AttachThreadInput($me, $fg, $true)
  [void][W]::SetForegroundWindow($h)
  [void][W]::AttachThreadInput($me, $fg, $false)
  Start-Sleep -Milliseconds 700
  if ([W]::GetForegroundWindow() -ne $h) { [void][W]::ShowWindow($h, 6); Start-Sleep -Milliseconds 500; [void][W]::ShowWindow($h, 9); Start-Sleep -Milliseconds 900 }
}
$r = New-Object W+RECT
[void][W]::GetWindowRect($h, [ref]$r)
$p = New-Object W+POINT
$p.X = [int](($r.L + $r.R) / 2); $p.Y = [int](($r.T + $r.B) / 2)
$ex = [W]::GetWindowLongPtr($h, -20).ToInt64()
$hit = [W]::GetAncestor([W]::WindowFromPoint($p), 2)
$lk = [uint32]0; $la = [byte]255; $lf = [uint32]0
$alpha = 255
if (($ex -band 0x80000) -and [W]::GetLayeredWindowAttributes($h, [ref]$lk, [ref]$la, [ref]$lf) -and ($lf -band 2)) { $alpha = [int]$la }
$g = New-Object W+GUI
$g.cbSize = [Runtime.InteropServices.Marshal]::SizeOf([type][W+GUI])
[void][W]::GetGUIThreadInfo(0, [ref]$g)
$out = @{
  topmost = [bool]($ex -band 0x8); transparent = [bool]($ex -band 0x20); layered = [bool]($ex -band 0x80000)
  hit = ($hit -eq $h)
  alpha = $alpha
  idle = $idle
  # on the taskbar and in Alt+Tab, and activatable: visible, WS_EX_APPWINDOW, neither WS_EX_TOOLWINDOW nor WS_EX_NOACTIVATE
  switchable = ([W]::IsWindowVisible($h) -and [bool]($ex -band 0x40000) -and -not ($ex -band 0x80) -and -not ($ex -band 0x8000000))
  foreground = ([W]::GetForegroundWindow() -eq $h)
  focusInside = ($g.focus -ne [IntPtr]::Zero -and [W]::GetAncestor($g.focus, 2) -eq $h)
}
if ($Op -eq "pixel") {
  $bmp = New-Object Drawing.Bitmap 1, 1
  $gr = [Drawing.Graphics]::FromImage($bmp)
  $gr.CopyFromScreen($p.X, $p.Y, 0, 0, $bmp.Size)
  $c = $bmp.GetPixel(0, 0)
  $out.pixel = @($c.R, $c.G, $c.B)
}
$out | ConvertTo-Json -Compress
`;
const probeFile = path.join(TMP, "probe.ps1");
const probe = (hwnd, op = "state") => JSON.parse(execFileSync("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", probeFile, "-Hwnd", String(hwnd), "-Op", op], { encoding: "utf8" }).trim());

function corner() {
  try {
    const o = execFileSync("powershell", ["-NoProfile", "-Command", "Add-Type -AssemblyName System.Windows.Forms; $a=[System.Windows.Forms.Screen]::PrimaryScreen.WorkingArea; \"$($a.Right),$($a.Bottom)\""], { encoding: "utf8" }).trim().split(",").map(Number);
    return `${o[0] - 1000},${o[1] - 660},980,640`;
  } catch { return "40,40,980,640"; }
}
function start(args) {
  const p = spawn(EXE, args, { env: { ...process.env, GLEANASH_APPDATA: PROFILE, GLEANASH_TEST_CONTROL: "1" }, stdio: ["ignore", "pipe", "pipe"] });
  const run = { p, exited: null, err: "" };
  p.stdout.on("data", () => {});
  p.stderr.on("data", (d) => { run.err += d; });
  p.on("exit", (code) => { run.exited = { code }; });
  run.exit = async (ms = 30000) => { const t0 = Date.now(); while (!run.exited && Date.now() - t0 < ms) await sleep(50); return run.exited; };
  return run;
}
const until = async (c, expr, ms = 20000) => c.evaluate(`(async () => { const t = performance.now(); for (;;) { let v; try { v = await (${expr}); } catch (e) { v = false; } if (v) return v; if (performance.now() - t > ${ms}) return false; await new Promise(r => setTimeout(r, 50)); } })()`);
/** The page of the (new) window with the library on screen. */
async function page() {
  const t0 = Date.now();
  for (;;) {
    if (Date.now() - t0 > 180000) throw new Error("the shell did not show the library");
    let c;
    try {
      c = await connect(PORT, { timeout: 30000 });
      if (await until(c, `typeof DS !== "undefined" && !!document.querySelector("#d-side") && !!document.querySelector("#d-caption")`, 20000)) {
        await c.send("Runtime.enable").catch(() => {});
        c.on((m) => { if (m.method === "Runtime.exceptionThrown") R.page_errors.push(String(m.params.exceptionDetails.exception ? m.params.exceptionDetails.exception.description : m.params.exceptionDetails.text).slice(0, 400)); });
        return c;
      }
    } catch (_) { /* the window is still coming */ }
    if (c) c.close();
    await sleep(300);
  }
}
const state = (c) => c.evaluate(`DS.shell("window")`);
const tray = (c, id = "") => c.evaluate(`DS.shell("test_tray_menu", { id: ${J(id)} })`);
const hwndOf = (c) => c.evaluate(`DS.shell("test_hwnd")`);
const openIt = async (c, id) => { await c.evaluate(`openBoard(${J(id)}); true`); return until(c, `!!BOARD && BOARD.root.dataset.state === "ready" && DS.shell("window").then((w) => w.board)`, 15000); };
const closeIt = async (c) => { await c.evaluate(`closeLayer(BOARD.root); true`); return until(c, `!BOARD && DS.shell("window").then((w) => !w.board)`, 10000); };
/** A CDP key event into the page (not input to the desktop). Modifiers: 2 Ctrl, 8 Shift. */
async function key(c, k, code, vk, modifiers = 0) {
  await c.send("Input.dispatchKeyEvent", { type: "rawKeyDown", key: k, code, windowsVirtualKeyCode: vk, modifiers });
  await c.send("Input.dispatchKeyEvent", { type: "keyUp", key: k, code, windowsVirtualKeyCode: vk, modifiers });
}
const ctrlT = (c) => key(c, "t", "KeyT", 84, 2);
const through = (c, on) => until(c, `DS.shell("window").then((w) => w.click_through === ${on} && document.documentElement.classList.contains("click-through") === ${on})`, 8000);
const prefs = () => JSON.parse(fs.readFileSync(path.join(PROFILE, "desktop-beta.json"), "utf8"));

/** A PNG of one colour (the zlib and the CRC by hand; no tool needed). */
function png(w, h, [r, g, b]) {
  const crcT = new Int32Array(256).map((_, n) => { let c = n; for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1; return c; });
  const crc = (x) => { let c = -1; for (const v of x) c = crcT[(c ^ v) & 255] ^ (c >>> 8); return (c ^ -1) >>> 0; };
  const chunk = (t, d) => { const o = Buffer.alloc(12 + d.length); o.writeUInt32BE(d.length, 0); o.write(t, 4); d.copy(o, 8); o.writeUInt32BE(crc(o.subarray(4, 8 + d.length)), 8 + d.length); return o; };
  const ihdr = Buffer.alloc(13); ihdr.writeUInt32BE(w, 0); ihdr.writeUInt32BE(h, 4); ihdr[8] = 8; ihdr[9] = 2;
  const raw = Buffer.alloc((w * 3 + 1) * h);
  for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) { const o = y * (w * 3 + 1) + 1 + x * 3; raw[o] = r; raw[o + 1] = g; raw[o + 2] = b; }
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk("IHDR", ihdr), chunk("IDAT", zlib.deflateSync(raw)), chunk("IEND", Buffer.alloc(0))]);
}
const isPink = (p) => !!p && p[0] > 200 && p[1] < 80 && p[2] > 200;
function killOrphans() {
  try { execFileSync("powershell", ["-NoProfile", "-Command", `Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" | Where-Object { $_.CommandLine -like '*${PROFILE.replace(/'/g, "''")}*' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }`]); } catch {}
}

let A = null;
async function main() {
  if (!fs.existsSync(EXE)) throw new Error("build the shell first: node web/build.mjs && cargo build --release -p gleanash-desktop");
  fs.rmSync(TMP, { recursive: true, force: true });
  for (const d of [PROFILE, IN]) fs.mkdirSync(d, { recursive: true });
  fs.writeFileSync(probeFile, PROBE);
  fs.writeFileSync(path.join(IN, "pink.png"), png(800, 600, [255, 0, 255]));
  fs.writeFileSync(path.join(PROFILE, "config.json"), J({ lang: "ko", keep_running: true }));
  const args = ["--library", LIB, "--password", PW, "--cdp", String(PORT), "--pos", corner(), "--no-sync"];

  // ---------------------------------------------------------------- a library, a picture, a board
  A = start([...args, "--create", "보드 창 시험"]);
  let a = await page();
  await a.evaluate(`DS.shell("test_drop", { paths: ${J([path.join(IN, "pink.png")])} })`);
  check("a picture dropped in", await until(a, `HMUI.S.list.length === 1`, 60000));
  const id = await a.evaluate(`DS.boardNew("창 시험 보드", "", [HMUI.S.list[0].id])`);
  check("a board of it", await until(a, `HMUI.S.list.length === 2`, 20000));
  let hwnd = await hwndOf(a);

  // ---------------------------------------------------------------- always on top: two settings
  await a.evaluate(`setOnTop(true)`);
  check("library: always on top on", probe(hwnd).topmost);
  check("the board opens in board mode", await openIt(a, id), await state(a));
  check("…with its own 'always on top' (off)", !probe(hwnd).topmost && (await state(a)).on_top === false);
  await key(a, "A", "KeyA", 65, 2 + 8);
  check("Ctrl+Shift+A: on top", await until(a, `DS.shell("window").then((w) => w.on_top)`, 8000) && probe(hwnd).topmost);
  check("closing the board: the library's setting again", (await closeIt(a)) && probe(hwnd).topmost);
  await a.evaluate(`setOnTop(false)`);
  check("library: off", !probe(hwnd).topmost && prefs().on_top === false && prefs().board_on_top === true, prefs());
  await openIt(a, id);
  check("the board's setting is remembered", probe(hwnd).topmost);
  check("the picture is drawn", await until(a, `!!document.querySelector(".mboard .bd-pic img[src]")`, 10000));

  // ---------------------------------------------------------------- click-through
  await sleep(600);
  let p = probe(hwnd, "pixel");
  check("before: the window takes the pointer, and draws the picture", !p.transparent && p.hit && isPink(p.pixel), p);
  check("…the tray item is off", (await tray(a)).click_off_enabled === false);
  await ctrlT(a);
  check("Ctrl+T: click-through on", await through(a, true), await state(a));
  await sleep(600);
  p = probe(hwnd, "pixel");
  check("…the window is transparent to the pointer (WS_EX_TRANSPARENT | WS_EX_LAYERED)", p.transparent && p.layered && p.topmost, p);
  check("…a hit test at its middle finds what is under it", p.hit === false, p);
  check("…and it still draws", isPink(p.pixel), p);
  check("…the tray item can be chosen", (await tray(a)).click_off_enabled === true);
  check("…still on the taskbar and in Alt+Tab, and it can be activated (so it can get the keyboard again)", p.switchable, p);

  // The keyboard while clicks pass through: is the focus in the page once the window is activated (as Alt+Tab or the taskbar do)?
  p = probe(hwnd, "focus");
  R.focus = { ...p, document: await a.evaluate(`document.hasFocus()`) };
  console.log("     focus: " + J(R.focus));
  if (p.foreground) {
    check("activated while click-through: the keyboard focus is inside the window", p.focusInside && R.focus.document, R.focus);
    check("…and clicks still pass through", p.transparent && !p.hit, p);
  } else skip("keyboard focus while click-through", p.idle < 60 ? "somebody is using this machine: the window is not brought to the front" : "Windows did not let this process bring the window to the front");

  await ctrlT(a);
  check("Ctrl+T again: off", await through(a, false), await state(a));
  await sleep(600);
  p = probe(hwnd, "pixel");
  check("…the window takes the pointer again and draws", !p.transparent && p.hit && isPink(p.pixel), p);
  check("…the tray item is off", (await tray(a)).click_off_enabled === false);

  await ctrlT(a);
  await through(a, true);
  await tray(a, "click_off");
  check("the tray item turns it off", await through(a, false), await state(a));
  p = probe(hwnd);
  check("…the window takes the pointer", !p.transparent && p.hit, p);

  // ---------------------------------------------------------------- the window's opacity
  const slider = (v) => a.evaluate(`(() => { const i = document.querySelector("#bd-opacity"); i.value = "${v}"; i.dispatchEvent(new Event("input")); return true; })()`);
  const opacity = (v) => until(a, `DS.shell("window").then((w) => w.opacity === ${v})`, 8000);
  await slider(40);
  check("the slider: the window at 40 %", await opacity(0.4), await state(a));
  await sleep(600);
  p = probe(hwnd, "pixel");
  check("…layered with alpha 102, and it still takes the pointer", p.layered && p.alpha === 102 && !p.transparent && p.hit, p);
  check("…drawn see-through: the picture's pink mixed with what is under it", !!p.pixel && J(p.pixel) !== J([255, 0, 255]) && p.pixel[0] >= 95 && p.pixel[2] >= 95, p);
  await key(a, "A", "KeyA", 65, 2 + 8);
  await until(a, `DS.shell("window").then((w) => !w.on_top)`, 8000);
  await sleep(400);
  p = probe(hwnd);
  check("…kept when 'always on top' changes (tao writes the styles again)", p.layered && p.alpha === 102 && !p.topmost, p);
  await key(a, "A", "KeyA", 65, 2 + 8);
  await until(a, `DS.shell("window").then((w) => w.on_top)`, 8000);
  await ctrlT(a);
  await through(a, true);
  await sleep(400);
  p = probe(hwnd);
  check("…with click-through on: passes the pointer, alpha kept", p.transparent && !p.hit && p.alpha === 102, p);
  await ctrlT(a);
  await through(a, false);
  await sleep(400);
  p = probe(hwnd);
  check("…click-through off again: takes the pointer, alpha kept", !p.transparent && p.hit && p.layered && p.alpha === 102, p);
  await slider(100);
  await opacity(1);
  await sleep(400);
  p = probe(hwnd, "pixel");
  check("100 %: opaque, no longer layered, the picture drawn as it is", !p.layered && p.hit && isPink(p.pixel), p);
  await slider(40);
  await opacity(0.4);

  await ctrlT(a);
  await through(a, true);
  check("closing the board turns it off", (await closeIt(a)) && (await state(a)).click_through === false);
  check("…and the window is opaque", (await state(a)).opacity === 1 && probe(hwnd).alpha === 255, probe(hwnd));
  p = probe(hwnd);
  check("…the window takes the pointer, the library's 'on top' (off)", !p.transparent && !p.layered && !p.topmost, p);

  // ---------------------------------------------------------------- the window closed to the tray with click-through on
  await openIt(a, id);
  await ctrlT(a);
  await through(a, true);
  await a.evaluate(`DS.shell("close").catch(() => {}); true`);
  a.close();
  await sleep(3000);
  const second = start(["--cdp", String(PORT)]);
  await second.exit(20000);
  a = await page();
  hwnd = await hwndOf(a);
  let w = await state(a);
  p = probe(hwnd);
  // (no hit test here: the window is not topmost now, another window may cover it)
  check("closed to the tray and opened again: no click-through, no board", !w.click_through && !w.board && !p.transparent && !p.layered && !p.topmost, { w, p });
  check("…the tray item is off", (await tray(a)).click_off_enabled === false);

  // ---------------------------------------------------------------- quit with click-through on, started again
  await openIt(a, id);
  await ctrlT(a);
  await through(a, true);
  await a.evaluate(`DS.shell("quit").catch(() => {}); true`);
  a.close();
  check("quit", !!(await A.exit()), A.err);
  A = start(args);
  a = await page();
  hwnd = await hwndOf(a);
  w = await state(a);
  p = probe(hwnd);
  check("after a restart: no click-through", !w.click_through && !w.board && !p.transparent && !p.layered, { w, p });
  await openIt(a, id);
  w = await state(a);
  p = probe(hwnd);
  check("…nor when the board opens; its 'on top' is still remembered", !w.click_through && w.on_top && p.topmost && !p.transparent && p.hit, { w, p });
  check("…and its remembered opacity (40 %)", await until(a, `DS.shell("window").then((w) => w.opacity === 0.4)`, 8000) && probe(hwnd).alpha === 102, probe(hwnd));

  // ---------------------------------------------------------------- the WebView's keys
  await a.evaluate(`window.__marker = 1; true`);
  await key(a, "F5", "F5", 116);
  await key(a, "r", "KeyR", 82, 2);
  await sleep(2000);
  check("on a board F5 and Ctrl+R do not reload", await a.evaluate(`window.__marker === 1 && !!BOARD`));
  await a.evaluate(`DS.shell("quit").catch(() => {}); true`);
  a.close();
  check("quit", !!(await A.exit()), A.err);
}

try {
  await main();
} catch (e) {
  check("the run", false, String(e && e.stack || e));
} finally {
  if (A && !A.exited) A.p.kill();
  killOrphans();
  check("no page errors", R.page_errors.length === 0, R.page_errors);
  const out = path.join(CRATE, "results");
  fs.mkdirSync(out, { recursive: true });
  const f = path.join(out, `e2e-board-${new Date().toISOString().replace(/[:.]/g, "-").slice(0, 19)}.json`);
  fs.writeFileSync(f, JSON.stringify(R, null, 1));
  for (let i = 0; i < 20; i++) { try { fs.rmSync(TMP, { recursive: true, force: true }); break; } catch { await sleep(500); } }
  const bad = R.checks.filter((c) => !c.ok).length;
  console.log(`${R.checks.length - bad}/${R.checks.length} ok, ${R.skipped.length} skipped -> ${path.relative(ROOT, f)}`);
  process.exit(bad ? 1 : 0);
}
