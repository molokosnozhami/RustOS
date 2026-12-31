#!/usr/bin/env bash
# No disk arguments. Run on private copies, one per bus.
set -euo pipefail
cd "$(dirname "$0")/.."
source tools/guest.sh
if [[ ${1:-} != --built ]]; then ./tools/build-image.sh; fi
work=$(mktemp -d target/qa10.XXXXXXXX)
trap 'rm -rf -- "$work"' EXIT
disk=$work/base.img
cp --reflink=auto target/rust-os.img "$disk"
./sdk/build.sh tools/stage10-probe.c "$work/probe"
./tools/rustfs.sh "$disk" put "$work/probe" /bin/qa10
printf A >"$work/a"
printf B >"$work/b"
./tools/rustfs.sh "$disk" put "$work/a" /qa-doc
./tools/rustfs.sh "$disk" put "$work/b" /qa-doc2
for bus in sata ata; do
    boot "$disk" "$bus" 512
    command_line 'qa10' 'PASS stage10 readiness'
    echo "$bus: $response"
    command_line 'mem -v' 'tasks=1 handles=3 statuses=0'
    close_vm
done
