#!/bin/bash
# SPDX-License-Identifier: GPL-2.0
# `bcw mount` in the Windows 11 test VM, from the snapshot `clean`, whose first start logs the user on, which a
# later one does not; so WinFsp is installed anew each time. bcw.exe and the images go in, mount.ps1 runs at the desktop as a user without administrator's
# rights, its results come out, then a picture of Explorer with the drive, and the VM stops. The VM proves nothing
# for alpha or beta (docs/agents/decisions.md, 2026-12-16).
# usage: scripts/winvm/mount.sh IMAGES OUT [PARTS]
#   IMAGES  a directory with mixed.img, damaged.img, gone.img, pair.img, locked.img, many.img, small.img, large.img
#           (mount-images.py)
#   OUT     a directory for results.txt and explorer.png
#   PARTS   of mixed,damaged,gone,ends,crash,locked,speed; all without it
# Exit 0 only if results.txt has a PASS and no FAIL.
source "$(dirname "$0")/lib.sh"

ROOT=$(cd "$WINVM/../.." && pwd)
WINDOWS=x86_64-pc-windows-gnu
BUILT=${CARGO_TARGET_DIR:-$ROOT/crates/bcw/target}/$WINDOWS
GUEST='C:\mount' GUEST_SCP=C:/mount
WAIT=${WINVM_MOUNT_TIMEOUT:-3600}

[[ $# -eq 2 || $# -eq 3 ]] || die "usage: mount.sh IMAGES OUT [PARTS]"
images=$1 out=$2 parts=${3:-mixed,damaged,gone,ends,crash,locked,speed}
[[ "$parts" =~ ^[a-z,]+$ ]] || die "$parts: not a list of parts"
running && die "the VM is running; scripts/winvm/stop.sh first (this run starts from the snapshot clean)"
need=()
[[ "$parts" != *mixed* && "$parts" != *ends* ]] || need+=("$images/mixed.img")
[[ "$parts" != *damaged* ]] || need+=("$images/damaged.img")
[[ "$parts" != *gone* ]] || need+=("$images/gone.img")
[[ "$parts" != *crash* ]] || need+=("$images/pair.img")
[[ "$parts" != *locked* ]] || need+=("$images/locked.img")
[[ "$parts" != *speed* ]] || need+=("$images"/{many,small,large}.img)
[[ " ${need[*]} " == *"/mixed.img "* ]] || need+=("$images/mixed.img")  # for the picture
for f in "${need[@]}"; do [[ -f "$f" ]] || die "$f is missing (scripts/winvm/mount-images.py makes it)"; done
mkdir -p "$out"
check_lock winfsp-msi
msi=$(lock_path winfsp-msi)

(cd "$ROOT/crates/bcw" && cargo build --locked --release --target "$WINDOWS" && cargo build --locked --target "$WINDOWS")
debug=$(mktemp -d)
cp "$BUILT/debug/bcw.exe" "$debug/bcw-debug.exe"

trap 'rm -rf "$debug"; "$WINVM/stop.sh"' EXIT
"$WINVM/snapshot.sh" restore clean
"$WINVM/start.sh"
vm_ssh "mkdir $GUEST"
"$WINVM/copy-in.sh" "$BUILT/release/bcw.exe" "$debug/bcw-debug.exe" "$WINVM/mount.ps1" "$msi" "${need[@]}" "$GUEST_SCP/"
code=0
without=$(vm_ssh "$GUEST\\bcw.exe mount $GUEST\\mixed.img X:" 2>&1) && without+=" (exit code 0)"
if [[ "$without" == *"WinFsp is not installed."*"https://winfsp.dev/rel/"* && "$without" != *"exit code 0"* ]]; then
  echo "PASS without WinFsp it says so"
else
  echo "FAIL without WinFsp it says so: $without"
  code=1
fi
vm_ssh "start /wait msiexec /i $GUEST\\$(basename "$msi") /qn /norestart"
vm_ssh "powershell -NoProfile -ExecutionPolicy Bypass -File $GUEST\\mount.ps1 -Only admin & type $GUEST\\admin.txt" | tee "$out/admin.txt"
grep -aq '^PASS' "$out/admin.txt" && ! grep -aq 'FAIL ' "$out/admin.txt" || code=1

if [[ "$parts" == *locked* ]]; then
  mapfile -t opts < <(common_opts)
  python3 -I "$WINVM/mount-console.py" "$GUEST" \
    ssh "${opts[@]}" -p "$WINVM_SSH_PORT" "$WINVM_USER@127.0.0.1" 2>&1 | tee "$out/locked.txt" || code=1
fi

# at_desktop TASK ARGS...: mount.ps1 with ARGS in the session of whoever is logged on, without administrator's rights
at_desktop() { vm_ssh "powershell -NoProfile -ExecutionPolicy Bypass -File $GUEST\\mount.ps1 -Start $*"; }

wait_for 300 vm_ssh 'tasklist /fi "imagename eq explorer.exe" | findstr /i explorer.exe' >/dev/null 2>&1 \
  || die "nobody is logged on at the VM's desktop"
at_desktop bcw-check -Only "$parts"
wait_for "$WAIT" vm_ssh "if not exist $GUEST\\done.txt exit 1" || { echo "winvm: mount.ps1 did not end in ${WAIT}s" >&2; code=1; }
"$WINVM/copy-out.sh" "$GUEST_SCP/results.txt" "$out/results.txt" || code=1
cat "$out/results.txt"
grep -aq '^PASS' "$out/results.txt" || code=1
! grep -aq 'FAIL ' "$out/results.txt" || code=1

at_desktop bcw-show -Show mixed.img
wait_for 300 vm_ssh "if not exist $GUEST\\shown.txt exit 1" || { echo "winvm: no drive to show" >&2; code=1; }
sleep "${WINVM_SHOW_WAIT:-20}"  # for Explorer to draw it
"$WINVM/screen.sh" "$out/explorer.png"
exit "$code"
