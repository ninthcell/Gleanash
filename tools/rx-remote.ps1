# The renderpc side of tools/rx (see tools/rx.sh). Not run by hand: the caller
# sends a tiny bootstrap (over ssh from another machine, or straight to pwsh on
# renderpc itself) that loads this file from the pushed snapshot
# (`git show <sha>:tools/rx-remote.ps1`), so the runner always matches the
# snapshot it runs. Arguments arrive in $env:RX_ARGS as `key=base64;...`.
#
# Layout under $Root (the root the caller names: tools/rx-root.txt, or RX_ROOT):
#   repo.git            bare repository; snapshots arrive as refs/rx/<name>
#   wt\<name>           one persistent worktree per name (target/, node_modules/,
#                       verify/.lake survive between runs: only `git clean -fd`;
#                       a new name gets relay/node_modules copied from another wt)
#   wt\<name>\.rx-copy.json
#                       when rx last used the copy and its size (with tmp\<name>),
#                       for the quota (see Free-Room); kept out of git
#   tmp\<name>          TEMP/TMP of that name's runs (emptied before each run)
#   locks\              wt-<name>.lock (one run per name), heavy-<i>.lock (the
#                       heavy seats), quick-<i>.lock (the quick lane), queue.lock
#                       (a mutex held for a moment while a line is read or
#                       changed), ports.lock, history.lock, load.lock, quota.lock
#                       (held while old copies are dropped)
#   queue\, quickq\     one ticket file per run that waits or is about to, heavy
#                       and quick (<utc ticks>-<pid>.t, held open by its runner: a
#                       ticket nobody holds is a dead runner's and is deleted)
#   history.jsonl       one line per finished run: how long it waited and ran (the
#                       expected times and `rx stats` come from it)
#   load.txt            the last 90 s of the machine's CPU times, for the average
#   runs\<name>.json    what is running now (for `rx status` / `rx kill`)
#   ports.json          name -> port slot
#   sccache\            the shared compiler cache (one server for all names)
#   rx.json             machine settings: heavyMin (2), heavyMax (3), admitCpu
#                       (65), admitFreeGB (6), admitGapSec (60), cpuWindowSec
#                       (30), quickSlots (2), quickMaxSec (120), agingPerSec (1),
#                       unknownEstSec (600), jobs, wtQuotaGB (300), minFreeGB (40);
#                       heavySlots is only read by runners from before ticket version 2
#   bin\rx-runner2.ps1  last runner seen, used by `status` / `kill` / `drop` /
#                       `stats` (rx-runner.ps1: one from before ticket version 2)
#
# A heavy run also hangs a note on Paseo's shared board while it runs
# (~\.paseo\plugin-data\vikunja-bridge\board.d\rx-<name>.json, see Set-BoardNote).
#
# Every run puts itself in a Windows job object (kill on close); when the
# command ends, times out, is killed or the ssh connection drops, everything it
# started (browsers, wrangler/workerd, WebView2, test binaries) goes with it,
# and nothing of another run is touched.
$ErrorActionPreference = 'Stop'
# The bootstrap sets RX_ROOT (an older tools/rx only has its own $r).
$Root = if ($env:RX_ROOT) { $env:RX_ROOT } else { $r }
if (-not $Root) { [Console]::Error.WriteLine('rx: no root (RX_ROOT is empty)'); exit 64 }
$Root = [IO.Path]::GetFullPath($Root).TrimEnd('\')
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$null = & chcp.com 65001

function Say($t) { [Console]::Error.WriteLine("rx: $t") }

$A = @{}
foreach ($kv in ($env:RX_ARGS -split ';')) {
  if (-not $kv) { continue }
  $k, $v = $kv -split '=', 2
  $A[$k] = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($v))
}
$op = $A.op
# Test hooks (not for normal use): RX_QUEUE_NS keeps the seats, the lines and the
# history in a namespace of their own, so a test of the queue does not stand in
# the way of real runs. RX_HEAVY_SLOTS sets a fixed number of heavy seats, and
# with a namespace RX_CONFIG names another rx.json.
$ns = if ($env:RX_QUEUE_NS -match '^[A-Za-z0-9_-]+$') { "-$($env:RX_QUEUE_NS)" } else { '' }
$queueDir = Join-Path $Root "queue$ns"
$quickDir = Join-Path $Root "quickq$ns"
foreach ($d in 'wt', 'tmp', 'locks', 'runs', 'bin', 'sccache', "queue$ns", "quickq$ns") { New-Item -ItemType Directory -Force (Join-Path $Root $d) | Out-Null }
$cfgPath = if ($ns -and $env:RX_CONFIG) { $env:RX_CONFIG } else { Join-Path $Root 'rx.json' }
$cfg = if (Test-Path $cfgPath) { Get-Content -Raw $cfgPath | ConvertFrom-Json } else { [pscustomobject]@{ jobs = 8 } }
# The settings of the seats (rx.json; see the header).
function Get-Sched {
  $min = [int]($cfg.heavyMin ?? 2)
  $max = [int]($cfg.heavyMax ?? [math]::Max($min, 3))
  $oldSlots = [int]($cfg.heavySlots ?? 2)   # what a runner from before ticket version 2 takes
  if ($env:RX_HEAVY_SLOTS -match '^\d+$') { $min = $max = $oldSlots = [int]$env:RX_HEAVY_SLOTS }
  [pscustomobject]@{
    min = [math]::Min($min, $max); max = $max; oldSlots = $oldSlots
    cpu = [double]($cfg.admitCpu ?? 65); freeGB = [double]($cfg.admitFreeGB ?? 6)
    gap = [double]($cfg.admitGapSec ?? 60); window = [double]($cfg.cpuWindowSec ?? 30)
    quick = [int]($cfg.quickSlots ?? 2); quickMax = [double]($cfg.quickMaxSec ?? 120)
    aging = [double]($cfg.agingPerSec ?? 1); unknown = [double]($cfg.unknownEstSec ?? 600)
  }
}
function Heavy-LockPath($i) { Join-Path $Root "locks\heavy$ns-$i.lock" }
function Quick-LockPath($i) { Join-Path $Root "locks\quick$ns-$i.lock" }

