# Samples the shell process and its descendants (its WebView2 processes) every
# interval and prints one JSON line per sample on stdout until it is killed:
#   {t: ms since start, procs: [{role, pid, priv_mb, ws_mb, cpu_s}]}
# role: shell (the program itself), browser, renderer, gpu, utility, other (WebView2 by
# its --type). cpu_s is the process's total CPU seconds (user + kernel), so a
# difference of two samples over the wall time is its CPU use.
# Usage: proc-sample.ps1 -Id <pid> [-IntervalMs 1000]
param([int]$Id, [int]$IntervalMs = 1000)
$t0 = [Diagnostics.Stopwatch]::StartNew()
$roles = @{}
$lastTree = -100000
while ($true) {
  if ($t0.ElapsedMilliseconds - $lastTree -ge 5000) {
    $lastTree = $t0.ElapsedMilliseconds
    $all = Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId, Name, CommandLine
    $set = New-Object System.Collections.Generic.List[int]
    $set.Add($Id)
    for ($i = 0; $i -lt $set.Count; $i++) {
      foreach ($p in $all) { if ($p.ParentProcessId -eq $set[$i] -and -not $set.Contains([int]$p.ProcessId)) { $set.Add([int]$p.ProcessId) } }
    }
    $roles = @{}
    foreach ($p in $all) {
      if (-not $set.Contains([int]$p.ProcessId)) { continue }
      $r = "other"
      if ($p.ProcessId -eq $Id) { $r = "shell" }
      elseif ($p.Name -eq "msedgewebview2.exe") {
        if ($p.CommandLine -match '--type=renderer') { $r = "renderer" }
        elseif ($p.CommandLine -match '--type=gpu-process') { $r = "gpu" }
        elseif ($p.CommandLine -match '--type=utility') { $r = "utility" }
        elseif ($p.CommandLine -notmatch '--type=') { $r = "browser" }
      }
      $roles[[int]$p.ProcessId] = $r
    }
  }
  $out = @()
  foreach ($k in @($roles.Keys)) {
    try {
      $pr = [Diagnostics.Process]::GetProcessById($k)
      $out += @{ role = $roles[$k]; pid = $k; priv_mb = [math]::Round($pr.PrivateMemorySize64 / 1MB, 1); ws_mb = [math]::Round($pr.WorkingSet64 / 1MB, 1); cpu_s = [math]::Round($pr.TotalProcessorTime.TotalSeconds, 2) }
    } catch { $roles.Remove($k) }
  }
  @{ t = $t0.ElapsedMilliseconds; procs = $out } | ConvertTo-Json -Compress -Depth 4
  [Console]::Out.Flush()
  Start-Sleep -Milliseconds $IntervalMs
}
