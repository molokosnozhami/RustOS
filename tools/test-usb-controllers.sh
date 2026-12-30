#!/usr/bin/env bash
# USB transport matrix. No physical devices, redirects or user disks.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ ${1:-} == --built ]]; then shift; else ./tools/build-usb-live.sh; fi
source tools/usb-guest.sh
if (( !$# )); then set -- uhci ehci ich9 xhci; fi
for name; do
    usb_model "$name"
    cpus=4
    case "$name" in
        uhci) speed=full; label=UHCI ;;
        ehci|ich9) speed=high; label=EHCI ;;
        xhci) speed=super; label=xHCI; cpus=1 ;;
        ohci) speed=full; label=OHCI ;;
    esac
    begin q35,i8042=off 82 -device "$keyboard" -device "$pointer" \
        -drive "file=$work/internal,if=none,id=back,format=raw"
    [[ $response == *"SMP online=$cpus"* && $response == *'/bin/sh | help'* ]]
    cmd hw "$label: online=true"
    [[ $response == *'USB keyboard=true mouse=true'* && $response == *"speed=$speed sector=512"* ]]
    if [[ $name == ich9 ]]; then
        [[ $(rg -c 'UHCI: online=true' <<<"$response") == 3 ]]
        [[ $(rg -c 'HID_armed=1' <<<"$response") == 2 ]]
    fi
    cmd 'mem -v' 'tasks=1 handles=3 statuses=0'
    before=${response#*tasks=}
    cmd 'usb check' 'bytes=1048576 crc32=242eeb58'
    cmd 'usb rescan' 'generation=2'
    cmd 'usb check' 'bytes=1048576 crc32=242eeb58'
    # Slow down the backing file only after BIOS boot. Unplug during a read.
    hmp 'block_set_io_throttle stick 0 65536 0 0 0 0'
    printf 'usb check\r' >&"$input"
    diagnostic 'USB read port='
    sleep .10
    hmp 'device_del flash'
    expect 'error: USB unplugged'
    echo "$response" >> "$logdir/$name.log"
    sleep 1
    cmd 'usb check' 'error: no matching USB Live data'
    hmp 'device_add usb-storage,id=reconnected,bus=u.0,port=1,drive=back'
    sleep 1.4
    cmd 'usb check' 'bytes=1048576 crc32=242eeb58'
    cmd usb 'pending_io=0'
    [[ $response != *'pending_io=1'* && $response != *'online=false'* ]]
    cmd 'mem -v' 'tasks=1 handles=3 statuses=0'
    [[ ${response#*tasks=} == "$before" ]]
    end
    cmp "$work/internal" "$work/before"
    echo "PASS $name storage, rescan, cancellation, reattach and stable RAM"
done
name=two_buses
usb_model xhci
begin q35 82 -device pci-ohci,id=second -drive "file=$work/internal,if=none,id=twin,format=raw" \
    -device usb-storage,id=copy,bus=second.0,port=1,drive=twin
cmd 'usb check' 'error: ambiguous USB Live copies'
end
cmp "$work/internal" "$work/before"
echo 'PASS identical media on xHCI and OHCI refused'
for name; do
    USB_LOGS="$logdir" ./tools/test-usb-input.sh --built "$name"
done
