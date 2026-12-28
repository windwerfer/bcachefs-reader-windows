#!/bin/bash
# SPDX-License-Identifier: GPL-2.0
# The kit for one run on a real Windows PC, as one zip: run-all.ps1 with its guide, the self-test of kit.sh (bcw.exe,
# test-real.ps1, selftest/), a corpus bundle with its hostile part, corpus.py with what it needs, and the pinned
# Python (scripts/winvm/winvm.lock). FILES.txt in it says what is what, with each file's sha256.
# usage: scripts/real/run-kit.sh OUT BUNDLE
#   OUT     a directory; the kit goes to OUT/bcachefs-reader-run-kit-COMMIT.zip (and .sha256 beside it)
#   BUNDLE  made by `scripts/port-tests.sh bundle --hostile`
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
# shellcheck source=scripts/lib.sh
. "$ROOT/scripts/lib.sh"
REAL=$ROOT/scripts/real

die() { echo "run-kit: $*" >&2; exit 1; }

[[ $# -eq 2 ]] || die "usage: scripts/real/run-kit.sh OUT BUNDLE"
out=$1 bundle=$2
use_corpus || die "no bcachefs-test-images checkout at the CORPUS pin (scripts/corpus-fetch.sh)"
python3 -I - "$ROOT/scripts/corpus" "$bundle" <<'P' || die "$bundle has no whole hostile part (scripts/port-tests.sh bundle --hostile)"
import sys
sys.path.insert(0, sys.argv[1])
import corpus
changes, _ = corpus.Bundle(sys.argv[2], "").hostile()
sys.exit((len(changes), sum(map(len, changes.values()))) != corpus.HOSTILE_WHOLE)
P
read -r _ python_zip python_sha < <(grep '^python-embed ' "$ROOT/scripts/winvm/winvm.lock")
[[ -f "$python_zip" ]] || die "no $python_zip (scripts/winvm/winvm.lock)"
echo "$python_sha  $python_zip" | sha256sum --quiet -c - || die "$python_zip is not the pinned one"

mkdir -p "$out"
work=$(mktemp -d "$(realpath -- "$out")/kit-XXXXXX")
trap 'rm -rf "$work"' EXIT
"$REAL/kit.sh" "$work/real" "$bundle"
small=$(echo "$work"/real/bcachefs-reader-real-kit-*.zip)
name=$(basename "$small" .zip)
commit=${name#bcachefs-reader-real-kit-}
kit=$work/bcachefs-reader-run-kit-$commit
mkdir -p "$kit/corpus" "$kit/python"
unpack() { python3 -I -c 'import sys, zipfile; zipfile.ZipFile(sys.argv[1]).extractall(sys.argv[2])' "$1" "$2"; }
unpack "$small" "$work"
mv "$work/$name"/{bcw.exe,test-real.ps1,selftest,LICENSE} "$kit/"
unpack "$python_zip" "$kit/python"
cp -r "$bundle" "$kit/bundle"
cp -r "$ROOT"/scripts/corpus/{corpus.py,damage.py,expect} "$BCW_CORPUS"/{lib/bti,manifests} "$kit/corpus/"
rm -rf "$kit/corpus/bti/__pycache__"
cp "$REAL"/{run-all.ps1,expected.txt,GUIDE.txt,ANLEITUNG.txt} "$kit/"
python3 -I "$REAL/files.py" list "$kit" "$commit"

zip=$(realpath -- "$out")/$(basename "$kit").zip
python3 -I "$REAL/files.py" zip "$kit" "$zip"
(cd "$(dirname "$zip")" && sha256sum "$(basename "$zip")" >"$(basename "$zip").sha256")
echo "run-kit: $zip ($(du -h "$zip" | cut -f1), $(find "$kit" -type f | wc -l) files, unpacked $(du -sh "$kit" | cut -f1)), sha256 $(cut -d' ' -f1 "$zip.sha256")"
