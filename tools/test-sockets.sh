#!/usr/bin/env bash
# Exhaust real guest memory, not a mock allocator or a counted capacity.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
source tools/guest.sh
if [[ ${1:-} != --built ]]; then ./tools/build-image.sh; fi
work=$(mktemp -d target/sockets.XXXXXXXX)
cleanup(){
    if [[ -n ${VM_PID:-} ]]; then
        printf '\001x' >&"$input" || true
        wait "$VM_PID" || true
    fi
    rm -rf -- "$work"
}
trap cleanup EXIT
./sdk/build.sh tools/socket-stress.c "$work/stress"
cp --reflink=auto target/rust-os.img "$work/base.img"
./tools/rustfs.sh "$work/base.img" put "$work/stress" /bin/stress
measure(){
    command_line "mem -v" "tasks=1 handles=3 statuses=0"
    meter=${response#*tasks=}
    echo "$response"
}
exhaust(){
    printf 'stress %s\r' "$1" >&"$input"
    IFS= read -r -t 240 -d '$' -u "$output" response || { echo "timeout: $response"; exit 1; }
    echo "$response"
    [[ $response == *'PASS exhaustion, sparse close, reuse'* ]]
    measure
    [[ $meter == "$before" ]]
}
for mem in 16 512; do
    for bus in sata ata; do
        machine=q35
        [[ $bus == sata ]] || machine=pc
        cp --reflink=auto "$work/base.img" "$work/guest.img"
        coproc VM { timeout 540s qemu-system-x86_64 -machine "$machine" -smp 1 -m "${mem}M" \
            -nic user,model=e1000,ipv6=off -display none -monitor none -serial mon:stdio \
            -drive "file=$work/guest.img,format=raw,if=ide,index=0"; }
        pid=$VM_PID
        input=${VM[1]}
        output=${VM[0]}
        expect 'RustFS mounted on /'
        command_line 'net dhcp' 'IPv4 10.0.2.15/24'
        echo "$bus $mem MiB"
        measure
        before=$meter
        exhaust tcp
        exhaust udp
        if [[ $mem == 512 ]]; then
            # One process is killed, another interrupted. Both leave
            # sockets open deliberately, to exercise bulk descriptor drop.
            command_line 'stress hold &' 'Running stress'
            [[ $response =~ \[([0-9]+)\] ]]
            first=${BASH_REMATCH[1]}
            sleep .3
            command_line 'stress hold &' 'Running stress'
            sleep .3
            command_line 'net stats' 'sockets=320 (RAM)'
            command_line "kill $first"
            printf 'fg\r' >&"$input"
            sleep .3
            printf '\003' >&"$input"
            expect rustos
            command_line wait
            command_line 'net stats' 'sockets=0 (RAM)'
            measure
            [[ $meter == "$before" ]]
        fi
        command_line 'ping -c 1 10.0.2.2' 'seq=1'
        close_vm
        echo "PASS $bus $mem MiB socket stress, restored resources and ping"
    done
done
