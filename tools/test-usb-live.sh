#!/usr/bin/env bash
# No passthrough. Every writable drive below is a temporary regular file.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ ${1:-} != --built ]];then ./tools/build-usb-live.sh;fi
source tools/usb-guest.sh
rustc --edition 2021 --test src/usb/protocol.rs -o target/test-usb-protocol
target/test-usb-protocol
hid=(-device usb-kbd,id=kbd,bus=u.0,port=2 -device usb-mouse,id=pointer,bus=u.0,port=3)
for name in only sata ata;do
    extra=()
    model=q35
    if [[ $name != only ]];then
        [[ $name != ata ]] || model=pc
        extra=(-drive "file=$work/internal,if=none,id=clone,format=raw" -device ide-hd,drive=clone,bus=ide.0,unit=0,serial=PRIVATE-SERIAL)
    fi
    begin "$model,i8042=off" 82 "${hid[@]}" "${extra[@]}"
    [[ $response == *'/bin/sh | help'* && $response == *'SMP online=4'* ]]
    cmd hw 'root=RAM'
    [[ $response != *DO-NOT-PUBLISH* && $response != *PRIVATE-SERIAL* ]]
    if [[ $name != only ]];then
        [[ $response == *'unselected RO Live image'* ]]
        cmd 'hw full' 'PRIVATE-SERIAL'
        [[ $response == *DO-NOT-PUBLISH* ]]
    fi
    cmd 'usb ls' 'control.txt 1048576'
    cmd 'usb check' 'bytes=1048576 crc32=242eeb58'
    [[ $response =~ requests=([1-9][0-9]+) ]]
    cmd 'usb get /control.txt /volatile' 'bytes=1048576 crc32=242eeb58'
    cmd 'wc -c /volatile' $'\n1048576\n'
    cmd hw 'pending_io=0'
    [[ $response =~ COW=([1-9][0-9]+) ]]
    if [[ $name == sata ]]; then
        # A full overlay must not route a single request to the internal clone.
        for i in {1..9}; do
            cmd "cp /volatile /fill$i"
            if [[ $response == *'disk full'* ]]; then break; fi
        done
        [[ $response == *'disk full'* ]]
        cmd 'wc -c /volatile' $'\n1048576\n'
    fi
    hmp system_reset
    expect 'RustFS mounted on /'
    cmd 'ls /' guide.txt
    [[ $response != *volatile* ]]
    cmd 'simple' 'RustOS rescue'
    cmd 'tasks demo' 'started spin'
    cmd 'tasks run spin' 'started spin'
    cmd 'tasks run spin' 'started spin'
    cmd 'top -1' 'RAM free'
    cmd 'cpu' 'Ring3 peak=4'
    end
    if [[ $name != only ]];then
        cmp "$work/internal" "$work/before"
        [[ $(awk '/^blk_co_preadv .*offset 65536 bytes 512/{print $3}' "$logdir/$name.trace" | sort -u | wc -l) == 2 ]]
        echo "PASS identical $name clone unchanged"
    fi
done

name=hotplug
cp --reflink=auto target/rust-os.img "$work/other"
cp --reflink=auto target/rust-os.img "$work/4k"
begin q35,i8042=off 82 "${hid[@]}" -drive "file=$work/other,if=none,id=other,format=raw" \
    -drive "file=$work/4k,if=none,id=odd,format=raw" -drive "file=$work/internal,if=none,id=back,format=raw"
cmd 'mem -v' 'tasks=1 handles=3 statuses=0'
baseline=${response#*tasks=}
printf 'usb check\r' >&"$input"
diagnostic 'USB read port='
sleep .12
hmp 'device_del flash'
expect 'error: USB unplugged'
echo "$response" >> "$logdir/$name.log"
hmp 'device_add usb-storage,id=replacement,bus=u.0,port=1,drive=other'
sleep .85
cmd 'usb check' 'error: no matching USB Live data'
cmd usb 'unselected'
hmp 'device_del replacement'
sleep .65
hmp 'device_add usb-storage,id=odd4k,bus=u.0,port=1,drive=odd,logical_block_size=4096,physical_block_size=4096'
sleep .85
cmd usb 'logical sector is not 512'
hmp 'device_del odd4k'
sleep .7
hmp 'device_add usb-storage,id=backagain,bus=u.0,port=1,drive=back'
sleep .9
cmd 'usb check' 'bytes=1048576 crc32=242eeb58'
cmd usb 'pending_io=0 HID_armed=2'
cmd 'mem -v' 'tasks=1 handles=3 statuses=0'
[[ ${response#*tasks=} == "$baseline" ]]
end
echo "PASS interrupted read, different media, 4KiB refusal, reinsertion, no leaks"

name=timeout
begin q35 82 -drive "file=$work/internal,if=none,id=slow,format=raw,bps_rd=4096"
hmp 'device_del flash'
sleep .6
hmp 'device_add usb-storage,id=throttled,bus=u.0,port=1,drive=slow'
sleep .75
cmd 'usb check' 'error: OHCI transfer timeout'
cmd 'echo alive' $'\nalive\n'
end
name=duplicate
begin pc 82 -drive "file=$work/internal,if=none,id=twin,format=raw" -device usb-storage,id=second,bus=u.0,port=2,drive=twin
cmd 'usb check' 'error: ambiguous USB Live copies'
end
echo "PASS delayed device and simultaneous clones"

name=diag
cpus=1 begin pc 83
[[ $response == *'no automount'* && $response != *'mounted on /'* ]]
cmd hw 'root=none'
cmd 'usb check' 'bytes=1048576 crc32=242eeb58'
end
name=no_usb
begin q35,i8042=off 81
[[ $response == *'no supported USB controller'* && $response == *'/bin/sh | help'* ]]
[[ $response == *'VBE ready'* && $response == *'USB unavailable'* ]]
cmd hw 'no supported USB controller'
cmd 'echo still here' $'\nstill here\n'
end
name=no_vbe
begin pc 81 -vga none
[[ $response == *'no compatible mode'* && $response == *'/bin/sh | help'* ]]
cmd hw 'VBE failed'
end
echo "PASS diagnostic without automount, PS/2 + COM1 fallback, VBE failure"
USB_LOGS="$logdir" ./tools/test-usb-input.sh --built
