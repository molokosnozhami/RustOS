#!/usr/bin/env bash
# Exercise actual WM shortcut, streaming preview and both picker outcomes.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
if [[ ${1:-} != --built ]]; then ./tools/build-image.sh; fi
source tools/gui-vm.sh
rustc --edition 2021 -O tools/net-server.rs -o "$work/server"
"$work/server" "$work" > "$work/port" &
peer=$!
for i in {1..50}; do [[ ! -s "$work/port" ]] || break; sleep .1; done
read -r port < "$work/port"
size=$(stat -c %s "$work/binary")
nic='user,model=e1000,ipv6=off' boot_gui "${BUS:-sata}"
expect_gui 'desktop ready'
type_gui 'echo original > keep'
keys ret alt-w
sleep .4
keys ctrl-u
type_gui "http://10.0.2.2:$port/bin"
keys ret
expect_gui "HTTP window: received $size bytes"
keys ctrl-s
sleep .4
keys k e e p ret ret
expect_gui "HTTP window: cancelled"
keys ctrl-s
sleep .4
keys k e e p ret tab ret
expect_gui "HTTP window: saved $size bytes"
keys alt-f4
stop_gui
./tools/rustfs.sh "$work/disk.img" get /keep | cmp - "$work/binary"
echo 'PASS: GUI stream > pipe, default refusal and confirmed binary replacement'
