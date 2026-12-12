# Cross-check pqc/tests/vectors_v4.json against an independent implementation:
# the Go standard library (main.go, crypto/hpke and crypto/mlkem).
# Run on renderpc:  tools\rx.ps1 'tools/pqc-xcheck/run.ps1'
#
# Downloads are pinned by version and SHA-256 and cached under -Cache
# (default $env:PQC_XCHECK_CACHE, else target/pqc-xcheck):
#   Go 1.27.4 windows-amd64 (go.dev/dl).
# -Offline never downloads: it fails if Go is missing. tools/sweep
# (full, suite verify:pqc-xcheck) runs it that way against the copy installed
# once in E:\gleanash\tools\pqc-xcheck, and skips the suite where Go is not
# there (like verify:proverif).
param([string]$Cache, [switch]$Offline)
$ErrorActionPreference = 'Stop'
$here = $PSScriptRoot
$repo = (Resolve-Path (Join-Path $here '../..')).Path
$cache = if ($Cache) { $Cache } elseif ($env:PQC_XCHECK_CACHE) { $env:PQC_XCHECK_CACHE } else { Join-Path $repo 'target/pqc-xcheck' }
New-Item -ItemType Directory -Force $cache | Out-Null
$vectors = Join-Path $repo 'pqc/tests/vectors_v4.json'

$goVer = 'go1.27.4'
$goSha = '178ab98950ac69ab25069307dc6ade79f3816e414cce95b4da166a115cde1e7e'
$goRoot = Join-Path $cache "$goVer/go"
if (-not (Test-Path (Join-Path $goRoot 'bin/go.exe'))) {
    if ($Offline) { throw "-Offline: no Go at $goRoot (run once without -Offline to install)" }
    $zip = Join-Path $cache "$goVer.windows-amd64.zip"
    Invoke-WebRequest "https://go.dev/dl/$goVer.windows-amd64.zip" -OutFile $zip
    $got = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLower()
    if ($got -ne $goSha) { Remove-Item $zip; throw "Go zip SHA-256 mismatch: $got" }
    Expand-Archive $zip -DestinationPath (Join-Path $cache $goVer) -Force
    Remove-Item $zip
}
$go = Join-Path $goRoot 'bin/go.exe'

$env:GOTOOLCHAIN = 'local'
$env:GOFLAGS = '-mod=mod'
$env:GOCACHE = Join-Path $cache 'gocache'
$env:GOPATH = Join-Path $cache 'gopath'
$sw = [Diagnostics.Stopwatch]::StartNew()
Push-Location $here
try { & $go run . $vectors; $goExit = $LASTEXITCODE } finally { Pop-Location }
"go: exit $goExit, $([math]::Round($sw.Elapsed.TotalSeconds, 1)) s"
if ($goExit) { exit 1 }
