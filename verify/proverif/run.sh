#!/bin/sh
# Rerun every ProVerif query of P1-P5 (verify/notes/protocol-pv.md).
#   verify/proverif/run.sh <path to proverif> [log dir]
# Prints each file's RESULT lines and time; exit 1 if a result differs from
# the expected one (same table as run.ps1; per-query timing: run.ps1 -PerQuery).
set -eu
pv=${1:?usage: run.sh <proverif> [logdir]}
logs=${2:-${TMPDIR:-/tmp}/gleanash-pv}
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$logs"
"$pv" -help 2>&1 | head -n 1
bad=0
for spec in "p1_p2:false,false,false,false,true,true,true,true,true,true,true,true,true,true" \
            "p3:false,true,true,true" \
            "p4:false,true,true,true,true,false,true" \
            "p4b:false,false,false,true,false,true,false" \
            "p5:true,true,true,true"; do
  f=${spec%%:*}; want=${spec#*:}
  log="$logs/$f.log"
  t0=$(date +%s.%N 2>/dev/null || date +%s)
  "$pv" -lib "$here/hs" "$here/$f.pv" >"$log" 2>&1 || true
  t1=$(date +%s.%N 2>/dev/null || date +%s)
  res=$(sed 's/\x1b\[[0-9;]*m//g' "$log" | grep '^RESULT [^(]' || true)
  got=$(printf '%s\n' "$res" | sed -n 's/.* is \(true\|false\)\.\{0,1\}$/\1/p; /cannot be proved/s/.*/cannot/p' | paste -sd, -)
  printf '=== %s.pv  (%s s, log %s)\n' "$f" "$(awk "BEGIN { printf \"%.2f\", $t1 - $t0 }")" "$log"
  printf '%s\n' "$res" | sed 's/^/  /'
  if [ "$got" != "$want" ]; then
    echo "  MISMATCH: expected $want, got $got"; bad=$((bad + 1))
  fi
done
if [ "$bad" -ne 0 ]; then echo "FAILED: $bad file(s) differ"; exit 1; fi
echo 'all results as expected'
