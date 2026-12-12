# Memory of a process and all its descendants (the shell + its WebView2
# processes): private commit (MB), working set (MB), count, and how many are
# msedgewebview2.exe. One JSON line. Usage: mem.ps1 -Id <pid>
param([int]$Id)
$all = Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId, Name, PrivatePageCount, WorkingSetSize
$set = New-Object System.Collections.Generic.List[int]
$set.Add($Id)
for ($i = 0; $i -lt $set.Count; $i++) {
  foreach ($p in $all) { if ($p.ParentProcessId -eq $set[$i] -and -not $set.Contains([int]$p.ProcessId)) { $set.Add([int]$p.ProcessId) } }
}
$procs = $all | Where-Object { $set.Contains([int]$_.ProcessId) }
$priv = ($procs | Measure-Object PrivatePageCount -Sum).Sum / 1MB
$ws = ($procs | Measure-Object WorkingSetSize -Sum).Sum / 1MB
$wv = @($procs | Where-Object { $_.Name -eq "msedgewebview2.exe" }).Count
$each = @($procs | ForEach-Object { "$($_.Name):$($_.ProcessId):$([math]::Round($_.PrivatePageCount / 1MB))" })
@{ private_mb = [math]::Round($priv, 1); ws_mb = [math]::Round($ws, 1); procs = @($procs).Count; webview = $wv; alive = [bool]($all | Where-Object { $_.ProcessId -eq $Id }); each = $each } | ConvertTo-Json -Compress
