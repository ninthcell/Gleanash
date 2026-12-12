# Window facts for tools/mouse-check.mjs (reads only; no input). One JSON line.
#   -ProcId N                    the process's main window: {hwnd, rect, client, iconic, zoomed, topmost, fg}
#   -Explorer "C:\dir"          an Explorer window showing that folder: {hwnd, pid, rect}; with -Item name also the item's rect (UI Automation)
#   -TrayPid N                  the rectangle of that process's notification-area icon (Shell_NotifyIconGetRect)
#   -Title "text"               the first visible top-level window whose title contains text: {hwnd, pid, title, rect}
#   -Close HWND                 ask a window to close (WM_CLOSE)
#   -Place HWND -To x,y,w,h     move a window this script's caller opened (Explorer, Paint)
param([int]$ProcId = 0, [string]$Explorer = "", [string]$Item = "", [int]$TrayPid = 0, [string]$Title = "", [long]$Close = 0, [long]$Place = 0, [string]$To = "")
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class WI {
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
  [StructLayout(LayoutKind.Sequential)] public struct NII { public int cbSize; public IntPtr hWnd; public uint uID; public Guid guid; }
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc f, IntPtr l);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
  [DllImport("user32.dll")] public static extern bool IsZoomed(IntPtr h);
  [DllImport("user32.dll")] public static extern IntPtr GetWindow(IntPtr h, uint c);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref POINT p);
  [DllImport("user32.dll")] public static extern int GetWindowLong(IntPtr h, int i);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr v);
  [DllImport("shell32.dll")] public static extern int Shell_NotifyIconGetRect(ref NII id, out RECT r);
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int w, int hh, uint f);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int c);
  public static string Text(IntPtr h) { var s = new StringBuilder(512); GetWindowText(h, s, 512); return s.ToString(); }
  public static string Cls(IntPtr h) { var s = new StringBuilder(256); GetClassName(h, s, 256); return s.ToString(); }
  public static System.Collections.Generic.List<IntPtr> All() { var l = new System.Collections.Generic.List<IntPtr>(); EnumWindows((h, x) => { l.Add(h); return true; }, IntPtr.Zero); return l; }
  public static uint PidOf(IntPtr h) { uint p; GetWindowThreadProcessId(h, out p); return p; }
}
"@
[void][WI]::SetProcessDpiAwarenessContext([IntPtr](-4))
function Get-WRect($h) { $r = New-Object WI+RECT; [void][WI]::GetWindowRect($h, [ref]$r); @{ x = $r.L; y = $r.T; w = $r.R - $r.L; h = $r.B - $r.T } }
function Get-CRect($h) { $r = New-Object WI+RECT; [void][WI]::GetClientRect($h, [ref]$r); $p = New-Object WI+POINT; [void][WI]::ClientToScreen($h, [ref]$p); @{ x = $p.X; y = $p.Y; w = $r.R; h = $r.B } }
function Out($o) { [Console]::Out.WriteLine(($o | ConvertTo-Json -Compress -Depth 5)) }

