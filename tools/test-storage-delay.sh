#!/usr/bin/env bash
# A completed write can take longer than one million guest polls. Do not
# reissue the command: verify the bytes after a reboot of this private copy.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
source tools/guest.sh
if [[ ${1:-} != --built ]]; then ./tools/build-image.sh; fi
work=$(mktemp -d target/delay.XXXXXXXX)
trap 'if [[ -n ${VM_PID:-} ]]; then kill "$VM_PID" 2>/dev/null || true; fi; rm -rf -- "$work"' EXIT
for machine in pc q35; do
    cp --reflink=auto target/rust-os.img "$work/guest.img"
    coproc VM { exec timeout 90s qemu-system-x86_64 -machine "$machine" -m 512M -smp 1 \
        -nic none -display none -monitor none -serial mon:stdio \
        -drive "file=$work/guest.img,format=raw,if=ide,index=0,throttling.iops-write=2"; }
    pid=$VM_PID
    input=${VM[1]}
    output=${VM[0]}
    expect 'RustFS mounted on /'
    printf 'echo durable > slow\r' >&"$input"
    IFS= read -r -t 60 -u "$output" -d '$' response
    echo "$response"
    [[ $response != *'failed'* && $response != *'storage:'* ]]
    command_line 'cat slow' $'\ndurable\n'
    command_line reboot 'RustFS mounted on /'
    command_line 'cat slow' $'\ndurable\n'
    close_vm
    target/mkfs "$work/guest.img" --check
    printf 'durable\n' | cmp - <(target/mkfs "$work/guest.img" --get /slow)
    echo "PASS $machine delayed write, readback and reboot"
done
