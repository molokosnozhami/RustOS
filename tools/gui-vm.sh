#!/usr/bin/env bash
# Source from the checkout. All writes are confined to a disposable disk.
set -euo pipefail
work=$(mktemp -d target/gui.XXXXXXXX)
trap 'if [[ -n ${vm:-} ]]; then kill "$vm" 2>/dev/null || true; fi; if [[ -n ${peer:-} ]]; then kill "$peer" 2>/dev/null || true; fi; rm -rf -- "$work"' EXIT
cp --reflink=auto target/rust-os.img "$work/disk.img"
monitor(){ printf '%s\n' "$*" >&"$input"; }
boot_gui(){
    local model=q35
    [[ ${1:-} != ata ]] || model=pc
    if [[ ${ps2:-on} == off ]]; then model+=,i8042=off; fi
    printf '%b' "\\0${2:-1}" | dd of="$work/disk.img" bs=1 seek=509 count=1 conv=notrunc status=none
    : > "$work/log"
    coproc QEMU { exec qemu-system-x86_64 -machine "$model" -name rustos-qa,debug-threads=on -smp "${RUSTOS_CPUS:-1}" -m "${mem:-512}M" \
        -drive "file=$work/disk.img,format=raw,if=ide,index=0" -nic "${nic:-none}" \
        -vga "${gpu:-std}" -display none -monitor stdio -serial "file:$work/log" >/dev/null; }
    vm=$QEMU_PID
    input=${QEMU[1]}
}
stop_gui(){ monitor quit; wait "$vm"; unset vm; }
keys(){ for k; do monitor "sendkey $k 25"; sleep .06; done; sleep .2; }
type_gui(){
    local s=$1 c
    while [[ -n $s ]]; do
        c=${s:0:1}
        s=${s:1}
        case "$c" in
            ' ') c=spc;; /) c=slash;; :) c=shift-semicolon;; .) c=dot;; -) c=minus;;
            '&') c=shift-7;; '|') c=shift-backslash;; '>') c=shift-dot;;
        esac
        monitor "sendkey $c 24"
        sleep .055
    done
}
expect_gui(){
    local i
    for i in {1..150};do
        if [[ -f $work/log ]] && rg -q -F "$1" "$work/log";then return;fi
        sleep .1
    done
    cat "$work/log"; echo "GUI: missing $1"; return 1
}
shot(){ monitor "screendump $work/frame.ppm"; sleep .3; magick "$work/frame.ppm" "$1"; }
