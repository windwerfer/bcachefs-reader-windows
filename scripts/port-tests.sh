#!/bin/bash
# SPDX-License-Identifier: GPL-2.0
# The port's tests, for CI (.github/workflows/ci.yml) and scripts/verify.sh alike. Needs the patched
# bcachefs-tools/; image files only.
# usage: scripts/port-tests.sh native [CARGO ARGS]   bcachefs-tools' tests on Linux
#        scripts/port-tests.sh wine                  the engine's tests and the console test under Wine
#        scripts/port-tests.sh bcw                   crates/bcw on Linux, clippy and tests
#        scripts/port-tests.sh bcw-wine              crates/bcw's and crates/winfsp's tests under Wine
#        scripts/port-tests.sh fixture               bc-fixture (bcachefs-test-images fixture/) built against
#                                                    our bcachefs-tools/, its path printed; with BCW_ORACLE
#                                                    (a bcachefs binary) its tests run too
#        scripts/port-tests.sh windows TARGET        both of these without the console test; in Git
#                                                    Bash on Windows, or under Wine
#        scripts/port-tests.sh rcu                   crates/rcu-model, clippy and the loom models
#        scripts/port-tests.sh fuzz                  the fuzz crate, clippy and its harness's tests (no fuzzing)
#        scripts/port-tests.sh corpus [--subset] DIR ORACLE RESULTS [WRITER [FIXTURE]]
#                                                    build bcw and bcw.exe, then corpus.py check;
#                                                    FIXTURE is a built bc-fixture, WRITER may be ""
#        scripts/port-tests.sh bundle [--hostile] WORK ORACLE DIR [WRITER]
#                                                    build bcw (release, as bcw.exe is) and bc-fixture, then
#                                                    corpus.py bundle; without WRITER no lz4 and gzip rows;
#                                                    --hostile (needs WRITER): with the hostile part
#        scripts/port-tests.sh check-bundle DIR RESULTS    build bcw.exe, then corpus.py check-bundle;
#                                                    in Git Bash on Windows, or under Wine
#        scripts/port-tests.sh check-hostile DIR RESULTS [STATE] [--rerun ROW]...
#                                                    the same with corpus.py check-hostile
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
# shellcheck source=scripts/lib.sh
. "$ROOT/scripts/lib.sh"
WINDOWS=x86_64-pc-windows-gnu
CORPUS=$ROOT/scripts/corpus/corpus.py
BCW_TARGET=${CARGO_TARGET_DIR:-$ROOT/crates/bcw/target}
if [[ "${OS:-}" = Windows_NT ]]; then
  PYTHON=python
else
  PYTHON=python3
  # `wine`, not `wine64`: Debian and Ubuntu ship no /usr/bin/wine64.
  export WINEDEBUG=${WINEDEBUG:--all} CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUNNER=${CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUNNER:-wine}
  # winedbg: a test that crashes on purpose would wait for that debugger, some for ever
  export WINEDLLOVERRIDES=${WINEDLLOVERRIDES:-winedbg.exe=d}
fi

usage() { sed -n 's/^# usage: /usage: /p; s/^#       /      /p' "$0" >&2; exit 2; }

lint_and_test() {
  cd "$ROOT/$1"
  cargo clippy --locked --all-targets -- -D warnings
  cargo test --locked
}

# The skips here and in `native` are docs/gaps.md G17; --exact, so that any other failing test still fails.
engine_tests() {
  cd "$ROOT/bcachefs-tools"
  cargo test --locked --target "$1" -p bcachefs-kernel -- \
    --test-threads=1 --exact --skip locking::seqlock::tests::no_torn_reads
}

bcw_tests() {
  (cd "$ROOT" && cargo test --locked --target "$1" -p winfsp)
  cd "$ROOT/crates/bcw"
  cargo test --locked --target "$1"
}

[[ $# -gt 0 ]] || usage
mode=$1
shift
case "$mode" in
  native)
    cd "$ROOT/bcachefs-tools"
    cargo test --locked "$@" -- --exact \
      --skip backtrace_test::backtrace_current --skip backtrace_test::backtrace_other_thread
    ;;
  wine)
    engine_tests "$WINDOWS"
    "$ROOT/scripts/console-test.sh"
    ;;
  bcw) lint_and_test crates/bcw ;;
  bcw-wine) bcw_tests "$WINDOWS" ;;
  fixture)
    use_corpus
    build_fixture "$BCW_CORPUS" "${BCW_ORACLE:-}"
    ;;
  windows)
    [[ $# -eq 1 ]] || usage
    engine_tests "$1"
    bcw_tests "$1"
    ;;
  rcu) lint_and_test crates/rcu-model ;;
  fuzz) lint_and_test fuzz ;;
  corpus)
    subset=()
    if [[ "${1:-}" = --subset ]]; then subset=(--subset); shift; fi
    [[ $# -ge 3 ]] || usage
    dir=$1 oracle=$2 results=$3
    shift 3
    (cd "$ROOT/crates/bcw" && cargo build --locked && cargo build --locked --release --target "$WINDOWS")
    use_corpus
    "$PYTHON" -I "$CORPUS" check "${subset[@]}" "$dir" "$oracle" \
      "$BCW_TARGET/debug/bcw" "$BCW_TARGET/$WINDOWS/release/bcw.exe" "$results" "$@"
    ;;
  bundle)
    hostile=()
    if [[ "${1:-}" = --hostile ]]; then hostile=(--hostile); shift; fi
    [[ $# -eq 3 || $# -eq 4 ]] || usage
    (cd "$ROOT/crates/bcw" && cargo build --locked --release)
    use_corpus
    fixture=$(build_fixture "$BCW_CORPUS")
    "$PYTHON" -I "$CORPUS" bundle "${hostile[@]}" "$1" "$2" "$BCW_TARGET/release/bcw" "$3" "$fixture" "${4:-}"
    ;;
  check-bundle)
    [[ $# -eq 2 ]] || usage
    (cd "$ROOT/crates/bcw" && cargo build --locked --release --target "$WINDOWS")
    use_corpus
    "$PYTHON" -I "$CORPUS" check-bundle "$1" "$BCW_TARGET/$WINDOWS/release/bcw.exe" "$2"
    ;;
  check-hostile)
    [[ $# -ge 2 ]] || usage
    (cd "$ROOT/crates/bcw" && cargo build --locked --release --target "$WINDOWS")
    use_corpus
    "$PYTHON" -I "$CORPUS" check-hostile "$1" "$BCW_TARGET/$WINDOWS/release/bcw.exe" "${@:2}"
    ;;
  *) usage ;;
esac
