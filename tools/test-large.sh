#!/usr/bin/env bash
# Requires sparse-file support and about 540 MiB of real free space.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
./tools/build-image.sh
rustc --edition=2021 --test -O src/fs.rs -o target/test-large
work=$(mktemp -d target/large.XXXXXXXX)
cleanup() {
    rm -f -- "$work/run.sh" "$work/target/rust-os.img" "$work/target/mkfs" "$work/.rustos/disk.img" "$work/wide-test.img"
    rmdir -- "$work/target" "$work/.rustos" "$work"
}
trap cleanup EXIT
mkdir "$work/target" "$work/.rustos"
cp run.sh "$work/"
cp --reflink=auto target/rust-os.img target/mkfs "$work/target/"
(
    cd -- "$work"
    ../test-large --ignored large_image_fixture
)
image="$work/.rustos/disk.img"
mv -T -- "$work/wide-test.img" "$image"
base=$(( (1 << 32) + 4096 ))
tail_digest() {
    dd if="$image" bs=1M iflag=skip_bytes,count_bytes skip=$(( (base+1)*512 )) \
        count=$(( ((513*1024*1024-404+499)/500)*512 )) status=none | sha256sum
}
digest=$(tail_digest)
expect() {
    local result
    if ! IFS= read -r -t "${3:-10}" -u "$output" -d "${2:-$}" result ||
        [[ $result != *"$1"* || $result == *'error: '* ]]; then
        echo "Expected '$1', got $result" >&2
        exit 1
    fi
    response=$result
}
memory() {
    local cmd=$1 delimiter=$2
    printf '%s\r' "$cmd" >&"$input"
    expect 'Free frames: ' "$delimiter"
    [[ $response =~ Free\ frames:\ ([0-9]+) ]]
    frames=${BASH_REMATCH[1]}
    [[ $response =~ Peak\ busy:\ ([0-9]+) ]]
    peak=${BASH_REMATCH[1]}
}
check() {
    local mode=$1 old=$2 new=$3 response frames peak before
    coproc VM { timeout 35s "$work/run.sh" "$mode"; }
    local pid=$VM_PID input=${VM[1]} output=${VM[0]}
    expect 'RustFS mounted on /'
    memory 'mem -v' '$'
    before=$frames
    printf 'df\r' >&"$input"
    expect 'RustFS v3'
    printf 'ls huge\r' >&"$input"
    expect '537919488 B'
    printf 'edit huge\r' >&"$input"
    expect "1 | $old" '>'
    memory ':mem' '>'
    (( before - frames == 32 ))
    printf ':n\r' >&"$input"
    expect '17 | ' '>'
    printf ':info\r' >&"$input"
    expect '537919488 B, page offset 7404, line 17' '>'
    printf ':r 1 %s\r' "$new" >&"$input"
    expect edit '>'
    printf ':wq\r' >&"$input"
    expect saved
    memory 'mem -v' '$'
    (( frames == before ))
    echo "PASS  $mode  513 MiB edit: $before free frames before and after, peak $peak busy"
    # A new transaction checkpoints the high-LBA edits to their home sectors.
    printf 'touch %s\r' "$mode" >&"$input"
    expect rustos
    printf 'reboot\r' >&"$input"
    expect 'RustFS mounted on /'
    printf 'edit huge\r' >&"$input"
    expect "1 | $new" '>'
    # A spill must not copy or replace the 513 MiB source.
    local line index
    printf -v line '%0511d' 1
    for ((index=0; index<193; index++)); do
        printf '%s\r' "$line" >&"$input"
        expect edit '>'
    done
    printf ':info\r' >&"$input"
    expect 'draft 98304 B on disk (unsaved)' '>'
    printf ':q!\r' >&"$input"
    expect rustos
    memory 'mem -v' '$'
    (( frames == before ))
    printf 'ls huge\r' >&"$input"
    expect '537919488 B'
    printf '\001x' >&"$input"
    wait "$pid"
    unset VM
    printf '%s' "$new" | cmp -n 6 -i "$((base*512+104)):0" "$image" -
    echo "PASS  $mode  512 MiB RAM  513 MiB file  write/read LBA $base  reboot, draft and discard"
}
check sata before edited
check ata edited second
if [[ ${RUSTOS_COUNT_LARGE:-0} == 1 ]]; then
    target/mkfs "$image" --base-copy target/apps
    for mode in sata ata; do
        coproc VM { timeout 610s "$work/run.sh" "$mode"; }
        pid=$VM_PID input=${VM[1]} output=${VM[0]}
        expect 'RustFS mounted on /'
        memory 'mem -v' '$'
        before=$frames
        echo "Counting 513 MiB on $mode via /bin/count"
        printf 'count huge\r' >&"$input"
        expect 'bytes=537919488 lines=1075841' '$' 600
        [[ $response == *'exit 0'* ]]
        memory 'mem -v' '$'
        (( frames == before && peak < 256 ))
        echo "PASS $mode count 513 MiB with 512 MiB RAM: $frames free before/after, peak $peak busy pages"
        printf '\001x' >&"$input"
        wait "$pid"
        unset VM
    done
fi
[[ $(tail_digest) == "$digest" ]]
echo "PASS  untouched data chain verified"
