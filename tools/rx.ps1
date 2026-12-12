# rx for PowerShell: the same as tools/rx.sh (read its header), except that the
# remote command runs in PowerShell 7 by default (`-Shell bash` for Git Bash).
#
#   tools\rx.ps1 [-As NAME] [-Get PATH[,PATH]] [-Timeout MIN] [-Light] [-Shell pwsh|bash] [-NoCache] [-LockWait SEC] <command...>
#   tools\rx.ps1 status
#   tools\rx.ps1 stats [hours]
#   tools\rx.ps1 kill [name]
#
# Several words are joined with spaces into one command line; quote it as one
# string when it holds PowerShell syntax that must reach the remote side as is:
#   tools\rx.ps1 'cargo test -p gleanash-core; node web/tests/core_unit.mjs'
[CmdletBinding(PositionalBinding = $false)]
param(
  [string]$As,
  [string[]]$Get = @(),
  [double]$Timeout = 60,
  [switch]$Light,
  [ValidateSet('pwsh', 'bash')][string]$Shell = 'pwsh',
  [switch]$NoCache,
  [int]$LockWait = 3600,
  [Parameter(ValueFromRemainingArguments = $true)][string[]]$Command
)
$ErrorActionPreference = 'Stop'
$HostName = if ($env:RX_HOST) { $env:RX_HOST } else { 'renderpc' }
# The root on renderpc: one place for it (tools/rx-root.txt), RX_ROOT overrides.
$RemoteRoot = (($env:RX_ROOT ? $env:RX_ROOT : (Get-Content -Raw (Join-Path $PSScriptRoot 'rx-root.txt'))).Trim()) -replace '\\', '/'
$sshOpts = @('-o', 'BatchMode=yes', '-o', 'LogLevel=ERROR')
# On renderpc itself: no ssh to itself. The runner starts here, in this
# session (so a GUI test gets the desktop), and the snapshot goes straight
# into the bare repository.
$Local = $HostName -ieq [Environment]::MachineName

function B64([string]$s) { [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($s)) }

