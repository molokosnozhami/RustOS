#!/usr/bin/env bash
# Real keyboard, pointer capture and clipboard on a private disk copy only.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ ${1:-} != --built ]]; then ./tools/build-image.sh; fi
source tools/gui-vm.sh
disk(){ target/mkfs "$work/disk.img" "$@"; }
./sdk/build.sh tools/workspace-probe.c "$work/probe"
disk --put-copy "$work/probe" /bin/workcheck
boot_gui sata 1
expect_gui 'desktop ready'
keys alt-x
expect_gui 'rustos$'
type_gui 'startx /bin/workcheck'
keys ret
expect_gui 'probe: focused'
monitor 'mouse_button 1'
expect_gui 'probe: captured'
keys alt-n
expect_gui 'probe: released and denied'
monitor 'mouse_move 35 0'
monitor 'mouse_button 0'
keys a alt-backspace
expect_gui 'probe: focus restored'
keys alt-backspace
expect_gui 'Сначала перенесите'
keys alt-n alt-n alt-n alt-n alt-n
expect_gui 'workspace active=6 '
keys alt-pgup alt-pgdn
for _ in {1..16}; do keys alt-t; done
keys alt-m alt-spc alt-right alt-down alt-l
expect_gui 'Раскладка сохранена'
keys alt-x
stop_gui
! rg 'probe: (stale|hidden|missing)|kernel panic|PAGE FAULT' "$work/log" || exit 1
disk --get /desktop.layout > "$work/layout"
# No client names, document paths, permissions or app data in this fixture.
[[ $(stat -c %s "$work/layout") == $((8*(6+16+1))) ]]
boot_gui ata 4
expect_gui 'VBE 800x600'
expect_gui 'workspace restored: 6 windows=16'
expect_gui 'desktop ready'
keys alt-tab alt-ret alt-ret
type_gui 'echo ok > fresh'
keys ret alt-x
expect_gui 'rustos$'
stop_gui
[[ $(disk --get /fresh) == ok ]]
# Change only the last byte: no partial relaunch before full validation.
printf '\001' | dd of="$work/layout" bs=1 seek=$((8*(6+16+1)-1)) conv=notrunc status=none
disk --put-copy "$work/layout" /desktop.layout
boot_gui sata 4
expect_gui 'Повреждённая раскладка'
expect_gui 'desktop ready'
type_gui 'echo default > fallback'
keys ret alt-x
expect_gui 'rustos$'
stop_gui
[[ $(disk --get /fallback) == default ]]
! rg 'workspace restored|kernel panic|PAGE FAULT' "$work/log" || exit 1
echo 'PASS capture, clipboard, create/close, 6 desks and 16 terminals, smaller screen, bad layout'
