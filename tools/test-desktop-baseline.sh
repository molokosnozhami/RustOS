#!/usr/bin/env bash
# Compare the default three-frame desktop, an empty desktop and the shell.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
if [[ ${1:-} != --built ]]; then ./tools/build-image.sh; fi
source tools/gui-vm.sh
for bus in sata ata; do
    cp --reflink=auto target/rust-os.img "$work/disk.img"
    boot_gui "$bus"
    expect_gui 'desktop ready'
    keys f12 alt-x
    expect_gui 'rustos$'
    type_gui 'mem -v'
    keys ret
    expect_gui 'tasks=1 handles=3 statuses=0'
    type_gui 'startx empty'
    keys ret
    sleep 2
    keys f12 alt-x
    sleep .5
    type_gui 'mem -v'
    keys ret
    sleep .5
    stop_gui
    echo "$bus"
    rg 'SMP online=|desktop |Used incl.|tasks=' "$work/log"
    [[ $(rg -c 'desktop sample KiB=' "$work/log") == 2 ]]
    [[ $(rg -c 'tasks=1 handles=3 statuses=0' "$work/log") == 2 ]]
    ! rg 'kernel panic|PAGE FAULT|code=1(32|39)' "$work/log" || exit 1
done