if ($Place) { $v = $To.Split(",") | ForEach-Object { [int]$_ }; [void][WI]::ShowWindow([IntPtr]$Place, 9); [void][WI]::SetWindowPos([IntPtr]$Place, [IntPtr]::Zero, $v[0], $v[1], $v[2], $v[3], 0x0014); Out @{ placed = $Place; rect = (Get-WRect ([IntPtr]$Place)) }; exit 0 }
if ($Close) { [void][WI]::PostMessage([IntPtr]$Close, 0x10, [IntPtr]::Zero, [IntPtr]::Zero); Out @{ closed = $Close }; exit 0 }
if ($ProcId) {
  $best = [IntPtr]::Zero; $area = 0
  foreach ($h in [WI]::All()) {
    if ([WI]::PidOf($h) -ne $ProcId -or -not [WI]::IsWindowVisible($h) -or [WI]::GetWindow($h, 4) -ne [IntPtr]::Zero) { continue }
    # Helper windows (the tray icon's, 16×16 at 0,0) are not the window.
    $rr = Get-WRect $h; if ($rr.w -lt 200 -or $rr.h -lt 150) { if (-not [WI]::IsIconic($h)) { continue } }
    $r = Get-WRect $h; $a = [long]$r.w * $r.h
    if ($a -gt $area -or [WI]::IsIconic($h)) { $area = $a; $best = $h }
  }
  if ($best -eq [IntPtr]::Zero) { Out @{ none = $true }; exit 0 }
  if ($Item) {
    # Elements of the window by name (UI Automation). "a|b": the first that exists.
    $root = [System.Windows.Automation.AutomationElement]::FromHandle($best)
    $found = @{}
    foreach ($n in $Item.Split("|")) {
      $cond = New-Object System.Windows.Automation.PropertyCondition ([System.Windows.Automation.AutomationElement]::NameProperty), $n
      $el = $root.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $cond)
      if ($el) { $b = $el.Current.BoundingRectangle; $found[$n] = @{ x = [int]$b.X; y = [int]$b.Y; w = [int]$b.Width; h = [int]$b.Height; type = $el.Current.ControlType.ProgrammaticName } }
    }
    Out @{ hwnd = [long]$best; items = $found }; exit 0
  }
  Out @{ hwnd = [long]$best; rect = (Get-WRect $best); client = (Get-CRect $best); iconic = [WI]::IsIconic($best); zoomed = [WI]::IsZoomed($best); topmost = (([WI]::GetWindowLong($best, -20) -band 8) -ne 0); fg = ([WI]::GetForegroundWindow() -eq $best); title = [WI]::Text($best) }
  exit 0
}
if ($Title) {
  foreach ($h in [WI]::All()) { if ([WI]::IsWindowVisible($h) -and ([WI]::Text($h)).Contains($Title)) { Out @{ hwnd = [long]$h; pid = [WI]::PidOf($h); title = [WI]::Text($h); rect = (Get-WRect $h); cls = [WI]::Cls($h) }; exit 0 } }
  Out @{ none = $true }; exit 0
}
if ($Explorer) {
  $leaf = Split-Path -Leaf $Explorer
  foreach ($h in [WI]::All()) {
    if ([WI]::Cls($h) -ne "CabinetWClass" -or -not [WI]::IsWindowVisible($h)) { continue }
    if (-not ([WI]::Text($h)).Contains($leaf)) { continue }
    $o = @{ hwnd = [long]$h; pid = [WI]::PidOf($h); rect = (Get-WRect $h); title = [WI]::Text($h) }
    if ($Item) {
      $root = [System.Windows.Automation.AutomationElement]::FromHandle($h)
      $cond = New-Object System.Windows.Automation.PropertyCondition ([System.Windows.Automation.AutomationElement]::NameProperty), $Item
      $el = $root.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $cond)
      if ($el) { $b = $el.Current.BoundingRectangle; $o.item = @{ x = [int]$b.X; y = [int]$b.Y; w = [int]$b.Width; h = [int]$b.Height } }
      # The empty part of the file list (to drop on).
      $lc = New-Object System.Windows.Automation.PropertyCondition ([System.Windows.Automation.AutomationElement]::ControlTypeProperty), ([System.Windows.Automation.ControlType]::List)
      $list = $root.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $lc)
      if ($list) { $b = $list.Current.BoundingRectangle; $o.list = @{ x = [int]$b.X; y = [int]$b.Y; w = [int]$b.Width; h = [int]$b.Height } }
    }
    Out $o; exit 0
  }
  Out @{ none = $true }; exit 0
}
if ($TrayPid) {
  foreach ($h in [WI]::All()) {
    if ([WI]::PidOf($h) -ne $TrayPid -or [WI]::Cls($h) -notlike "tray_icon_app*") { continue }
    for ($id = 1; $id -le 16; $id++) {
      $n = New-Object WI+NII; $n.cbSize = [System.Runtime.InteropServices.Marshal]::SizeOf([type][WI+NII]); $n.hWnd = $h; $n.uID = $id
      $r = New-Object WI+RECT
      if ([WI]::Shell_NotifyIconGetRect([ref]$n, [ref]$r) -eq 0) { Out @{ hwnd = [long]$h; uid = $id; rect = @{ x = $r.L; y = $r.T; w = $r.R - $r.L; h = $r.B - $r.T } }; exit 0 }
    }
  }
  Out @{ none = $true }; exit 0
}
