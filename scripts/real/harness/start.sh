#!/bin/bash
# SPDX-License-Identifier: GPL-2.0
# One program of run-all.ps1 (prelude-all.ps1's Start-Process): powershell.exe with test-real.ps1 by run.sh, any
# other under Wine, each Unix path as Z:\...; $TEMP is its TEMP. usage: start.sh OUT ERR PROGRAM [ARGS...]
# HARNESS_PART=1: check-hostile takes a bundle with fewer than the 640 variants.
set -euo pipefail
H=$(cd "$(dirname "$0")" && pwd)
exec >"$1" 2>"$2" </dev/null
program=$3
shift 3
if [[ "$program" == *powershell.exe ]]; then
  # -NoProfile -ExecutionPolicy Bypass -File KIT/test-real.ps1 -SelfTest ...
  exec "$H/run.sh" "$(dirname "$5")" "$TEMP/run" "${@:6}"
fi
windows() { [[ "$1" != /* ]] && printf '%s' "$1" || printf 'Z:%s' "${1//\//\\}"; }
args=()
for a in "$@"; do args+=("$(windows "$a")"); done
[[ "${HARNESS_PART:-0}" == 1 && " $* " == *" check-hostile "* ]] && args+=(--part)
# Wine gives a program the TEMP and TMP of its own registry, so cmd sets them. No path here has a space.
its_temp=$(windows "$TEMP")
exec wine cmd /c "set TEMP=$its_temp&&set TMP=$its_temp&&$(windows "$program") ${args[*]}"
