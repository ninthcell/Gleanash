# Real OS input for the checks that need it (for example
# the Microsoft Korean IME through TSF; drags from Explorer, the tray, the caption
# buttons). Synthesized with SendInput (keys by scan code, VK_HANGUL / VK_HANJA by
# virtual key, the mouse in absolute coordinates) into ONE window of ONE process:
# before every burst the foreground window must belong to -TargetPid (it is
# brought forward once; if another window keeps the focus the script stops with
# exit code 3 and sends nothing). Steps come as a JSON array (file -Steps):
#
#   {"keys": "gksrmf", "delay": 40}   letters/digits/space/punctuation as scan codes (US positions;
#                                      in Hangul mode the IME makes them jamo: 2-beolsik)
#   {"vk": "ENTER"|"BACK"|"HANGUL"|"HANJA"|"ESCAPE"|"TAB"|"LEFT"|"RIGHT"|"DOWN"|"SPACE"|"HOME"|"END"}
#   {"ctrl": "v"}                     Ctrl + a key (also "a", "c", "b", "i"); {"alt": "LEFT"}
#   {"mode": "hangul"|"english"}      read the IME's conversion mode, press VK_HANGUL if it differs
#   {"click": [x, y], "button": "left"|"right", "double": false}   client coordinates (physical px) of the target window
#   {"move": [x, y]}, {"down": [x, y]}, {"up": [x, y]}   (screen coordinates with "screen": true)
#   {"wait": 300}                     milliseconds
#   {"shot": "name", "region": [x, y, w, h]}   PNG of the target window (or that screen region) into -ShotDir
#   {"state": "label"}                prints {"state": label, "mode": …, "open": …, "fg": pid} (JSON line)
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File osinput.ps1 -TargetPid 1234 -Steps steps.json [-ShotDir dir] [-Restore]
#
# -Restore: at the end the window that had the focus before gets it back, and
# its IME conversion mode is set to what it was (no key goes to it).
param(
  [Parameter(Mandatory = $true)][int]$TargetPid,
  [Parameter(Mandatory = $true)][string]$Steps,
  [string]$ShotDir = "",
  [switch]$Restore,
  [int]$Hwnd = 0
)
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Drawing
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class OsIn {
  [StructLayout(LayoutKind.Sequential)] public struct MOUSEINPUT { public int dx, dy; public uint mouseData, dwFlags, time; public IntPtr extra; }
  [StructLayout(LayoutKind.Sequential)] public struct KEYBDINPUT { public ushort wVk, wScan; public uint dwFlags, time; public IntPtr extra; }
  [StructLayout(LayoutKind.Explicit)] public struct UNION { [FieldOffset(0)] public MOUSEINPUT mi; [FieldOffset(0)] public KEYBDINPUT ki; }
  [StructLayout(LayoutKind.Sequential)] public struct INPUT { public uint type; public UNION u; }
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
  [DllImport("user32.dll", SetLastError = true)] public static extern uint SendInput(uint n, INPUT[] inputs, int size);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool BringWindowToTop(IntPtr h);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
  [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref POINT p);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern int GetWindowTextLength(IntPtr h);
  [DllImport("user32.dll")] public static extern IntPtr GetWindow(IntPtr h, uint cmd);
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr v);
  [DllImport("user32.dll")] public static extern uint MapVirtualKey(uint code, uint type);
  [DllImport("user32.dll")] public static extern short VkKeyScan(char c);
  [DllImport("user32.dll")] public static extern int GetSystemMetrics(int i);
  [DllImport("imm32.dll")] public static extern IntPtr ImmGetDefaultIMEWnd(IntPtr h);
  [DllImport("user32.dll")] public static extern IntPtr SendMessage(IntPtr h, uint msg, IntPtr w, IntPtr l);
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc f, IntPtr l);
  public static IntPtr MainWindowOf(uint pid) {
    IntPtr best = IntPtr.Zero; long area = 0;
    EnumWindows((h, l) => {
      uint p; GetWindowThreadProcessId(h, out p);
      if (p == pid && IsWindowVisible(h) && GetWindow(h, 4) == IntPtr.Zero) {
        RECT r; GetWindowRect(h, out r); long a = (long)(r.R - r.L) * (r.B - r.T);
        if (a > area) { area = a; best = h; }
      }
      return true;
    }, IntPtr.Zero);
    return best;
  }
  public static uint PidOf(IntPtr h) { uint p; GetWindowThreadProcessId(h, out p); return p; }
  static INPUT Key(ushort vk, ushort scan, uint flags) { var i = new INPUT(); i.type = 1; i.u.ki.wVk = vk; i.u.ki.wScan = scan; i.u.ki.dwFlags = flags; return i; }
  public static void Send(INPUT[] a) { if (SendInput((uint)a.Length, a, Marshal.SizeOf(typeof(INPUT))) != a.Length) throw new Exception("SendInput refused (" + Marshal.GetLastWin32Error() + ")"); }
  // A key by scan code (the layout decides the virtual key, as a real keyboard).
  public static void Scan(ushort scan, bool ext) { uint e = ext ? 1u : 0u; Send(new[] { Key(0, scan, 8u | e), Key(0, scan, 8u | 2u | e) }); }
  // A key by virtual key (VK_HANGUL, VK_HANJA: what the Korean keyboard's keys send).
  public static void Vk(ushort vk, bool ext) { ushort sc = (ushort)MapVirtualKey(vk, 0); uint e = ext ? 1u : 0u; Send(new[] { Key(vk, sc, e), Key(vk, sc, 2u | e) }); }
  public static void Down(ushort vk) { Send(new[] { Key(vk, (ushort)MapVirtualKey(vk, 0), 0) }); }
  public static void Up(ushort vk) { Send(new[] { Key(vk, (ushort)MapVirtualKey(vk, 0), 2) }); }
  public static void Mouse(int x, int y, uint flags) {
    // Absolute over the virtual screen.
    int vx = GetSystemMetrics(76), vy = GetSystemMetrics(77), vw = GetSystemMetrics(78), vh = GetSystemMetrics(79);
    var i = new INPUT(); i.type = 0;
    i.u.mi.dx = (int)Math.Round((x - vx) * 65535.0 / (vw - 1)); i.u.mi.dy = (int)Math.Round((y - vy) * 65535.0 / (vh - 1));
    i.u.mi.dwFlags = flags | 0x8000u | 0x4000u | 1u; // ABSOLUTE | VIRTUALDESK | MOVE
    Send(new[] { i });
  }
  [StructLayout(LayoutKind.Sequential)] public struct GUITHREADINFO { public int cbSize, flags; public IntPtr active, focus, capture, menuOwner, moveSize, caret; public RECT rcCaret; }
  [DllImport("user32.dll")] public static extern bool GetGUIThreadInfo(uint tid, ref GUITHREADINFO g);
  // The window with the keyboard focus inside top-level h (WebView2: the browser process's child).
  public static IntPtr FocusOf(IntPtr h) {
    uint p; uint tid = GetWindowThreadProcessId(h, out p);
    var g = new GUITHREADINFO(); g.cbSize = Marshal.SizeOf(typeof(GUITHREADINFO));
    if (GetGUIThreadInfo(0, ref g) && g.focus != IntPtr.Zero) return g.focus;
    if (GetGUIThreadInfo(tid, ref g) && g.focus != IntPtr.Zero) return g.focus;
    return h;
  }
  public static int ImeConv(IntPtr h) { var ime = ImmGetDefaultIMEWnd(FocusOf(h)); if (ime == IntPtr.Zero) return -1; return (int)SendMessage(ime, 0x283, (IntPtr)1, IntPtr.Zero); }
  public static int ImeOpen(IntPtr h) { var ime = ImmGetDefaultIMEWnd(FocusOf(h)); if (ime == IntPtr.Zero) return -1; return (int)SendMessage(ime, 0x283, (IntPtr)5, IntPtr.Zero); }
  public static void ImeSetConv(IntPtr h, int mode) { var ime = ImmGetDefaultIMEWnd(FocusOf(h)); if (ime != IntPtr.Zero) SendMessage(ime, 0x283, (IntPtr)2, (IntPtr)mode); }
}
"@
# Physical pixels everywhere (screenshots, clicks).
[void][OsIn]::SetProcessDpiAwarenessContext([IntPtr](-4))

