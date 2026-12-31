#!/usr/bin/env bash
# ABI/WM integration separate from test-browser's real renderer. Use probes
# only on a fresh disposable copy, never write target/rust-os.img.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
if [[ ${1:-} != --built ]]; then ./tools/build-image.sh; fi
source tools/gui-vm.sh
export RUSTOS_SDK_OUT="$work/compiler"
./sdk/build.sh tools/browser-grant-probe.c "$work/probe"
./sdk/build.sh tools/browser-worker-probe.c "$work/raster"
printf '<h1>Local grant</h1>' >"$work/doc"
./tools/rustfs.sh "$work/disk.img" put "$work/probe" /bin/tiles
./tools/rustfs.sh "$work/disk.img" put "$work/raster" /bin/raster
./tools/rustfs.sh "$work/disk.img" put "$work/raster" /bin/net
./tools/rustfs.sh "$work/disk.img" put "$work/doc" /00grant.HTML
boot_gui "${RUSTOS_BUS:-sata}" "${RUSTOS_GUI_MODE:-1}"
expect_gui 'desktop ready'
keys f11 down down down down down ret
expect_gui 'PASS isolated workers'
keys ctrl-d ctrl-c ctrl-v
expect_gui 'PASS gesture allows a single copy'
expect_gui 'PASS gesture allows a single paste'
expect_gui 'PASS scoped bookmarks reject stale save'
keys ctrl-o
sleep .5
keys esc
sleep .3
keys alt-t
sleep .5
# A multiline web selection must not run a shell command by itself.
keys ctrl-shift-v ctrl-u
keys ctrl-shift-v ret
sleep .4
keys alt-f
sleep .5
keys f3
type_gui '00grant'
keys ret
sleep .4
keys ret
expect_gui 'PASS single-file browser grant'
expect_gui 'PASS no helper inherits the grant'
keys alt-f4 alt-x
expect_gui 'rustos$'
stop_gui
! rg 'FAIL browser|kernel panic|PAGE FAULT' "$work/log" || exit 1
[[ $(./tools/rustfs.sh "$work/disk.img" get /line) == explicit ]]
printf 'https://example.test/one\n' >"$work/want"
./tools/rustfs.sh "$work/disk.img" get /browser.bookmarks | cmp - "$work/want"
echo 'PASS browser launcher, HTML association, scope, worker isolation, bookmark conflict and safe terminal paste'
