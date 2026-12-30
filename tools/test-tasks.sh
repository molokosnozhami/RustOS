#!/usr/bin/env bash
# Real CPL3 execution on disposable BIOS guests (one CPU by default).
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
source tools/guest.sh
./tools/build-image.sh
RUSTOS_MEMORY_TEST=1 ./tools/build-image.sh
work=$(mktemp -d target/tasks.XXXXXXXX)
cleanup(){
    for file in "$work/guest.img" "$work/keyboard.log"; do
        if [[ -f $file ]]; then unlink "$file"; fi
    done
    rmdir "$work"
}
trap cleanup EXIT

fail(){
    echo "FAIL $*; guest: $response" >&2
    exit 1
}
start(){
    command_line "tasks run $1" "started $1 PID "
    [[ $response =~ PID\ ([0-9]+) ]] || fail 'PID'
    id=${BASH_REMATCH[1]}
}
collect(){
    command_line "wait $1" "exit $2"
}
resources(){
    command_line 'tasks stats' 'input-lost=0 output-lost=0'
    [[ $response =~ tasks=([0-9]+)\ waiters=([0-9]+)\ statuses=([0-9]+)\ handles=([0-9]+) ]] || fail 'queues'
    totals="${BASH_REMATCH[1]} ${BASH_REMATCH[2]} ${BASH_REMATCH[3]} ${BASH_REMATCH[4]}"
    [[ $response =~ free=([0-9]+)\ tables=([0-9]+) ]] || fail 'memory'
    totals+=" ${BASH_REMATCH[1]} ${BASH_REMATCH[2]}"
}
row(){
    local wanted=$1
    while read -r n parent state name cpu kib progress wakes late; do
        if [[ $n == "$wanted" && $parent == 1 ]]; then return; fi
    done <<< "$response"
    fail "missing PID $wanted"
}
snapshot(){
    command_line 'top -1' 'RAM free'
    local line
    while read -r mark n parent state name pct cpu kib progress; do
        case "$name" in
            counter) first_pct=$pct ;;
            spin) second_pct=$pct ;;
        esac
    done <<< "$response"
}
clock_us(){
    stamp=${EPOCHREALTIME/./}
}
test_bus(){
    local bus=$1 start_us delta i initial counter spin sleeper slowest=0
    boot "$normal" "$bus" 512
    resources
    initial=$totals
    [[ $initial == '0 0 0 0 '* ]] || fail 'unexpected resident processes'
    [[ $response =~ extra=([0-9]+) ]] || fail 'idle samples'
    before=${BASH_REMATCH[1]}
    command_line 'top -1' 'idle '
    resources
    [[ $response =~ extra=([0-9]+) ]] || fail 'idle samples'
    echo "PASS $bus idle timer-only wakes per snapshot: $((BASH_REMATCH[1]-before))"
    command_line 'kill 1' 'error: protected system task'
    command_line 'kill 777' 'error: unknown PID'
    command_line 'tasks stress' 'PASS 1000 exits'
    resources
    [[ $totals == "$initial" ]] || fail 'stress leak'
    start hello
    [[ $response == *'Hello from Ring 3!'* ]] || fail 'output syscall'
    collect "$id" 0
    start parent
    collect "$id" 42
    start orphan
    collect "$id" 7
    collect "$((id+1))" 42
    start event
    command_line 'top -1' 'event'
    command_line "wake $id" 'OK'
    collect "$id" 17
    start event
    printf 'wait %s\rq' "$id" >&"$input"
    expect 'error: wait interrupted'
    command_line "kill -9 $id" OK
    collect "$id" 137
    start sleep
    command_line 'top -1' 'sleep'
    command_line "kill $id" 'OK'
    collect "$id" 143
    command_line "wait $id" 'error: unknown PID'
    resources
    [[ $totals == "$initial" ]] || fail 'parent, orphan, event or sleep leak'
    echo "PASS $bus 1000 lifetimes, child wait, orphan, event, sleep and exit collection: $totals"

    command_line 'tasks demo' 'started sleep'
    [[ $response =~ counter\ PID\ ([0-9]+).*spin\ PID\ ([0-9]+).*sleep\ PID\ ([0-9]+) ]] || fail 'demo'
    counter=${BASH_REMATCH[1]} spin=${BASH_REMATCH[2]} sleeper=${BASH_REMATCH[3]}
    snapshot
    (( first_pct >= 24 && second_pct >= 24 )) || fail 'starvation'
    command_line ps 'counter'
    row "$counter"
    (( kib==40 && progress>0 )) || fail 'private pages'
    c0=$progress
    row "$spin"
    s0=$progress
    row "$sleeper"
    (( wakes>0 )) || fail 'timer did not wake'
    for ((i=0;i<20;i++)); do
        clock_us
        start_us=$stamp
        command_line 'echo ping' $'\nping\n'
        clock_us
        delta=$((stamp-start_us))
        if (( delta>slowest )); then slowest=$delta; fi
    done
    (( slowest < 1000000 )) || fail 'shell response over 1s'
    printf 'top\r' >&"$input"
    diagnostic 'q quits'
    printf 'q' >&"$input"
    expect 'page '
    command_line ps 'counter'
    row "$counter"
    (( progress>c0 )) || fail 'counter stalled'
    dc=$((progress-c0))
    row "$spin"
    (( progress>s0 )) || fail 'spin stalled'
    ds=$((progress-s0))
    row "$sleeper"
    echo "PASS $bus CPU $first_pct/$second_pct%, progress +$dc/+$ds, wakes $wakes max late $late ms, 20 echo max $slowest us"

    command_line "stop $counter" OK
    command_line ps 'stop'
    row "$counter"
    c0=$progress
    snapshot
    command_line ps 'stop'
    row "$counter"
    [[ $state == stop && $progress == "$c0" ]] || fail 'stopped task ran'
    command_line "cont $counter" OK

    for probe in kernel stack code ud port cr3 vga nx div; do
        case $probe in
            kernel) reason='#14 protection read'; code=139 ;;
            stack) reason='#14 not-present write'; code=139 ;;
            code|vga) reason='#14 protection write'; code=139 ;;
            ud) reason='#6 invalid opcode'; code=132 ;;
            port|cr3) reason='#13 general protection'; code=139 ;;
            nx) reason='#14 protection execute'; code=139 ;;
            div) reason='#0 divide error'; code=136 ;;
        esac
        command_line "tasks fault $probe" "$reason"
        [[ $response =~ started.*PID\ ([0-9]+) ]] || fail 'fault PID'
        id=${BASH_REMATCH[1]}
        [[ $response == *"PID $id ($probe) terminated:"* ]] || fail 'fault attribution'
        command_line "kill $id" 'error: process already exited'
        collect "$id" "$code"
        command_line ps 'spin'
        row "$counter"
        (( progress>c0 )) || fail "peer stopped on $probe"
        c0=$progress
        row "$spin"
        row "$sleeper"
    done
    echo "PASS $bus 9 isolated Ring 3 faults, registers, private data, x87, SSE and controls"
    start reader
    local reader1=$id
    start reader
    snapshot
    command_line ps reader
    row "$reader1"
    (( progress>0 )) || fail 'first reader stalled'
    row "$id"
    (( progress>0 )) || fail 'reader stalled'
    resources
    [[ $response == *'handles=2'* ]] || fail 'readers not independent'
    command_line "kill -9 $reader1" OK
    collect "$reader1" 137
    resources
    [[ $response == *'handles=1'* ]] || fail 'other reader lost'
    command_line "kill -9 $id" OK
    collect "$id" 137
    resources
    [[ $response == *'handles=0'* ]] || fail 'leaked reader'
    command_line 'mkdir jobs'
    edit_line 'edit jobs/log' 'type to append'
    printf -v line '%0511d' 1
    for ((i=0;i<193;i++)); do edit_line "$line"; done
    edit_line ':info' 'draft 98304 B on disk'
    edit_line ':r 1 committed'
    clock_us
    start_us=$stamp
    printf ':w\r' >&"$input"
    sleep 0.01
    clock_us
    queued=$stamp
    printf ':info\r' >&"$input"
    expect 'saved' '>'
    clock_us
    delta=$((stamp-start_us))
    expect 'draft 0 B' '>'
    clock_us
    echo "PASS $bus command sent during write answered in $((stamp-queued)) us"
    edit_line ':r 1 cancelled'
    command_line ':q!'
    resources
    [[ $response =~ save-ms=([0-9]+)\ requests=([0-9]+)\ turns=([0-9]+)\ max-gap-ms=([0-9]+) ]] || fail 'missing I/O metrics'
    (( BASH_REMATCH[2] > 100 && BASH_REMATCH[3] > 0 )) || fail 'short or uninterrupted save'
    echo "PASS $bus save host $delta us; ${BASH_REMATCH[0]}"
    command_line ps 'counter'
    row "$counter"
    (( progress>c0 )) || fail 'no peer progress during edit'
    row "$sleeper"
    echo "PASS $bus under I/O: wakes=$wakes max-late-ms=$late"
    command_line "kill -9 $spin" OK
    collect "$spin" 137
    command_line "kill $counter" OK
    collect "$counter" 143
    command_line "kill $sleeper" OK
    collect "$sleeper" 143
    resources
    [[ $totals == "$initial" ]] || fail "leak after demo: $totals, expected $initial"
    command_line 'tasks demo' 'started counter'
    command_line reboot 'RustFS mounted on /'
    edit_line 'edit jobs/log' '1 | committed'
    edit_line ':p 193' '193 | '
    command_line ':q'
    resources
    [[ $totals == "$initial" ]] || fail 'resources after reboot'
    start reader
    collect "$id" 0
    resources
    [[ $totals == "$initial" ]] || fail 'reader completion leak'
    local -a events=() spins=()
    for ((i=0;i<96;i++)); do start event; events+=("$id"); done
    for ((i=0;i<40;i++)); do start spin; spins+=("$id"); done
    for ((i=0;i<4;i++)); do command_line 'top -1' 'tasks 136'; done
    [[ $response =~ $id[[:space:]]+1[[:space:]]+(ready|run)[[:space:]]+spin ]] || fail 'top truncated'
    command_line ps spin
    for i in "${spins[@]}"; do
        row "$i"
        (( progress>0 )) || fail "starved PID $i"
    done
    for i in "${spins[@]}"; do
        command_line "kill -9 $i" OK
        collect "$i" 137
    done
    for i in "${events[@]}"; do
        command_line "wake $i" OK
        collect "$i" 17
    done
    resources
    [[ $totals == "$initial" ]] || fail 'many processes leaked'
    echo "PASS $bus 40 CPU-bound + 96 waiting, ps, top, wake and cleanup: $totals"
    close_vm

    boot "$diag" "$bus" 512
    resources
    initial=$totals
    # 6 frames for code+data+tables, then two stack tables and only one
    # of the two stack pages fit. No process may become visible.
    command_line 'memlimit 9'
    command_line 'tasks run spin' 'error: out of memory'
    resources
    [[ $totals == "$initial" ]] || fail 'stack allocation rollback'
    # All ten private pages fit, but the first descriptor slab does not.
    command_line 'memlimit 10'
    command_line 'tasks run spin' 'error: out of memory'
    resources
    [[ $totals == "$initial" ]] || fail 'descriptor allocation rollback'
    command_line 'memlimit 11'
    command_line 'tasks run reader' 'error: out of memory'
    resources
    [[ $totals == "$initial" ]] || fail 'reader allocation rollback'
    # The first spin now occupies all eleven available frames.
    start spin
    local survivor=$id
    command_line 'tasks run spin' 'error: out of memory'
    command_line ps spin
    row "$survivor"
    command_line "stop $survivor" OK
    command_line 'top -1' 'stop'
    command_line "cont $survivor" OK
    command_line "kill -9 $id" OK
    collect "$id" 137
    start spin
    command_line "kill $id" OK
    collect "$id" 143
    command_line 'memlimit off'
    resources
    [[ $totals == "$initial" ]] || fail 'cleanup under pressure'
    command_line 'tasks capacity' 'PASS capacity:'
    [[ $response =~ ([0-9]+)\ live,\ ([0-9]+)\ pages\ free ]] || fail 'capacity output'
    (( BASH_REMATCH[1] > 10000 && BASH_REMATCH[2] <= 10 )) || fail 'capacity unexpectedly low'
    echo "PASS $bus ${BASH_REMATCH[1]} live until OOM, ${BASH_REMATCH[2]} pages free, reuse OK"
    resources
    [[ $totals == "$initial" ]] || fail 'capacity leak'
    close_vm
    echo "PASS $bus partial stack OOM, allocation-free termination, reboot, saved file and discard"
}
test_bus sata
test_bus ata

# Drive the emulated keyboard through QEMU, independently of COM1 RX.
cp "$normal" "$work/guest.img"
coproc KEYS { timeout 12s qemu-system-x86_64 -machine q35 -m 512M -smp 1 -nic none \
    -drive "file=$work/guest.img,format=raw,if=ide,index=0" -display none \
    -monitor stdio -serial "file:$work/keyboard.log"; }
pid=$KEYS_PID
input=${KEYS[1]}
for ((i=0;i<100;i++)); do
    if [[ -f $work/keyboard.log && $(<"$work/keyboard.log") == *'rustos$ '* ]]; then break; fi
    sleep .05
done
for key in p s ret; do
    printf 'sendkey %s 30\n' "$key" >&"$input"
    sleep .1
done
printf 'quit\n' >&"$input"
wait "$pid"
[[ $(<"$work/keyboard.log") == *"PID  PPID STATE"* ]] || fail 'PS/2 input'
echo 'PASS PS/2 keyboard to shell via IRQ1'
