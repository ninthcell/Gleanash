#!/usr/bin/env bash
# rx: run a command on renderpc against this worktree's current files.
#
#   tools/rx [options] [--] <command...>     run (remote shell: Git Bash)
#   tools/rx status                          seats, load, what runs and what waits (place in line, expected time)
#   tools/rx stats [hours]                   waits, load and sweep failures of the finished runs (default 24 h)
#   tools/rx kill [name]                     stop a run and everything it started
#   tools/rx drop [name]                     delete that name's worktree on renderpc (target/ too)
#
# Options:
#   --as NAME        remote worktree name (default: this worktree's directory name)
#   --get PATH       after the run (also on failure) copy PATH (file or directory,
#                    relative to the worktree) back to the same place here; repeatable
#   --timeout MIN    kill the run after MIN minutes (default 60)
#   --light          take no seat (quick commands: git, a single unit test)
#                    (otherwise: a command that has lately ended within 2 minutes goes to the quick
#                    lane, the rest to the heavy seats: 2 or 3 at a time, the 3rd only while
#                    the machine has room; shortest expected first, waiting counts)
#   --shell pwsh     run the command with PowerShell 7 instead of Git Bash
#   --no-cache       no sccache for this run (incremental builds instead)
#   --lock-wait SEC  how long to wait for the name's previous run / a seat (3600)
#
# What it does: snapshots the working tree as it is (tracked, modified and
# untracked-but-not-ignored files; not .claude/ or verify/.lake) into a commit
# through a temporary index - the real index, HEAD and the stash are not
# touched - pushes it to refs/rx/NAME on the remote `renderpc`
# (<root>/repo.git), checks it out into <root>/wt/NAME (ignored
# build outputs stay warm; files deleted here disappear there), and runs the
# command there with output streamed back and its exit code returned.
# Environment there: RX=1, RX_NAME, RX_PORT_BASE..RX_PORT_END (1000 ports of
# this name only; pass them to the tests' --port), RX_JOBS, TEMP/TMP of the
# name, GLEANASH_APPDATA set to a throwaway folder, sccache for rustc.
# <root> is the line in tools/rx-root.txt (RX_ROOT overrides it).
# Before a run, the least recently used copies are dropped while all of them are
# over wtQuotaGB or the drive has under minFreeGB free (<root>/rx.json).
set -euo pipefail

HOST=${RX_HOST:-renderpc}
# The root on renderpc: one place for it (tools/rx-root.txt), RX_ROOT overrides.
REMOTE_ROOT=${RX_ROOT:-$(tr -d '\r\n' < "$(dirname "$0")/rx-root.txt")}
REMOTE_ROOT=${REMOTE_ROOT//\\//}
SSH=(ssh -o BatchMode=yes -o LogLevel=ERROR)
# On renderpc itself: no ssh to itself. The runner starts here, in this
# session (so a GUI test gets the desktop), and the snapshot goes straight
# into the bare repository.
LOCAL=0; [ "$(printf '%s' "$HOST" | tr a-z A-Z)" = "$(hostname | tr a-z A-Z)" ] && LOCAL=1

die() { echo "rx: $*" >&2; exit 64; }
b64() { printf '%s' "$1" | base64 -w0; }

# The bootstrap: load the runner from the snapshot (or the last one seen) and
# run it with RX_ARGS. Only base64 crosses the shell quoting on the remote side.
remote() { # remote <sha-or-empty> key=value...
  local sha=$1; shift
  local args="" kv
  for kv in "$@"; do args+="${kv%%=*}=$(b64 "${kv#*=}");"; done
  local boot
  boot=$(cat <<EOF
\$ErrorActionPreference='Stop'; \$env:RX_ARGS='$args'; \$r=[IO.Path]::GetFullPath('$REMOTE_ROOT'); \$env:RX_ROOT=\$r
New-Item -ItemType Directory -Force "\$r\\bin" | Out-Null
\$f = "\$r\\bin\\rx-runner2.ps1"
\$s = \$null
# A branch from before tools/rx or its root setting has no runner that fits: use the last one seen.
# (Runners from before ticket version 2 are kept apart, in rx-runner.ps1: \`status\` stays the new one.)
if ('$sha') { \$s = (git --git-dir="\$r\\repo.git" show '$sha:tools/rx-remote.ps1' 2>\$null) -join "\`n" }
if (\$s -and \$s.Contains('RX_ROOT')) { if (-not \$s.Contains('quickq')) { \$f = "\$r\\bin\\rx-runner.ps1" }; \$t = "\$f.\$PID"; Set-Content -Encoding utf8 \$t \$s; Move-Item -Force \$t \$f } else { if (-not (Test-Path \$f)) { \$f = "\$r\\bin\\rx-runner.ps1" }; \$s = Get-Content -Raw \$f }
& ([scriptblock]::Create(\$s)); exit \$LASTEXITCODE
EOF
)
  local line="\$b='$(b64 "$boot")'; iex ([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String(\$b)))"
  # (Locally as a plain -Command too: `rx kill` finds runners by `$b='...'` on a pwsh command line.)
  if [ "$LOCAL" = 1 ]; then MSYS2_ARG_CONV_EXCL='*' pwsh -NoProfile -NonInteractive -Command "$line"
  else "${SSH[@]}" "$HOST" "$line"; fi
}

root=$(git rev-parse --show-toplevel 2>/dev/null) || die "not inside a git worktree"
name=$(basename "$root")
gets=(); timeout=60; heavy=1; shell=bash; nocache=0; lockwait=3600

case "${1:-}" in
  status) remote "" op=status; exit ;;
  stats) remote "" op=stats hours="${2:-24}"; exit ;;
  kill) remote "" op=kill name="${2:-$name}"; exit ;;
  drop) remote "" op=drop name="${2:-$name}"; exit ;;
  ""|-h|--help) sed -n '2,36p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
