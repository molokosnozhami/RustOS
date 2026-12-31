#!/usr/bin/env bash
# Full /bin/sh image, disposable RustFS, one CPU, legacy BIOS.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
source tools/guest.sh
source tools/check-jobs.sh
./tools/build-image.sh
work=$(mktemp -d target/shell.XXXXXXXX)
trap 'rm -rf -- "$work"' EXIT
cc -std=c11 -O2 -Wall -Wextra -Werror tools/test-parser.c -o "$work/parser"
"$work/parser" "$work/big"
disk=$work/base.img
cp --reflink=auto target/rust-os.img "$disk"
./tools/rustfs.sh "$disk" put "$work/big" /big
./tools/rustfs.sh "$disk" put tools/terminal-demo.sh /demo
./tools/rustfs.sh "$disk" put tools/pipe-stress.sh /stress
./sdk/build.sh tools/tty-probe.c "$work/tty-probe"
./tools/rustfs.sh "$disk" put "$work/tty-probe" /bin/tty-probe
./sdk/build.sh tools/dir-grant.c "$work/dir-grant"
./tools/rustfs.sh "$disk" put "$work/dir-grant" /bin/dir-grant
guest_timeout=180s
bytes=$(stat -c %s target/kernel.elf)
fail(){ echo "FAIL $bus: expected $1, got: ${response: -800}" >&2; exit 1; }
# A dollar in an expansion or a prompt repainted in the middle of
# editing is not the final prompt on its own line.
prompt(){
    local part
    response=
    while IFS= read -r -t "${2:-15}" -d '$' -u "$output" part; do
        response+=${part//$'\r'/}
        if [[ $response == *$'\nrustos' || $response == *$'\033[2Jrustos' || $response == *$'\033[?25hrustos' ]]; then
            [[ $response == *"$1"* ]] || fail "$1"
            return
        fi
        response+='$'
    done
    response+=$part
    fail "prompt ($1)"
}
cmd(){ printf '%s\r' "$1" >&"$input"; prompt "${2:-rustos}" "${3:-15}"; }
meters(){
    cmd "mem -v" "tasks=1 handles=3 statuses=0"
    meter=${response#*tasks=}
    echo "$bus: ${response#*BIOS }"
}
for bus in sata ata; do
    boot "$disk" "$bus" 512
    [[ $response == *'/bin/sh | help'* ]] || fail 'Ring 3 shell'
    meters
    cmd '/bin/dir-grant' 'PASS directory grant'
    cmd 'mkdir notes'
    cmd 'cd notes'
    cmd 'NAME="старый ПК"'
    cmd 'echo "Привет, $NAME" > log'
    cmd 'echo "ещё строка" >> log'
    cmd 'cat log | grep "ПК" | wc -l' $'\n1\n'
    cmd 'cat missing 2> errors || echo "Файл не найден"' $'\nФайл не найден\n'
    cmd 'cat errors' 'missing: not found'
    cmd $'for item in один два три\rdo\recho "$item" >> log\rdone'
    cmd 'head -n 2 log' $'\nПривет, старый ПК\nещё строка\n'
    cmd 'tail -n 2 log' $'\nдва\nтри\n'
    cmd 'sleep 30 &' 'Running sleep'
    cmd 'jobs' 'Running sleep'
    cmd 'jobs | grep Running' 'Running sleep'
    cmd 'stop $!' 'Stopped sleep'
    cmd 'bg $!' 'Running sleep'
    cmd 'kill $!; wait $!; echo $?' $'\n143\n'
    printf 'sleep 30 | cat\r' >&"$input"
    sleep .25
    printf '\032' >&"$input"
    prompt 'Stopped sleep |'
    cmd 'bg' 'Running sleep'
    printf 'fg\r' >&"$input"
    sleep .25
    printf '\003' >&"$input"
    prompt rustos
    cmd 'echo $?' $'\n130\n'
    cmd "write nested 'sleep 30 | cat'"
    printf 'sh nested\r' >&"$input"
    sleep .25
    printf '\003' >&"$input"
    prompt rustos
    cmd 'echo $?' $'\n130\n'
    meters
    echo "PASS $bus Cyrillic, redirections, jobs, Ctrl-Z/bg/fg/Ctrl-C"
    cmd 'reboot' 'RustFS mounted on /'
    cmd 'wc -l notes/log' $'\n5\n'
    cmd 'sh /demo again "two words"; echo $?' $'\n7\n'
    for token in $'\n1\n' 'Running sleep' 'wait=143' '2:again again two words' 'loop=b' 'missing: not found'; do
        [[ $response == *"$token"* ]] || fail "$token"
    done
    cmd 'cat /boot/kernel.elf | cat | count' "bytes=$bytes "
    cmd 'cat /boot/kernel.elf | head -n 1 | wc -l' $'\n1\n'
    cmd 'count < /boot/kernel.elf' "bytes=$bytes "
    cmd 'cat missing 2>&1 | grep missing' $'\nmissing: not found\n'
    cmd 'echo KEEP > guard'
    cmd 'echo bad > guard; echo "oops' 'unclosed quote'
    cmd 'echo bad > guard; echo $(no)' 'unsupported shell expression'
    cmd 'echo bad > guard | no-such | wc' 'no-such: not found'
    cmd 'help < missing > guard' 'missing: not found'
    cmd 'cat guard' $'\nKEEP\n'
    cmd 'tty-probe background & wait $!; echo $?' $'\n42\n'
    cmd 'tty-probe' $'\033[0m\033[?25h'
    cmd 'echo $?' $'\n132\n'
    cmd "write broken 'echo NO > guard'"
    cmd "append broken \"echo 'unfinished\""
    cmd 'sh broken' 'broken:2:'
    cmd 'sh /big' '/big:2050:'
    cmd 'cat guard' $'\nKEEP\n'
    cmd 'help cat | grep stream' 'stream bytes'
    cmd 'ls /bin' 'hello'
    cmd 'cp guard bak; mv bak moved; cat moved' $'\nKEEP\n'
    cmd 'export YES=OK; LOCAL=hidden; env | grep YES' $'\nYES=OK\n'
    cmd 'env | grep LOCAL || echo private' $'\nprivate\n'
    cmd 'echo /bin/co*' '/bin/count'
    cmd 'cd notes | cat; pwd' $'\n/\n'
    cmd 'top > flat; cat flat' 'PPID'
    [[ $response != *$'\033'* ]] || fail 'plain redirected output'
    echo "PASS $bus script after reboot, binary pipe $bytes B, early EOF and rollback"
    cmd $'echo Приет\033[D\033[Dв' $'\nПривет\n'
    cmd $'echo draft\033[A\033[B' $'\ndraft\n'
    cmd $'echo "gua\t"' $'\nguard\n'
    cmd $'echo 1\027OK' $'\nOK\n'
    cmd 'history -c'
    cmd 'history off'
    cmd 'echo secret'
    cmd 'history on'
    cmd ' echo private'
    cmd 'history'
    [[ $response != *private* && $response != *secret* ]] || fail 'private history'
    cmd 'echo wanted'
    cmd $'\022want\r' $'\nwanted\n'
    cmd 'sleep 1 &' 'Running sleep'
    printf 'echo Приет\033[D\033[D' >&"$input"
    sleep 1.4
    cmd 'в' $'\nПривет\n'
    [[ $response == *'Done(0) sleep'* ]] || fail 'notice during input'
    printf -v long '%0900d' 1
    cmd $'echo '"$long"$'\033[DX\033[F' "X1"
    # Read the echo concurrently, including the re-painted prompt.
    # A rejected oversized line must NOT execute even the first command.
    printf -v long '%017000d' 1
    exec {feedfd}>&"$input"
    printf 'echo NO > guard; echo %s\r' "$long" >&"$feedfd" &
    sender=$!
    prompt 'input rejected' 40
    wait "$sender"
    exec {feedfd}>&-
    cmd 'cat guard' $'\nKEEP\n'
    printf 'count\rabc\r\004' >&"$input"
    prompt 'bytes=4 lines=1'
    printf 'less guard\rq' >&"$input"
    prompt 'RustOS / less'
    printf 'top\rq' >&"$input"
    prompt 'RustOS / top'
    printf 'edit notes/log\r' >&"$input"
    expect '1 | Привет' '>'
    edit_line $'\006три' '5 | три'
    printf '\033[5~' >&"$input"
    expect '1 | Привет' '>'
    edit_line 'discard'
    cmd ':q!'
    cmd 'wc -l notes/log' $'\n5\n'
    echo "PASS $bus history, UTF-8 editing, wrapped line, Tab, Ctrl-D, top, less, edit"
    cmd reboot 'RustFS mounted on /'
    meters
    initial=$meter
    cmd 'sh /stress' 'stress-ok' 100
    [[ $(grep -c '^sample$' <<<"$response") == 200 ]] || fail '200 pipes'
    meters
    [[ $meter == "$initial" ]] || fail "resources: $initial"
    many_jobs
    cmd simple 'RustOS rescue'
    cmd 'mem -v' 'Free frames:'
    echo "$response"
    cmd shell 'RustOS /bin/sh'
    close_vm
    echo "PASS $bus 200 pipelines, no resource drift, recovery and restart"
    small_ram_jobs
    if [[ ${RUSTOS_JOBS_OOM:-0} == 1 ]]; then
        full_ram_jobs
    fi
done
./tools/test-keyboard.sh
