#!/usr/bin/env bash
# Drive the real desktop via PS/2, inspect only the disposable disk after exit.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
if [[ ${1:-} != --built ]]; then ./tools/build-image.sh; fi
source tools/gui-vm.sh
boot_gui
expect_gui 'desktop ready'
type_gui 'echo second > z'
keys ret
keys alt-tab alt-tab ctrl-end x ctrl-o
sleep .5
keys delete n esc
sleep .5
keys y ctrl-s ctrl-o
sleep .5
keys down down down down down ret
sleep .6
keys ctrl-home a ctrl-s
keys alt-x
expect_gui 'rustos$'
stop_gui
! rg 'kernel panic|PAGE FAULT' "$work/log" || exit 1
{ cat sdk/desktop/guide.txt; printf xy; } > "$work/expected"
./tools/rustfs.sh "$work/disk.img" get /guide.txt | cmp - "$work/expected"
[[ $(./tools/rustfs.sh "$work/disk.img" get /z) == asecond ]]
echo 'PASS Ctrl+O: cancel preserves edits and focus; selection opens a separate document'
