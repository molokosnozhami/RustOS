#!/usr/bin/env bash
set -euo pipefail

root_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root_dir"

out=target
options=()
if [[ ${RUSTOS_MEMORY_TEST:-0} == 1 ]]; then
    out=target/memory-test
    options=(--features memory-test --target-dir "$out")
fi
mkdir -p "$out"
RUSTOS_SDK_OUT="$out/apps" ./sdk/build.sh

cargo build --release "${options[@]}"
cp "$out"/x86_64-unknown-linux-gnu/release/os "$out"/kernel.elf
rustc --edition=2021 -O tools/mkfs.rs -o "$out"/mkfs

rustc --edition=2021 --target x86_64-unknown-linux-gnu \
    -C linker=ld.lld -C link-arg=-Tboot/loader.ld -C link-arg=-nostdlib \
    -C relocation-model=static -C no-redzone=yes -C panic=abort \
    -C opt-level=z -C lto=fat -C codegen-units=1 --cfg loader boot/loader.rs -o "$out"/loader.elf
objcopy -O binary "$out"/loader.elf "$out"/loader.bin
loader_size=$(stat -c %s "$out"/loader.bin)
sectors=$(( (loader_size + 511) / 512 ))
if (( sectors < 1 || sectors > 127 )); then
    echo "stage 2 must fit between the BIOS sector and RustFS" >&2
    exit 1
fi

# The last sector is zero padded in the new image. od treats an odd final
# byte as the low byte of a word on this x86-64 build host.
words=$(od -An -v -tu2 "$out"/loader.bin)
sum=0
for word in $words; do sum=$(( (sum + word) & 65535 )); done
as --32 --defsym LOADER_SECTORS="$sectors" --defsym LOADER_SUM="$sum" boot/boot.S -o "$out"/boot.o
ld -m elf_i386 -T boot/boot.ld -o "$out"/boot.elf "$out"/boot.o
objcopy -O binary "$out"/boot.elf "$out"/boot.bin

boot_size="$(stat -c '%s' "$out"/boot.bin)"
if [[ "$boot_size" -ne 512 ]]; then
    echo "boot sector must be exactly 512 bytes, got $boot_size" >&2
    exit 1
fi

# Publish a fresh zero-padded image only when both payloads are complete.
image=$(mktemp "$out"/rust-os.img.XXXXXXXX)
trap 'rm -f -- "$image"' EXIT
"$out"/mkfs "$image" "$@" --kernel "$out"/kernel.elf
"$out"/mkfs "$image" --base-copy "$out/apps"
dd if="$out"/boot.bin of="$image" bs=512 seek=0 conv=notrunc status=none
dd if="$out"/loader.bin of="$image" bs=512 seek=1 conv=notrunc status=none
cp --reflink=auto "$image" "$out"/rust-rescue.img
"$out"/mkfs "$image" --apps-copy "$out/apps"
mv -T -- "$image" "$out"/rust-os.img
trap - EXIT

echo "built $out/rust-os.img (loader: $loader_size bytes, /boot/kernel.elf: $(stat -c %s "$out"/kernel.elf) bytes)"
