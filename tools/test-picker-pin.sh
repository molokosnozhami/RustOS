#!/usr/bin/env bash
# Selecting a stage-07 pinned base as a save target must not alter the
# original, even when the user types the ordinary replacement sequence.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
if [[ ${1:-} != --built ]]; then ./tools/build-image.sh; fi
source tools/gui-vm.sh
head -c 32768 /dev/zero | tr '\000' a >"$work/base"
./tools/rustfs.sh "$work/disk.img" put "$work/base" /z
boot_gui "${RUSTOS_BUS:-sata}"
expect_gui 'desktop ready'
keys alt-tab alt-tab ctrl-o
sleep .6
keys down down down ret
sleep .8
keys ctrl-end d
expect_gui 'Recovery #'
monitor system_reset
expect_gui 'Documents available'
sleep 2
keys alt-e
sleep .6
keys q ctrl-shift-s
sleep .6
keys alt-ret z ret
sleep .3
# On an ordinary target Tab Enter would accept replacement. Here the
# blocked picker instead returns to directory navigation and can cancel.
keys tab ret esc
sleep .6
keys ctrl-s alt-x
expect_gui 'rustos$'
stop_gui
! rg 'kernel panic|PAGE FAULT|code=[1-9]|GUI: ' "$work/log" || exit 1
key=$(sed -n 's/^Recovery #\([0-9]*\).*/\1/p' "$work/log" | head -1)
[[ -n $key ]]
get(){ ./tools/rustfs.sh "$work/disk.img" get "/$1"; }
[[ $(get note-1) == q ]]
get z | cmp - "$work/base"
printf d >>"$work/base"
./tools/rustfs.sh "$work/disk.img" get-point "$key" | cmp - "$work/base"
echo 'PASS stage 07 pinned base refuses Save a Copy; original and checkpoint match'
