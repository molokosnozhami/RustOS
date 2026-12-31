#!/usr/bin/env bash
# Crash after exporting a copy. The checkpoint must still be recoverable.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
if [[ ${1:-} != --built ]]; then ./tools/build-image.sh; fi
source tools/gui-vm.sh
boot_gui "${RUSTOS_BUS:-sata}"
expect_gui 'desktop ready'
keys alt-e
sleep .5
keys a b c
expect_gui 'Recovery #'
keys ctrl-shift-s
sleep .6
keys c o p y ret ret
sleep .8
monitor system_reset
expect_gui 'Documents available'
sleep 2
keys e ret
sleep 1
keys ctrl-end x ctrl-s
sleep .5
keys alt-x
expect_gui 'rustos$'
stop_gui
! rg 'kernel panic|PAGE FAULT|code=[1-9]|GUI: ' "$work/log" || exit 1
get(){ ./tools/rustfs.sh "$work/disk.img" get "/$1"; }
key=$(sed -n 's/^Recovery #\([0-9]*\).*/\1/p' "$work/log" | head -1)
[[ -n $key ]]
[[ $(get copy) == abc && $(get restored-"$key") == abcx ]]
get note-1 >"$work/original"
[[ ! -s "$work/original" ]]
echo 'PASS stage 07 checkpoint survives Save a Copy; E confirms a new restricted editor'
