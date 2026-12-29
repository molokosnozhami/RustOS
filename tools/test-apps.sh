#!/usr/bin/env bash
# Run only disposable, single-core BIOS guests. No access to .rustos.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
source tools/guest.sh
./tools/build-image.sh
RUSTOS_MEMORY_TEST=1 ./tools/build-image.sh
work=$(mktemp -d target/programs.XXXXXXXX)
cleanup(){
    for file in "$work"/*; do
        if [[ -f $file ]]; then unlink "$file"; fi
    done
    rmdir "$work"
}
trap cleanup EXIT
disk=$work/base.img
cp "$normal" "$disk"
rustc --edition 2021 tools/app-fixtures.rs -o "$work/fixtures"
"$work/fixtures" "$work"
./sdk/build.sh tools/abi-probe.c "$work/probe"
cp sdk/rustos.rs sdk/abi.rs "$work/"
./sdk/build.sh "$work/hello.rs" "$work/v2"
put(){ ./tools/rustfs.sh "$disk" put "$1" "$2"; }
for name in probe bad magic wrong offset phdr permissions dynamic interp tls abi align filelen overlap overflow kernel entry reloc nosections; do
    put "$work/$name" "/bin/$name"
done
put "$work/bytes" /bytes
put "$work/empty" /empty
resources(){
    command_line 'tasks stats' 'tasks=0 waiters=0 statuses=0 handles=0'
    [[ $response =~ free=([0-9]+)\ tables=([0-9]+) ]]
    totals="${BASH_REMATCH[1]} ${BASH_REMATCH[2]}"
}
for bus in sata ata; do
    boot "$disk" "$bus" 512
    if msg=$(./tools/rustfs.sh "$work/guest.img" put "$work/v2" /bin/hello 2>&1); then
        echo 'unlocked QEMU disk' >&2; exit 1
    fi
    [[ $msg == 'disk busy' ]]
    echo "PASS $bus import refused on running disk"
    resources
    base=$totals
    command_line '/bin/hello Мир Rust' 'Привет, RustOS! v1 PID=2'
    [[ $response == *'arg: Мир'*'arg: Rust'*'PID 2 exit 0'* ]]
    command_line 'cd /bin'
    command_line './hello relative' 'PID 3 exit 0'
    command_line 'cd /'
    command_line 'hello path' 'PID 4 exit 0'
    command_line 'nosections' 'PID 5 exit 0'
    command_line 'not-found' 'error: program not found'
    reject(){
        command_line "$1" "error: ELF: $2"
        resources
        [[ $totals == "$base" ]]
    }
    reject bad truncated
    reject magic 'invalid magic'
    reject wrong 'need x86-64'
    reject offset truncated
    reject phdr truncated
    reject permissions 'invalid permissions'
    reject dynamic 'dynamic linking'
    reject interp interpreter
    reject tls TLS
    reject abi 'missing RustOS'
    reject align 'invalid segment alignment'
    reject filelen 'filesz exceeds memsz'
    reject overlap 'overlapping load pages'
    reject overflow 'address overflow'
    reject kernel 'outside image'
    reject entry 'entry not in'
    reject reloc 'relocation sections'
    echo "PASS $bus PATH, Cyrillic, stripped image without sections, 17 malformed/unsupported files"
    command_line 'count empty' 'bytes=0 lines=0'
    command_line 'count bytes' 'bytes=22001 lines=4'
    printf 'count\rabc\rxy\004' >&"$input"
    expect 'bytes=6 lines=2'
    command_line 'copy bytes /./bytes' 'same file'
    [[ $response == *'exit 1'* ]]
    command_line 'write result original'
    command_line 'copy bytes result' 'exit 0'
    command_line 'copy result second' 'exit 0'
    for ((i=0;i<20;i++)); do
        command_line 'probe' 'PASS ABI'
        [[ $response == *'exit 23'* ]]
    done
    command_line 'probe x' 'arg: exec-ok'
    [[ $response == *'exit 0'* ]]
    command_line 'probe f' '#6 invalid opcode'
    [[ $response == *'exit 132'* ]]
    resources
    [[ $totals == "$base" ]]
    command_line 'reboot' 'RustFS mounted on /'
    command_line 'count second' 'bytes=22001 lines=4'
    close_vm
    guest=$work/guest.img
    for name in result second; do
        ./tools/rustfs.sh "$guest" get "/$name" | cmp - "$work/bytes"
    done
    echo "PASS $bus stdin, EOF, short writes, binary compare after reboot, 20 ABI runs: $totals"
    before=$(./tools/rustfs.sh "$guest" get /boot/kernel.elf | sha256sum)
    ./tools/rustfs.sh "$guest" put "$work/v2" /bin/hello
    after=$(./tools/rustfs.sh "$guest" get /boot/kernel.elf | sha256sum)
    [[ $after == "$before" ]]
    if msg=$(./tools/rustfs.sh "$guest" apps 2>&1); then echo 'overwrote a custom app' >&2; exit 1; fi
    [[ $msg == *'existing file differs'* ]]
    mv -T "$guest" "$work/v2.img"
    boot "$work/v2.img" "$bus" 512
    command_line 'hello' 'Привет, RustOS! v2 PID=2'
    close_vm
    echo "PASS $bus hello v1 -> v2, identical kernel SHA256: $after"

    boot "$diag" "$bus" 512
    resources
    base=$totals
    for limit in 4 22 24; do
        command_line "memlimit $limit"
        command_line hello 'error: out of memory'
        command_line 'memlimit off'
        resources
        [[ $totals == "$base" ]]
    done
    command_line hello 'exit 0'
    close_vm
    small=$(mktemp "$work/small.XXXXXXXX")
    bytes=$(stat -c %s target/kernel.elf)
    target/mkfs "$small" --sectors "$((272 + (bytes - 424 + 503) / 504))" --kernel target/kernel.elf
    dd if="$normal" of="$small" bs=512 count=128 conv=notrunc status=none
    truncate -s 8M "$small"
    target/mkfs "$small" --base-copy target/apps
    ./tools/rustfs.sh "$small" put "$work/bytes" /bytes
    boot "$small" "$bus" 512
    command_line 'write result original'
    command_line df ' free '
    usage=$response
    command_line 'copy bytes result' 'copy: disk full'
    [[ $response == *'exit 1'* ]]
    command_line df ' free '
    [[ $response == "$usage" ]]
    command_line reboot 'RustFS mounted on /'
    command_line 'cat result' 'original'
    close_vm
    echo "PASS $bus OOM cleanup; full disk retained original after reboot"
done