$VK = @{ ENTER = 0x0D; BACK = 0x08; HANGUL = 0x15; HANJA = 0x19; ESCAPE = 0x1B; TAB = 0x09; LEFT = 0x25; UP = 0x26; RIGHT = 0x27; DOWN = 0x28; SPACE = 0x20; HOME = 0x24; END = 0x23; DELETE = 0x2E; CONTROL = 0x11; MENU = 0x12; SHIFT = 0x10 }
$EXT = @{ LEFT = 1; UP = 1; RIGHT = 1; DOWN = 1; HOME = 1; END = 1; DELETE = 1 }
# US scan codes (set 1) of the characters the steps use; shifted ones press Shift.
$SC = @{}
$rows = [ordered]@{ "1234567890-=" = 0x02; "qwertyuiop[]" = 0x10; "asdfghjkl;'" = 0x1E; "zxcvbnm,./" = 0x2C }
foreach ($s in $rows.Keys) { for ($i = 0; $i -lt $s.Length; $i++) { $SC[[string]$s[$i]] = @(([int]$rows[$s] + $i), $false) } }
$shifted = @{ "!" = "1"; "@" = "2"; "#" = "3"; "?" = "/"; ":" = ";"; '"' = "'"; "_" = "-"; "+" = "=" }
$SC[" "] = @(0x39, $false)

