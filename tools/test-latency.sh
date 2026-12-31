#!/usr/bin/env bash
# Identical two-frame geometry; only the companion client's workload changes.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
if [[ ${1:-} != --built ]]; then ./tools/build-image.sh; fi
source tools/gui-vm.sh
./sdk/build.sh tools/response-probe.c "$work/probe"
for client in quiet reader timed; do
    target/mkfs "$work/disk.img" --put-copy "$work/probe" "/bin/$client"
done
mv "$work/disk.img" "$work/base.img"
for bus in sata ata; do
    for client in quiet reader; do
        cp --reflink=auto "$work/base.img" "$work/disk.img"
        boot_gui "$bus"
        expect_gui 'desktop ready'
        keys alt-x
        expect_gui 'rustos$'
        type_gui "startx /bin/$client /bin/timed"
        keys ret
        expect_gui 'timed ready'
        if [[ $client == reader ]]; then expect_gui 'scan ready'; fi
        keys f12
        echo "bus=$bus client=$client cpus=${RUSTOS_CPUS:-1}"
        python3 tools/measure-response.py "$work/log" "$vm" "$client" >&"$input" || {
            cat "$work/log"
            exit 1
        }
        keys f12 alt-x
        sleep .5
        stop_gui
        rg 'desktop |response id=' "$work/log"
        ! rg 'kernel panic|PAGE FAULT|failed|code=1(32|39)' "$work/log" || exit 1
    done
done