# ---- the job object (compiled once, cached as a DLL under bin\)
# The command is created suspended, put in a new job (kill on close), then
# resumed, so everything it starts is in that job from the first instruction.
# (Putting the runner itself in the job does not work: the ssh session's job
# allows breakaway, and PowerShell's launches leave.) A process that still
# breaks away (PowerShell's Start-Process does) is not chased (see Clear-Job).
$jobSrc = @'
using System; using System.Runtime.InteropServices;
public static class RxJob {
  [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)] static extern IntPtr CreateJobObject(IntPtr a, string name);
  [DllImport("kernel32.dll", SetLastError = true)] static extern bool SetInformationJobObject(IntPtr job, int cls, ref EXT info, int len);
  [DllImport("kernel32.dll", SetLastError = true)] static extern bool AssignProcessToJobObject(IntPtr job, IntPtr proc);
  [DllImport("kernel32.dll", SetLastError = true)] static extern bool QueryInformationJobObject(IntPtr job, int cls, IntPtr info, int len, IntPtr ret);
  [DllImport("kernel32.dll", SetLastError = true)] static extern uint ResumeThread(IntPtr t);
  [DllImport("kernel32.dll", SetLastError = true)] static extern IntPtr GetStdHandle(int n);
  [DllImport("kernel32.dll", SetLastError = true)] static extern uint WaitForSingleObject(IntPtr h, uint ms);
  [DllImport("kernel32.dll", SetLastError = true)] static extern bool GetExitCodeProcess(IntPtr h, out uint code);
  [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)] static extern bool CreateProcess(string app, System.Text.StringBuilder cmd, IntPtr pa, IntPtr ta, bool inherit, uint flags, IntPtr env, string dir, ref SI si, out PI pi);
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] struct SI { public int cb; public string r; public string d; public string t; public int x, y, xs, ys, xc, yc, fill, flags; public short show, r2; public IntPtr r3, hin, hout, herr; }
  [StructLayout(LayoutKind.Sequential)] struct PI { public IntPtr hProcess, hThread; public int pid, tid; }
  [StructLayout(LayoutKind.Sequential)] struct BASIC { public long a; public long b; public uint LimitFlags; public UIntPtr c; public UIntPtr d; public uint e; public UIntPtr f; public uint g; public uint h; }
  [StructLayout(LayoutKind.Sequential)] struct IOC { public ulong a, b, c, d, e, f; }
  [StructLayout(LayoutKind.Sequential)] struct EXT { public BASIC Basic; public IOC Io; public UIntPtr a; public UIntPtr b; public UIntPtr c; public UIntPtr d; }
  [DllImport("kernel32.dll", SetLastError = true)] static extern bool GetSystemTimes(out long idle, out long kernel, out long user);
  [StructLayout(LayoutKind.Sequential)] struct MEM { public uint len, load; public ulong totalPhys, availPhys, totalPage, availPage, totalVirt, availVirt, availExt; }
  [DllImport("kernel32.dll", SetLastError = true)] static extern bool GlobalMemoryStatusEx(ref MEM m);
  // The machine's CPU times since boot: idle, and all of it (kernel time holds the idle time).
  public static long[] CpuTimes() { long i, k, u; GetSystemTimes(out i, out k, out u); return new long[] { i, k + u }; }
  // Physical memory in GB: available, total.
  public static double[] Memory() { var m = new MEM(); m.len = (uint)Marshal.SizeOf(typeof(MEM)); GlobalMemoryStatusEx(ref m); return new double[] { m.availPhys / 1073741824.0, m.totalPhys / 1073741824.0 }; }
  public static IntPtr Job, Proc;
  public static int Pid;
  // BELOW_NORMAL_PRIORITY_CLASS: a person may be using this PC; children inherit it.
  public static void Start(string cmdline, string dir) {
    Job = CreateJobObject(IntPtr.Zero, null);
    if (Job == IntPtr.Zero) throw new Exception("CreateJobObject " + Marshal.GetLastWin32Error());
    var info = new EXT(); info.Basic.LimitFlags = 0x2000; // JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
    if (!SetInformationJobObject(Job, 9, ref info, Marshal.SizeOf(typeof(EXT)))) throw new Exception("SetInformationJobObject " + Marshal.GetLastWin32Error());
    var si = new SI(); si.cb = Marshal.SizeOf(typeof(SI)); si.flags = 0x100; // STARTF_USESTDHANDLES
    si.hin = GetStdHandle(-10); si.hout = GetStdHandle(-11); si.herr = GetStdHandle(-12);
    PI pi;
    // CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT | BELOW_NORMAL_PRIORITY_CLASS
    if (!CreateProcess(null, new System.Text.StringBuilder(cmdline), IntPtr.Zero, IntPtr.Zero, true, 0x4 | 0x400 | 0x4000, IntPtr.Zero, dir, ref si, out pi)) throw new Exception("CreateProcess " + Marshal.GetLastWin32Error());
    if (!AssignProcessToJobObject(Job, pi.hProcess)) throw new Exception("AssignProcessToJobObject " + Marshal.GetLastWin32Error());
    ResumeThread(pi.hThread);
    Proc = pi.hProcess; Pid = pi.pid;
  }
  // Exit code, or -1 if still running after ms.
  public static long Wait(uint ms) {
    if (WaitForSingleObject(Proc, ms) != 0) return -1;
    uint c; GetExitCodeProcess(Proc, out c); return (long)(int)c;
  }
  public static int[] Pids() {
    int n = 8192, size = 8 + n * IntPtr.Size; IntPtr buf = Marshal.AllocHGlobal(size);
    try {
      if (!QueryInformationJobObject(Job, 3, buf, size, IntPtr.Zero)) return new int[0];
      int count = Marshal.ReadInt32(buf, 4); var r = new int[count];
      for (int i = 0; i < count; i++) r[i] = (int)Marshal.ReadIntPtr(buf, 8 + i * IntPtr.Size).ToInt64();
      return r;
    } finally { Marshal.FreeHGlobal(buf); }
  }
}
'@
function Load-Job {
  if ('RxJob' -as [type]) { return }
  $h = [BitConverter]::ToString([Security.Cryptography.SHA256]::HashData([Text.Encoding]::UTF8.GetBytes($jobSrc))).Replace('-', '').Substring(0, 12)
  $dll = Join-Path $Root "bin\rxjob-$h.dll"
  if (-not (Test-Path $dll)) {
    $tmpDll = "$dll.$PID.tmp"
    Add-Type -TypeDefinition $jobSrc -OutputAssembly $tmpDll -OutputType Library
    Move-Item -Force $tmpDll $dll -ErrorAction SilentlyContinue
  }
  Add-Type -Path $dll
}

# Kill what is left of this run: the processes of its job, and nothing else.
# (No guessing by parent pid: pids are reused, and a guess once took other
# sessions' sshd/pwsh/tmux with it.) A process that broke away from the job
# (PowerShell's Start-Process does) is not killed; the run's log names the
# job's members only.
function Clear-Job {
  $killed = @()
  for ($round = 0; $round -lt 20; $round++) {
    $targets = @([RxJob]::Pids() | Where-Object { $_ -ne $PID })
    if (-not $targets) { break }
    foreach ($p in $targets) {
      $proc = Get-Process -Id $p -ErrorAction SilentlyContinue
      if ($proc) { if ($round -eq 0) { $killed += $proc.ProcessName }; try { $proc.Kill() } catch {} }
    }
    Start-Sleep -Milliseconds 300
  }
  return $killed
}

# ---- exclusive lock files (released by the system if the holder dies)
function Try-Lock($path) {
  try { return [IO.File]::Open($path, 'OpenOrCreate', 'ReadWrite', 'None') } catch [IO.IOException] { return $null }
}
function Wait-Lock($path, $what, $maxSec) {
  $t0 = Get-Date; $said = $false
  while ($true) {
    $h = Try-Lock $path
    if ($h) { return $h }
    if (-not $said) { Say "waiting for $what"; $said = $true }
    if (((Get-Date) - $t0).TotalSeconds -gt $maxSec) { Say "gave up waiting for $what after $maxSec s"; exit 75 }
    Start-Sleep -Milliseconds 500
  }
}

function Alive($pidN) { $null -ne (Get-Process -Id $pidN -ErrorAction SilentlyContinue) }

# Runner processes of a name, found by their bootstrap's arguments (the only
# base64 on a pwsh command line): `$b='...'` holds RX_ARGS with op and name.
function Find-Runners($n) {
  foreach ($p in Get-CimInstance Win32_Process -Filter "Name='pwsh.exe'") {
    if ($p.ProcessId -eq $PID -or $p.CommandLine -notmatch "\`$b='([A-Za-z0-9+/=]+)'") { continue }
    try { $boot = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($Matches[1])) } catch { continue }
    if ($boot -notmatch "RX_ARGS='([^']*)'") { continue }
    $kv = @{}
    foreach ($x in ($Matches[1] -split ';')) { if ($x) { $k, $v = $x -split '=', 2; try { $kv[$k] = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($v)) } catch {} } }
    if ($kv.op -eq 'run' -and $kv.name -eq $n) { [int]$p.ProcessId }
  }
}