function Out-Json($o) { [Console]::Out.WriteLine(($o | ConvertTo-Json -Compress -Depth 5)) }
$target = if ($Hwnd -ne 0) { [IntPtr]$Hwnd } else { [OsIn]::MainWindowOf([uint32]$TargetPid) }
if ($target -eq [IntPtr]::Zero) { Out-Json @{ error = "no window of process $TargetPid" }; exit 2 }
$before = [OsIn]::GetForegroundWindow()
$beforeConv = [OsIn]::ImeConv($before)

function Test-Ours { [OsIn]::PidOf([OsIn]::GetForegroundWindow()) -eq [uint32]$TargetPid }
function Ensure-Focus {
  if (Test-Ours) { return }
  if ([OsIn]::IsIconic($target)) { [void][OsIn]::ShowWindow($target, 9) }
  # A key event of our own first lets SetForegroundWindow through the foreground lock.
  [OsIn]::Down(0x12); [OsIn]::Up(0x12)
  [void][OsIn]::BringWindowToTop($target); [void][OsIn]::SetForegroundWindow($target)
  Start-Sleep -Milliseconds 250
  if (-not (Test-Ours)) {
    $fg = [OsIn]::GetForegroundWindow()
    Out-Json @{ error = "focus is elsewhere"; fg_pid = [OsIn]::PidOf($fg); target = $TargetPid }
    exit 3
  }
}
function Shot($name, $region) {
  if (-not $ShotDir) { return }
  New-Item -ItemType Directory -Force $ShotDir | Out-Null
  $r = New-Object OsIn+RECT; [void][OsIn]::GetWindowRect($target, [ref]$r)
  if ($region) { $r.L = [int]$region[0]; $r.T = [int]$region[1]; $r.R = $r.L + [int]$region[2]; $r.B = $r.T + [int]$region[3] }
  $w = $r.R - $r.L; $h = $r.B - $r.T
  $bmp = New-Object System.Drawing.Bitmap $w, $h
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $g.CopyFromScreen($r.L, $r.T, 0, 0, (New-Object System.Drawing.Size $w, $h))
  $p = Join-Path $ShotDir "$name.png"
  $bmp.Save($p, [System.Drawing.Imaging.ImageFormat]::Png); $g.Dispose(); $bmp.Dispose()
  Out-Json @{ shot = $p }
}
function Client-Point($x, $y) { $p = New-Object OsIn+POINT; $p.X = $x; $p.Y = $y; [void][OsIn]::ClientToScreen($target, [ref]$p); return $p }

