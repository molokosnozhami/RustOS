#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ ${1:-} != --built ]];then ./tools/build-image.sh;fi
source tools/gui-vm.sh
rustc --edition 2021 --test -O src/fs.rs -o "$work/fs"
rustc --edition 2021 -O tools/verify-large.rs -o "$work/verify"
./sdk/build.sh tools/recovery-probe.c "$work/probe"
(
 cd "$work"
 RUSTOS_NEAR_FULL=1 ./fs --ignored large_image_fixture
)
mv "$work/wide-test.img" "$work/disk.img"
img=$work/disk.img
target/mkfs "$img" --install-system target/rust-os.img
dd if=target/rust-os.img of="$img" bs=512 count=128 conv=notrunc status=none
target/mkfs "$img" --apps-copy target/apps
target/mkfs "$img" --put-copy "$work/probe" /bin/big
target/mkfs "$img" --put-copy "$work/probe" /bin/fill
RUSTOS_CPUS=${RUSTOS_CPUS:-4} boot_gui "${BUS:-sata}"
expect_gui 'desktop ready'
keys alt-x
expect_gui 'rustos$'
type_gui 'startx /bin/big /bin/fill'
keys ret
expect_gui 'Saving 513 MiB'
for i in {1..600};do
    if rg -q 'PASS 513|FAIL|panic' "$work/log";then break;fi
    sleep 1
done
expect_gui 'PASS 513 MiB saved'
expect_gui 'PASS safe refusal'
keys f12
monitor system_reset
sleep 3
keys f12
stop_gui
tail -26 "$work/log"
[[ $(rg -c 'RustOS x86_64' "$work/log") == 2 ]]
! rg 'Documents available' "$work/log"
target/mkfs "$img" --get /huge | "$work/verify"
