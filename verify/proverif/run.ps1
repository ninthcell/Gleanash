# Rerun every ProVerif query of P1-P5 (verify/notes/protocol-pv.md).
#   pwsh verify/proverif/run.ps1 -ProVerif <path to proverif(.exe)> [-LogDir <dir>] [-PerQuery]
# Prints each file's RESULT lines and time; full logs go to -LogDir (default: TEMP\gleanash-pv).
# -PerQuery also runs every query alone (a copy of the file with the other
# queries removed, written to -LogDir) and prints its time.
# Exit code 1 if a result differs from the expected one below (or a file does not parse).
param(
  [Parameter(Mandatory = $true)][string]$ProVerif,
  [string]$LogDir = (Join-Path ([IO.Path]::GetTempPath()) 'gleanash-pv'),
  [switch]$PerQuery
)
$ErrorActionPreference = 'Stop'
$here = $PSScriptRoot
$lib = Join-Path $here 'hs'
New-Item -ItemType Directory -Force $LogDir | Out-Null

# Expected RESULT lines per file, in order. "false" on a sanity query means
# "reachable" (wanted); on a security query it means an attack was found.
$expected = [ordered]@{
  'p1_p2' = @('false', 'false', 'false', 'false', 'true', 'true', 'true', 'true', 'true', 'true', 'true', 'true', 'true', 'true')
  'p3'    = @('false', 'true', 'true', 'true')
  'p4'    = @('false', 'true', 'true', 'true', 'true', 'false', 'true')
  'p4b'   = @('false', 'false', 'false', 'true', 'false', 'true', 'false')
  'p5'    = @('true', 'true', 'true', 'true')
}

function Invoke-PV([string]$file, [string]$log) {
  $sw = [Diagnostics.Stopwatch]::StartNew()
  & $ProVerif -lib $lib $file *> $log
  $sw.Stop()
  # ProVerif colours its output; "(even ...)" lines are comments on the line before.
  $res = @(Get-Content $log | ForEach-Object { $_ -replace "`e\[[0-9;]*m", '' } | Where-Object { $_ -match '^RESULT [^(]' })
  $got = @($res | ForEach-Object { if ($_ -match ' is (true|false)\.?$') { $Matches[1] } elseif ($_ -match 'cannot be proved') { 'cannot' } else { '?' } })
  [pscustomobject]@{ Seconds = [math]::Round($sw.Elapsed.TotalSeconds, 2); Lines = $res; Got = $got }
}

$bad = 0
& $ProVerif -help 2>&1 | Select-Object -First 1
foreach ($f in $expected.Keys) {
  $log = Join-Path $LogDir "$f.log"
  $r = Invoke-PV (Join-Path $here "$f.pv") $log
  "=== $f.pv  ($($r.Seconds) s, log $log)"
  $r.Lines | ForEach-Object { "  $_" }
  if (($r.Got -join ',') -ne ($expected[$f] -join ',')) {
    "  MISMATCH: expected $($expected[$f] -join ','), got $($r.Got -join ',')"
    $bad++
  }
  if ($PerQuery) {
    $src = Get-Content -Raw (Join-Path $here "$f.pv")
    # A query statement starts a line with `query` / `weaksecret` and ends with "." at a line end.
    $qs = [regex]::Matches($src, '(?ms)^(query|weaksecret)\b.*?\.[ \t]*(?=\r?\n)')
    for ($i = 0; $i -lt $qs.Count; $i++) {
      $one = $src
      for ($j = $qs.Count - 1; $j -ge 0; $j--) {
        if ($j -ne $i) { $one = $one.Remove($qs[$j].Index, $qs[$j].Length) }
      }
      $tmp = Join-Path $LogDir "$f.q$($i + 1).pv"
      [IO.File]::WriteAllText($tmp, $one)
      $q = Invoke-PV $tmp (Join-Path $LogDir "$f.q$($i + 1).log")
      "  q$($i + 1): $($q.Seconds) s  $(($q.Lines | ForEach-Object { $_ -replace '^RESULT ', '' }) -join ' / ')"
    }
  }
}
if ($bad) { "FAILED: $bad file(s) differ"; exit 1 } else { 'all results as expected' }
