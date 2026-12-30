#!/usr/bin/env bash
# No libc, dynamic loader or target downloads. Optional: source and output.
set -euo pipefail
sdk=$(cd -- "$(dirname -- "$0")" && pwd)
out="${RUSTOS_SDK_OUT:-$sdk/../target/apps}"
mkdir -p "$out"
release=${RUSTOS_RELEASE:-1}
[[ $release =~ ^[1-9][0-9]{0,8}$ ]] || exit 2
sed -nE 's/^pub const ([A-Z0-9_]+): u64 = ([0-9]+);.*/#define \1 \2/p' "$sdk/abi.rs" > "$out/abi.h"
cc -nostdlib -include "$out/abi.h" -c "$sdk/start.S" -o "$out/start.o"
build() {
    local src=$1 dest=$2
    case "$src" in
        *.rs)
            rustc --edition 2021 -C panic=abort -C opt-level=z -C lto=fat \
                -C relocation-model=static -C code-model=large -C codegen-units=1 \
                -C linker=ld.lld -C strip=symbols -C link-arg=-nostdlib -C link-arg=-static \
                -C link-arg="-T$sdk/app.ld" -C link-arg="$out/start.o" "$src" -o "$dest" ;;
        *.c)
            cc -std=c11 -Os -ffreestanding -fno-stack-protector -fno-pie -mcmodel=large "-DROS_RELEASE=\"$release\"" \
                -Wall -Wextra -Werror -I"$sdk" -I"$out" -c "$src" -o "$out/program.o"
            ld.lld -static -s --gc-sections -z max-page-size=4096 -T "$sdk/app.ld" \
                "$out/start.o" "$out/program.o" -o "$dest" ;;
        *) echo "expected .rs or .c" >&2; exit 1 ;;
    esac
    # Private EI_OSABI, EI_ABIVERSION. Do this last, after stripping.
    printf '\376\001' | dd of="$dest" bs=1 seek=7 conv=notrunc status=none
    stat -c '%n: %s bytes' "$dest"
}
if (( $# == 0 )); then
    build "$sdk/hello.rs" "$out/hello"
    build "$sdk/count.c" "$out/count"
    build "$sdk/copy.c" "$out/copy"
    build "$sdk/box.c" "$out/box"
    build "$sdk/sh.c" "$out/sh"
    build "$sdk/net.c" "$out/net"
    build "$sdk/desktop/wm.c" "$out/startx"
    build "$sdk/desktop/tiles.c" "$out/tiles"
    build "$sdk/pixels.rs" "$out/pixels"
elif (( $# == 2 )); then
    build "$1" "$2"
else
    echo "usage: $0 [source.c|source.rs output]" >&2
    exit 2
fi
