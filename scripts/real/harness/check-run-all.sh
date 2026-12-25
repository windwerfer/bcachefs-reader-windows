#!/bin/bash
# SPDX-License-Identifier: GPL-2.0
# The kit for one run on a real PC, end to end here: run-kit.sh's zip, unpacked and made smaller (two rows of damaged
# images), its run-all.ps1 on Linux PowerShell with bcw.exe and the kit's own Python under Wine. A good run is killed
# once and stopped with Ctrl+C once; then a finding that is clean in a second run, a changed file, no space, and a
# program that cannot start, that crashes, that hangs (docs/real-windows-test.md, "The kit for one run").
# usage: scripts/heavy.sh scripts/real/harness/check-run-all.sh WORK BUNDLE
#   WORK    a directory of its own below /var/tmp, replaced; the zip stays in WORK/zip, what was printed in WORK/*.log
#   BUNDLE  made by `scripts/port-tests.sh bundle --hostile`
set -euo pipefail
[[ $# -eq 2 ]] || { echo "usage: check-run-all.sh WORK BUNDLE" >&2; exit 2; }
H=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$H/../../.." && pwd)
work=$(realpath -m -- "$1") bundle=$2
[[ "$work" == /var/tmp/*/* ]] || { echo "check-run-all.sh: $work is not /var/tmp/NAME/..." >&2; exit 2; }
ROWS=(v1.0-empty snapshots)
PWSH=$(command -v pwsh || echo /var/tmp/bcw/pwsh-7.4.22/pwsh)
export PWSH TERM=dumb WINEDEBUG=-all WINEPREFIX=${WINEPREFIX:-/var/tmp/bcw/wineprefix} HARNESS_PART=1
unset TMPDIR  # Wine dies of it

# the person at the PC, whose names must not be in a result
export USERNAME=harnessuser COMPUTERNAME=HARNESSPC SystemRoot=/windows
export USERPROFILE=$work/harnessuser LOCALAPPDATA=$work/harnessuser/AppData/Local
SCRATCH=$LOCALAPPDATA/bcwkit

began=$SECONDS
step() { echo "== $((SECONDS - began)) s: $*"; }
fail() { echo "run-all harness FAILED: $*"; exit 1; }
# want LOG PATTERN...: each is a line of LOG
want() {
  local log=$1 p
  shift
  for p in "$@"; do grep -qE -- "$p" "$log" || { tail -40 "$log"; fail "$log: no line '$p'"; }; done
}
# run KIT LOG [ARGS...]: run-all.ps1 to its end; $code is how it ended
run() {
  code=0
  "$PWSH" -NoProfile -Command ". '$H/prelude-all.ps1'; & '$1/run-all.ps1' ${*:3}; exit \$LASTEXITCODE" >"$2" 2>&1 || code=$?
}
# stop KIT LOG INT|KILL PATTERN: the same, stopped at the first line that matches
stop() {
  python3 -I "$H/stop-at.py" "$3" "$4" "$PWSH" -NoProfile -Command \
    ". '$H/prelude-all.ps1'; & '$1/run-all.ps1'" >"$2" 2>&1 || { tail -40 "$2"; fail "$2: was not stopped at '$4'"; }
  wineserver -k || true
}
# result KIT: its one result file
result() {
  local found=("$1"/bcw-result-*.txt)
  [[ ${#found[@]} -eq 1 && -f "${found[0]}" ]] || fail "$1: ${#found[@]} result files"
  echo "${found[0]}"
}
# last KIT TEXT: the last line of its result
last() { [[ "$(tail -1 "$(result "$1")" | tr -d '\r')" == "$2" ]] || { tail -30 "$(result "$1")"; fail "$1: the last line is not '$2'"; }; }
no_scratch() { [[ ! -e "$SCRATCH" ]] || fail "$1: $SCRATCH is still there"; }
copy() { cp -r "$pristine" "$USERPROFILE/$1"; echo "$USERPROFILE/$1"; }

rm -rf "$work"
mkdir -p "$LOCALAPPDATA"
step "build the kit"
"$ROOT/scripts/real/run-kit.sh" "$work/zip" "$bundle" >"$work/build.log" 2>&1 || { tail -20 "$work/build.log"; fail "run-kit.sh"; }
tail -1 "$work/build.log"
python3 -I -c 'import sys, zipfile; zipfile.ZipFile(sys.argv[1]).extractall(sys.argv[2])' "$work"/zip/*.zip "$work"
pristine=$work/pristine
mv "$work"/winbcachefs-run-kit-* "$pristine"
(cd "$pristine" && sha256sum --quiet -c FILES.txt) || fail "FILES.txt is not the list of its files"
python3 -I "$H/part.py" rows "$pristine" "${ROWS[@]}"
kit=$(copy kit)

step "killed in step 3, as by a closed window or a restart"
stop "$kit" "$work/1-killed.log" KILL '^  1 read'
compgen -G "$SCRATCH/1/tmp*" >/dev/null || fail "Python left nothing in $SCRATCH/1: it unpacked elsewhere"
step "stopped with Ctrl+C in the second row of step 4"
stop "$kit" "$work/2-stopped.log" INT '^  40 of 64 damaged'
want "$work/2-stopped.log" '^step 2 of 4' '^  PASS \(done in an earlier start\)' '^Stopped\. Start it again'
no_scratch "after Ctrl+C"
[[ "$(wc -l <"$(echo "$kit"/state-*/hostile.jsonl)")" -eq 1 ]] || fail "not one finished row after the stop"
step "to the end"
run "$kit" "$work/3-end.log"
want "$work/3-end.log" '^  32 of 64 damaged images read \(v1.0-empty: in an earlier start\)' '^  64 of 64 ' '^RESULT: PASS'
[[ "$(grep -c 'done in an earlier start' "$work/3-end.log")" -eq 2 && $code -eq 0 ]] || fail "a finished step was done again"
last "$kit" "RESULT: PASS"
no_scratch "after the end"
step "started once more: nothing is left to do"
run "$kit" "$work/4-again.log"
[[ "$(grep -c 'done in an earlier start' "$work/4-again.log")" -eq 3 && $code -eq 0 ]] || fail "a finished step was done again"
last "$kit" "RESULT: PASS"

step "a finding of the first row, clean in the second run"
python3 -I - "$kit"/state-*/hostile.jsonl <<'P'
import json, sys
with open(sys.argv[1]) as f:
    first, *rest = [json.loads(line) for line in f]
first.update(clean=31, hang=1, bad=["v1.0-empty/truncate-0 list -R: no exit within 120s; last output: "])
with open(sys.argv[1], "w") as f:
    f.writelines(json.dumps(s) + "\n" for s in [first, *rest])
P
rm "$kit"/state-*/hostile.done
run "$kit" "$work/5-second.log"
want "$(result "$kit")" 'BAD: v1.0-empty/truncate-0 list -R: no exit' 'SECOND RUN: v1.0-empty: 32 of 32 variants clean' 'hostile_hang: 1, expected 0'
last "$kit" "RESULT: FAIL, but clean in a second run (step 4)"

step "a changed file; no space"
bad=$(copy changed)
printf x >>"$bad/bundle/names.tsv"
run "$bad" "$work/6-changed.log"
want "$work/6-changed.log" '^1 files of the kit are missing or changed.*bundle/names.tsv: it is not as it was packed'
last "$bad" "RESULT: FAIL (stopped before the end)"
run "$kit" "$work/7-space.log" -NeedGB 1000000
want "$work/7-space.log" '^There are [0-9]+ GB free on the drive of .*Free some space and start again' '^RESULT: FAIL'

step "a program that cannot start; one that is gone"
echo "not a program" >"$work/none.exe"
bad=$(copy none)
python3 -I "$H/part.py" program "$bad" "$work/none.exe"
run "$bad" "$work/8-none.log"
want "$work/8-none.log" '^bcw.exe could not start: .*make no exception for it' '^RESULT: FAIL'
rm "$bad/bcw.exe"
run "$bad" "$work/8-gone.log"
want "$work/8-gone.log" '^bcw.exe could not start: it is missing' '^RESULT: FAIL'

step "a program that crashes"
x86_64-w64-mingw32-gcc -o "$work/crash.exe" "$H/fake.c"
bad=$(copy crash)
python3 -I "$H/part.py" program "$bad" "$work/crash.exe"
run "$bad" "$work/9-crash.log"
want "$(result "$bad")" 'BAD: v1.0-empty/undamaged list -R: exit [0-9]+' 'BAD: snapshots/undamaged' 'SECOND RUN: BAD: ' 'hostile_crash: 2, expected 0'
last "$bad" "RESULT: FAIL (step 2, step 3, step 4)"

step "a program that hangs: the limit of run-all.ps1, then that of corpus.py"
x86_64-w64-mingw32-gcc -DHANG -o "$work/hang.exe" "$H/fake.c"
bad=$(copy hang)
python3 -I "$H/part.py" rows "$bad" v1.0-empty
python3 -I "$H/part.py" program "$bad" "$work/hang.exe"
run "$bad" "$work/10-hang.log" -QuietMinutes 0.5
[[ "$(grep -c 'a hang: no sign of life' "$work/10-hang.log")" -eq 3 ]] || fail "not every step ended as a hang"
last "$bad" "RESULT: FAIL (step 2, step 3, step 4)"
no_scratch "after a hang"
rm "$bad"/state-*/hostile.*
run "$bad" "$work/11-hang.log" -QuietMinutes 10
want "$(result "$bad")" 'BAD: v1.0-empty/undamaged list -R: no exit within 120s' 'SECOND RUN: BAD: v1.0-empty/undamaged list -R: no exit' 'hostile_hang: 1, expected 0'

step "no result names the user, the PC or a folder of either"
if grep -ilE "$USERNAME|$COMPUTERNAME|${work//\//[\\\\/]+}" "$USERPROFILE"/*/bcw-result-*.txt; then fail "these do"; fi
echo "run-all harness: a run killed, stopped and ended, a second run, a changed file, no space, no start, a crash, a hang: passed ($("$PWSH" --version))"
