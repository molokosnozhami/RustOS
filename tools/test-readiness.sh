#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
if [[ ${1:-} != --built ]]; then ./tools/build-image.sh; fi
source tools/gui-vm.sh
python3 - "$work" <<'PY' &
import os, socket, sys, time
directory = sys.argv[1]
with socket.socket() as server:
    server.bind(('127.0.0.1', 0))
    server.listen()
    server.settimeout(60)
    with open(directory + '/port.tmp', 'w') as port:
        print('#define PEER_PORT', server.getsockname()[1], file=port)
    os.rename(directory + '/port.tmp', directory + '/port')
    for _ in range(2):
        client, _ = server.accept()
        with client:
            client.settimeout(20)
            if client.recv(1) != b'?':
                sys.exit('bad request')
            time.sleep(.2)
            client.sendall(b'!')
            if client.recv(1) != b'+':
                sys.exit('missing acknowledgement')
PY
peer=$!
for i in {1..100}; do [[ -f $work/port ]] && break; sleep .05; done
cat "$work/port" tools/readiness-probe.c > "$work/probe.c"
./sdk/build.sh "$work/probe.c" "$work/probe"
./tools/rustfs.sh "$work/disk.img" put "$work/probe" /bin/ready
mv "$work/disk.img" "$work/base.img"
for bus in sata ata; do
    cp --reflink=auto "$work/base.img" "$work/disk.img"
    nic='user,model=e1000,ipv6=off' boot_gui "$bus"
    expect_gui 'desktop ready'
    keys alt-x
    expect_gui 'rustos$'
    type_gui 'net dhcp'
    keys ret
    expect_gui 'IPv4 10.0.2.15/24'
    type_gui 'startx /bin/ready'
    keys ret
    expect_gui 'ready for x'
    keys x
    expect_gui 'ready for y'
    keys y
    expect_gui 'PASS mixed readiness'
    stop_gui
    ! rg 'kernel panic|PAGE FAULT|readiness failed' "$work/log" || exit 1
    echo "PASS $bus WAIT_ANY GUI + TCP + deadline"
done
wait "$peer"
unset peer
