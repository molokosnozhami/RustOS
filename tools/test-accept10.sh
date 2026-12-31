#!/usr/bin/env bash
# Private copies only. No path to physical or persistent disks is accepted.
set -euo pipefail
cd "$(dirname "$0")/.."
source tools/guest.sh
if [[ ${1:-} != --built ]]; then ./tools/build-image.sh; fi
work=$(mktemp -d target/accept10.XXXXXXXX)
cleanup(){
    if [[ -n ${VM_PID:-} ]]; then
        printf '\001x' >&"$input" || true
        wait "$VM_PID" || true
    fi
    rm -rf -- "$work"
}
trap cleanup EXIT
disk=$work/base.img
cp --reflink=auto target/rust-os.img "$disk"
export RUSTOS_SDK_OUT=$work/sdk
./sdk/build.sh tools/accept10.c "$work/accept10"
./sdk/build.sh tools/authority-probe.rs "$work/check10"
./tools/rustfs.sh "$disk" put "$work/accept10" /bin/accept10
./tools/rustfs.sh "$disk" put "$work/check10" /bin/check10
printf alpha >"$work/a"
printf beta >"$work/b"
./tools/rustfs.sh "$disk" put "$work/a" /qa-a
./tools/rustfs.sh "$disk" put "$work/b" /qa-ab
for cpu in 1 4; do
    for bus in sata ata; do
        machine=q35
        [[ $bus == sata ]] || machine=pc
        cp --reflink=auto "$disk" "$work/guest.img"
        coproc VM { exec timeout 90s qemu-system-x86_64 -machine "$machine" -smp "$cpu" \
            -m 512M -nic user,model=e1000,ipv6=off,restrict=on \
            -display none -monitor none -serial mon:stdio \
            -drive "file=$work/guest.img,format=raw,if=ide,index=0"; }
        pid=$VM_PID
        input=${VM[1]}
        output=${VM[0]}
        expect 'RustFS mounted on /'
        command_line 'net static 10.0.2.15/24 10.0.2.2 10.0.2.3' 'IPv4 10.0.2.15/24'
        command_line 'mem -v' 'tasks=1 handles=3 statuses=0'
        before=${response#*tasks=}
        command_line 'accept10' 'PASS acceptance 1+2'
        echo "$bus CPU=$cpu: $response"
        command_line 'net stats' 'sockets=0 (RAM)'
        command_line 'mem -v' 'tasks=1 handles=3 statuses=0'
        echo "$response"
        [[ ${response#*tasks=} == "$before" ]] || { echo "before: $before"; exit 1; }
        close_vm
        ./tools/rustfs.sh "$work/guest.img" get /qa-a | cmp - "$work/a"
        ./tools/rustfs.sh "$work/guest.img" get /qa-ab | cmp - "$work/b"
    done
done
