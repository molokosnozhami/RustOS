#!/usr/bin/env bash
# The fault injection build is never installed as the normal boot template.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
./tools/build-image.sh
rustc --edition 2021 --test src/memory/frames.rs -o target/test-frames
target/test-frames
RUSTOS_MEMORY_TEST=1 ./tools/build-image.sh
source tools/guest.sh
work=$(mktemp -d target/memory.XXXXXXXX)
trap 'if [[ -f $work/guest.img ]]; then unlink "$work/guest.img"; fi; rmdir "$work"' EXIT
declare -A stats=()

measure() {
    local line
    if [[ ${1:-} == edit ]]; then
        edit_line ':mem' 'Busy frames:'
    else
        command_line 'mem -v' 'Busy frames:'
    fi
    stats=()
    while IFS= read -r line; do
        if [[ $line =~ ^([^:]+):\ ([0-9]+) ]]; then
            stats["${BASH_REMATCH[1]}"]=${BASH_REMATCH[2]}
        fi
    done <<< "$response"
    (( stats[Managed] == stats["Free frames"] + stats["Busy frames"] ))
    (( stats[Free] == 4 * stats["Free frames"] ))
    (( stats[Free] + stats["Used incl. low reserve"] + stats["Above 4 GiB excluded"] / 1024 == stats["BIOS usable RAM"] ))
    counters="${stats[Free]} ${stats[Busy frames]} ${stats[Heap committed]} ${stats[Heap live]} ${stats[Heap reusable slots]} ${stats[Page tables]}"
}

unchanged() {
    measure
    [[ $counters == "$base" ]] || { echo "leak: $base -> $counters" >&2; exit 1; }
}

workload() {
    local bus=$1 ram=$2 cycles=$3 i line base free used live active peak heap stack
    boot "$normal" "$bus" "$ram"
    measure
    base=$counters
    free=${stats[Free]}
    used=${stats[Used incl. low reserve]}
    live=${stats[Heap live]}
    if (( ram == 512 )); then
        (( stats["Kernel image + stacks + busy frames"] <= 4096 && used <= 8192 ))
    fi
    command_line "echo stable > memo"
    edit_line "edit memo" '1 | stable'
    measure edit
    (( stats["Heap live"] - live == 128 * 1024 ))
    active=${stats[Used incl. low reserve]}
    for ((i=0; i<193; i++)); do
        printf -v line '%0511d' "$i"
        edit_line "$line"
    done
    edit_line ':info' 'draft 98304 B on disk'
    edit_line ':r 1 changed'
    edit_line ':w' 'saved'
    edit_line 'discard this'
    command_line ':q!'
    unchanged
    for ((i=0; i<cycles; i++)); do
        edit_line 'edit memo' '1 | changed'
        edit_line 'unpublished'
        command_line ':q!'
        unchanged
    done
    peak=${stats[Peak busy]}
    heap=${stats[Heap peak committed]}
    stack=${stats[Stack high water (low)]}
    command_line 'memtest' 'PASS 4096'
    unchanged
    command_line reboot 'RustFS mounted on /'
    edit_line 'edit memo' '1 | changed'
    edit_line ':p 194' '194 | '
    edit_line ':p 195' 'error: no such line'
    command_line ':q'
    unchanged
    close_vm
    echo "PASS $bus $ram MiB $cycles cycles: free $free KiB, system $used KiB, editor $active KiB, peak $peak busy pages, heap $heap KiB, tables ${stats[Page tables]} KiB, stack $stack B"
}

pressure() {
    local bus=$1 base cap
    boot "$diag" "$bus" 512
    measure
    base=$counters
    command_line "echo intact > safe"
    for cap in 1 24 30 31; do
        command_line "memlimit $cap"
        command_line "edit safe" 'error: out of memory'
        command_line "cat safe" $'\nintact\n'
        unchanged
    done
    command_line "echo second >> safe"
    command_line "memlimit 32"
    edit_line "edit safe" '1 | intact'
    # Equal-sized patches no longer allocate a page. Shift the suffix
    # to force the buffered replacement path under the same memory limit.
    edit_line ':r 1 edited-longer'
    edit_line ':w' 'error: out of memory'
    edit_line ':p' '1 | edited-longer'
    command_line ':q!'
    command_line 'cat safe' $'\nintact\nsecond\n'
    unchanged
    command_line 'memlimit 1'
    command_line 'memtest' 'error: out of memory'
    command_line 'memlimit off'
    command_line 'memtest' 'PASS 4096'
    unchanged
    command_line reboot 'RustFS mounted on /'
    command_line 'cat safe' $'\nintact\n'
    close_vm
    echo "PASS $bus allocation failures, partial editor setup, shell and disk recovery"
}

fault() {
    local addr
    printf -v addr '%016x' "$2"
    boot "$diag" sata 512
    printf 'memfault %s\r' "$1" >&"$input"
    diagnostic "PAGE FAULT addr=$addr"
    [[ $response == *' rip='*"$3"* ]]
    close_vm
    echo "PASS $1 $addr $3"
}

for bus in sata ata; do
    workload "$bus" 512 40
    pressure "$bus"
done
workload sata 64 2
workload sata 1024 2
if [[ ${RUSTOS_TEST_HIGH:-0} == 1 ]]; then
    boot "$normal" sata 5120
    measure
    base=$counters
    (( stats["Above 4 GiB excluded"] >= 1024**3 ))
    command_line 'memtest' 'PASS 4096'
    unchanged
    close_vm
    echo "PASS 5 GiB VM, excluded high RAM bytes ${stats[Above 4 GiB excluded]}"
fi
fault zero 0 'not-present read'
fault text 0x100000 'protection write'
fault stack 0x4fff8 'not-present write'
fault nx 0x50000 'protection execute'
fault protect "$((1<<39))" 'protection write'
boot "$normal" sata 512 qemu64,-nx
command_line 'mem -v' 'NX unavailable'
command_line 'memtest' 'PASS 4096'
close_vm
echo 'PASS NX unavailable'
