<#
.SYNOPSIS
  Gleanash 릴리스 빌드: 웹 UI를 내장한 Tauri 데스크톱 앱(dist\windows\gleanash.exe)과 웹 앱(web\dist).

.DESCRIPTION
  릴레이 주소와 웹 앱 주소를 받아 두 앱에 넣어 빌드하고, 빠른 검사를 돌리고,
  relay\wrangler.toml 의 ALLOWED_ORIGINS 와 맞는지 확인한 뒤 다음에 할 일을 알려 준다.
  로그인, 배포, 업로드는 하지 않는다 (cargo / npm 이 의존성을 받는 것 말고는 네트워크를 쓰지 않는다).

  주소가 들어가는 곳 (각각 한 곳):
    - 릴레이 주소 (wss://…)      : 이 스크립트의 -Relay  → 웹 앱 기본값과 데스크톱 기본값 (웹 CSP는 이제 어떤 wss: 도 허용하므로 여기에 들어가지 않음)
    - 웹 앱 주소 (https://…)     : 이 스크립트의 -WebOrigin → 데스크톱이 보여 주는 QR 코드 / 연결 링크
    - 릴레이가 허용하는 웹 주소  : relay\wrangler.toml 의 ALLOWED_ORIGINS (이 스크립트가 -WebOrigin 과 비교)

.PARAMETER Relay
  릴레이 주소, 예: wss://gleanash-relay.myname.workers.dev  (비우면 오프라인 빌드)

.PARAMETER WebOrigin
  웹 앱 주소, 예: https://gleanash.pages.dev  (비우면 https://gleanash.pages.dev)

.PARAMETER Seq
  업데이트 릴리스 번호(정수, 릴리스마다 1씩 커짐). -UpdateUrl 과 함께 주거나 함께 생략한다.
  주면 exe 에 GLEANASH_RELEASE_SEQ 로 들어가고, 서명 전 매니페스트와 버전 붙은 exe 가 만들어진다.
  dist\windows\last-seq.txt 의 번호보다 작거나 같으면 멈춘다.

.PARAMETER UpdateUrl
  업데이트 매니페스트 주소, 예: https://dl.example.com/windows/stable.json  (https, 경로 포함, 포트 없음)
  exe 에 GLEANASH_UPDATE_URL 로 들어간다. exe 주소는 이 주소의 폴더 + <버전>-<번호>/gleanash.exe.

.PARAMETER Notes
  업데이트 노트 Markdown 파일. '## ko', '## en', '## ja', '## zh' 제목으로 언어를 나눈다 (-Seq 와 함께).

.PARAMETER Channel
  업데이트 채널 (기본 stable).

.PARAMETER Rollout
  처음 받는 사용자 비율 0-100 (기본 100). 새 릴리스는 10 으로 시작하기를 권한다 (docs/DESKTOP_UPDATE.md 5-4).

.PARAMETER SkipChecks
  빠른 검사를 건너뛴다.

.EXAMPLE
  .\packaging\build-release.ps1 -Relay wss://gleanash-relay.myname.workers.dev -WebOrigin https://gleanash.pages.dev

.EXAMPLE
  .\packaging\build-release.ps1 -Relay wss://gleanash-relay.myname.workers.dev -WebOrigin https://gleanash.pages.dev `
    -Seq 12 -UpdateUrl https://dl.example.com/windows/stable.json -Notes notes\0.2.0.md -Rollout 10
  (업데이트 릴리스: 서명 전 매니페스트 dist\windows\release\stable.json.unsigned 까지 만든다. 서명과 올리기는 직접 한다)

.EXAMPLE
  .\packaging\build-release.ps1
  (주소 없이: 로컬/오프라인 빌드)
#>
param(
  [string]$Relay = "",
  [string]$WebOrigin = "",
  [string]$Seq = "",
  [string]$UpdateUrl = "",
  [string]$Notes = "",
  [ValidatePattern('^[A-Za-z0-9._-]{1,32}$')][string]$Channel = "stable",
  [ValidateRange(0, 100)][int]$Rollout = 100,
  [switch]$SkipChecks
)

$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $PSScriptRoot
$DefaultWebOrigin = "https://gleanash.pages.dev"   # src/sync.rs WEB_ORIGIN_PLACEHOLDER
$warnings = New-Object System.Collections.Generic.List[string]

function Say($text) { Write-Host $text }
function Step($text) { Write-Host ""; Write-Host "== $text" -ForegroundColor Cyan }
function Warn($text) { $script:warnings.Add($text); Write-Host "주의: $text" -ForegroundColor Yellow }
function Fail($text) { Write-Host "실패: $text" -ForegroundColor Red; exit 1 }
function Run($exe, [string[]]$argList, $what) {
  & $exe @argList
  if ($LASTEXITCODE -ne 0) { Fail "$what (종료 코드 $LASTEXITCODE)" }
}

# ---------------------------------------------------------------- addresses
$Relay = $Relay.Trim().TrimEnd("/")
$WebOrigin = $WebOrigin.Trim().TrimEnd("/")
if ($Relay -match '^https?://') { Fail "릴레이 주소는 https:// 가 아니라 wss:// 로 시작합니다. 예: $($Relay -replace '^https?://', 'wss://')" }
if ($Relay -and $Relay -notmatch '^wss://[A-Za-z0-9.-]+(:\d+)?$' -and $Relay -notmatch '^ws://(127\.0\.0\.1|localhost)(:\d+)?$') {
  Fail "릴레이 주소가 이상합니다: '$Relay'. 'wss://호스트' 꼴이어야 하고 경로(/…)는 없습니다."
}
if ($Relay -like "ws://*") { Warn "ws:// 릴레이는 이 컴퓨터 안에서 시험할 때만 씁니다. 배포용이 아닙니다." }
if (-not $WebOrigin) { $WebOrigin = $DefaultWebOrigin; $webGiven = $false } else { $webGiven = $true }
if ($WebOrigin -notmatch '^https://[A-Za-z0-9.-]+(:\d+)?$' -and $WebOrigin -notmatch '^http://(127\.0\.0\.1|localhost)(:\d+)?$') {
  Fail "웹 앱 주소가 이상합니다: '$WebOrigin'. 'https://호스트' 꼴이어야 하고 경로(/…)는 없습니다."
}

Step "주소"
if ($Relay) { Say "  릴레이      : $Relay" } else { Say "  릴레이      : (없음 — 오프라인 빌드: 기기 추가와 동기화가 꺼진 채로 만들어집니다)" }
Say "  웹 앱 주소  : $WebOrigin$(if (-not $webGiven) { '  (기본값)' })"

# ---------------------------------------------------------------- update release (docs/DESKTOP_UPDATE.md 5)
$Seq = $Seq.Trim()
$UpdateUrl = $UpdateUrl.Trim()
$distDir = Join-Path $Root "dist\windows"
$releaseDir = Join-Path $distDir "release"
$lastSeqFile = Join-Path $distDir "last-seq.txt"
$isRelease = [bool]($Seq -and $UpdateUrl)
if ([bool]$Seq -ne [bool]$UpdateUrl) { Fail "-Seq 와 -UpdateUrl 은 함께 주거나 함께 생략해야 합니다 (하나만 있으면 업데이트가 되지 않는 빌드가 조용히 만들어집니다)." }
if (-not $isRelease) {
  foreach ($n in @("Notes", "Channel", "Rollout")) {
    if ($PSBoundParameters.ContainsKey($n)) { Fail "-$n 은 -Seq 와 -UpdateUrl 을 함께 줄 때만 씁니다." }
  }
}
$manifestHost = ""; $manifestLeaf = ""; $urlDir = ""; $seqNum = [int64]0; $lastSeq = [int64]0
if ($isRelease) {
  if ($Seq -notmatch '^[1-9][0-9]{0,15}$') { Fail "-Seq 는 1 이상의 정수여야 합니다: '$Seq'" }
  $seqNum = [int64]$Seq
  $um = [regex]::Match($UpdateUrl, '^https://([A-Za-z0-9.-]+)(/[A-Za-z0-9._~%/-]*[A-Za-z0-9._~%-])$')
  if (-not $um.Success) { Fail "-UpdateUrl 이 이상합니다: '$UpdateUrl'. 'https://호스트/경로/stable.json' 꼴이어야 합니다 (경로 필요, 포트·사용자·?·# 없음)." }
  $manifestHost = $um.Groups[1].Value.ToLower()
  if ($manifestHost -match '^[0-9.]+$' -or $manifestHost -match '(^|\.)(\.|-)|(\.|-)(\.|$)') { Fail "-UpdateUrl 의 호스트 '$manifestHost' 는 IP 주소나 이상한 이름일 수 없습니다." }
  $manifestLeaf = $UpdateUrl.Substring($UpdateUrl.LastIndexOf("/") + 1)
  $urlDir = $UpdateUrl.Substring(0, $UpdateUrl.LastIndexOf("/") + 1)
  if ($Notes -and -not (Test-Path -LiteralPath $Notes -PathType Leaf)) { Fail "-Notes 파일이 없습니다: $Notes" }
  if (Test-Path -LiteralPath $lastSeqFile) {
    $lastText = (Get-Content -Raw -LiteralPath $lastSeqFile).Trim()
    if ($lastText -notmatch '^[0-9]{1,16}$') { Fail "$lastSeqFile 의 내용이 정수가 아닙니다: '$lastText'" }
    $lastSeq = [int64]$lastText
  }
  if ($seqNum -le $lastSeq) { Fail "-Seq $seqNum 는 지난 릴리스 번호 $lastSeq 보다 커야 합니다 (dist\windows\last-seq.txt). 같은 번호를 다시 쓰지 마세요: 이미 올린 번호의 파일을 바꾸면 앱이 거절합니다. 다음 번호는 $($lastSeq + 1) 입니다." }
  # The trusted keys and hosts the app is built with.
  $trust = Get-Content -Raw -Encoding UTF8 (Join-Path $Root "packaging\update-keys.json") | ConvertFrom-Json
  $trustKeys = @($trust.keys)
  $trustHosts = @($trust.hosts | ForEach-Object { "$_".ToLower() })
  if ($trustKeys.Count -eq 0) { Warn "업데이트 키가 아직 없습니다: U7 절차 (docs/DESKTOP_UPDATE.md 6). packaging\update-keys.json 의 keys 가 비어 있어 이 빌드는 업데이트를 하지 않습니다." }
  if ($trustHosts -notcontains $manifestHost) { Warn "-UpdateUrl 의 호스트 '$manifestHost' 가 packaging\update-keys.json 의 hosts 에 없습니다 ($(if ($trustHosts.Count) { $trustHosts -join ', ' } else { '비어 있음' })). 앱은 이 호스트의 업데이트를 받지 않습니다." }
} else {
  Warn "-Seq 와 -UpdateUrl 이 없어서 이 빌드는 업데이트를 하지 않습니다 (손으로 exe 를 바꿔야 합니다). 서명 전 매니페스트도 만들지 않습니다."
}
if ($isRelease) {
  Step "업데이트 릴리스"
  Say "  번호        : $seqNum  (지난 릴리스 $lastSeq)"
  Say "  매니페스트  : $UpdateUrl  (채널 $Channel, 처음 받는 비율 $Rollout%)"
  if ($Notes) { Say "  노트        : $Notes" }
}

# ---------------------------------------------------------------- only committed sources
# A release is the commit it names: nothing uncommitted or untracked (ignored files aside) goes into it.
Step "작업 트리"
if (-not (Get-Command git -ErrorAction SilentlyContinue)) { Fail "git 이 없습니다." }
$changes = @(git -C $Root status --porcelain --untracked-files=normal)
if ($LASTEXITCODE -ne 0) { Fail "git status 를 읽지 못했습니다 (저장소 안에서 실행해야 합니다)." }
if ($changes.Count) {
  foreach ($c in ($changes | Select-Object -First 15)) { Say "  $c" }
  Fail "커밋 안 된 변경이 $($changes.Count)개 있습니다. 커밋하거나 치운 뒤 다시 실행하세요 (릴리스는 커밋된 소스로만 만듭니다)."
}
Say "  깨끗함"

# ---------------------------------------------------------------- cross-check with relay/wrangler.toml
$toml = Get-Content -Raw -Encoding UTF8 (Join-Path $Root "relay\wrangler.toml")
$origins = @()
$m = [regex]::Match($toml, '(?m)^\s*ALLOWED_ORIGINS\s*=\s*"([^"]*)"')
if ($m.Success) { $origins = $m.Groups[1].Value.Split(",") | ForEach-Object { $_.Trim() } | Where-Object { $_ } }
$workerName = ([regex]::Match($toml, '(?m)^\s*name\s*=\s*"([^"]+)"')).Groups[1].Value
$route = ([regex]::Match($toml, '(?m)^\s*routes\s*=\s*\[\s*\{\s*pattern\s*=\s*"([^"]+)"')).Groups[1].Value
Step "relay\wrangler.toml 과 맞춰 보기"
Say "  ALLOWED_ORIGINS : $($origins -join ', ')"
if ($Relay -and -not ($Relay -like "ws://*")) {
  if ($origins | Where-Object { $_ -match 'REPLACE-ME' }) {
    Warn "relay\wrangler.toml 의 ALLOWED_ORIGINS 가 아직 REPLACE-ME 입니다. '$WebOrigin' 으로 바꾸고 릴레이를 다시 배포하세요."
  } elseif ($origins -notcontains $WebOrigin -and $origins -notcontains "*") {
    Warn "웹 앱 주소 '$WebOrigin' 이 ALLOWED_ORIGINS 에 없습니다. 이대로면 브라우저/폰이 릴레이에 접속하지 못합니다. wrangler.toml 에 넣고 'npx wrangler deploy' 를 다시 하세요."
  }
  $relayHost = ($Relay -replace '^wss://', '') -replace ':\d+$', ''
  $okHost = ($route -and $relayHost -eq $route) -or ($relayHost -like "$workerName.*.workers.dev")
  if (-not $okHost) {
    $expect = "$workerName.<계정 이름>.workers.dev"
    if ($route) { $expect = "$route 또는 $expect" }
    Warn "릴레이 주소의 호스트 '$relayHost' 가 wrangler.toml 과 맞지 않아 보입니다 (예상: $expect). 'npx wrangler deploy' 가 알려 준 주소를 wss:// 로 쓰세요."
  }
}
if ($origins -contains "*") { Warn "ALLOWED_ORIGINS 가 '*' 입니다. 아무 웹사이트에서나 릴레이에 접속할 수 있습니다. 웹 앱 주소만 넣으세요." }

# ---------------------------------------------------------------- tools
Step "도구"
foreach ($t in @("cargo", "node", "rustup")) {
  if (-not (Get-Command $t -ErrorAction SilentlyContinue)) { Fail "$t 가 없습니다." }
}
Say "  $(cargo --version)"
Say "  node $(node --version)"
$nodeMajor = [int]((node --version).TrimStart("v").Split(".")[0])
if ($nodeMajor -lt 18) { Fail "Node 18 이상이 필요합니다 (지금 $(node --version))." }
if (-not ((rustup target list --installed) -contains "wasm32-unknown-unknown")) {
  Say "  wasm32-unknown-unknown 타깃을 설치합니다 (한 번만)"
  Run "rustup" @("target", "add", "wasm32-unknown-unknown") "rustup target add"
}

Push-Location $Root
try {
  # ---------------------------------------------------------------- web app
  Step "웹 앱 빌드 (web\dist, core.wasm 포함)"
  $webArgs = @("web/build.mjs", "--locked")
  if ($Relay) { $webArgs += "--relay=$Relay" }
  $out = & node @webArgs
  if ($LASTEXITCODE -ne 0) { Fail "웹 앱 빌드" }
  Say "  $out"
  $webVersion = (Get-Content -Raw (Join-Path $Root "web\dist\version.json") | ConvertFrom-Json).version
  $headers = Get-Content -Raw (Join-Path $Root "web\dist\_headers")
  # exactly 'self' wss: https: (a ws://127.0.0.1 test relay goes before https:, for local builds only)
  if ($headers -notmatch "connect-src 'self' wss:( ws://[^ ;]+)? https:;") { Fail "web\dist\_headers 의 connect-src 가 'self' wss: https: 가 아닙니다" }

  # ---------------------------------------------------------------- quick checks
  if (-not $SkipChecks) {
    Step "빠른 검사"
    Run "node" @("web/tests/qr_unit.mjs") "QR 검사"
    Run "node" @("web/tests/net_unit.mjs") "전송 검사"
    Run "node" @("web/tests/core_unit.mjs") "core.wasm 검사"
    Run "cargo" @("test", "--locked", "--quiet", "-p", "gleanash", "--lib", "i18n::") "번역 검사"
  }

  # ---------------------------------------------------------------- desktop app
  Step "데스크톱 앱 빌드 (release)"
  $saved = @{ R = $env:GLEANASH_RELAY; W = $env:GLEANASH_WEB_ORIGIN; S = $env:GLEANASH_RELEASE_SEQ; U = $env:GLEANASH_UPDATE_URL }
  try {
    # An empty variable would be baked in as "" (no web address): leave it unset for the default.
    if ($Relay) { $env:GLEANASH_RELAY = $Relay } else { Remove-Item Env:GLEANASH_RELAY -ErrorAction SilentlyContinue }
    $env:GLEANASH_WEB_ORIGIN = $WebOrigin
    # Both or neither: a build with one of them does not update. Never inherit them from the shell.
    if ($isRelease) { $env:GLEANASH_RELEASE_SEQ = "$seqNum"; $env:GLEANASH_UPDATE_URL = $UpdateUrl } else { Remove-Item Env:GLEANASH_RELEASE_SEQ -ErrorAction SilentlyContinue; Remove-Item Env:GLEANASH_UPDATE_URL -ErrorAction SilentlyContinue }
    Run "cargo" @("build", "--locked", "--release", "-p", "gleanash-desktop") "Tauri 데스크톱 빌드"
  } finally {
    if ($null -ne $saved.R) { $env:GLEANASH_RELAY = $saved.R } else { Remove-Item Env:GLEANASH_RELAY -ErrorAction SilentlyContinue }
    if ($null -ne $saved.W) { $env:GLEANASH_WEB_ORIGIN = $saved.W } else { Remove-Item Env:GLEANASH_WEB_ORIGIN -ErrorAction SilentlyContinue }
    if ($null -ne $saved.S) { $env:GLEANASH_RELEASE_SEQ = $saved.S } else { Remove-Item Env:GLEANASH_RELEASE_SEQ -ErrorAction SilentlyContinue }
    if ($null -ne $saved.U) { $env:GLEANASH_UPDATE_URL = $saved.U } else { Remove-Item Env:GLEANASH_UPDATE_URL -ErrorAction SilentlyContinue }
  }
  $exe = Join-Path $Root "target\release\gleanash-desktop.exe"
  # No test hooks in what goes out (they are compiled out without the `test-hooks` feature).
  $text = [System.Text.Encoding]::ASCII.GetString([System.IO.File]::ReadAllBytes($exe))
  if ($text.Contains("GLEANASH_TEST_")) { Fail "빌드된 데스크톱 앱에 시험용 환경 변수(GLEANASH_TEST_*)를 읽는 코드가 있습니다. 릴리스에는 test-hooks feature 와 debug-assertions 가 없어야 합니다." }
  # The two addresses really are in the program (they are plain strings in it).
  if ($Relay -and -not $text.Contains($Relay)) { Fail "빌드된 데스크톱 앱에 릴레이 주소가 없습니다" }
  if (-not $text.Contains($WebOrigin)) { Fail "빌드된 데스크톱 앱에 웹 앱 주소가 없습니다" }
  # The update address is a plain string in the program too. (The number is baked as a digit
  # string among thousands of others: it cannot be searched for. The address proves the same
  # build saw both variables.)
  if ($isRelease -and -not $text.Contains($UpdateUrl)) { Fail "빌드된 데스크톱 앱에 업데이트 주소가 없습니다. 앱이 GLEANASH_UPDATE_URL 을 option_env! 로 읽어야 합니다 (U3: src/update.rs)." }
  New-Item -ItemType Directory -Force $distDir | Out-Null
  Copy-Item -Force $exe (Join-Path $distDir "gleanash.exe")
  $hash = (Get-FileHash -Algorithm SHA256 (Join-Path $distDir "gleanash.exe")).Hash.ToLower()
  $oldBeta = Join-Path $distDir "gleanash-desktop.exe"
  if (Test-Path -LiteralPath $oldBeta) { Remove-Item -LiteralPath $oldBeta -Force }
  $cargoVersion = ([regex]::Match((Get-Content -Raw (Join-Path $Root "desktop-tauri\Cargo.toml")), '(?ms)^\[package\].*?^version\s*=\s*"([^"]+)"')).Groups[1].Value

  # ---------------------------------------------------------------- update release files
  $updateInfo = @("update       : (없음 — -Seq 와 -UpdateUrl 없이 만든 빌드: 업데이트를 하지 않음)")
  $versionedExe = ""; $unsignedPath = ""; $manifestHash = ""; $exeUrl = ""; $appVersion = ""; $signTool = ""
  if ($isRelease) {
    Step "업데이트 매니페스트 (서명 전)"
    # The version the app reports (src/control.rs Hello: CARGO_PKG_VERSION of the root crate).
    $appVersion = ([regex]::Match((Get-Content -Raw (Join-Path $Root "Cargo.toml")), '(?ms)^\[package\].*?^version\s*=\s*"([^"]+)"')).Groups[1].Value
    if (-not $appVersion) { Fail "루트 Cargo.toml 에서 버전을 읽지 못했습니다" }
    Run "cargo" @("build", "--locked", "--release", "-p", "release-sign") "release-sign 도구 빌드"
    $signTool = Join-Path $Root "target\release\release-sign.exe"
    # Only this release's files stay here: the sign tool finds the exe next to the manifest, so there must be one.
    New-Item -ItemType Directory -Force $releaseDir | Out-Null
    Get-ChildItem -LiteralPath $releaseDir -File | Where-Object { $_.Extension -in @(".exe", ".json", ".unsigned") } | Remove-Item -Force
    $versionedExe = Join-Path $releaseDir "gleanash-$appVersion-$seqNum.exe"
    Copy-Item -Force $exe $versionedExe
    $unsignedPath = Join-Path $releaseDir "$manifestLeaf.unsigned"
    $exeUrl = "$urlDir$appVersion-$seqNum/gleanash.exe"
    $mArgs = @("manifest", "--exe", $versionedExe, "--seq", "$seqNum", "--version", $appVersion, "--url", $exeUrl, "--rollout", "$Rollout", "--channel", $Channel, "--out", $unsignedPath)
    if ($Notes) { $mArgs += @("--notes", (Resolve-Path -LiteralPath $Notes).Path) }
    Run $signTool $mArgs "매니페스트 만들기 (release-sign manifest)"
    $manifestHash = (Get-FileHash -Algorithm SHA256 $unsignedPath).Hash.ToLower()
    $updateInfo = @(
      "update seq   : $seqNum  (채널 $Channel, 처음 받는 비율 $Rollout%)",
      "update url   : $UpdateUrl",
      "exe url      : $exeUrl",
      "app version  : $appVersion",
      "manifest     : $manifestLeaf.unsigned (서명 전) SHA-256 $manifestHash"
    )
  }
  $commit = (git -C $Root rev-parse --short HEAD)
  $info = @(
    "Gleanash $cargoVersion — $(Get-Date -Format 'yyyy-MM-dd HH:mm')",
    "commit       : $commit",
    "relay        : $(if ($Relay) { $Relay } else { '(없음, 오프라인)' })",
    "web origin   : $WebOrigin",
    "web build    : $webVersion",
    "gleanash.exe SHA-256: $hash"
  ) + $updateInfo
  Set-Content -Encoding UTF8 (Join-Path $distDir "BUILD-INFO.txt") $info
  # Last, so a failed run does not use the number up.
  if ($isRelease) { Set-Content -Encoding ASCII -LiteralPath $lastSeqFile "$seqNum" }
} finally {
  Pop-Location
}

# ---------------------------------------------------------------- what next
Step "완료"
Say "  데스크톱 앱 : dist\windows\gleanash.exe  (SHA-256 $hash)"
Say "  웹 앱       : web\dist  (빌드 $webVersion)"
Say "  기록        : dist\windows\BUILD-INFO.txt"
if ($isRelease) {
  Say "  업데이트    : dist\windows\release\$(Split-Path -Leaf $versionedExe)  +  $manifestLeaf.unsigned  (번호 $seqNum, 서명 전)"
}
Step "다음에 할 일"
if (-not $Relay) {
  Say "  주소 없이 만든 로컬/오프라인 빌드입니다. 이 컴퓨터 혼자서는 모두 동작하지만 다른 기기와 연결되지 않습니다."
  Say "  배포용은 릴레이와 웹 앱 주소를 넣어 다시 실행하세요:"
  Say "    .\packaging\build-release.ps1 -Relay wss://gleanash-relay.<계정>.workers.dev -WebOrigin https://<프로젝트>.pages.dev"
} else {
  $project = "<Pages 프로젝트 이름>"
  if ($WebOrigin -match '^https://([a-z0-9-]+)\.pages\.dev$') { $project = $Matches[1] }
  Say "  1. 웹 앱 올리기:"
  Say "       cd relay"
  Say "       npx wrangler --cwd .. pages deploy web\dist --project-name $project --branch main --commit-dirty=true"
  Say "       cd .."
  Say "     확인: 브라우저로 $WebOrigin/version.json 을 열면 $webVersion"
  Say "  2. 릴레이가 이 웹 주소를 허용하는지: relay\wrangler.toml 의 ALLOWED_ORIGINS = `"$WebOrigin`""
  Say "  3. dist\windows\gleanash.exe 를 쓸 컴퓨터에 복사해서 실행"
}
if ($isRelease) {
  $rel = "dist\windows\release"
  $exeName = Split-Path -Leaf $versionedExe
  $urlPath = ([regex]::Match($UpdateUrl, '^https://[^/]+/(.*)$')).Groups[1].Value
  $exePath = ([regex]::Match($exeUrl, '^https://[^/]+/(.*)$')).Groups[1].Value
  $bucket = "gleanash-updates"   # docs/DESKTOP_UPDATE.md 5-1: your R2 bucket's name
  # Fixed "latest" copy for a website download link: <manifest folder>/gleanash.exe (docs/DESKTOP_UPDATE.md 5-1).
  $aliasPath = ([regex]::Match($urlPath, '^(.*/)?')).Value + "gleanash.exe"
  $aliasUrl = ([regex]::Match($UpdateUrl, '^(https://[^/]+/(?:.*/)?)')).Groups[1].Value + "gleanash.exe"
  Step "업데이트 올리기 (서명과 올리기는 직접 합니다: 이 스크립트는 키를 다루지 않고 아무것도 올리지 않습니다)"
  Say "  1. 서명 (USB 의 키; 비밀번호를 묻습니다. 서명 뒤 공개 키와 exe 해시를 다시 확인합니다):"
  Say "       .\target\release\release-sign.exe sign --key <USB 경로>\gleanash-update-k1.key $rel\$manifestLeaf.unsigned"
  Say "     -> $rel\$manifestLeaf 이 생깁니다. (예비 키 K2 는 평소 릴리스에 쓰지 않습니다. K1 이 유출·분실됐을 때만: docs/DESKTOP_UPDATE.md 1-2)"
  Say "  2. 올리기 (exe 먼저, 매니페스트 나중: 순서가 바뀌면 앱이 없는 파일을 받으려 합니다). R2 라면:"
  Say "       cd relay"
  Say "       npx wrangler r2 object put $bucket/$exePath --file ..\$rel\$exeName --remote"
  if ($Rollout -ge 100) {
    Say "       npx wrangler r2 object put $bucket/$aliasPath --file ..\$rel\$exeName --cache-control `"no-cache`" --content-disposition `"attachment; filename=gleanash.exe`" --remote"
  }
  Say "       npx wrangler r2 object put $bucket/$urlPath --file ..\$rel\$manifestLeaf --cache-control `"no-cache`" --remote"
  Say "       cd .."
  if ($Rollout -ge 100) {
    Say "     (가운데 줄은 웹사이트 내려받기 링크용 고정 주소 $aliasUrl 의 사본입니다: 같은 exe 파일이고 앱 업데이트 경로와 무관합니다. docs/DESKTOP_UPDATE.md 5-1)"
  } else {
    Say "     (웹사이트 내려받기 링크용 고정 주소 $aliasUrl 의 사본은 비율이 100 이 된 뒤 아래 4 에서 올립니다.)"
  }
  Say "     (버킷 이름 '$bucket' 은 예시입니다. GitHub Releases 를 쓰면 gh release 로 같은 순서로 올립니다.)"
  Say "  3. 확인:"
  Say "       .\target\release\release-sign.exe verify $rel\$manifestLeaf --exe $rel\$exeName"
  Say "       curl.exe -sI $UpdateUrl     (Cache-Control: no-cache 가 보여야 합니다)"
  Say "       curl.exe -s $UpdateUrl -o `$env:TEMP\check.json; .\target\release\release-sign.exe verify `$env:TEMP\check.json --exe $rel\$exeName"
  Say "       curl.exe -sIL $aliasUrl     (고정 주소 사본: 200 과 Content-Length 가 exe 크기와 같아야 합니다)"
  Say "     앱 쪽 확인은 U3 의 'gleanash.exe --check-update $UpdateUrl' 과 설정의 [지금 확인] 입니다."
  if ($Rollout -lt 100) {
    Say "  4. 하루쯤 본 뒤 모두에게: 같은 번호로 비율만 올려 다시 서명하고 매니페스트만 다시 올립니다 (exe 는 그대로):"
    Say "       .\target\release\release-sign.exe manifest --exe $rel\$exeName --seq $seqNum --version $appVersion --url $exeUrl --channel $Channel --rollout 100$(if ($Notes) { " --notes $Notes" }) --out $rel\$manifestLeaf.unsigned"
    Say "     그다음 1 의 서명, 그리고 고정 주소 사본(exe 와 매니페스트 사이)과 매니페스트 올리기:"
    Say "       cd relay"
    Say "       npx wrangler r2 object put $bucket/$aliasPath --file ..\$rel\$exeName --cache-control `"no-cache`" --content-disposition `"attachment; filename=gleanash.exe`" --remote"
    Say "       npx wrangler r2 object put $bucket/$urlPath --file ..\$rel\$manifestLeaf --cache-control `"no-cache`" --remote"
    Say "       cd .."
    Say "     (다시 만든 매니페스트의 issued 는 앞 것보다 늦어야 합니다: 앱은 같은 번호의 더 이른 매니페스트를 되돌려 낸 것으로 보고 거절합니다.)"
  } else {
    Say "  (비율을 $Rollout% 로 바로 내보냈습니다. 새 릴리스는 -Rollout 10 으로 시작해 하루 보고 100 으로 올리기를 권합니다: docs/DESKTOP_UPDATE.md 5-4)"
  }
  Say "  문제가 보이면 같은 번호로 --rollout 0 매니페스트를 서명해 올려 멈춥니다. 되돌리기는 옛 커밋을 더 큰 -Seq 로 다시 빌드해 냅니다 (5-4)."
}
if ($warnings.Count) {
  Write-Host ""
  Write-Host "주의 $($warnings.Count)개 — 위 내용을 확인하세요:" -ForegroundColor Yellow
  foreach ($w in $warnings) { Write-Host "  - $w" -ForegroundColor Yellow }
}
