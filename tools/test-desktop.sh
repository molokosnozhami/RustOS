#!/usr/bin/env bash
# Real framebuffer captures, PS/2 input and disposable RustFS only.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
if [[ ${1:-} != --built ]]; then ./tools/build-image.sh; fi
source tools/gui-vm.sh
mkdir -p target/desktop
fresh(){ cp --reflink=auto target/rust-os.img "$work/disk.img"; }
get(){ ./tools/rustfs.sh "$work/disk.img" get "$1"; }
console(){ keys alt-x; expect_gui 'rustos$'; }
check_log(){
    if rg 'kernel panic|PAGE FAULT|GUI probe failed|code=1(32|39)' "$work/log";then exit 1;fi
    rg 'desktop |present |window exit|tasks=|VBE:|HTTP window:' "$work/log"
}
sample(){ keys f12; }
for bus in sata ata;do
    fresh
    if [[ $bus == sata ]]; then mode=1; size=1024x768; else mode=4; size=800x600;fi
    boot_gui "$bus" "$mode"
    expect_gui 'desktop ready'
    expect_gui "VBE $size"
    sample
    sleep 3
    sample
    keys f10
    expect_gui 'present 1024'
    keys e c h o spc f2 shift-g h b d t n f2 ret
    keys p w d ret
    monitor 'mouse_move 120 90'
    sleep .3
    shot target/desktop/"$size".png
    [[ $(magick identify -format '%wx%h' target/desktop/"$size".png) == "$size" ]]
    sample
    keys alt-x
    expect_gui 'rustos$'
    keys m e m spc minus v ret
    for i in 1 2;do
        type_gui 'startx empty'
        keys ret
        sleep 1
        keys alt-t alt-f4 alt-t alt-f4 alt-d alt-f4
        keys alt-x
        sleep .3
        keys m e m spc minus v ret
    done
    [[ $(rg -c 'tasks=1 handles=3 statuses=0' "$work/log") == 3 ]]
    [[ $(rg '^tasks=' "$work/log"|sort -u|wc -l) == 1 ]]
    stop_gui
    check_log
    echo "PASS $bus $size desktop and console resource recovery"
done
fresh
boot_gui
expect_gui 'desktop ready'
keys alt-tab f7 t e s t ret
keys down down ret
keys n d o c ret
keys f2 shift-g h b d t n f2 ctrl-a ctrl-c ctrl-s
keys alt-t
type_gui 'echo '
keys ctrl-shift-v
type_gui ' > copied'
keys ret
keys alt-f4
keys alt-x
expect_gui 'rustos$'
monitor system_reset
sleep 2
keys alt-tab down down ret ret
keys alt-ret ctrl-end x alt-f4 esc ctrl-s
keys alt-x
sleep .5
stop_gui
check_log
[[ $(get /test/doc) == Приветx ]]
[[ $(get /copied) == Привет ]]
echo 'PASS create folder, edit, copy to shell, reboot, reopen, cancel close and save'
fresh
boot_gui
expect_gui 'desktop ready'
keys alt-tab alt-tab alt-f4
keys down down f5
type_gui 'clone'
keys ret
sleep .5
keys f6
type_gui 'alpha'
keys ret
keys delete esc
console
stop_gui
get /alpha | cmp - sdk/desktop/guide.txt
echo 'PASS copy, rename and cancel deletion'
fresh
boot_gui
expect_gui 'desktop ready'
type_gui 'mkdir a'
keys ret
type_gui 'cd a'
keys ret
type_gui 'sleep 30'
keys ret
sleep .35
keys ctrl-c
type_gui 'pwd > /first'
keys ret alt-t
type_gui 'pwd > /second'
keys ret
type_gui 'echo abc | wc -c > /number'
keys ret
sleep .4
console
stop_gui
[[ $(get /first) == /a && $(get /second) == / && $(get /number) == 4 ]]
echo 'PASS independent TTYs, Ctrl+C and pipe'
fresh
boot_gui
expect_gui 'desktop ready'
keys alt-h
sleep .4
keys alt-p
sleep .4
keys alt-ret down down down down
sleep .3
keys delete ret
expect_gui 'window exit 6 code=137'
keys alt-f4 alt-tab alt-tab alt-right alt-m alt-spc
keys alt-s alt-ret ret tab tab tab ret
shot target/desktop/settings.png
keys alt-f4 alt-w ctrl-u
type_gui 'http://10.0.2.2:8080/hello'
keys ret
expect_gui 'HTTP window: error'
stop_gui
check_log
get /desktop.conf | rg 'small=1'
echo 'PASS kill unresponsive client, settings and offline HTTP'
fresh
./sdk/build.sh tools/gui-probe.c "$work/probe"
./tools/rustfs.sh "$work/disk.img" put "$work/probe" /bin/probe
boot_gui
expect_gui 'desktop ready'
keys alt-x
expect_gui 'rustos$'
type_gui 'startx /bin/probe /bin/probe'
keys ret
sleep 3
keys alt-x
sleep .5
cat "$work/log"
stop_gui
./tools/rustfs.sh "$work/disk.img" get /first | wc -c
./tools/rustfs.sh "$work/disk.img" get /other | wc -c
[[ $(rg -c 'PASS GUI private draft' "$work/log") == 2 ]]
[[ $(get /first | wc -c) == 229376 && $(get /other | wc -c) == 229376 ]]
echo 'PASS two concurrent editor clients, 224 KiB each'
fresh
mem=4 boot_gui
expect_gui 'out of memory'
expect_gui 'rustos$'
stop_gui
ps2=off boot_gui
expect_gui 'mouse=0'
expect_gui 'desktop ready'
stop_gui
gpu=none boot_gui
expect_gui 'VBE: no compatible mode'
expect_gui 'rustos$'
stop_gui
echo 'PASS OOM, no i8042, no VBE'
fresh
rustc --edition 2021 -O tools/net-server.rs -o "$work/server"
"$work/server" "$work" > "$work/port" &
peer=$!
sleep .2
read -r port < "$work/port"
nic='user,model=e1000,ipv6=off' boot_gui
expect_gui 'desktop ready'
type_gui "fetch -o download http://10.0.2.2:$port/slow &"
keys ret
keys alt-w
sleep .2
keys alt-ret ctrl-u
type_gui "http://10.0.2.2:$port/hello"
keys ret
sleep .4
expect_gui "HTTP window: received"
shot target/desktop/http.png
keys ctrl-u
type_gui "http://10.0.2.2:$port/delayed"
keys ret
sleep .25
keys alt-ret alt-right esc
rg -q 'HTTP window: cancelled' "$work/log"
keys ctrl-u
type_gui "http://10.0.2.2:$port/bin"
keys ret
expect_gui "HTTP window: received $(stat -c %s "$work/binary") bytes"
keys alt-f4 alt-tab alt-tab alt-right
sleep 2
keys f12
sleep .25
cat "$work/log"
stop_gui
./tools/rustfs.sh "$work/disk.img" get /download | cmp - "$work/binary"
echo 'PASS HTTP, cancel while waiting, retry and parallel binary download'
