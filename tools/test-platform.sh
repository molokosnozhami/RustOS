#!/usr/bin/env bash
# Ring 3, disposable RustFS copies, TCG, no network or physical devices.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
source tools/guest.sh
if [[ ${1:-} != --built ]]; then ./tools/build-image.sh; fi
work=$(mktemp -d target/platform.XXXXXXXX)
trap 'rm -rf -- "$work"' EXIT
rustc --edition 2021 --test src/tasks/apps/platform/calendar.rs -o "$work/calendar"
"$work/calendar"
disk=$work/base.img
cp --reflink=auto target/rust-os.img "$disk"
./sdk/build.sh tools/platform-probe.c "$work/probe"
./tools/rustfs.sh "$disk" put "$work/probe" /bin/platform-probe
for bus in sata ata; do
    boot "$disk" "$bus" 512 qemu64,+rdrand
    command_line clock 'UTC untrusted | RNG: RDRAND'
    command_line 'platform-probe untrusted' 'PASS untrusted'
    command_line 'clock trust' 'UTC trusted (this boot)'
    command_line 'platform-probe yes' 'PASS trusted utc='
    [[ $response =~ utc=([0-9]+) ]]
    delta=$(($(date -u +%s) - BASH_REMATCH[1]))
    (( delta >= -5 && delta < 120 ))
    command_line 'clock revoke' 'UTC untrusted'
    command_line 'platform-probe untrusted' 'PASS untrusted'
    command_line 'clock trust' 'UTC trusted (this boot)'
    command_line 'clock set 20240229010100' '2024-02-29 01:01:0'
    command_line 'platform-probe untrusted' 'PASS untrusted'
    command_line 'clock trust' 'UTC trusted (this boot)'
    command_line 'clock set 20230229010100' 'invalid UTC date'
    command_line 'platform-probe untrusted' 'PASS untrusted'
    command_line reboot 'RustFS mounted on /'
    command_line 'platform-probe untrusted' 'PASS untrusted'
    close_vm
    boot "$disk" "$bus" 512 qemu64,-rdrand
    command_line 'clock trust' 'RNG: unavailable'
    command_line 'platform-probe no' 'PASS entropy refused'
    close_vm
    echo "PASS $bus RTC UTC, trust/deny/revoke/reboot, CAP_NET isolation, +/- RDRAND"
done