# Same bootstrap as rx.sh: only base64 crosses the remote shell.
function Invoke-Remote([string]$sha, [System.Collections.Specialized.OrderedDictionary]$kv) {
  $args1 = ($kv.GetEnumerator() | ForEach-Object { "$($_.Key)=$(B64 ([string]$_.Value));" }) -join ''
  $boot = @"
`$ErrorActionPreference='Stop'; `$env:RX_ARGS='$args1'; `$r=[IO.Path]::GetFullPath('$RemoteRoot'); `$env:RX_ROOT=`$r
New-Item -ItemType Directory -Force "`$r\bin" | Out-Null
`$f = "`$r\bin\rx-runner2.ps1"
`$s = `$null
if ('$sha') { `$s = (git --git-dir="`$r\repo.git" show '${sha}:tools/rx-remote.ps1' 2>`$null) -join "``n" }
if (`$s -and `$s.Contains('RX_ROOT')) { if (-not `$s.Contains('quickq')) { `$f = "`$r\bin\rx-runner.ps1" }; `$t = "`$f.`$PID"; Set-Content -Encoding utf8 `$t `$s; Move-Item -Force `$t `$f } else { if (-not (Test-Path `$f)) { `$f = "`$r\bin\rx-runner.ps1" }; `$s = Get-Content -Raw `$f }
& ([scriptblock]::Create(`$s)); exit `$LASTEXITCODE
"@
  $line = "`$b='$(B64 $boot)'; iex ([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String(`$b)))"
  # (Locally as a plain -Command too: `rx kill` finds runners by `$b='...'` on a pwsh command line.)
  if ($Local) { & pwsh -NoProfile -NonInteractive -Command $line | Out-Host }
  else { & ssh @sshOpts $HostName $line | Out-Host }
  return $LASTEXITCODE
}

$root = (& git rev-parse --show-toplevel 2>$null)
if (-not $root) { Write-Error 'rx: not inside a git worktree'; exit 64 }
$name = if ($As) { $As } else { Split-Path -Leaf $root }

$first = if ($Command) { $Command[0] } else { '' }
if ($first -eq 'status') { exit (Invoke-Remote '' ([ordered]@{ op = 'status' })) }
if ($first -eq 'stats') { $h = if ($Command.Count -gt 1) { $Command[1] } else { '24' }; exit (Invoke-Remote '' ([ordered]@{ op = 'stats'; hours = $h })) }
if ($first -eq 'drop') { $n = if ($Command.Count -gt 1) { $Command[1] } else { $name }; exit (Invoke-Remote '' ([ordered]@{ op = 'drop'; name = $n })) }
if ($first -eq 'kill') { $n = if ($Command.Count -gt 1) { $Command[1] } else { $name }; exit (Invoke-Remote '' ([ordered]@{ op = 'kill'; name = $n })) }
if (-not $Command) { Get-Content $PSCommandPath -TotalCount 11 | ForEach-Object { $_ -replace '^# ?', '' }; exit 0 }
if ($name -notmatch '^[A-Za-z0-9._-]+$') { Write-Error "rx: bad name '$name' (use -As)"; exit 64 }
$cmd = $Command -join ' '

# ---- snapshot through a temporary index (real index, HEAD, stash untouched)
Push-Location $root
try {
  $tmpIdx = [IO.Path]::GetTempFileName()
  $realIdx = (& git rev-parse --path-format=absolute --git-path index)
  if (Test-Path $realIdx) { Copy-Item -Force $realIdx $tmpIdx } else { Remove-Item -Force $tmpIdx }
  $env:GIT_INDEX_FILE = $tmpIdx
  & git -c core.safecrlf=false add -A -- . ':(exclude).claude' 2>$null
  if ($LASTEXITCODE -ne 0) { throw 'rx: git add (temporary index) failed' }
  $tree = (& git write-tree)
  Remove-Item Env:GIT_INDEX_FILE
  $parent = (& git rev-parse -q --verify HEAD 2>$null)
  $env:GIT_AUTHOR_NAME = 'rx'; $env:GIT_AUTHOR_EMAIL = 'rx@localhost'; $env:GIT_COMMITTER_NAME = 'rx'; $env:GIT_COMMITTER_EMAIL = 'rx@localhost'
  $ctArgs = @('commit-tree', $tree, '-m', "rx snapshot of $name"); if ($parent) { $ctArgs += @('-p', $parent) }
  $sha = (& git @ctArgs)
  foreach ($v in 'GIT_AUTHOR_NAME', 'GIT_AUTHOR_EMAIL', 'GIT_COMMITTER_NAME', 'GIT_COMMITTER_EMAIL') { Remove-Item "Env:$v" }
  $pushTo = if ($Local) { "$RemoteRoot/repo.git" } else { "${HostName}:$RemoteRoot/repo.git" }
  & git push -q -f $pushTo "${sha}:refs/rx/$name" 2>&1 | Where-Object { "$_" -notmatch 'post-quantum|store now|openssh.com/pq' } | ForEach-Object { [Console]::Error.WriteLine("$_") }
} finally {
  Remove-Item Env:GIT_INDEX_FILE -ErrorAction SilentlyContinue
  Remove-Item -Force $tmpIdx, "$tmpIdx.lock" -ErrorAction SilentlyContinue
  Pop-Location
}

# ---- run (Ctrl-C stops the remote run too: the dropped connection alone does
# not, the remote side only notices when it writes)
$finished = $false
try {
  $code = Invoke-Remote $sha ([ordered]@{ op = 'run'; name = $name; sha = $sha; cmd = $cmd; shell = $Shell; timeout = $Timeout; heavy = $(if ($Light) { '0' } else { '1' }); nocache = $(if ($NoCache) { '1' } else { '0' }); lockwait = $LockWait })
  $finished = $true
} finally {
  if (-not $finished) { [Console]::Error.WriteLine('rx: interrupted, stopping the remote run'); $null = Invoke-Remote '' ([ordered]@{ op = 'kill'; name = $name }) }
}

# ---- results back, also after a failure
foreach ($g in $Get) {
  $g = $g.TrimEnd('/', '\')
  $dest = Split-Path -Parent (Join-Path $root $g)
  New-Item -ItemType Directory -Force $dest | Out-Null
  if ($Local) {
    $ok = $true
    try { Copy-Item -Recurse -Force "$RemoteRoot/wt/$name/$g" "$dest/" -ErrorAction Stop } catch { $ok = $false }
  } else { & scp -q -r @sshOpts "${HostName}:$RemoteRoot/wt/$name/$g" "$dest/"; $ok = $LASTEXITCODE -eq 0 }
  if ($ok) { [Console]::Error.WriteLine("rx: got $g") } else { [Console]::Error.WriteLine("rx: could not get $g") }
}
exit $code
