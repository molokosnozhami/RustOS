#!/usr/bin/env bash
# Real waits on COM1 and the foreground PTY. No persistent disk argument.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ ${1:-} != --built ]]; then ./tools/build-image.sh; fi
source tools/guest.sh
work=$(mktemp -d target/tty-wait.XXXXXXXX)
trap 'if [[ -n ${VM_PID:-} ]]; then printf "\001x" >&"$input" || true; wait "$VM_PID" || true; fi; rm -rf -- "$work"' EXIT
disk=$work/test.img
cp --reflink=auto target/rust-os.img "$disk"
./sdk/build.sh tools/wait-tty.c "$work/waittty"
./sdk/build.sh tools/wait-rust.rs "$work/wrust"
./tools/rustfs.sh "$disk" put "$work/waittty" /bin/waittty
./tools/rustfs.sh "$disk" put "$work/wrust" /bin/wrust
for bus in sata ata; do
    boot "$disk" "$bus" 512
    command_line 'wrust' 'PASS Rust EINTR retry child'
    echo "$bus: $response"
    printf 'waittty\r' >&"$input"
    expect 'WAIT line' '!'
    printf a >&"$input"
    expect 'WAIT rest' '!'
    [[ $response == *'aWAIT rest'* ]]
    printf -v line "%137s" ""; printf "%s\r" "${line// /b}" >&"$input"
    expect 'WAIT raw' '!'
    printf 'x\004y' >&"$input"
    expect 'PASS wait v1 cooked raw EOF'
    echo "$bus: $response"
    command_line 'mem -v' 'tasks=1 handles=3 statuses=0'
    close_vm
    (
        base=$disk
        source tools/gui-vm.sh
        cp --reflink=auto "$base" "$work/disk.img"
        boot_gui "$bus"
        expect_gui 'desktop ready'
        type_gui 'waittty pty'
        keys ret
        sleep .5
        keys a b ret
        keys x ctrl-d y
        sleep .5
        stop_gui
        if rg 'kernel panic|PAGE FAULT' "$work/log"; then exit 1; fi
        [[ $(./tools/rustfs.sh "$work/disk.img" get /wait-result) == PTY ]]
        echo "$bus: PASS GUI PTY wait"
    )
done
