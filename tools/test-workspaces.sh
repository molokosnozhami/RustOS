#!/usr/bin/env bash
# Boot twice on a disposable RustFS copy. The pending shell input must disappear.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
if [[ ${1:-} != --built ]]; then ./tools/build-image.sh; fi
source tools/gui-vm.sh
boot_gui
expect_gui 'desktop ready'
keys alt-shift-2 alt-spc alt-ret alt-1 alt-tab alt-2
type_gui 'echo unsafe > replay'
keys alt-l
expect_gui 'Раскладка сохранена'
keys alt-x
expect_gui 'rustos$'
stop_gui
boot_gui
expect_gui 'workspace restored: 2 windows=3'
expect_gui 'desktop ready'
keys ret
type_gui 'echo ok > fresh'
keys ret alt-1 alt-2 alt-x
expect_gui 'rustos$'
stop_gui
! rg 'kernel panic|PAGE FAULT|code=1(32|39)' "$work/log" || exit 1
[[ $(./tools/rustfs.sh "$work/disk.img" get /fresh) == ok ]]
if ./tools/rustfs.sh "$work/disk.img" get /replay 2>"$work/error"; then exit 1; fi
rg -q "not found" "$work/error"
echo 'PASS workspace switch, restore, fresh shell'
