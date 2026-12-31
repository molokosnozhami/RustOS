#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
if [[ ${1:-} != --built ]]; then ./tools/build-image.sh; fi
source tools/gui-vm.sh
./sdk/build.sh tools/picker-probe.c "$work/probe"
./tools/rustfs.sh "$work/disk.img" put "$work/probe" /bin/pick
boot_gui "${RUSTOS_BUS:-sata}"
expect_gui 'desktop ready'
keys alt-x
expect_gui 'rustos$'
type_gui 'startx /bin/pick'
keys ret
expect_gui 'PASS picker transferred'
sleep .5
keys alt-f4
expect_gui 'PASS picker released'
keys alt-x
stop_gui
! rg 'FAIL|kernel panic|PAGE FAULT|code=[1-9]|GUI: ' "$work/log" || exit 1
echo 'PASS GUI 52/25/53: wrong path refused, no unpinned gap, lease released on viewer close'
