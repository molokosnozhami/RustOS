#!/usr/bin/env bash
# Run in a private copy of the launcher so no test can modify a user's .rustos.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
./tools/build-image.sh
rustc --edition=2021 --test -O src/fs.rs -o target/test-fs
target/test-fs

work=$(mktemp -d target/test-volume.XXXXXXXX)
cleanup() {
    rm -f -- "$work/run.sh" "$work/target/rust-os.img" "$work/target/mkfs" "$work/.rustos/disk.img"
    rmdir -- "$work/.rustos" "$work/target" "$work"
}
trap cleanup EXIT
mkdir "$work/target" "$work/.rustos"
cp run.sh "$work/"
cp --reflink=auto target/rust-rescue.img "$work/target/rust-os.img"
cp target/mkfs "$work/target/"

boot() {
    coproc VM { timeout 35s "$work/run.sh" "$@"; }
    pid=$VM_PID
    input=${VM[1]}
    output=${VM[0]}
    expect 'RustFS mounted on /'
}

expect() {
    local result
    if ! IFS= read -r -t 10 -u "$output" -d "${2:-$}" result; then
        echo "timeout waiting for '$1': $result" >&2
        exit 1
    fi
    if [[ $result != *"$1"* || ( $result == *'error: '* && $1 != 'error: '* ) ]]; then
        echo "expected '$1', got '$result'" >&2
        exit 1
    fi
    response=$result
}

command_line() {
    printf '%s\r' "$1" >&"$input"
    expect "${2:-rustos}" "${3:-$}"
}

close_vm() {
    printf '\001x' >&"$input"
    wait "$pid"
    unset VM
}

boot sata
command_line 'df' 'entries: 6'
baseline=$response
command_line 'ls /boot' 'kernel.elf'
command_line 'echo bad > /boot/kernel.elf' 'error: protected boot file'
command_line 'mv /boot /old' 'error: protected boot file'
command_line 'cd /boot'
command_line 'rm ./kernel.elf' 'error: protected boot file'
command_line 'edit ../boot/kernel.elf' 'error: protected boot file'
command_line 'append kernel.elf bad' 'error: protected boot file'
command_line 'cd /'
if message=$(timeout 3s "$work/run.sh" ata 2>&1); then
    echo "second writer was not blocked" >&2
    exit 1
else
    [[ $? == 1 && $message == *"Диск уже открыт"* ]]
fi
command_line 'mkdir docs'
command_line 'mkdir many'
for ((index=0; index<160; index++)); do
    command_line "touch many/f$index"
done
command_line 'df' 'entries: 168'
command_line 'edit wide.txt' 'type to append' '>'
long=$(printf '%0490d' 1)
for ((index=0; index<80; index++)); do
    command_line "$long" edit '>'
done
command_line ':wq' saved
command_line 'ls wide.txt' '39280 B'
command_line 'echo tail >> wide.txt'
prefix=$(printf '%0423d' 1)
command_line "write split.txt ${prefix}Я"
command_line 'cat split.txt' $'\n'"${prefix}Я"$'\r\n'
command_line 'mkdir заметки'
command_line $'echo Привет, мирр\177 > заметки/тест.txt'
command_line 'mkdir docs/drafts'
command_line 'cd docs/drafts'
command_line 'pwd' '/docs/drafts'
command_line 'touch empty.txt'
command_line 'ls' 'empty.txt  0 B'
command_line 'echo alpha > msg'
command_line 'echo beta >> msg'
command_line 'edit msg' '2 | beta' '>'
command_line ':r 2 gamma' edit '>'
command_line ':i 1 zero' edit '>'
command_line ':d 2' edit '>'
command_line ':p' $'1 | zero\r\n2 | gamma' '>'
command_line ':wq' 'saved'
command_line 'edit msg' '2 | gamma' '>'
command_line 'discard me' edit '>'
command_line ':q!' rustos
command_line 'mv msg ../note'
command_line 'cat ../note' $'\nzero\r\ngamma\r\n'
command_line 'rmdir /docs' 'error: directory in use'
command_line 'reboot' 'RustFS mounted on /'
command_line 'cat /docs/note' $'\nzero\r\ngamma\r\n'
command_line 'ls /docs/drafts' 'empty.txt  0 B'
close_vm
echo 'PASS  SATA  nested folders, editor, save, discard, rename and reboot'

# A changed boot sector in this disposable copy forces the kernel update path.
dd if=/dev/zero of="$work/.rustos/disk.img" bs=512 count=1 conv=notrunc status=none
boot ata
command_line 'ls many/f159' 'f159  0 B'
command_line 'ls wide.txt' '39285 B'
command_line 'edit wide.txt' '-- more (:n) --' '>'
command_line ':n' '17 | ' '>'
command_line ':b' '1 | ' '>'
command_line ':p 81' '81 | tail' '>'
command_line ':r 81 updated' edit '>'
command_line ':wq' saved
command_line 'ls wide.txt' '39288 B'
command_line 'cat /заметки/тест.txt' $'\nПривет, мир\r\n'
command_line 'cat /docs/note' $'\nzero\r\ngamma\r\n'
command_line 'rm docs/drafts/empty.txt'
command_line 'rmdir docs/drafts'
command_line 'rmdir docs' 'error: directory not empty'
command_line 'append docs/note delta'
command_line "write docs/big $long"
command_line "append docs/big $long"
command_line 'ls docs' 'big  982 B'
command_line 'reboot' 'RustFS mounted on /'
command_line 'cat docs/big' "$long"$'\r\n'"$long"
close_vm
echo 'PASS  ATA  boot area update, multi-sector writes and reboot'

