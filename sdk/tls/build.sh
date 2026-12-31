#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
if [[ -v RUSTOS_TLS_TEST_CA ]]; then
    if [[ ! -f ../../.tls-lab-only || $RUSTOS_TLS_TEST_CA != /* || ! -s $RUSTOS_TLS_TEST_CA ]]; then
        echo "TLS: require .tls-lab-only in a disposable test copy and absolute DER path" >&2
        exit 1
    fi
    echo "TLS LAB ONLY: replacing all public CA roots with $RUSTOS_TLS_TEST_CA" >&2
fi
export RUSTFLAGS='-C relocation-model=static -C code-model=large -C no-redzone=yes'
export CFLAGS_x86_64_unknown_linux_gnu='-mcmodel=large -fno-stack-protector -mno-red-zone -fno-pie'
cargo build --release --locked --target x86_64-unknown-linux-gnu --target-dir "$1" --manifest-path Cargo.toml