$list = Get-Content -Raw -Encoding UTF8 $Steps | ConvertFrom-Json
foreach ($s in $list) {
  if ($s.PSObject.Properties.Name -contains "wait") { Start-Sleep -Milliseconds ([int]$s.wait); continue }
  if ($s.PSObject.Properties.Name -contains "shot") { Shot $s.shot $(if ($s.PSObject.Properties.Name -contains "region") { $s.region } else { $null }); continue }
  Ensure-Focus
  $delay = if ($s.PSObject.Properties.Name -contains "delay") { [int]$s.delay } else { 30 }
  if ($s.PSObject.Properties.Name -contains "keys") {
    foreach ($ch in ([string]$s.keys).ToCharArray()) {
      if (-not (Test-Ours)) { Ensure-Focus }
      $c = [string]$ch; $shift = $false
      if ($shifted.ContainsKey($c)) { $c = $shifted[$c]; $shift = $true }
      elseif ($c -cmatch "[A-Z]") { $c = $c.ToLower(); $shift = $true }
      if (-not $SC.ContainsKey($c)) { throw "no scan code for '$ch'" }
      if ($shift) { [OsIn]::Down(0x10) }
      [OsIn]::Scan([uint16]$SC[$c][0], $false)
      if ($shift) { [OsIn]::Up(0x10) }
      if ($delay) { Start-Sleep -Milliseconds $delay }
    }
  } elseif ($s.PSObject.Properties.Name -contains "vk") {
    $n = [string]$s.vk; $count = if ($s.PSObject.Properties.Name -contains "n") { [int]$s.n } else { 1 }
    for ($i = 0; $i -lt $count; $i++) { [OsIn]::Vk([uint16]$VK[$n], [bool]$EXT[$n]); if ($delay) { Start-Sleep -Milliseconds $delay } }
  } elseif ($s.PSObject.Properties.Name -contains "ctrl") {
    $c = [string]$s.ctrl
    [OsIn]::Down(0x11)
    if ($VK.ContainsKey($c)) { [OsIn]::Vk([uint16]$VK[$c], [bool]$EXT[$c]) } else { [OsIn]::Scan([uint16]$SC[$c][0], $false) }
    [OsIn]::Up(0x11)
    if ($delay) { Start-Sleep -Milliseconds $delay }
  } elseif ($s.PSObject.Properties.Name -contains "alt") {
    [OsIn]::Down(0x12); [OsIn]::Vk([uint16]$VK[[string]$s.alt], [bool]$EXT[[string]$s.alt]); [OsIn]::Up(0x12)
    if ($delay) { Start-Sleep -Milliseconds $delay }
  } elseif ($s.PSObject.Properties.Name -contains "mode") {
    $want = if ($s.mode -eq "hangul") { 1 } else { 0 }
    $fg = [OsIn]::GetForegroundWindow()
    for ($k = 0; $k -lt 2 -and ((([OsIn]::ImeConv($fg)) -band 1) -ne $want); $k++) { [OsIn]::Vk(0x15, $false); Start-Sleep -Milliseconds 120 }
    $now = ([OsIn]::ImeConv($fg)) -band 1
    if ($now -ne $want) { Out-Json @{ error = "IME mode not reached"; want = $want; conv = [OsIn]::ImeConv($fg) }; exit 4 }
  } elseif ($s.PSObject.Properties.Name -contains "state") {
    $fg = [OsIn]::GetForegroundWindow()
    Out-Json @{ state = $s.state; conv = [OsIn]::ImeConv($fg); open = [OsIn]::ImeOpen($fg); fg = [OsIn]::PidOf($fg) }
  } else {
    $btn = if ($s.PSObject.Properties.Name -contains "button") { [string]$s.button } else { "left" }
    $dn = if ($btn -eq "right") { 0x0008 } else { 0x0002 }; $upf = if ($btn -eq "right") { 0x0010 } else { 0x0004 }
    $scr = ($s.PSObject.Properties.Name -contains "screen") -and $s.screen
    foreach ($kind in @("click", "move", "down", "up")) {
      if (-not ($s.PSObject.Properties.Name -contains $kind)) { continue }
      $xy = $s.$kind
      $p = if ($scr) { $q = New-Object OsIn+POINT; $q.X = [int]$xy[0]; $q.Y = [int]$xy[1]; $q } else { Client-Point ([int]$xy[0]) ([int]$xy[1]) }
      [OsIn]::Mouse($p.X, $p.Y, 0)
      Start-Sleep -Milliseconds 40
      if ($kind -eq "click") {
        $times = if (($s.PSObject.Properties.Name -contains "double") -and $s.double) { 2 } else { 1 }
        for ($i = 0; $i -lt $times; $i++) { [OsIn]::Mouse($p.X, $p.Y, $dn); Start-Sleep -Milliseconds 30; [OsIn]::Mouse($p.X, $p.Y, $upf); Start-Sleep -Milliseconds 60 }
      } elseif ($kind -eq "down") { [OsIn]::Mouse($p.X, $p.Y, $dn) }
      elseif ($kind -eq "up") { [OsIn]::Mouse($p.X, $p.Y, $upf) }
      if ($delay) { Start-Sleep -Milliseconds $delay }
    }
  }
}
if ($Restore) {
  if ($before -ne [IntPtr]::Zero -and [OsIn]::PidOf($before) -ne [uint32]$TargetPid) {
    [OsIn]::Down(0x12); [OsIn]::Up(0x12)
    [void][OsIn]::SetForegroundWindow($before)
    if ($beforeConv -ge 0) { [OsIn]::ImeSetConv($before, $beforeConv) }
  }
}
Out-Json @{ done = $true; fg = [OsIn]::PidOf([OsIn]::GetForegroundWindow()) }
