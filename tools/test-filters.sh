#!/usr/bin/env bash
# Test regular files, redirected descriptors and non-rewindable pipelines.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
source tools/guest.sh
./tools/build-image.sh
work=$(mktemp -d target/filters.XXXXXXXX)
trap 'rm -rf -- "$work"' EXIT
disk=$work/base.img
cp --reflink=auto target/rust-os.img "$disk"
rustc --edition=2021 -O tools/filter-fixtures.rs -o "$work/fixtures"
"$work/fixtures" "$work"
./sdk/build.sh tools/filter-probe.c "$work/probe"
./tools/rustfs.sh "$disk" put "$work/probe" /bin/probe
./tools/rustfs.sh "$disk" put "$work/input" /input
./tools/rustfs.sh "$disk" put "$work/lines" /lines
guest_timeout=300s
measure(){
    command_line df ' free | entries: '
    space=$response
    command_line 'mem -v' 'tasks=1 handles=3 statuses=0'
    memory=${response#*tasks=}
}
check(){
    command_line df ' free | entries: '
    [[ $space == "$response" ]] || { echo "space changed: $space -> $response"; exit 1; }
    command_line 'mem -v' 'tasks=1 handles=3 statuses=0'
    [[ $memory == "${response#*tasks=}" ]] || { echo "memory changed: $memory -> $response"; exit 1; }
}
compare(){
    ./tools/rustfs.sh "$work/guest.img" get "/$1" | cmp "$work/$2" -
}
for bus in sata ata; do
    boot "$disk" "$bus" 512
    measure
    command_line "grep '' /input | wc -c" $'\n477689\n'
    command_line 'cat /input | grep absent || echo missing' $'\nmissing\n'
    command_line 'tail -n 1 < /input | wc -c' $'\n150005\n'
    command_line 'cat /input | tail -n 0 | wc -c' $'\n0\n'
    command_line 'cat /input | grep aaaab | tail -n 1 | count' 'bytes=150005 lines=1'
    command_line 'cat /input | tail -n 2 | head -n 1 | wc -c' $'\n122868\n'
    command_line 'cat /input | grep aaaab | head -n 1 | wc -l' $'\n1\n'
    printf 'probe 20 hold | grep absent\r' >&"$input"
    expect ready '!'
    printf '\003' >&"$input"
    expect rustos
    check
    echo "PASS $bus pipe cleanup, reader closed, interrupt and partial final line"
    command_line 'grep aaaab /input > g1'
    command_line 'cat /input | grep aaaab > g2'
    command_line 'grep ПК < /input > utf'
    command_line 'tail -n 2 /input > t1'
    command_line 'cat /input | tail -n 2 > t2'
    command_line 'tail -n 1300 /lines > s1'
    command_line 'cat /lines | tail -n 1300 > s2'
    close_vm
    for i in 1 2; do
        compare g$i grep
        compare t$i tail
        compare s$i suffix
    done
    compare utf utf
    compare input input
    echo "PASS $bus exact bytes: NUL, overlapping pattern, split UTF-8, FIFO eviction, >1024 lines"
done

# Force a lack of temporary space without filling the host filesystem.
bus=sata
small=$(mktemp "$work/small.XXXXXXXX")
# The full application set no longer fits 800 KiB. 2304 KiB still leaves
# less than the 1280 KiB unbroken line; both ENOSPC checks remain mandatory.
target/mkfs "$small" --sectors 4608 --kernel target/kernel.elf
target/mkfs "$small" --apps-copy target/apps
target/mkfs "$small" --put-copy "$work/probe" /bin/probe
dd if="$disk" of="$small" bs=512 count=128 conv=notrunc status=none
truncate -s 8M "$small"
boot "$small" sata 512
measure
for filter in 'tail -n 1' 'grep end'; do
    command_line "probe 160 | $filter || echo failed" 'temporary storage: disk full'
    [[ $response == *$'\nfailed\n'* ]]
    check
done
command_line 'probe 160 | grep a | wc -c' $'\n1310723\n'
check
close_vm
echo 'PASS ENOSPC, rollback and early match without spooling'

# One line larger than all guest RAM, even before accounting for the OS.
large=$(mktemp "$work/large.XXXXXXXX")
target/mkfs "$large" --sectors 49152 --kernel target/kernel.elf
target/mkfs "$large" --apps-copy target/apps
target/mkfs "$large" --put-copy "$work/probe" /bin/probe
target/mkfs "$large" --put-copy "$work/huge" /huge
dd if="$disk" of="$large" bs=512 count=128 conv=notrunc status=none
guest_timeout=600s
boot "$large" sata 16
measure
huge(){
    printf '%s | wc -c\r' "$1" >&"$input"
    IFS= read -r -t 150 -u "$output" -d '$' response || { echo "timeout: $response"; exit 1; }
    response=${response//$'\r'/}
    [[ $response == *$'\n17825795\nrustos' ]] || { echo "unexpected: $response"; exit 1; }
    check
    echo "PASS 16 MiB guest: $1 (17 MiB + 3 bytes)"
}
huge 'grep end /huge'
huge 'tail -n 1 /huge'
command_line 'rm /huge'
measure
huge 'probe 2176 | grep end'
huge 'probe 2176 | tail -n 1'
close_vm