esac

while [ $# -gt 0 ]; do
  case "$1" in
    --as) name=$2; shift 2 ;;
    --get) gets+=("$2"); shift 2 ;;
    --timeout) timeout=$2; shift 2 ;;
    --light) heavy=0; shift ;;
    --shell) shell=$2; shift 2 ;;
    --no-cache) nocache=1; shift ;;
    --lock-wait) lockwait=$2; shift 2 ;;
    --) shift; break ;;
    -*) die "unknown option $1" ;;
    *) break ;;
  esac
done
[ $# -gt 0 ] || die "no command"
[[ "$name" =~ ^[A-Za-z0-9._-]+$ ]] || die "bad name '$name' (use --as)"
# One argument is taken as a command line as is; several are quoted for bash.
if [ $# -eq 1 ]; then cmd=$1; else cmd=$(printf '%q ' "$@"); cmd=${cmd% }; fi

# ---- snapshot (temporary index; the real one is copied first so unchanged
# files are not hashed again)
cd "$root"
tmpidx=$(mktemp "${TMPDIR:-/tmp}/rx-index.XXXXXX"); command -v cygpath >/dev/null && tmpidx=$(cygpath -m "$tmpidx")
trap 'rm -f "$tmpidx" "$tmpidx.lock"' EXIT
realidx=$(git rev-parse --path-format=absolute --git-path index)
[ -f "$realidx" ] && cp "$realidx" "$tmpidx" || rm -f "$tmpidx"
# (.claude/ is ignored on branches since 8e68e66; naming an ignored path makes `git add` fail)
if git check-ignore -q .claude; then GIT_INDEX_FILE=$tmpidx git -c core.safecrlf=false add -A -- .
else GIT_INDEX_FILE=$tmpidx git -c core.safecrlf=false add -A -- . ':(exclude).claude'; fi
tree=$(GIT_INDEX_FILE=$tmpidx git write-tree)
parent=$(git rev-parse -q --verify HEAD || true)
sha=$(GIT_AUTHOR_NAME=rx GIT_AUTHOR_EMAIL=rx@localhost GIT_COMMITTER_NAME=rx GIT_COMMITTER_EMAIL=rx@localhost \
  git commit-tree "$tree" ${parent:+-p "$parent"} -m "rx snapshot of $name")
# (By URL, not through a remote named renderpc, whose URL may name an old root.)
pushto="$HOST:$REMOTE_ROOT/repo.git"; [ "$LOCAL" = 1 ] && pushto="$REMOTE_ROOT/repo.git"
git push -q -f "$pushto" "$sha:refs/rx/$name" 2>&1 | grep -v -i 'post-quantum\|store now\|openssh.com/pq' >&2 || true

# ---- run (Ctrl-C or a kill of this script stops the remote run too: the
# connection alone does not, the remote side only notices when it writes)
set +e
trap 'echo "rx: interrupted, stopping the remote run" >&2; remote "" op=kill name="$name"; exit 130' INT TERM HUP
remote "$sha" op=run name="$name" sha="$sha" cmd="$cmd" shell="$shell" timeout="$timeout" heavy="$heavy" nocache="$nocache" lockwait="$lockwait"
code=$?
set -e

# ---- results back (also after a failure: logs are what one needs then)
for g in "${gets[@]}"; do
  g=${g%/}
  mkdir -p "$(dirname "$root/$g")"
  if [ "$LOCAL" = 1 ]; then cp -r "$REMOTE_ROOT/wt/$name/$g" "$(dirname "$root/$g")/"
  else scp -q -r -o BatchMode=yes -o LogLevel=ERROR "$HOST:$REMOTE_ROOT/wt/$name/$g" "$(dirname "$root/$g")/"; fi \
    && echo "rx: got $g" >&2 || echo "rx: could not get $g" >&2
done
exit $code
