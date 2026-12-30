#!/usr/bin/env bash
# Verify file-based boot and interrupted upgrades without touching .rustos.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
source tools/guest.sh
./tools/build-image.sh
cargo build --release --features boot-growth --target-dir target/boot-growth
rustc --edition=2021 --test -O src/fs.rs -o target/test-loader
work=$(mktemp -d target/loader.XXXXXXXX)
cleanup() {
    local file
    for file in "$work"/*.img "$work"/run.sh "$work"/hooks/* "$work"/target/* "$work"/.rustos/*; do
        if [[ -f $file ]]; then unlink "$file"; fi
    done
    for dir in "$work/hooks" "$work/target" "$work/.rustos" "$work"; do
        if [[ -d $dir ]]; then rmdir "$dir"; fi
    done
}
trap cleanup EXIT
(cd "$work"; ../test-loader --ignored boot_image_fixtures)

large=$work/fragmented.img
cmp -n 65536 "$normal" "$large"
for bus in sata ata; do
    boot "$large" "$bus" 512
    [[ $response == *'PASS large ELF and zeroed BSS'* ]]
    command_line memtest 'PASS 4096'
    command_line reboot 'PASS large ELF and zeroed BSS'
    close_vm
    echo "PASS $bus fragmented kernel $(stat -c %s target/boot-growth/x86_64-unknown-linux-gnu/release/os) bytes, 2 MiB extra BSS, unchanged boot area"
done

# The BIOS path must also follow fragmented extents, not a fixed raw kernel.
target/mkfs "$work/large-usb.img" --usb-live "$large" "$normal"
printf '\202' | dd of="$work/large-usb.img" bs=1 seek=509 count=1 conv=notrunc status=none
coproc VM { exec timeout 45s qemu-system-x86_64 -machine q35 -m 512M -smp 4 -nic none \
    -device pci-ohci,id=u -drive "file=$work/large-usb.img,format=raw,if=none,id=stick" \
    -device usb-storage,bus=u.0,drive=stick,bootindex=1 -display none -monitor none -serial mon:stdio; }
pid=$VM_PID
input=${VM[1]}
output=${VM[0]}
expect 'PASS large ELF and zeroed BSS'
[[ $response == *'BIOS EDD -> RAM seed'* ]]
close_vm
echo 'PASS USB Live fragmented kernel + extra BSS from BIOS seed'

reject() {
    start_vm "$work/$1.img" sata 64
    diagnostic "RustOS stage 2: /boot/kernel.elf: $2"
    close_vm
    cmp "$work/$1.img" "$work/guest.img"
    echo "PASS $1 rejected without disk writes"
}
reject map 'invalid or incomplete E820 map'
reject missing 'not found'
for variant in magic entry address offset; do
    reject "$variant" 'invalid RustOS ELF64'
done
reject memory 'kernel outside usable RAM'
reject crc 'sector checksum mismatch'
start_vm "$work/loader.img" ata 64
IFS= read -r -t 5 -u "$output" -d '!' response
close_vm
echo 'PASS stage 1 rejected corrupted stage 2'

mkdir "$work/target" "$work/.rustos" "$work/hooks"
cp run.sh "$work/"
cp target/mkfs "$work/target/"
cp "$large" "$work/target/rust-os.img"
disk=$work/.rustos/disk.img
boot "$normal" sata 512
command_line 'echo survives > memo'
command_line reboot 'RustFS mounted on /'
command_line 'cat memo' $'\nsurvives\n'
close_vm
cp "$work/guest.img" "$work/old.img"

# Stop the launcher at each publication boundary. Alter a spare sector only
# in the first case to also exercise a change to the BIOS area.
for point in partial before after; do
    cp "$work/old.img" "$disk"
    if [[ $point == partial ]]; then
        printf '\377' | dd of="$disk" bs=1 seek=65535 conv=notrunc status=none
        hook=$work/hooks/dd
        action="$(command -v dd) \"\$@\" count=13"
    else
        hook=$work/hooks/mv
        action=:
        if [[ $point == after ]]; then action="$(command -v mv) \"\$@\""; fi
    fi
    cp "$disk" "$work/before.img"
    printf '#!/bin/sh\nset -e\n%s\nexit 71\n' "$action" >"$hook"
    chmod +x "$hook"
    status=0
    PATH="$PWD/$work/hooks:$PATH" timeout 15s "$work/run.sh" || status=$?
    [[ $status == 71 ]]
    unlink "$hook"
    if [[ $point == after ]]; then
        cmp -n 65536 "$work/old.img" "$disk"
        target/mkfs "$disk" --check-system "$large"
    else
        cmp "$work/before.img" "$disk"
    fi
    boot "$disk" sata 512
    if [[ $point == after ]]; then [[ $response == *'PASS large ELF'* ]]; fi
    command_line 'cat memo' $'\nsurvives\n'
    close_vm
    echo "PASS update interrupted at $point, original file intact"
done

# An existing user file with this name on a pre-loader disk must survive.
cp "$work/conflict.img" "$disk"
dd if=/dev/zero of="$disk" bs=512 count=128 conv=notrunc status=none
cp "$disk" "$work/before.img"
if msg=$(timeout 10s "$work/run.sh" 2>&1); then exit 1; fi
[[ $msg == *"refusing to overwrite"* ]]
cmp "$work/before.img" "$disk"
echo "PASS old user file /boot/kernel.elf protected"


# A legacy volume with insufficient free blocks must stay byte-for-byte intact.
truncate -s 0 "$disk"
target/mkfs "$disk" --sectors 190
cp "$disk" "$work/before.img"
if msg=$(timeout 10s "$work/run.sh" 2>&1); then exit 1; fi
[[ $msg == *"no space left on disk"* ]]
cmp "$work/before.img" "$disk"
echo "PASS old volume unchanged on insufficient disk space"
