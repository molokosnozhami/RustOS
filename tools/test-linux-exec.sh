#!/usr/bin/env bash
# Native EXEC rollback, including a late failure under physical memory pressure.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
if [[ ${1:-} == --built ]]; then shift; else ./tools/build-image.sh; fi
(( $# == 0 )) || { echo "usage: $0 [--built]" >&2; exit 2; }
source tools/guest.sh
work=$(mktemp -d target/linux-exec.XXXXXXXX)
trap 'rm -rf -- "$work"' EXIT
RUSTOS_SDK_OUT="$work/sdk" ./sdk/build.sh tools/linux-exec.c "$work/exec14"
cc -Os -Wall -Wextra -Werror -s -static -no-pie -fno-pie -fno-stack-protector \
   -ffreestanding -nostdlib -o "$work/hello14" tools/linux/hello.c
printf 'int main(void) {return 0;}\n' | cc -no-pie -x c -o "$work/dyn14" -
head -c 19 "$work/hello14" > "$work/trunc14"
cp --reflink=auto target/rust-os.img "$work/source.img"
for name in exec14 hello14 dyn14 trunc14; do
    target/mkfs "$work/source.img" --put-copy "$work/$name" "/bin/$name"
done
for bus in sata ata; do
    echo "$bus, ${RUSTOS_CPUS:-1} CPU, 512 MiB"
    boot "$work/source.img" "$bus" 512
    command_line exec14 'PASS exec14'
    echo "$response"
    [[ $response == *'exec14 rollback: 7 errors, 4 OOM'*'exec-ok'* ]]
    command_line 'mem -v' 'tasks=1 handles=3 statuses=0'
    close_vm
done
