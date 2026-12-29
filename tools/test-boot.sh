#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
./tools/build-image.sh

check_boot() (
    local mode=$1 controller=$2 result
    coproc VM { timeout 15s ./run.sh "$mode" --live; }
    local pid=$VM_PID input_fd=${VM[1]} output_fd=${VM[0]}

    expect_prompt() {
        if ! IFS= read -r -t 8 -d '$' -u "$output_fd" result ||
            [[ "$result" != *"$1"* || "$result" != *rustos ]]; then
            echo "$mode: expected '$1' before prompt, got '$result'" >&2
            return 1
        fi
    }

    expect_prompt "$controller - verified 512 bytes at LBA 1"
    printf 'mem\r' >&"$input_fd"
    expect_prompt 'BIOS usable RAM:'
    [[ $result =~ RAM:\ ([0-9]+)\ KiB ]]
    local kib=${BASH_REMATCH[1]}
    if (( kib < 500 * 1024 || kib > 512 * 1024 )); then
        echo "$mode: unexpected BIOS RAM size ($kib KiB)" >&2
        exit 1
    fi
    printf 'disk\r' >&"$input_fd"
    expect_prompt "$controller - verified 512 bytes at LBA 1"
    printf 'ascii\r' >&"$input_fd"
    expect_prompt '( o.o )'
    printf 'echo okz\177\r' >&"$input_fd"
    expect_prompt $'\nok\r'
    printf '\001x' >&"$input_fd"
    wait "$pid"
    echo "PASS  $controller  512 MiB  BIOS $kib KiB  shell"
)

check_boot sata SATA/AHCI
check_boot ata ATA/IDE
