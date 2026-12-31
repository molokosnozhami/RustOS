#!/usr/bin/env bash
# Populate a disposable copy, then drive Files with guest keyboard events.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
if [[ ${1:-} != --built ]]; then ./tools/build-image.sh; fi
source tools/gui-vm.sh
disk(){ target/mkfs "$work/disk.img" "$@"; }
for i in {1..100}; do
    disk --put-copy sdk/desktop/guide.txt "/entry$i"
done
head -c 524288 /dev/urandom > "$work/data"
disk --put-copy "$work/data" "/needle$(printf '%050d' 1)"
boot_gui
expect_gui 'desktop ready'
keys alt-tab f3 n e e d l e ret
sleep 1
# Abandon a second search. Selection must remain on the 56-byte name.
keys f3 z z z
monitor "sendkey ret 12"
monitor "sendkey esc 12"
sleep .5
keys f5 a b o r t ret esc
sleep 1
keys f5 c l o n e ret
sleep 6
keys alt-x
expect_gui 'rustos$'
stop_gui
if rg 'kernel panic|PAGE FAULT|code=1(32|39)' "$work/log"; then exit 1; fi
disk --get /clone | cmp - "$work/data"
disk --get "/needle$(printf '%050d' 1)" | cmp - "$work/data"
if disk --get /abort >/dev/null 2>"$work/error"; then exit 1; fi
rg -q 'not found' "$work/error"
disk --check
echo 'PASS directory search, 56-byte name, cancel, retry and bytewise comparison'