# ---- the sccache server, started outside every run's job (WMI creates it
# with no parent in this session), so one run's cleanup never kills the cache
# server another run is using.
function Ensure-Sccache {
  $sc = Join-Path $HOME '.cargo\bin\sccache.exe'
  if (-not (Test-Path $sc)) { return $null }
  # Listening already? (Do not ask with `sccache --show-stats`: a client starts
  # a server of its own when none answers, and that one would be this run's.)
  $listening = { $null -ne (Get-NetTCPConnection -LocalPort 4226 -State Listen -ErrorAction SilentlyContinue) }
  if (& $listening) { return $sc }
  $cmd = "cmd.exe /c set SCCACHE_DIR=$Root\sccache&& set SCCACHE_CACHE_SIZE=60G&& set SCCACHE_IDLE_TIMEOUT=0&& set SCCACHE_START_SERVER=1&& set SCCACHE_NO_DAEMON=1&& `"$sc`""
  $null = Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{ CommandLine = $cmd; CurrentDirectory = $Root }
  for ($i = 0; $i -lt 50 -and -not (& $listening); $i++) { Start-Sleep -Milliseconds 200 }
  return $sc
}

# ---- port slots: name -> slot, base = 20000 + 2000 * slot. Ports base..base+999
# are the run's; base+1000.. are left free for `wrangler dev --inspector-port`
# (relay/test/dev.mjs uses port + 1000).
function Get-PortSlot($name) {
  $h = Wait-Lock (Join-Path $Root 'locks\ports.lock') 'the port table' 60
  try {
    $f = Join-Path $Root 'ports.json'
    $tab = @{}
    if (Test-Path $f) { (Get-Content -Raw $f | ConvertFrom-Json).PSObject.Properties | ForEach-Object { $tab[$_.Name] = $_.Value } }
    if ($tab.ContainsKey($name)) { $slot = $tab[$name].slot }
    else {
      $used = @($tab.Values | ForEach-Object { $_.slot })
      $slot = (0..13 | Where-Object { $used -notcontains $_ } | Select-Object -First 1)
      if ($null -eq $slot) {
        # Full: take the least recently used slot whose name is not running now.
        $victim = $tab.GetEnumerator() | Where-Object { -not (Test-Path (Join-Path $Root "runs\$($_.Key).json")) } | Sort-Object { $_.Value.used } | Select-Object -First 1
        if (-not $victim) { Say 'all 14 port slots are in use'; exit 75 }
        $slot = $victim.Value.slot; $tab.Remove($victim.Key)
      }
    }
    $tab[$name] = [pscustomobject]@{ slot = $slot; used = (Get-Date).ToString('s') }
    $tab | ConvertTo-Json | Set-Content -Encoding utf8 $f
    return [int]$slot
  } finally { $h.Dispose() }
}

# ---- the two lines: the heavy seats and the quick lane
# A run takes a ticket when it starts, <utc ticks>-<pid>.t in queue\ (heavy) or
# quickq\ (quick), and keeps it open (share mode Read) while it waits. A ticket
# nobody holds open belongs to a dead runner: whoever looks next deletes it, so a
# killed or crashed runner leaves the line by itself, as its seat locks are
# released by the system. Reading a line and changing it (new ticket, taking a
# seat) happen under queue.lock, held for a moment, so two runs never decide at
# the same time.
#
# The quick lane goes in order of arrival. The heavy line goes shortest expected
# run first, and waiting counts against the expected time (agingPerSec), so a long
# run is not passed for ever. heavyMin heavy runs go whatever the load; up to
# heavyMax only while the machine has room (Get-HoldBack). A running one is never
# stopped.
#
# Runners from before ticket version 2 (of a branch that does not have it) share the heavy
# line: their ticket has no `v`, they take a free seat below heavySlots only when
# their ticket is the oldest, and they look at no load. They are counted like any
# other run, and passed over while they cannot move.
function Lock-Queue {
  $p = Join-Path $Root "locks\queue$ns.lock"
  for ($i = 0; $i -lt 3000; $i++) { $h = Try-Lock $p; if ($h) { return $h }; Start-Sleep -Milliseconds 20 }
  Say 'the queue lock stays busy'; exit 75
}
function Short($t, $n) { $t = ("$t" -replace '\s+', ' ').Trim(); if ($t.Length -gt $n) { $t.Substring(0, $n - 3) + '...' } else { $t } }
# Live tickets of a line, oldest first (dead ones are deleted on the way).
function Get-Tickets($dir) {
  foreach ($f in Get-ChildItem $dir -Filter '*.t' -ErrorAction SilentlyContinue | Sort-Object Name) {
    try { $h = [IO.File]::Open($f.FullName, 'Open', 'ReadWrite', 'None'); $h.Dispose(); Remove-Item -Force $f.FullName -ErrorAction SilentlyContinue; continue }
    catch [IO.FileNotFoundException] { continue }
    catch { }   # held by its runner (or just being deleted)
    $info = $null
    try {
      $fs = [IO.File]::Open($f.FullName, 'Open', 'Read', 'ReadWrite')
      try { $info = (New-Object IO.StreamReader($fs)).ReadToEnd() | ConvertFrom-Json } finally { $fs.Dispose() }
    } catch { }
    $tpid = [int]($f.BaseName -split '-')[-1]
    [pscustomobject]@{ file = $f.Name; pid = $tpid; name = $info.name; cmd = $info.cmd; queued = $(if ($info.queued) { [datetime]$info.queued } else { $f.CreationTime }); v = [int]($info.v ?? 1); ready = [bool]$info.ready; est = $info.est }
  }
}
function Write-Ticket($t) {
  $bytes = [Text.Encoding]::UTF8.GetBytes(($t.info | ConvertTo-Json -Compress))
  $t.fs.SetLength(0); $t.fs.Write($bytes, 0, $bytes.Length); $t.fs.Flush()
}
# $est: the expected seconds of the run, or $null when its shape has no record.
function New-Ticket($dir, $est) {
  $m = Lock-Queue
  try {
    $ticks = [DateTime]::UtcNow.Ticks
    $last = Get-ChildItem $dir -Filter '*.t' -ErrorAction SilentlyContinue | Sort-Object Name | Select-Object -Last 1
    if ($last) { $lt = [long]($last.BaseName -split '-')[0]; if ($lt -ge $ticks) { $ticks = $lt + 1 } }
    $path = Join-Path $dir ('{0:D19}-{1}.t' -f $ticks, $PID)
    $t = [pscustomobject]@{ fs = [IO.File]::Open($path, 'CreateNew', 'ReadWrite', 'Read'); path = $path; file = Split-Path -Leaf $path
      info = [pscustomobject]@{ name = $name; pid = $PID; cmd = $A.cmd; queued = (Get-Date).ToString('o'); v = 2; ready = $false; est = $est } }
    Write-Ticket $t
    return $t
  } finally { $m.Dispose() }
}
# The runner is set up and polls: from now on its ticket may be first in line.
function Set-TicketReady($t) { $m = Lock-Queue; try { $t.info.ready = $true; Write-Ticket $t } finally { $m.Dispose() } }
function Remove-Ticket($t) { if ($t) { $t.fs.Dispose(); Remove-Item -Force $t.path -ErrorAction SilentlyContinue } }
# The held seats of a kind ('heavy' or 'quick'), whichever runner holds them.
function Get-HeldSeats($kind) {
  foreach ($f in Get-ChildItem (Join-Path $Root 'locks') -Filter "$kind$ns-*.lock" -ErrorAction SilentlyContinue) {
    if ($f.Name -notmatch "^$kind$ns-(\d+)\.lock$") { continue }
    $i = [int]$Matches[1]
    $h = Try-Lock $f.FullName
    if ($h) { $h.Dispose() } else { $i }
  }
}
# The heavy runs that hold a seat now (from runs\), for messages, the gap and `status`.
function Get-Running {
  foreach ($r in Get-ChildItem (Join-Path $Root 'runs') -Filter *.json -ErrorAction SilentlyContinue) {
    try { $j = Get-Content -Raw $r.FullName | ConvertFrom-Json } catch { continue }
    if ($j.state -eq 'running' -and $j.heavy -ge 0 -and "$($j.ns)" -eq $ns -and (Alive $j.pid)) { $j }
  }
}

# ---- the load: CPU averaged over the last cpuWindowSec, and free memory
# Runners that wait or run note the machine's CPU times in load.txt every few
# seconds (`<unix ms> <idle> <total>`, the last 90 s), so a runner that has just
# arrived can average over a window it did not see.
function Get-Samples {
  try {
    foreach ($l in [IO.File]::ReadAllLines((Join-Path $Root 'load.txt'))) {
      $x = $l -split ' '
      if ($x.Count -eq 3) { [pscustomobject]@{ ms = [long]$x[0]; idle = [long]$x[1]; total = [long]$x[2] } }
    }
  } catch { }
}
function Add-Sample {
  Load-Job
  $h = Try-Lock (Join-Path $Root 'locks\load.lock'); if (-not $h) { return }
  try {
    $now = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
    $keep = @(Get-Samples | Where-Object { $now - $_.ms -lt 90000 -and $_.ms -le $now })
    if ($keep.Count -and $now - $keep[-1].ms -lt 2000) { return }
    $c = [RxJob]::CpuTimes()
    $lines = @($keep | ForEach-Object { "$($_.ms) $($_.idle) $($_.total)" }) + "$now $($c[0]) $($c[1])"
    [IO.File]::WriteAllLines((Join-Path $Root 'load.txt'), [string[]]$lines)
  } catch { } finally { $h.Dispose() }
}
function Get-CpuPercent($idle0, $total0) {
  $c = [RxJob]::CpuTimes()
  if ($c[1] -le $total0) { return $null }
  [math]::Round(100 * (1 - ($c[0] - $idle0) / ($c[1] - $total0)))
}
# The average over the window, or $null with how many seconds of samples there are.
function Get-CpuAverage([double]$window) {
  Load-Job
  $now = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
  $all = @(Get-Samples)
  $from = $all | Where-Object { $now - $_.ms -ge ($window - 1) * 1000 -and $now - $_.ms -le 2000 * $window } | Select-Object -Last 1
  $have = 0; if ($all.Count) { $have = [math]::Min([math]::Round(($now - $all[0].ms) / 1000), $window - 1) }
  [pscustomobject]@{ cpu = $(if ($from) { Get-CpuPercent $from.idle $from.total } else { $null }); have = $have }
}
# Why no further heavy run may start while $held seats are taken: nothing when one
# may. Below heavyMin one always may. $cpuNow stands in for a missing average.
function Get-HoldBack([int]$held, $s, $cpuNow) {
  if ($held -lt $s.min) { return }
  if ($held -ge $s.max) { return "all $($s.max) seats are used (heavyMax)" }
  $starts = @(Get-Running | ForEach-Object { [datetime]$_.start } | Sort-Object)
  if ($starts.Count) {
    $ago = [math]::Round(((Get-Date) - $starts[-1]).TotalSeconds)
    if ($ago -lt $s.gap) { "last start $ago s ago < $($s.gap) s" }
  }
  $a = Get-CpuAverage $s.window
  $cpu = $a.cpu ?? $cpuNow
  if ($null -eq $cpu) { "cpu: only $($a.have) of $($s.window) s measured" }
  elseif ($cpu -ge $s.cpu) { "cpu $cpu % >= $($s.cpu) %" }
  $free = [math]::Round([RxJob]::Memory()[0], 1)
  if ($free -lt $s.freeGB) { "memory $free GB free < $($s.freeGB) GB" }
}
# The heavy line in the order the seats are given: only those that can move now.
# $me: the file of the caller's ticket (it counts even before it says ready).
function Get-HeavyOrder($live, $s, $held, $me) {
  $now = Get-Date
  $oldCanMove = $false
  for ($k = 0; $k -lt $s.oldSlots; $k++) { if ($held -notcontains $k) { $oldCanMove = $true } }
  $i = 0
  $c = foreach ($t in $live) {
    $new = $t.v -ge 2
    if (($new -and ($t.ready -or $t.file -eq $me)) -or (-not $new -and $i -eq 0 -and $oldCanMove)) {
      $est = [double]($t.est ?? $s.unknown)
      [pscustomobject]@{ file = $t.file; ticket = $t; score = $est - $s.aging * ($now - $t.queued).TotalSeconds }
    }
    $i++
  }
  $c | Sort-Object score, file
}
# The whole heavy line as the seats will be given, one after another as they come
# free (for messages and `status`; Step-Queue decides with Get-HeavyOrder). Those
# still checking out come last.
function Get-HeavyLine($live, $s, $me) {
  $left = @($live)
  while ($left.Count) {
    $next = @(Get-HeavyOrder $left $s @() $me) | Select-Object -First 1
    if (-not $next) { break }
    $next.ticket
    $left = @($left | Where-Object { $_.file -ne $next.file })
  }
  $left
}
# One look at a line: the first one takes a free seat if it may. Returns the seat
# (lock, index) or where the ticket stands (pos = how many are ahead).
function Step-Queue($t, $lane) {
  $m = Lock-Queue
  try {
    $s = Get-Sched
    if ($lane -eq 'quick') {
      $live = @(Get-Tickets $quickDir)
      $order = @($live | Where-Object { $_.ready -or $_.file -eq $t.file })
    } else {
      $live = @(Get-Tickets $queueDir)
      $held = @(Get-HeldSeats 'heavy')
      $order = @(Get-HeavyOrder $live $s $held $t.file)
    }
    $pos = 0; foreach ($x in $order) { if ($x.file -eq $t.file) { break }; $pos++ }
    # (shown: the place in the whole line, also behind runs that cannot move yet)
    $place = $pos
    if ($lane -ne 'quick') { $place = 0; foreach ($x in @(Get-HeavyLine $live $s $t.file)) { if ($x.file -eq $t.file) { break }; $place++ } }
    $r = [pscustomobject]@{ lock = $null; idx = -1; pos = $place; total = $live.Count }
    if ($pos -eq 0) {
      $n = 0
      if ($lane -eq 'quick') { $n = [math]::Max($s.quick, 1) }
      elseif (@(Get-HoldBack $held.Count $s).Count -eq 0) { $n = $s.max }
      for ($i = 0; $i -lt $n; $i++) {
        $l = Try-Lock $(if ($lane -eq 'quick') { Quick-LockPath $i } else { Heavy-LockPath $i })
        if (-not $l) { continue }
        $r.lock = $l; $r.idx = $i
        Remove-Ticket $t
        # Said at once, under the queue lock: the next look counts the gap from it.
        if ($lane -ne 'quick') { $heavyIdx = $i }   # what Write-Run records
        Write-Run 'running'
        break
      }
    }
    return $r
  } finally { $m.Dispose() }
}

# ---- the history of finished runs, and the expected time of the next one
# The shape of a command is what its time is remembered under: a sweep is its tier
# and the flags that choose the work (--base only names what changed), any other
# command is itself with commit ids blanked.
function Get-Shape($cmd) {
  $s = ("$cmd" -replace '\s+', ' ' -replace '\\(?=[,:])', '' -replace ' ?2>&1', '').Trim()
  if ($s -match '^(?:(?:node|bash) )?(?:\.[/\\])?tools[/\\]sweep(?:\.mjs|\.ps1)? (fast|full|affected)\b([^&;]*)$') {
    $tier = $Matches[1]; $rest = $Matches[2]
    $out = "sweep $tier"
    foreach ($f in '--only', '--skip') { if ($rest -match "$f[ =]([^ |>]+)") { $out += " $f " + (($Matches[1].Trim('"', "'") -split ',' | Sort-Object) -join ',') } }
    foreach ($f in '--no-cache', '--no-build', '--list', '--check-map') { if ($rest -match "$f\b") { $out += " $f" } }
    return $out
  }
  $s = $s -replace '\b[0-9a-f]{7,40}\b', '<rev>'
  if ($s.Length -gt 200) { $s = $s.Substring(0, 180) + ' #' + [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData([Text.Encoding]::UTF8.GetBytes($s))).Substring(0, 12) }
  return $s
}
$historyPath = Join-Path $Root "history$ns.jsonl"
function Get-History {
  try {
    $lines = @([IO.File]::ReadAllLines($historyPath) | Where-Object { $_.StartsWith('{') -and $_.EndsWith('}') })
    if ($lines.Count) { "[$($lines -join ',')]" | ConvertFrom-Json }
  } catch { }
}
# The longest of the last five runs of the shape that tell its time: passed, or
# ran long anyway (a build error ends early), and not a sweep that took most of its
# suites from the result cache. $null: no record.
function Get-Estimate($shape, $history) {
  $quickMax = (Get-Sched).quickMax
  $last = @($history | Where-Object { $_.shape -ceq $shape -and ($_.exit -eq 0 -or $_.run -gt $quickMax) -and (-not $_.sweep -or ($null -ne $_.sweep.ran -and $_.sweep.ran -ge $_.sweep.cached)) } | Select-Object -Last 5)
  if ($last.Count) { [double]($last | Measure-Object run -Maximum).Maximum }
}
function Add-History($entry) {
  $h = $null
  for ($i = 0; $i -lt 100 -and -not $h; $i++) { $h = Try-Lock (Join-Path $Root "locks\history$ns.lock"); if (-not $h) { Start-Sleep -Milliseconds 100 } }
  if (-not $h) { return }
  try {
    [IO.File]::AppendAllText($historyPath, ($entry | ConvertTo-Json -Compress -Depth 4) + "`n")
    $all = [IO.File]::ReadAllLines($historyPath)
    if ($all.Count -gt 4000) { [IO.File]::WriteAllLines($historyPath, [string[]]($all[($all.Count - 3000)..($all.Count - 1)])) }
  } finally { $h.Dispose() }
}
# What a sweep that ran just now found (for `rx stats`).
function Get-SweepOutcome($since) {
  $f = Join-Path $wt 'target\sweep\sweep-result.json'
  try {
    if (-not (Test-Path $f) -or (Get-Item $f).LastWriteTime -lt $since) { return }
    $r = Get-Content -Raw $f | ConvertFrom-Json
    $bad = @($r.suites | Where-Object { 'pass', 'cached', 'skipped', 'flaky' -notcontains $_.status } | ForEach-Object { $_.suite })
    $wobbly = @($r.suites | Where-Object { $_.status -eq 'flaky' } | ForEach-Object { $_.suite })
    $tests = @($r.suites | Where-Object { $_.phase -ne 'build' })
    [pscustomobject]@{ tier = $r.tier; ran = @($tests | Where-Object { 'cached', 'skipped' -notcontains $_.status }).Count; cached = @($tests | Where-Object { $_.status -eq 'cached' }).Count; failed = [int]$r.failed; flaky = [int]$r.flaky; bad = @($bad | Select-Object -First 10); wobbly = @($wobbly | Select-Object -First 10) }
  } catch { }
}
function Format-Sec($sec) { if ($null -eq $sec) { '?' } elseif ($sec -lt 90) { '{0:0} s' -f $sec } else { '{0:0.#} min' -f ($sec / 60) } }

