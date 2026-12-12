<#
  The four measurements behind docs/DESKTOP_UPDATE.md §3 B and §3-1. No window is opened (the
  program runs in the tray with its own profile), no keyboard or mouse input, no screen is looked at.

    pwsh desktop-tauri/tools/update-measure.ps1 [-Exe <gleanash-desktop.exe>]

  (i)   Can the exe of a running program be renamed (and have another file take its name)?
  (ii)  Does a file the app downloads with `ureq` carry a Mark-of-the-Web (Zone.Identifier)? Runs the
        ignored test `measure_motw_of_a_file_ureq_downloads` (needs the internet).
  (iii) What SmartScreen has to go on for the swapped exe: the streams of `gleanash.exe` after a swap.
        SmartScreen and the Attachment Manager act on a Zone.Identifier stream; without one the file is
        not "from the internet". (The screen itself is not looked at.)
  (iv)  Windows Defender: real-time protection state, a custom scan of the swapped exe (`MpCmdRun -Scan
        -ScanType 3 -File`), and whether the program starts from it.

  Results: desktop-tauri/results/update-measure-<time>.json (also printed).
#>
param([string]$Exe)
$ErrorActionPreference = 'Stop'
$root = Split-Path (Split-Path $PSScriptRoot)
if (-not $Exe) { $Exe = @("$root\target\debug\gleanash-desktop.exe", "$root\target\release\gleanash-desktop.exe") | Where-Object { Test-Path $_ } | Select-Object -First 1 }
if (-not $Exe) { throw 'no gleanash-desktop.exe (cargo build -p gleanash-desktop, or -Exe)' }
$tmp = Join-Path ([IO.Path]::GetTempPath()) ("gl-update-measure-" + $PID)
$bin = Join-Path $tmp 'bin'; $app = Join-Path $tmp 'app'
New-Item -ItemType Directory -Force $bin, $app | Out-Null
$r = [ordered]@{ exe = $Exe; os = (Get-CimInstance Win32_OperatingSystem).Caption + ' ' + (Get-CimInstance Win32_OperatingSystem).Version }
$env:GLEANASH_APPDATA = $app; $env:GLEANASH_TEST_CONTROL = '1'; $env:GLEANASH_TEST_SEQ = '11'
$proc = $null
try {
  # ---- (i) rename a running exe
  $run = Join-Path $bin 'gleanash.exe'
  Copy-Item $Exe $run
  $proc = Start-Process -FilePath $run -ArgumentList '--background' -PassThru -WindowStyle Hidden
  Start-Sleep -Seconds 3
  $i = [ordered]@{ running = -not $proc.HasExited }
  try { Rename-Item $run 'gleanash.exe.old'; $i.rename_running_exe = $true } catch { $i.rename_running_exe = $false; $i.rename_error = $_.Exception.Message }
  $i.still_running_after_rename = -not $proc.HasExited
  $i.image_path_after_rename = try { (Get-Process -Id $proc.Id).Path } catch { $null }
  try { Copy-Item $Exe $run; $i.another_file_takes_the_name = $true } catch { $i.another_file_takes_the_name = $false; $i.error2 = $_.Exception.Message }
  # Deleting the running file is another matter: the watcher runs from `<exe>.old`, so the clean-up must wait for it to end.
  try { Remove-Item "$run.old" -ErrorAction Stop; $i.delete_running_exe = $true } catch { $i.delete_running_exe = $false; $i.delete_error = $_.Exception.Message }
  # Stop it the way the app is stopped (a second start asks it to quit; the image is `.old` now, the new one is `$run`).
  $q = Start-Process -FilePath $run -ArgumentList '--quit' -PassThru -WindowStyle Hidden
  $q.WaitForExit(30000) | Out-Null
  $proc.WaitForExit(30000) | Out-Null
  if (-not $proc.HasExited) { $proc.Kill() }
  $r.i_rename_running_exe = $i

  # ---- (iii) the streams of the swapped exe, and (iv) Defender
  $streams = @((Get-Item -LiteralPath $run -Stream *).Stream)
  $r.iii_streams_of_swapped_exe = $streams
  $r.iii_has_zone_identifier = [bool]($streams | Where-Object { $_ -eq 'Zone.Identifier' })
  $mp = $null
  $st = Get-MpComputerStatus -ErrorAction SilentlyContinue
  if ($st) { $mp = [ordered]@{ antivirus = $st.AntivirusEnabled; real_time = $st.RealTimeProtectionEnabled; behavior_monitor = $st.BehaviorMonitorEnabled; ioav = $st.IoavProtectionEnabled; signatures = $st.AntivirusSignatureVersion } }
  $cmd = Get-ChildItem 'C:\ProgramData\Microsoft\Windows Defender\Platform' -Directory -ErrorAction SilentlyContinue | Sort-Object Name | Select-Object -Last 1 | ForEach-Object { Join-Path $_.FullName 'MpCmdRun.exe' }
  if (-not $cmd -or -not (Test-Path $cmd)) { $cmd = 'C:\Program Files\Windows Defender\MpCmdRun.exe' }
  $scan = [ordered]@{ status = $mp; tool = $cmd }
  if (Test-Path $cmd) {
    $out = & $cmd -Scan -ScanType 3 -File $run -DisableRemediation 2>&1 | Out-String
    $scan.exit_code = $LASTEXITCODE
    $scan.output = ($out -split "`r?`n" | Where-Object { $_.Trim() } | Select-Object -Last 4)
  }
  # A swapped exe that Defender had blocked would not start: start it once from where it lies.
  $p2 = Start-Process -FilePath $run -ArgumentList '--background' -PassThru -WindowStyle Hidden
  Start-Sleep -Seconds 3
  $scan.starts_from_swapped_exe = -not $p2.HasExited
  $q = Start-Process -FilePath $run -ArgumentList '--quit' -PassThru -WindowStyle Hidden
  $q.WaitForExit(30000) | Out-Null
  $p2.WaitForExit(30000) | Out-Null
  if (-not $p2.HasExited) { $p2.Kill() }
  $r.iv_defender = $scan
}
finally {
  if ($proc -and -not $proc.HasExited) { try { $proc.Kill() } catch {} }
  Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath -and $_.ExecutablePath.StartsWith($tmp, 'OrdinalIgnoreCase') } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
  Start-Sleep -Milliseconds 500
  Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}

# ---- (ii) the app's own download code (the ignored test) and its stream list
Push-Location $root
try {
  $o = cargo test -p gleanash --lib measure_motw -- --ignored --nocapture 2>&1 | Out-String
  $line = ($o -split "`r?`n" | Where-Object { $_ -like 'MOTW-MEASURE*' } | Select-Object -First 1)
  $r.ii_ureq_download = if ($line) { $line } else { 'the test did not print a result (no internet?): ' + ($o -split "`r?`n" | Select-Object -Last 6 | Out-String) }
}
finally { Pop-Location }

$dir = Join-Path (Split-Path $PSScriptRoot) 'results'
New-Item -ItemType Directory -Force $dir | Out-Null
$json = $r | ConvertTo-Json -Depth 6
Set-Content -Path (Join-Path $dir ("update-measure-" + (Get-Date -Format 'yyyyMMdd-HHmmss') + '.json')) -Value $json -Encoding UTF8
$json
