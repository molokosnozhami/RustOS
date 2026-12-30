#!/usr/bin/env bash
# No persistent launcher disks. Reset without closing any of the editors.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ ${1:-} != --built ]];then ./tools/build-image.sh;fi
source tools/gui-vm.sh
rustc --edition 2021 --test -O src/fs.rs -o "$work/fs"
"$work/fs" recovery_tests --nocapture
"$work/fs" interrupted_full_stream
./sdk/build.sh tools/recovery-probe.c "$work/probe"
img=$work/disk.img
check(){
    local before
    before=$(sha256sum "$img")
    ./tools/rustfs.sh "$img" check
    local remaining
    remaining=$(rg '^#[0-9]+ /doc-' "$work/log" | cut -d' ' -f1 | cut -c2-)
    [[ $(./tools/rustfs.sh "$img" get-point "$remaining" | wc -c) == 131072 ]]
    [[ $(./tools/rustfs.sh "$img" get-point "$remaining" | tr -d "$other" | wc -c) == 0 ]]
    [[ $(sha256sum "$img") == "$before" ]]
}
for bus in sata ata;do
    cp --reflink=auto target/rust-os.img "$img"
    for name in a b;do ./tools/rustfs.sh "$img" put "$work/probe" /bin/"$name";done
    RUSTOS_CPUS=${RUSTOS_CPUS:-4} boot_gui "$bus"
    expect_gui 'desktop ready'
    keys alt-x
    expect_gui 'rustos$'
    type_gui 'startx /bin/a /bin/b'
    keys ret
    expect_gui 'PASS checkpoint A'
    expect_gui 'PASS checkpoint B'
    keys f12 alt-e a b c
    for i in {1..100};do
        if [[ $(rg -c 'Recovery #' "$work/log") == 3 ]];then break;fi
        sleep .1
    done
    [[ $(rg -c 'Recovery #' "$work/log") == 3 ]]
    if [[ ${RUSTOS_CPUS:-4} -gt 1 ]];then
        rg -q 'AP jobs: [1-9]' "$work/log"
    fi
    keys d
    monitor system_reset
    expect_gui 'Documents available'
    sleep 2
    keys alt-ret ret esc delete left ret
    sleep .4
    keys c ret
    sleep 1
    keys esc f12
    monitor system_reset
    sleep 3
    keys esc alt-x
    sleep .6
    type_gui 'recover'
    keys ret
    expect_gui 'recover view ID'
    keys m e m spc minus v ret
    expect_gui 'Used incl. low reserve:'
    stop_gui
    rg 'SMP online|Recovery #|desktop (ready|sample|closing)|Used incl|^#' "$work/log"
    if rg 'FAIL|panic|PAGE FAULT' "$work/log";then exit 1;fi
    [[ $(rg -c '^#[0-9]+ /doc-[ab] 131072 B' "$work/log") == 1 ]]
    [[ $(rg -c 'Documents available' "$work/log") == 2 ]]
    key=$(rg 'Recovery #' "$work/log" | sed -n '2s/^Recovery #\([0-9]*\).*/\1/p')
    [[ $(target/mkfs "$img" --get /restored-"$key" | wc -c) == 131072 ]]
    other=$(rg '^#[0-9]+ /doc-' "$work/log" | cut -d- -f2 | cut -d' ' -f1)
    if [[ $other == a ]];then ch=b;else ch=a;fi
    [[ $(target/mkfs "$img" --get /restored-"$key" | tr -d "$ch" | wc -c) == 0 ]]
    for name in /note-1 /doc-a /doc-b;do [[ $(target/mkfs "$img" --get "$name" | wc -c) == 0 ]];done
    check
    echo "PASS $bus two resets, copy, postpone, discard, read-only check"
done