# ---- a note on Paseo's shared board while a heavy run goes (so an agent need
# not `board_post` for what it runs through rx). The bridge reads
# ~\.paseo\plugin-data\vikunja-bridge\board.d\<id>.json at every poll; the note
# ends when its file is gone, when expiresAt passes, or when its pid is no more
# (the runner died). Nothing happens when the bridge is not installed.
# Notes of runners that were killed (no cleanup ran): the bridge ignores a note
# whose pid is gone, the file is only litter. Whoever posts next sweeps it up.
function Clear-BoardNotes($dir) {
  foreach ($f in Get-ChildItem $dir -Filter 'rx-*.json' -ErrorAction SilentlyContinue) {
    try { $n = Get-Content -Raw $f.FullName | ConvertFrom-Json; if ($n.pid -and -not (Alive ([int]$n.pid))) { Remove-Item -Force $f.FullName -ErrorAction SilentlyContinue } } catch { }
  }
}
function Set-BoardNote($seat) {
  if ($ns) { return }   # a test of the queue
  try {
    $bridge = Join-Path $HOME '.paseo\plugin-data\vikunja-bridge'
    if (-not (Test-Path $bridge)) { return }
    $dir = Join-Path $bridge 'board.d'
    New-Item -ItemType Directory -Force $dir | Out-Null
    Clear-BoardNotes $dir
    $id = ('rx-' + ($name -replace '[^A-Za-z0-9_-]', '_')); if ($id.Length -gt 64) { $id = $id.Substring(0, 64) }
    $key = if ($name -match '^(?i)gl-(\d+)') { "GL-$($Matches[1])" } else { $null }
    $note = [ordered]@{
      body = "rx $($name): $(Short $A.cmd 80) (renderpc, $seat, $jobs jobs)"
      resources = @('cpu', 'memory', 'disk', 'ports')
      expiresAt = (Get-Date).ToUniversalTime().AddMinutes([math]::Min($timeoutMin + 5, 720)).ToString('o')
      issueKey = $key; authorName = "rx ($name)"; pid = $PID
    }
    $tmpF = Join-Path $dir "$id.tmp"
    [IO.File]::WriteAllText($tmpF, ($note | ConvertTo-Json), [Text.UTF8Encoding]::new($false))
    Move-Item -Force $tmpF (Join-Path $dir "$id.json")
    return (Join-Path $dir "$id.json")
  } catch { Say "board note skipped: $_" }
}