boot --live
command_line 'ls /docs' 'error: not found'
command_line 'mkdir temporary'
close_vm
boot sata
command_line 'cat wide.txt' $'\nupdated\r\n'
command_line 'rm wide.txt'
command_line 'ls wide.txt' 'error: not found'
echo 'PASS  160 files, UTF-8 across sectors, large file edit and append across boots'
command_line 'cat docs/note' $'\nzero\r\ngamma\r\ndelta\r\n'
command_line 'cat docs/big' "$long"$'\r\n'"$long"
command_line 'ls docs/drafts' 'error: not found'
command_line 'ls temporary' 'error: not found'
close_vm
echo 'PASS  persistence across QEMU sessions, ATA to SATA, live isolation'

# Cross the 96 KiB threshold twice, modify text already on disk, save,
# then discard another spill and verify the last explicit save after reboot.
boot --live
command_line 'edit draft.txt' 'type to append' '>'
for ((index=0; index<411; index++)); do
    command_line "$long" edit '>'
done
command_line ':info' 'draft 196400 B on disk (unsaved)' '>'
command_line ':p 399' '401 | ' '>'
command_line ':r 1 first' edit '>'
command_line ':r 201 middle' edit '>'
command_line 'last' edit '>'
command_line ':w' 'saved' '>'
command_line ':info' 'draft 0 B on disk' '>'
command_line ':r 1 cancelled' edit '>'
for ((index=0; index<202; index++)); do
    command_line "$long" edit '>'
done
command_line ':info' 'draft 98210 B on disk (unsaved)' '>'
command_line ':q' 'error: unsaved changes' '>'
command_line ':q!' rustos
command_line 'reboot' 'RustFS mounted on /'
command_line 'edit draft.txt' '1 | first' '>'
command_line ':p 201' '201 | middle' '>'
command_line ':p 412' '412 | last' '>'
command_line ':q' rustos
command_line 'rm draft.txt'
command_line 'df' 'entries: 6'
[[ $response == "$baseline" ]]
close_vm
echo 'PASS  automatic draft spill, edits across buffers, explicit save and discard'

# Leave room for the insert but not a second chain. Reboot after refusal,
# then free a reserve and retry without risking the original.
small="$work/target/rust-os.img"
truncate -s 0 "$small"
bytes=$(stat -c %s target/kernel.elf)
# Reserve 60 sectors of the 180 after the boot files.
target/mkfs "$small" --sectors "$((362 + (bytes - 424 + 503) / 504))" --kernel target/kernel.elf
dd if=target/rust-os.img of="$small" bs=512 count=128 conv=notrunc status=none
# Keep the virtual drive large enough for BIOS geometry detection.
truncate -s 8M "$small"
boot --live
command_line 'edit reserve' 'type to append' '>'
for ((index=0; index<61; index++)); do command_line "$long" edit '>';done
command_line ':wq' saved
command_line 'edit near.txt' 'type to append' '>'
for ((index=0; index<80; index++)); do
    command_line "$long" edit '>'
done
command_line 'final' edit '>'
command_line ':wq' saved
command_line 'edit near.txt' '1 | ' '>'
command_line ':i 1 inserted' edit '>'
command_line ':wq' 'error: no space left on disk' '>'
command_line ':q!' rustos
command_line 'reboot' 'RustFS mounted on /'
command_line 'edit near.txt' "1 | $long" '>'
command_line ':p 81' '81 | final' '>'
command_line ':q' rustos
command_line 'rm reserve'
command_line 'edit near.txt' '1 | ' '>'
command_line ':i 1 inserted' edit '>'
command_line ':wq' saved
command_line 'mem -v' 'Heap committed: 12 KiB'
[[ $response =~ Heap\ peak\ committed:\ ([0-9]+) ]]
echo "Near-full volume, heap peak ${BASH_REMATCH[1]} KiB"
[[ $response =~ Peak\ busy:\ ([0-9]+) ]]
echo "Near-full volume, peak ${BASH_REMATCH[1]} busy pages"
command_line 'reboot' 'RustFS mounted on /'
command_line 'edit near.txt' '1 | inserted' '>'
command_line ':p 82' '82 | final' '>'
command_line ':d 2' edit '>'
command_line ':wq' saved
command_line 'reboot' 'RustFS mounted on /'
command_line 'ls near.txt' '38804 B'
command_line 'edit near.txt' '1 | inserted' '>'
command_line ':p 81' '81 | final' '>'
command_line ':q' rustos
close_vm
echo 'PASS  safe refusal, original after reboot, retry and shrink'
