#!/usr/bin/env bash
# The fault and wrong-entry cases are run only on a disposable RustOS guest.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ ${1:-} != --built ]]; then ./tools/build-image.sh; fi
source tools/guest.sh
work=$(mktemp -d target/linux-context.XXXXXXXX)
trap 'if [[ -n ${VM_PID:-} ]]; then printf "\001x" >&"$input" || true; fi
rm -f -- "$work/guest.img" "$work/context" "$work/base.img" "$work/from-guest" "$work/native" "$work/native.c"
rmdir "$work"' EXIT
cc -nostdlib -static -no-pie -s tools/linux-context.S -o "$work/context"
cat > "$work/native.c" <<'PROBE'
#include "rustos.h"
int app_main(int argc, char **argv, char **envp) {
    (void)argc; (void)argv; (void)envp;
    long n = SYS_PID;
    // Neither native PID nor Linux close(-1) may run via this wrong gate.
    __asm__ volatile ("syscall" : "+a"(n) : "D"(-1L) : "rcx", "r11", "cc", "memory");
    if (n != -ENOSYS || pid() <= 0) return 1;
    print("native gate OK\n");
    return 0;
}
PROBE
./sdk/build.sh "$work/native.c" "$work/native"
[[ $("$work/context" A | "$work/context" B) == B ]]
cp --reflink=auto target/rust-os.img "$work/base.img"
./tools/rustfs.sh "$work/base.img" put "$work/context" /bin/context
./tools/rustfs.sh "$work/base.img" put "$work/native" /bin/test-gate
./tools/rustfs.sh "$work/base.img" get /bin/context > "$work/from-guest"
cmp "$work/context" "$work/from-guest"
sha256sum "$work/context" "$work/from-guest"
status() {
    command_line 'echo $?' 'echo '
    expect $'\n'"$1"$'\n'
}
meter() {
    command_line 'mem -v' 'tasks=1 handles=3 statuses=0'
    [[ $response =~ free=([0-9]+)\ tables=([0-9]+)\ heap=([0-9]+) ]]
    meter=${BASH_REMATCH[0]}
}
for bus in sata ata; do
    RUSTOS_CPUS=1
    if [[ $bus == ata ]]; then RUSTOS_CPUS=4; fi
    boot "$work/base.img" "$bus" 512
    [[ $response == *"SMP online=$RUSTOS_CPUS"* ]]
    meter; before=$meter
    for _ in {1..3}; do
        command_line 'linux /bin/context A | linux /bin/context B' $'\nB'
        status 0
    done
    command_line 'linux /bin/context X'
    status 0
    command_line '/bin/test-gate' 'native gate OK'
    status 0
    for mode in R K; do
        command_line "linux /bin/context $mode"
        status 139
        command_line 'hello OK' 'arg: OK'
    done
    meter
    [[ $meter == "$before" ]]
    echo "PASS Linux $bus/$RUSTOS_CPUS FS pipeline x3, wrong entry, EFAULT, supervisor and RX faults; $meter"
    close_vm
done

RUSTOS_CPUS=1
boot "$work/base.img" sata 512 qemu64,-syscall
command_line 'linux /bin/context A' 'CPU lacks SYSCALL'
command_line 'hello OK' 'arg: OK'
close_vm
echo 'PASS missing SYSCALL is not fatal for native apps'
