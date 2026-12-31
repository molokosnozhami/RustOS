#!/usr/bin/env bash
# Real keyboard events; no direct GUI messages or access to a user's disk.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
if [[ ${1:-} != --built ]]; then ./tools/build-image.sh; fi
source tools/gui-vm.sh
get(){ ./tools/rustfs.sh "$work/disk.img" get "/$1"; }
save_as(){
    keys ctrl-shift-s
    sleep .5
    if [[ $bus == ata ]]; then keys alt-ret; fi
    type_gui "$1"
    keys ret
}
for bus in sata ata; do
    cp --reflink=auto target/rust-os.img "$work/disk.img"
    [[ $bus == sata ]] && mode=1 || mode=4
    boot_gui "$bus" "$mode"
    expect_gui 'desktop ready'
    type_gui 'echo unchanged > z'
    keys ret
    keys alt-e
    sleep .5
    keys a b c
    save_as copy
    keys ret
    sleep .5
    keys d
    save_as copy
    keys ret # Default for an existing file is *cancel*, also on key repeat.
    sleep .5
    save_as missing
    keys esc
    sleep .5
    save_as replace
    keys ret
    sleep .5
    keys e
    save_as replace
    keys tab ret
    sleep .5
    keys f ctrl-s
    # The next client gets only read access. Select the last file (z),
    # try editing and saving, and use its own Ctrl+O / Esc to cancel.
    keys ctrl-r
    sleep .6
    keys down down down down down down down down ret
    sleep .6
    keys x ctrl-s ctrl-o
    sleep .6
    keys esc
    sleep .5
    keys alt-f4
    sleep .5
    keys alt-x
    expect_gui 'rustos$'
    stop_gui
    ! rg 'kernel panic|PAGE FAULT|code=[1-9]|GUI: ' "$work/log" || exit 1
    [[ $(rg -c 'window exit .*code=0' "$work/log") -ge 10 ]]
    [[ $(get z) == unchanged && $(get note-1) == abcdef ]]
    [[ $(get copy) == abc && $(get replace) == abcde ]]
    if get missing >/dev/null 2>&1; then exit 1; fi
    echo "PASS $bus: new copy, cancel, explicit replacement, source preserved, reader opens picker"
done
