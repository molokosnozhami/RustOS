#!/usr/bin/env bash
# Native input with no i8042; also cover firmware + PS/2 on the baseline profile.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ ${1:-} != --built ]];then ./tools/build-usb-live.sh;fi
source tools/gui-vm.sh
source tools/usb-model.sh
profile=${2:-ohci}
usb_model "$profile"
evidence=${USB_LOGS:-$(mktemp -d target/usb-input.XXXXXXXX)}
echo "Input evidence: $evidence"
trap 'tail -25 "$work/log"' ERR
cp --reflink=auto target/rust-usb.img "$work/disk.img"
start(){
    # Do not let expect_gui match the previous VM's prompt before QEMU opens COM1.
    truncate -s 0 "$work/log"
    coproc QEMU { exec qemu-system-x86_64 -machine "$1" -m 512M -smp 4 -display none -nic none \
        "${controllers[@]}" -drive "file=$work/disk.img,if=none,id=stick,format=raw" \
        -device usb-storage,id=flash,bus=u.0,port=1,bootindex=1,drive=stick \
        -serial "file:$work/log" -monitor stdio "${@:2}" >/dev/null; }
    vm=$QEMU_PID
    input=${QEMU[1]}
}
move(){ monitor "mouse_move $1 $2"; sleep .32; }
click(){ monitor "mouse_button $1"; sleep .25; }
ru(){
    keys e c h o spc f2 shift-g h b d t n f2 ret
    expect_gui Привет
    rg -q $'^Привет\r?$' "$work/log"
}
start q35,i8042=off -device "$keyboard" -device "$pointer"
expect_gui 'desktop ready'
move -370 -364
keys f12
click 1
move 450 78
click 0
keys f12
expect_gui 'swaps=1'
move 0 -78
click 1
monitor 'device_del pointer'
expect_gui 'pointer disconnected: drag cancelled'
keys alt-tab f12
monitor 'mouse_button 0'
monitor "device_add $pointer"
for i in {1..100}; do
    [[ $(rg -c 'USB HID mouse' "$work/log") -ge 2 ]] && break
    sleep .1
done
sleep .4
move 40 22
keys f12
expect_gui 'pointer=632,42 swaps=1'
keys alt-x
expect_gui 'rustos$'
ru
type_gui 'sleep 20'
keys ret
keys ctrl-c
type_gui 'echo ok'
keys ret
rg -q $'^ok\r?$' "$work/log"
type_gui 'echo '
monitor 'sendkey a 720'
sleep 1.8
keys ret
expect_gui 'aaaa'
rg -q $'^aaaa+\r?$' "$work/log"
type_gui 'mem -v'
keys ret
expect_gui 'tasks=1 handles=3 statuses=0'
type_gui 'usb'
keys ret
expect_gui 'pending_io=0'
[[ $(awk -F'HID_armed=' '/HID_armed=/{n+=$2} END{print n}' "$work/log") == 2 ]]
type_gui 'startx empty'
keys ret
for i in {1..100}; do
    [[ $(rg -c 'desktop ready' "$work/log") == 2 ]] && break
    sleep .1
done
[[ $(rg -c 'desktop ready' "$work/log") == 2 ]]
keys alt-x
type_gui 'mem -v'
keys ret
[[ $(rg -c 'tasks=1 handles=3 statuses=0' "$work/log") == 2 ]]
[[ $(rg '^tasks=' "$work/log" | sort -u | wc -l) == 1 ]]
stop_gui
rg 'desktop |pointer disconnected|HCI:|Used incl.' "$work/log"
cp "$work/log" "$evidence/$profile-gui.log"
cmp "$work/disk.img" target/rust-usb.img
echo "PASS $profile USB-only keyboard, Ctrl+C, repeat, F2 Russian, drag, loss and reattach"
if [[ $profile != ohci ]]; then exit 0; fi
cp "$work/log" "$evidence/usb-gui.log"

start pc
sleep 1.5
keys 2
expect_gui 'rustos$'
ru
type_gui 'hw'
keys ret
expect_gui 'input PS/2 status=true'
rg -q 'bytes=[1-9][0-9]* USB keyboard=false' "$work/log"
stop_gui
cp "$work/log" "$evidence/ps2.log"
cmp "$work/disk.img" target/rust-usb.img
echo 'PASS BIOS text choice and legacy PS/2 with USB disk'

start q35,i8042=off -device usb-kbd,id=kbd,bus=u.0,port=2 -device usb-mouse,id=pointer,bus=u.0,port=3
sleep 1.5
keys 3
expect_gui 'no automount'
type_gui hw
keys ret
expect_gui 'root=none'
expect_gui 'USB keyboard=true mouse=true'
monitor 'sendkey shift 1200'
sleep .25
monitor 'device_del kbd'
expect_gui 'OHCI generation=2'
sleep 1.1
monitor 'device_add usb-kbd,id=kbd2,bus=u.0,port=2'
expect_gui 'OHCI generation=3'
type_gui usb
keys ret
expect_gui 'OHCI: online=true generation=3'
stop_gui
cp "$work/log" "$evidence/menu-usb.log"
cmp "$work/disk.img" target/rust-usb.img
echo 'PASS BIOS USB keyboard to native HID, no stuck Shift after unplug'

# Both backends present. A repeated make code must not duplicate the line.
printf '\202' | dd of="$work/disk.img" bs=1 seek=509 count=1 conv=notrunc status=none
start pc -device usb-kbd,id=kbd,bus=u.0,port=2
expect_gui 'rustos$'
ru
type_gui 'hw'
keys ret
expect_gui 'USB keyboard=true'
rg -q 'input PS/2 status=true' "$work/log"
[[ $(rg -c $'^Привет\r?$' "$work/log") == 1 ]]
stop_gui
cp "$work/log" "$evidence/mixed.log"
echo 'PASS one Russian line with i8042 and USB HID present'
