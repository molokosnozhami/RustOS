#!/usr/bin/env bash
# Requires an unprivileged Linux x86-64 user; root bypasses chmod-based DAC.
set -euo pipefail
cd "$(dirname "$0")/.."
if (( EUID==0 ));then echo 'Use an unprivileged Linux user for the host reference.' >&2; exit 2; fi
if [[ ${1:-} != --built ]]; then ./tools/build-image.sh; fi
source tools/guest.sh
work=$(mktemp -d "$PWD"/target/linux-resource.XXXXXXXX)
cleanup(){
    if [[ -n ${VM_PID:-} ]]; then
        printf '\001x' >&"$input" || true
        wait "$VM_PID" || true
    fi
    rm -rf -- "$work"
}
trap cleanup EXIT
cc -Os -Wall -Wextra -Werror -s -static -no-pie -fno-pie -fno-stack-protector \
    -ffreestanding -nostdlib -o "$work/access14" tools/linux/access14.c
RUSTOS_SDK_OUT="$work/apps" ./sdk/build.sh tools/linux-resources.c "$work/limits14"
printf alpha > "$work/allow14"; printf beta > "$work/allow14-other"
cp --reflink=auto target/rust-os.img "$work/base.img"
for name in access14 limits14 allow14 allow14-other;do
    at=/$name
    [[ $name == allow* ]] || at=/bin/$name
    target/mkfs "$work/base.img" --put-copy "$work/$name" "$at"
done
sha256sum "$work/access14"
target/mkfs "$work/base.img" --get /bin/access14 | cmp - "$work/access14"
# On host the temporary prefix differs. No privileged host access is needed.
chmod 400 "$work/allow14"; chmod 000 "$work/allow14-other"
env -i LC_ALL=C "$work/access14" "$work/allow14" "$work/allow14-other"
chmod 600 "$work/allow14-other"
echo 'PASS host Linux file mode reference; executable cmp'
for bus in sata ata;do
    guest_timeout=180s
    if [[ $bus == ata ]];then export RUSTOS_CPUS=4; else export RUSTOS_CPUS=1;fi
    start_vm "$work/base.img" "$bus" 512
    expect 'RustFS mounted on /'
    command_line 'mem -v' 'tasks=1 handles=3 statuses=0'
    before=${response#*tasks=}
    echo "$bus: $response"
    printf 'limits14\r' >&"$input"
    IFS= read -r -t 150 -u "$output" -d '$' response || { echo "$response";exit 1; }
    echo "$response"
    [[ $response == *'PASS Linux: scoped read'* ]]
    command_line 'echo native-alive' $'\nnative-alive\n'
    command_line 'mem -v' 'tasks=1 handles=3 statuses=0'
    echo "$response"
    [[ ${response#*tasks=} == "$before" ]]
    close_vm
    for name in allow14 allow14-other;do
        target/mkfs "$work/guest.img" --get "/$name" | cmp - "$work/$name"
    done
    echo "PASS $bus: resources fully restored"
done
