#!/usr/bin/env bash
# Real CPU contexts and user-visible APIC IDs on disposable BIOS disks.
set -euo pipefail
cd "$(dirname "$0")/.."
source tools/guest.sh
if [[ ${1:-} != --built ]]; then ./tools/build-image.sh; fi
work=$(mktemp -d target/smp.XXXXXXXX)
trap 'if [[ -n ${VM_PID:-} ]]; then printf "\001x" >&"$input" || true; fi
rm -f -- "$work/guest.img" "$work/probe" "$work/base.img"
rmdir "$work"' EXIT
fail() { echo "FAIL $bus/$RUSTOS_CPUS: $1: $response" >&2; exit 1; }
meter() {
    command_line 'tasks stats' 'tasks=0 waiters=0 statuses=0 handles=0'
    [[ $response =~ free=([0-9]+)\ tables=([0-9]+) ]] || fail meter
    current=${BASH_REMATCH[0]}
}
progress() {
    command_line ps spin
    local n p state name ms kb value rest
    while read -r n p state name ms kb value rest; do
        if [[ $n == "$1" ]]; then
            saved=$value
            return
        fi
    done <<< "$response"
    fail "missing PID $1"
}
compute() {
    local current base id i saved prev code
    local -a pids=()
    boot "$normal" "$bus" 512
    [[ $response == *"SMP online=$RUSTOS_CPUS"* ]] || fail online
    meter
    base=$current
    for ((i=0;i<RUSTOS_CPUS+3;i++)); do
        command_line 'tasks run spin' 'started spin'
        [[ $response =~ PID\ ([0-9]+) ]] || fail spin
        pids+=("${BASH_REMATCH[1]}")
    done
    command_line 'top -1' 'RAM free'
    command_line 'top -1' 'RAM free'
    command_line cpu "Ring3 peak=$RUSTOS_CPUS "
    echo "$bus $response"
    if (( RUSTOS_CPUS == 1 )); then
        [[ $response == *parallel_ticks=0* ]] || fail serial
    else
        [[ $response =~ parallel_ticks=([0-9]+) ]] && (( BASH_REMATCH[1] > 4 )) || fail parallel
    fi
    [[ $(rg -c '^CPU [0-9]+ slices=[1-9][0-9]* user_ticks=[1-9]' <<< "$response") == "$RUSTOS_CPUS" ]] || fail idle
    for id in "${pids[@]}"; do
        progress "$id"
        (( saved > 0 )) || fail "starved $id"
        command_line "stop $id" OK
    done
    progress "${pids[0]}"
    prev=$saved
    command_line 'top -1' stop
    progress "${pids[0]}"
    [[ $saved == "$prev" ]] || fail stop
    for id in "${pids[@]}"; do command_line "cont $id" OK; done
    for i in kernel ud stack div; do
        command_line "tasks fault $i" "($i) terminated"
        [[ $response =~ started.*PID\ ([0-9]+) ]] || fail fault
        id=${BASH_REMATCH[1]}
        case $i in ud) code=132;; div) code=136;; *) code=139;; esac
        command_line "wait $id" "exit $code"
    done
    command_line 'top -1' spin
    progress "${pids[0]}"
    (( saved > prev )) || fail continue
    for id in "${pids[@]}"; do
        if (( id % 2 )); then command_line "kill -9 $id" OK; code=137
        else command_line "kill $id" OK; code=143; fi
        command_line "wait $id" "exit $code"
    done
    meter
    [[ $base == "$current" ]] || fail leak
    close_vm
    echo "PASS $bus/$RUSTOS_CPUS CPU: preemption, progress, stop/cont, faults, kill/wait, $current"
}
./sdk/build.sh tools/smp-probe.c "$work/probe"
cp --reflink=auto target/rust-os.img "$work/base.img"
./tools/rustfs.sh "$work/base.img" put "$work/probe" /bin/smp-probe
bus=sata
RUSTOS_CPUS=1 compute
for bus in sata ata; do
    RUSTOS_CPUS=4
    compute
    boot "$work/base.img" "$bus" 512
    for i in 1 2; do
        command_line /bin/smp-probe 'PASS SMP ELF'
        echo "$bus $response"
        command_line 'mem -v' 'tasks=1 handles=3 statuses=0'
    done
    command_line cpu 'Ring3 peak=4 '
    echo "$response"
    close_vm
done
