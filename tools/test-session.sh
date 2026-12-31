#!/usr/bin/env bash
# All mutations use a fresh, disposable image. No external network.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
if [[ ${1:-} != --built ]]; then ./tools/build-image.sh; fi
source tools/gui-vm.sh
disk(){ target/mkfs "$work/disk.img" "$@"; }
line(){ type_gui "$1"; keys ret; }
check_log(){
    rg 'desktop |window exit|workspace restored|SMP online=|Used incl.|tasks=' "$work/log"
    ! rg 'kernel panic|PAGE FAULT|code=1(32|39)' "$work/log" || exit 1
}
for bus in sata ata; do
    cp --reflink=auto target/rust-os.img "$work/disk.img"
    for i in {1..120}; do disk --put-copy sdk/desktop/guide.txt "/entry$i"; done
    head -c 1048576 /dev/urandom > "$work/data"
    disk --put-copy "$work/data" /needle
    boot_gui "$bus" 1
    expect_gui 'desktop ready'
    expect_gui 'VBE 1024x768'
    keys f12
    line 'mkdir first'
    line 'cd first'
    # Leave an incomplete command in this terminal.
    type_gui 'echo left'
    keys alt-tab f3 n e e d l e ret
    sleep 1
    keys f5 c l o n e ret
    keys alt-shift-2 alt-1
    # Moving Files leaves the editor selected in workspace 1.
    keys ctrl-home a b ctrl-s alt-t
    line 'mkdir second'
    line 'cd second'
    type_gui 'echo right'
    keys alt-shift-2 alt-spc alt-right alt-ret alt-ret f12
    keys alt-h
    sleep .5
    keys alt-p
    sleep .5
    # startx, Files, editor, two shells, hung client, task manager
    keys alt-ret down down down down down
    sleep .4
    keys delete ret
    expect_gui 'code=137'
    keys alt-f4
    sleep .5
    keys alt-tab
    line ' > text'
    line 'pwd > /cwdtwo'
    keys alt-1 ctrl-home c ctrl-s alt-tab
    line ' > text'
    line 'pwd > /cwdone'
    keys alt-m alt-right alt-spc f12
    sleep 5
    type_gui 'echo unsafe > /replay'
    keys alt-l
    expect_gui 'Раскладка сохранена'
    keys alt-x
    expect_gui 'rustos$'
    line 'mem -v'
    expect_gui 'tasks=1 handles=3 statuses=0'
    stop_gui
    check_log
    disk --get /clone | cmp - "$work/data"
    disk --get /needle | cmp - "$work/data"
    [[ $(disk --get /first/text) == left && $(disk --get /second/text) == right ]]
    [[ $(disk --get /cwdone) == /first && $(disk --get /cwdtwo) == /second ]]
    { printf cab; cat sdk/desktop/guide.txt; } | cmp - <(disk --get /guide.txt)
    boot_gui "$bus" 4
    expect_gui 'VBE 800x600'
    expect_gui 'workspace restored: 1 windows=4'
    expect_gui 'desktop ready'
    keys ret
    line 'echo fresh > /fresh'
    keys alt-2 alt-1 f12 alt-x
    expect_gui 'rustos$'
    line 'mem -v'
    expect_gui 'tasks=1 handles=3 statuses=0'
    stop_gui
    check_log
    [[ $(disk --get /fresh) == fresh ]]
    if disk --get /replay >/dev/null 2>"$work/error"; then exit 1; fi
    rg -q 'not found' "$work/error"
    disk --check
    echo "PASS $bus session, independent terminals, copy, task kill, 1024 -> 800"
done