# ---- the copies (wt\<name>): size, last use, quota, drop
$Drive = [IO.Path]::GetPathRoot($Root).TrimEnd('\')
function Get-FreeGB { [IO.DriveInfo]::new("$Drive\").AvailableFreeSpace / 1GB }
function Get-QuotaGB { [double]($cfg.wtQuotaGB ?? 300) }
function Get-MinFreeGB { [double]($cfg.minFreeGB ?? 40) }
# Bytes of the files under a folder; links are not followed. (A hard link counts
# once per name, so cargo's target/ reads a little high.)
function Get-DirBytes($p) {
  $sum = [long]0
  if (-not (Test-Path -LiteralPath $p)) { return $sum }
  $o = [IO.EnumerationOptions]::new()
  $o.RecurseSubdirectories = $true; $o.IgnoreInaccessible = $true; $o.AttributesToSkip = [IO.FileAttributes]::ReparsePoint
  try { foreach ($f in [IO.DirectoryInfo]::new($p).EnumerateFiles('*', $o)) { $sum += $f.Length } } catch {}
  return $sum
}
function Get-CopyBytes($n) { (Get-DirBytes (Join-Path $Root "wt\$n")) + (Get-DirBytes (Join-Path $Root "tmp\$n")) }
# The record in the copy. `used` is written by every run; `stale` while a run goes.
function Read-CopyRecord($n) { try { Get-Content -Raw -LiteralPath (Join-Path $Root "wt\$n\.rx-copy.json") -ErrorAction Stop | ConvertFrom-Json } catch { $null } }
function Write-CopyRecord($n, $used, $bytes, [bool]$stale) {
  $d = Join-Path $Root "wt\$n"
  if (-not (Test-Path -LiteralPath $d)) { return }
  try { [pscustomobject]@{ used = $used; bytes = $bytes; measured = (Get-Date).ToString('o'); stale = $stale } | ConvertTo-Json -Compress | Set-Content -Encoding utf8 -LiteralPath (Join-Path $d '.rx-copy.json') } catch { Say "could not write the record of $($n): $_" }
}
# Keep the record out of every copy's `git status`, `git clean` and snapshots.
function Hide-CopyRecord {
  $f = Join-Path $Root 'repo.git\info\exclude'
  try {
    if ((Test-Path $f) -and ((Get-Content $f) -contains '/.rx-copy.json')) { return }
    New-Item -ItemType Directory -Force (Split-Path $f) | Out-Null
    Add-Content -Encoding ascii $f "`n/.rx-copy.json"
  } catch {}
}
# Every copy with its size, when it was last used and whether a run holds it
# (running or waiting). The size comes from the record, measured again when the
# record is out of date. ports.json also tells of runs by a tools/rx from before
# the record.
function Get-Copies {
  $ports = @{}
  $pf = Join-Path $Root 'ports.json'
  try { if (Test-Path $pf) { (Get-Content -Raw $pf | ConvertFrom-Json).PSObject.Properties | ForEach-Object { $ports[$_.Name] = [datetime]$_.Value.used } } } catch {}
  foreach ($d in Get-ChildItem (Join-Path $Root 'wt') -Directory -ErrorAction SilentlyContinue) {
    $n = $d.Name
    $l = Try-Lock (Join-Path $Root "locks\wt-$n.lock"); $busy = -not $l; if ($l) { $l.Dispose() }
    $rec = Read-CopyRecord $n
    $used = if ($rec.used) { [datetime]$rec.used } else { $null }
    if ($ports[$n] -and (-not $used -or $ports[$n] -gt $used)) { $used = $ports[$n] }
    if (-not $used) { $used = $d.CreationTime }
    $bytes = $rec.bytes
    # (ports.json has whole seconds, written during a run: later than the measurement = another run since.)
    $old = $rec.stale -or ($rec.measured -and $ports[$n] -and $ports[$n] -gt [datetime]$rec.measured)
    if ($null -eq $bytes -or ($old -and -not $busy)) {
      $bytes = Get-CopyBytes $n
      if (-not $busy) { Write-CopyRecord $n $used.ToString('o') $bytes $false }
    }
    [pscustomobject]@{ name = $n; used = $used; bytes = [long]$bytes; busy = $busy }
  }
}
# Delete a name's copy (target/ and all), temp folder, ref and port slot, holding
# the name's lock so no run starts on it meanwhile. Returns nothing, or why not.
function Remove-Copy($n) {
  $h = Try-Lock (Join-Path $Root "locks\wt-$n.lock")
  if (-not $h) { return 'in use' }
  try {
    # Retry: a browser of a just-killed run may take a few seconds to let go of its profile.
    foreach ($d in (Join-Path $Root "wt\$n"), (Join-Path $Root "tmp\$n")) {
      for ($i = 0; $i -lt 10 -and (Test-Path -LiteralPath $d); $i++) { try { Remove-Item -Recurse -Force -LiteralPath $d -ErrorAction Stop } catch { if ($i -eq 9) { return "could not remove $($d): $_" }; Start-Sleep -Seconds 2 } }
    }
    $rd = Join-Path $Root 'repo.git'
    & git --git-dir=$rd worktree prune
    & git --git-dir=$rd update-ref -d "refs/rx/$n" 2>$null
    $pf = Join-Path $Root 'ports.json'
    $pl = Wait-Lock (Join-Path $Root 'locks\ports.lock') 'the port table' 60
    try { if (Test-Path $pf) { $t = Get-Content -Raw $pf | ConvertFrom-Json; $t.PSObject.Properties.Remove($n); $t | ConvertTo-Json | Set-Content -Encoding utf8 $pf } } finally { $pl.Dispose() }
  } finally { $h.Dispose() }
}
# Before a run: while the copies are over wtQuotaGB or the drive has less than
# minFreeGB free, drop the least recently used one. Kept: copies a run holds
# (running or waiting; this run's own is one) and main-full. $name's ref is the
# snapshot this run is about to check out, so it is never a candidate. Returns
# whether there is room now.
function Free-Room {
  $quota = Get-QuotaGB; $minFree = Get-MinFreeGB
  $q = Wait-Lock (Join-Path $Root 'locks\quota.lock') 'the cleanup of old copies' 900
  try {
    $copies = @(Get-Copies)
    $total = [double]($copies | Measure-Object bytes -Sum).Sum / 1GB
    $free = Get-FreeGB
    foreach ($c in ($copies | Where-Object { -not $_.busy -and $_.name -ne 'main-full' -and $_.name -ne $name } | Sort-Object used)) {
      if ($total -le $quota -and $free -ge $minFree) { break }
      $why = Remove-Copy $c.name
      if ($why) { Say "old copy $($c.name) not dropped: $why"; continue }
      $total -= $c.bytes / 1GB; $free = Get-FreeGB
      Say ("dropped the least recently used copy {0} ({1:0.##} GB, last used {2:MM-dd HH:mm}); copies {3:0.##} of {4} GB, {5} free {6:0} GB (minimum {7})" -f $c.name, ($c.bytes / 1GB), $c.used, $total, $quota, $Drive, $free, $minFree)
    }
    if ($total -le $quota -and $free -ge $minFree) { return $true }
    $kept = @(Get-Copies | Sort-Object used | ForEach-Object { '{0} ({1:0.##} GB{2})' -f $_.name, ($_.bytes / 1GB), $(if ($_.busy) { ', in use' } else { '' }) })
    $what = @()
    if ($total -gt $quota) { $what += 'the copies take {0:0.##} GB, over the quota of {1} GB (wtQuotaGB)' -f $total, $quota }
    if ($free -lt $minFree) { $what += '{0} has {1:0} GB free, under the minimum of {2} GB (minFreeGB)' -f $Drive, $free, $minFree }
    Say "not starting: $($what -join '; ')"
    Say "no more copies can be dropped; left: $($kept -join ', ')"
    Say "wait for those runs, make room on $Drive or change $cfgPath"
    return $false
  } finally { $q.Dispose() }
}

function Show-Status {
  Load-Job
  $s = Get-Sched
  $c0 = [RxJob]::CpuTimes(); Start-Sleep -Milliseconds 1000
  $cpu = Get-CpuPercent $c0[0] $c0[1]
  $avg = (Get-CpuAverage $s.window).cpu
  $mem = [RxJob]::Memory()
  $avgText = if ($null -ne $avg) { "$avg % over $($s.window) s" } else { "no $($s.window) s average (nothing has been sampling)" }
  "renderpc  cpu $cpu % now, $avgText  memory free {0:0.0} / {1:0.0} GB" -f $mem[0], $mem[1]
  $copies = @(Get-Copies)
  "copies: {0} ({1} in use), {2:0.##} GB of {3} GB quota; {4} free {5:0} GB (minimum {6}); root {7}" -f $copies.Count, @($copies | Where-Object busy).Count, ([double]($copies | Measure-Object bytes -Sum).Sum / 1GB), (Get-QuotaGB), $Drive, (Get-FreeGB), (Get-MinFreeGB), $Root
  $held = @(Get-HeldSeats 'heavy')
  $quickHeld = @(Get-HeldSeats 'quick')
  $tickets = @(Get-Tickets $queueDir)
  $quickTickets = @(Get-Tickets $quickDir)
  $why = @(Get-HoldBack $held.Count $s ($avg ?? $cpu))
  $open = if ($why.Count) { [math]::Max($held.Count, $s.min) } else { [math]::Max([math]::Min($held.Count + 1, $s.max), $s.min) }
  "heavy seats: {0} used, {1} open now (min {2}, max {3}), {4} jobs each; waiting: {5}" -f $held.Count, $open, $s.min, $s.max, $cfg.jobs, $tickets.Count
  "  a seat above $($s.min) opens when cpu < $($s.cpu) %, free memory >= $($s.freeGB) GB and $($s.gap) s have passed since the last start"
  if ($why.Count) { "  not starting more heavy runs now: $($why -join '; ')" }
  "quick lane: {0} of {1} used (for runs expected within {2} s); waiting: {3}" -f $quickHeld.Count, $s.quick, $s.quickMax, $quickTickets.Count
  $runs = @(Get-ChildItem (Join-Path $Root 'runs') -Filter *.json -ErrorAction SilentlyContinue | ForEach-Object {
    $j = Get-Content -Raw $_.FullName | ConvertFrom-Json
    if (-not (Alive $j.pid)) { Remove-Item -Force $_.FullName -ErrorAction SilentlyContinue } else { $j }
  })
  $history = @(Get-History)
  $waitingPids = @(@($tickets) + @($quickTickets) | ForEach-Object { $_.pid })
  $going = @($runs | Where-Object { $waitingPids -notcontains $_.pid -and $_.state -notlike 'waiting for*' })
  $old = @($runs | Where-Object { $waitingPids -notcontains $_.pid -and $_.state -eq 'waiting for a heavy slot' })
  if (-not $runs) { 'no runs' }
  if ($going) { 'running:' }
  foreach ($j in ($going | Sort-Object { [datetime]$_.start })) {
    $mins = [math]::Round(((Get-Date) - [datetime]$j.start).TotalMinutes, 1)
    $what = if ($j.state -and $j.state -ne 'running') { $j.state } elseif ($j.heavy -ge 0) { "heavy#$($j.heavy)" } elseif ($j.lane -eq 'quick') { 'quick' } else { 'light' }
    $est = $j.est ?? (Get-Estimate (Get-Shape $j.cmd) $history)
    "  {0,-22} {1,6} min  expected {2,-8} {3}  ports {4}  pid {5}  {6}" -f $j.name, $mins, (Format-Sec $est), $what, $j.ports, $j.pid, (Short $j.cmd 100)
  }
  if ($quickTickets) { 'waiting for the quick lane (the first one starts first):' }
  $n = 0
  foreach ($t in $quickTickets) {
    $n++
    "  #{0} {1,-20} {2,6} min  expected {3,-8} pid {4}  {5}" -f $n, $t.name, [math]::Round(((Get-Date) - $t.queued).TotalMinutes, 1), (Format-Sec $t.est), $t.pid, (Short $t.cmd 100)
  }
  if ($tickets -or $old) { 'waiting for a heavy seat (the first one starts first):' }
  # Runners from before ticket version 2 say no expected time: it comes from the history.
  foreach ($t in $tickets) { if ($t.v -lt 2) { $t.est = Get-Estimate (Get-Shape $t.cmd) $history } }
  $n = 0
  foreach ($t in @(Get-HeavyLine $tickets $s '')) {
    $n++
    $j = $runs | Where-Object { $_.pid -eq $t.pid } | Select-Object -First 1
    $mins = [math]::Round(((Get-Date) - $t.queued).TotalMinutes, 1)
    $note = if ($j -and $j.state -eq 'checkout') { '  (checking out)' } elseif ($t.v -lt 2) { '  (rx from before ticket version 2: its turn is by arrival)' } else { '' }
    "  #{0} {1,-20} {2,6} min  expected {3,-8} pid {4}  {5}{6}" -f $n, $t.name, $mins, (Format-Sec $t.est), $t.pid, (Short $t.cmd 100), $note
  }
  foreach ($j in $old) { "  #? {0,-20} {1,6} min  pid {2}  {3}  (an older rx: no place in the line)" -f $j.name, [math]::Round(((Get-Date) - [datetime]$j.start).TotalMinutes, 1), $j.pid, (Short $j.cmd 100) }
  $names = 'cargo', 'rustc', 'node', 'msedge', 'msedgewebview2', 'workerd', 'lake', 'lean', 'gleanash', 'gleanash-desktop', 'sccache'
  # Runs started over ssh are in session 0; runs started on this PC itself are
  # in the desktop session, where a person's own Edge or apps count too.
  $counts = Get-Process -ErrorAction SilentlyContinue | Where-Object { $names -contains $_.ProcessName } | Group-Object { if ($_.SessionId -eq 0) { "$($_.ProcessName)" } else { "$($_.ProcessName)(desktop)" } } | ForEach-Object { "$($_.Name)x$($_.Count)" }
  "processes: $($counts -join ' ')"
  $sc = Join-Path $HOME '.cargo\bin\sccache.exe'
  if ((Test-Path $sc) -and (Get-Process sccache -ErrorAction SilentlyContinue)) {
    $st = & $sc --show-stats 2>$null | Select-String -Pattern '^(Compile requests|Cache hits|Cache misses|Cache size|Max cache size)\s' | ForEach-Object { ($_.Line -replace '\s{2,}', ' ').Trim() }
    "sccache: $($st -join '; ')"
  }
}

# `rx stats [hours]`: what the finished runs in the history waited and ran, and
# how the sweeps did by the number of heavy runs they shared the machine with.
function Get-Mean($xs) { $v = @($xs | Where-Object { $null -ne $_ }); if ($v.Count) { ($v | Measure-Object -Average).Average } }
function Get-P90($xs) { $v = @($xs | Sort-Object); if ($v.Count) { $v[[math]::Ceiling(0.9 * $v.Count) - 1] } }
function Show-Stats([double]$hours) {
  $since = (Get-Date).AddHours(-$hours)
  $all = @(Get-History | Where-Object { [datetime]$_.t -ge $since })
  if (-not $all.Count) { "no runs in the history of the last $hours h"; return }
  "runs finished in the last $hours h: $($all.Count) (the first at $(([datetime]$all[0].t).ToString('MM-dd HH:mm')))"
  foreach ($lane in 'heavy', 'quick', 'light') {
    $g = @($all | Where-Object lane -eq $lane); if (-not $g.Count) { continue }
    "  {0,-5} {1,4} runs  wait mean {2}, p90 {3}  run mean {4}  cpu mean {5:0} %" -f $lane, $g.Count, (Format-Sec (Get-Mean $g.wait)), (Format-Sec (Get-P90 $g.wait)), (Format-Sec (Get-Mean $g.run)), (Get-Mean $g.cpu)
  }
  'heavy runs, by the most heavy runs at once while each ran:'
  foreach ($g in ($all | Where-Object lane -eq 'heavy' | Group-Object seats | Sort-Object { [int]$_.Name })) {
    $sw = @($g.Group | Where-Object { $_.sweep })
    $bad = @($sw | Where-Object { $_.sweep.failed -gt 0 }).Count
    $wob = @($sw | Where-Object { $_.sweep.flaky -gt 0 }).Count
    "  {0} at once: {1,3} runs  cpu mean {2:0} %  lowest free memory {3:0.0} GB  sweeps {4}: {5} failed, {6} with a flaky suite" -f $g.Name, $g.Count, (Get-Mean $g.Group.cpu), ($g.Group.memMin | Measure-Object -Minimum).Minimum, $sw.Count, $bad, $wob
  }
  $names = @($all | Where-Object { $_.sweep } | ForEach-Object { @($_.sweep.bad) + @($_.sweep.wobbly) } | Where-Object { $_ })
  if ($names.Count) { 'suites that failed or were flaky: ' + (($names | Group-Object | Sort-Object Count -Descending | Select-Object -First 8 | ForEach-Object { "$($_.Name) x$($_.Count)" }) -join ', ') }
}

switch ($op) {
  'status' { Show-Status; exit 0 }
  'stats' { Show-Stats ([double]($A.hours ? $A.hours : '24')); exit 0 }
  'kill' {
    # Every runner of the name: the one in runs\ and any other (waiting for the
    # name or a heavy slot, or left by an older rx that wrote no record).
    $n = $A.name
    $pids = @(Find-Runners $n)
    $f = Join-Path $Root "runs\$n.json"
    if (Test-Path $f) { $j = Get-Content -Raw $f | ConvertFrom-Json; if (Alive $j.pid) { $pids += [int]$j.pid } }
    $pids = @($pids | Where-Object { $_ -ne $PID } | Select-Object -Unique)
    if (-not $pids) { Remove-Item -Force $f -ErrorAction SilentlyContinue; Say "nothing running as $n"; exit 1 }
    foreach ($p in $pids) { Stop-Process -Id $p -Force -ErrorAction SilentlyContinue }
    Remove-Item -Force $f -ErrorAction SilentlyContinue
    $bd = Join-Path $HOME '.paseo\plugin-data\vikunja-bridge\board.d'
    if (Test-Path $bd) { Start-Sleep -Milliseconds 300; Clear-BoardNotes $bd }
    # The name's lock goes with its holder; wait until it is free.
    $h = $null; for ($i = 0; $i -lt 50 -and -not $h; $i++) { $h = Try-Lock (Join-Path $Root "locks\wt-$n.lock"); if (-not $h) { Start-Sleep -Milliseconds 200 } }
    if ($h) { $h.Dispose() }
    Say ("killed {0} runner(s) of {1} ({2}); their jobs take every process they started{3}" -f $pids.Count, $n, ($pids -join ', '), $(if ($h) { '' } else { '; the name is still locked' }))
    exit 0
  }
  'drop' {
    # Remove a name's worktree (target/ and all), temp folder and port slot.
    $n = $A.name
    if ($n -notmatch '^[A-Za-z0-9._-]+$') { Say "bad name '$n'"; exit 64 }
    $why = Remove-Copy $n
    if ($why -eq 'in use') { Say "$n is in use (runner(s) $((@(Find-Runners $n)) -join ', ')); tools/rx kill $n first"; exit 75 }
    if ($why) { Say $why; exit 1 }
    Say ("dropped {0}; {1} free {2:0} GB" -f $n, $Drive, (Get-FreeGB))
    exit 0
  }
  'run' { }
  default { Say "unknown op '$op'"; exit 64 }
}

# ---------------------------------------------------------------- run
$name = $A.name; $sha = $A.sha
if ($name -notmatch '^[A-Za-z0-9._-]+$') { Say "bad name '$name'"; exit 64 }
$timeoutMin = [double]($A.timeout ?? '60')
$heavy = $A.heavy -ne '0'
$wt = Join-Path $Root "wt\$name"
$repo = Join-Path $Root 'repo.git'

# One run per name at a time.
$wtLock = Wait-Lock (Join-Path $Root "locks\wt-$name.lock") "the previous run of '$name' (tools/rx status)" ([double]($A.lockwait ?? '3600'))
# From here on the name is ours: record it at once (also while waiting for a
# heavy slot), so `rx status` shows it and `rx kill` can stop it.
$runFile = Join-Path $Root "runs\$name.json"
$slot = $null; $base = $null; $heavyIdx = -1; $quickIdx = -1
# Which line: --light takes no seat; a run whose shape has ended within
# quickMaxSec the last times goes to the quick lane; anything else to the heavy
# seats: a command with no record too, a build in a copy that has built nothing yet,
# and a sweep without --only (its time hangs on what changed, not on the command).
$s = Get-Sched
$shape = Get-Shape $A.cmd
$est = Get-Estimate $shape @(Get-History)
if ($est -and $A.cmd -match '\b(cargo|sweep)\b' -and -not @('debug', 'release', 'simcheck' | Where-Object { Test-Path (Join-Path $wt "target\$_") }).Count) { $est = [math]::Max($est, $s.unknown) }
$wholeSweep = $shape -like 'sweep *' -and $shape -notmatch ' --(only|list|check-map)\b'
$lane = if (-not $heavy) { 'light' } elseif ($s.quick -gt 0 -and $null -ne $est -and $est -le $s.quickMax -and -not $wholeSweep) { 'quick' } else { 'heavy' }
function Write-Run($state) {
  [pscustomobject]@{ name = $name; pid = $PID; start = (Get-Date).ToString('o'); state = $state; slot = $slot; ports = $(if ($null -ne $base) { "$base-$($base + 999)" } else { '' }); heavy = $heavyIdx; lane = $lane; est = $est; ns = $ns; sha = $sha; cmd = $A.cmd } | ConvertTo-Json | Set-Content -Encoding utf8 $runFile
}
Write-Run 'checkout'
# A run takes its place in its line now, before the checkout, so waiting counts
# from arrival (the checkout and the setup below then happen while it waits). Its
# seat is taken further down, when it is first in line.
$ticket = $null; $tQueued = Get-Date
if ($heavy) { $ticket = New-Ticket $(if ($lane -eq 'quick') { $quickDir } else { $queueDir }) $est }

# Room for this run first (old copies go; see Free-Room).
if (-not (Free-Room)) { Remove-Ticket $ticket; Remove-Item -Force $runFile -ErrorAction SilentlyContinue; $wtLock.Dispose(); exit 73 }

# Check the snapshot out. Ignored files (target/, node_modules/, .lake) stay.
$t0 = Get-Date
# A copy made under another root names that path in its git link: repair
# it, and make the copy again when that cannot be done.
if (Test-Path (Join-Path $wt '.git')) {
  & git --git-dir=$repo worktree repair $wt 2>&1 | Out-Null
  & git -C $wt rev-parse -q --verify HEAD 2>&1 | Out-Null
  if ($LASTEXITCODE -ne 0) { Say "the git link of the copy $name is broken: making the copy again"; Remove-Item -Force -LiteralPath (Join-Path $wt '.git') }
}
if (-not (Test-Path (Join-Path $wt '.git'))) {
  # (A drop that could not finish leaves files and no .git.)
  if (Test-Path -LiteralPath $wt) { Remove-Item -Recurse -Force -LiteralPath $wt -ErrorAction SilentlyContinue }
  & git --git-dir=$repo worktree prune
  & git --git-dir=$repo worktree add --detach --force $wt $sha 2>&1 | Out-Null
  if ($LASTEXITCODE -ne 0) { Say "git worktree add failed"; exit 70 }
} else {
  & git -C $wt checkout --quiet --force --detach $sha
  if ($LASTEXITCODE -ne 0) { Say "git checkout failed"; exit 70 }
}
Hide-CopyRecord
& git -C $wt clean -fdq
Write-CopyRecord $name (Get-Date).ToString('o') (Read-CopyRecord $name).bytes $true
$checkout = [math]::Round(((Get-Date) - $t0).TotalSeconds, 1)

# relay/node_modules: when this name has none, copy it from another wt\* whose
# modules were installed from the same relay/package-lock.json (an `npm ci` that
# misses npm's cache takes 2-9 minutes; the copy takes seconds). A copy, never a
# junction or link: wrangler writes state under node_modules. No donor: nothing
# happens and the sweep's own `npm ci` runs as before.
#
# Marker `relay/node_modules/.rx-lock-sha256` = SHA-256 of the package-lock.json
# the modules were installed from. A donor counts when its marker equals ours,
# or (no marker: it came from a plain `npm ci`) when npm's own record of what is
# installed (node_modules/.package-lock.json) agrees with our lock file. The copy
# is built beside the target and renamed, so a half copy is never taken for
# modules (the sweep only checks that node_modules/wrangler exists).
function Get-FileSha($p) { [BitConverter]::ToString([Security.Cryptography.SHA256]::HashData([IO.File]::ReadAllBytes($p))).Replace('-', '').ToLowerInvariant() }
# Does npm's record of the installed packages match this lock file? Every
# installed package is in the lock at the same version, and every lock package
# that is not optional / platform-specific / peer is installed.
function Test-ModulesMatchLock($nm, $lockPath) {
  $hidden = Join-Path $nm '.package-lock.json'
  if (-not ((Test-Path $hidden) -and (Test-Path (Join-Path $nm 'wrangler\package.json')))) { return $false }
  try {
    $have = (Get-Content -Raw $hidden | ConvertFrom-Json -AsHashTable).packages
    $want = (Get-Content -Raw $lockPath | ConvertFrom-Json -AsHashTable).packages
  } catch { return $false }
  if (-not $have -or -not $want -or $have.Count -eq 0) { return $false }
  foreach ($k in $want.Keys) {
    if ($k -eq '') { continue }
    $v = $want[$k]
    if (-not $have.ContainsKey($k)) { if (-not ($v.optional -or $v.peer -or $v.os -or $v.cpu -or $v.link)) { return $false } }
    elseif ($have[$k].version -ne $v.version) { return $false }
  }
  foreach ($k in $have.Keys) { if (-not $want.ContainsKey($k)) { return $false } }
  return $true
}
function Seed-RelayModules {
  $lock = Join-Path $wt 'relay\package-lock.json'
  $nm = Join-Path $wt 'relay\node_modules'
  if (-not (Test-Path $lock)) { return }
  if (Test-Path (Join-Path $nm 'wrangler')) { return }   # what the sweep checks; leave it alone
  $t = Get-Date
  $want = Get-FileSha $lock
  $donors = Get-ChildItem (Join-Path $Root 'wt') -Directory -ErrorAction SilentlyContinue | Where-Object { $_.Name -ne $name } | ForEach-Object {
    $d = Join-Path $_.FullName 'relay\node_modules'
    if (Test-Path (Join-Path $d 'wrangler\package.json')) { [pscustomobject]@{ name = $_.Name; dir = $d; when = (Get-Item $d).LastWriteTimeUtc } }
  } | Sort-Object when -Descending
  $skipped = 0
  foreach ($c in $donors) {
    $marker = Join-Path $c.dir '.rx-lock-sha256'
    $ok = if (Test-Path $marker) { (Get-Content -Raw $marker).Trim() -eq $want } else { $false }
    if (-not $ok) { $ok = Test-ModulesMatchLock $c.dir $lock }
    if (-not $ok) { $skipped++; continue }
    $tmpNm = "$nm.seed-$PID"
    if (Test-Path $tmpNm) { Remove-Item -Recurse -Force $tmpNm -ErrorAction SilentlyContinue }
    if (Test-Path $nm) { Remove-Item -Recurse -Force $nm -ErrorAction SilentlyContinue }   # an incomplete one (no wrangler)
    # /XD .cache: wrangler's per-install cache is not part of the install.
    $null = & robocopy $c.dir $tmpNm /E /XD .cache /R:1 /W:1 /MT:16 /NFL /NDL /NJH /NJS /NP
    if ($LASTEXITCODE -ge 8 -or -not (Test-Path (Join-Path $tmpNm 'wrangler\package.json'))) {
      Say "relay node_modules: copy from $($c.name) failed (robocopy $LASTEXITCODE); trying the next"
      Remove-Item -Recurse -Force $tmpNm -ErrorAction SilentlyContinue; continue
    }
    Set-Content -Path (Join-Path $tmpNm '.rx-lock-sha256') -Value $want -Encoding ascii -NoNewline
    Move-Item $tmpNm $nm
    Say ("relay node_modules: copied from wt\{0} (same package-lock {1}) in {2} s" -f $c.name, $want.Substring(0, 12), [math]::Round(((Get-Date) - $t).TotalSeconds, 1))
    return
  }
  Say ("relay node_modules: no donor with package-lock {0} ({1} wt with modules, {2} differ); the sweep's npm ci runs" -f $want.Substring(0, 12), @($donors).Count, $skipped)
}
# (Under quota.lock, so the donor is not dropped while it is copied.)
try {
  $q = Wait-Lock (Join-Path $Root 'locks\quota.lock') 'the cleanup of old copies' 900
  try { Seed-RelayModules } finally { $q.Dispose() }
} catch { Say "relay node_modules seed skipped: $_" }

# Environment.
$slot = Get-PortSlot $name
$base = 20000 + 2000 * $slot
$tmp = Join-Path $Root "tmp\$name"
if (Test-Path $tmp) { Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue }
New-Item -ItemType Directory -Force $tmp | Out-Null
$jobs = [int]$cfg.jobs
$env:PATH = "$HOME\.cargo\bin;$HOME\.elan\bin;C:\Program Files\nodejs;C:\Program Files\Git\cmd;$env:PATH"
$env:RX = '1'; $env:RX_NAME = $name; $env:RX_SLOT = "$slot"; $env:RX_ROOT = $Root
$env:RX_PORT_BASE = "$base"; $env:RX_PORT_END = "$($base + 999)"; $env:RX_JOBS = "$jobs"
$env:GLEANASH_TEST_RELAY_PORT = "$($base + 77)"   # src/sync_tests.rs (also uses +1)
$env:LIVE_PORT = "$($base + 61)"                    # sync/tests/live.rs
$env:SYNC_BENCH_PORT = "$($base + 65)"              # sync/tests/bench.rs
$env:TEMP = $tmp; $env:TMP = $tmp
# Anything that would fall back to the real profile gets a throwaway one.
$env:GLEANASH_APPDATA = Join-Path $tmp 'appdata'
$env:CARGO_BUILD_JOBS = "$jobs"
$env:CARGO_INCREMENTAL = '0'          # sccache cannot cache incremental builds
$env:CARGO_TERM_COLOR = 'never'
$env:NODE_OPTIONS = ''
$sc = if ($A.nocache -eq '1') { $null } else { Ensure-Sccache }
if ($sc) { $env:RUSTC_WRAPPER = $sc; $env:SCCACHE_DIR = "$Root\sccache" } else { Remove-Item Env:RUSTC_WRAPPER -ErrorAction SilentlyContinue; $env:CARGO_INCREMENTAL = '1' }

# The seats (see Step-Queue). Waiting happens here, so the caller's shell command
# simply stays running; every 30 s and whenever the place or the runs ahead
# change, one line says where it stands and why nothing more is started.
$seatLock = $null; $waited = 0
Load-Job
if ($heavy) {
  Write-Run "waiting for a $lane slot"
  Set-TicketReady $ticket
  $lastSay = [datetime]::MinValue; $lastKey = ''
  while (-not $seatLock) {
    # Re-read the settings while waiting: a change applies at once.
    try { $cfg = Get-Content -Raw $cfgPath | ConvertFrom-Json } catch {}
    Add-Sample
    $r = Step-Queue $ticket $lane
    if ($r.lock) { $seatLock = $r.lock; if ($lane -eq 'quick') { $quickIdx = $r.idx } else { $heavyIdx = $r.idx }; break }
    $running = @(Get-Running | Where-Object { $_.pid -ne $PID } | Sort-Object { [datetime]$_.start })
    $key = "$($r.pos)|" + (($running | ForEach-Object { $_.name }) -join ',')
    if ($key -ne $lastKey -or ((Get-Date) - $lastSay).TotalSeconds -ge 30) {
      $ahead = if ($r.pos -gt 0) { "$($r.pos) ahead" } else { 'first in line' }
      if ($lane -eq 'quick') {
        Say ("waiting for the quick lane: #{0} of {1} in line ({2}), expected {3}" -f ($r.pos + 1), $r.total, $ahead, (Format-Sec $est))
      } else {
        $s = Get-Sched
        $now = ($running | Select-Object -First 4 | ForEach-Object { '{0} ({1}, {2} min)' -f $_.name, (Short $_.cmd 40), [math]::Round(((Get-Date) - [datetime]$_.start).TotalMinutes) }) -join '; '
        $held = @(Get-HeldSeats 'heavy').Count
        $why = @(Get-HoldBack $held $s)
        Say ("waiting for a heavy seat: #{0} of {1} in line ({2}), expected {3}; {4} seats used (min {5}, max {6}){7}; running: {8}" -f ($r.pos + 1), $r.total, $ahead, (Format-Sec $est), $held, $s.min, $s.max, $(if ($why.Count) { ', no more start: ' + ($why -join ', ') } else { '' }), $(if ($now) { $now } else { 'none seen' }))
      }
      $lastSay = Get-Date; $lastKey = $key
    }
    if (((Get-Date) - $tQueued).TotalSeconds -gt [double]($A.lockwait ?? '3600')) { Remove-Ticket $ticket; Remove-Item -Force $runFile -ErrorAction SilentlyContinue; Say "gave up waiting for a $lane seat"; exit 75 }
    Start-Sleep -Milliseconds 700
  }
  $waited = [math]::Round(((Get-Date) - $tQueued).TotalSeconds)
}

$cmd = $A.cmd
$shell = $A.shell ?? 'bash'
if (-not $heavy) { Write-Run 'running' }   # with a seat, Step-Queue has said it
$seat = if ($lane -eq 'quick') { "quick lane $quickIdx" } elseif ($lane -eq 'heavy') { "heavy seat $heavyIdx" } else { 'light' }
$boardNote = if ($heavy) { Set-BoardNote $seat } else { $null }
Say ("{0} @ {1} in {2} (checkout {3} s), ports {4}-{5}, {6}" -f $name, $sha.Substring(0, 10), $wt, $checkout, $base, ($base + 999), $(if ($heavy) { "$seat after waiting $waited s, expected $(Format-Sec $est), $jobs jobs" } else { 'light' }))

# The command crosses as an environment variable, so no quoting is involved.
$env:RX_CMD = $cmd
if ($shell -eq 'pwsh') {
  $line = '"{0}" -NoProfile -NonInteractive -Command "Invoke-Expression $env:RX_CMD; exit $LASTEXITCODE"' -f (Get-Process -Id $PID).Path
} else {
  $line = '"C:\Program Files\Git\bin\bash.exe" -c "eval \"$RX_CMD\""'
}
$t1 = Get-Date
$cpu0 = [RxJob]::CpuTimes()
$seats = 0; $memMin = [RxJob]::Memory()[0]; $tick = 0
[RxJob]::Start($line, $wt)
$deadline = $t1.AddMinutes($timeoutMin)
$code = -1
while ($true) {
  $c = [RxJob]::Wait(1000)
  if ($c -ne -1) { $code = $c; break }
  if ((Get-Date) -gt $deadline) { Say "timeout after $timeoutMin min: killing the run"; $code = 124; break }
  # The load: for the runs that wait, and for this run's line in the history.
  if ($tick++ % 5 -eq 0) {
    try {
      Add-Sample
      $seats = [math]::Max($seats, @(Get-Running).Count)
      $memMin = [math]::Min($memMin, [RxJob]::Memory()[0])
    } catch { }
  }
}
$ran = [math]::Round(((Get-Date) - $t1).TotalSeconds, 1)
$cpuRun = Get-CpuPercent $cpu0[0] $cpu0[1]
$left = Clear-Job
if ($left) { Say ("cleaned up {0} leftover process(es): {1}" -f $left.Count, (($left | Group-Object | ForEach-Object { if ($_.Count -gt 1) { "$($_.Name) x$($_.Count)" } else { $_.Name } }) -join ', ')) }
Say ("exit {0} after {1} s" -f $code, $ran)
Remove-Item -Force $runFile -ErrorAction SilentlyContinue
if ($boardNote) { Remove-Item -Force $boardNote -ErrorAction SilentlyContinue }
if ($seatLock) { $seatLock.Dispose() }
try { Add-History ([pscustomobject]@{ t = (Get-Date).ToString('o'); name = $name; shape = $shape; lane = $lane; wait = $waited; run = $ran; exit = $code; seats = $seats; cpu = $cpuRun; memMin = [math]::Round($memMin, 1); sweep = (Get-SweepOutcome $t1) }) } catch { Say "history not written: $_" }
# The copy's size and last use, for the quota (a killed run leaves `stale`, measured later).
Write-CopyRecord $name (Get-Date).ToString('o') (Get-CopyBytes $name) $false
$wtLock.Dispose()
exit $code
