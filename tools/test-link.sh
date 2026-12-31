#!/usr/bin/env bash
# Private Ethernet peer and QEMU monitor, no NAT or host network changes.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
source tools/guest.sh
if [[ ${1:-} == --built ]]; then shift; else ./tools/build-image.sh; fi
mem=512M
probe=probe
if [[ ${1:-} == --pressure ]]; then
    mem=16M
    probe='probe pressure'
fi
work=$(mktemp -d target/link.XXXXXXXX)
trap 'if [[ -n ${peer:-} ]]; then kill "$peer" 2>/dev/null || true; fi; rm -rf -- "$work"' EXIT
rustc --edition 2021 -O tools/net-peer.rs -o "$work/peer"
./sdk/build.sh tools/net-probe.c "$work/probe"
cp --reflink=auto target/rust-os.img "$work/disk.img"
./tools/rustfs.sh "$work/disk.img" put "$work/probe" /bin/probe
"$work/peer" > "$work/log" &
peer=$!
for i in {1..100}; do
    [[ -s "$work/log" ]] && break
    sleep .02
done
read -r port < "$work/log"
# Private FIFO works also on hosts where AF_UNIX is unavailable.
mkfifo "$work/monitor.in" "$work/monitor.out"
exec 8<>"$work/monitor.in" 9<>"$work/monitor.out"
mon(){
    printf '%s\n' "$*" >&8
    if [[ $1 != quit ]]; then
        local reply
        IFS= read -r -t 10 -d ')' reply <&9
        [[ $reply == *"(qemu" ]]
    fi
}
coproc VM { timeout 65s qemu-system-x86_64 -S -machine q35 -smp 1 -m "$mem" -display none \
    -drive "file=$work/disk.img,format=raw,if=ide,index=0" \
    -netdev "socket,id=lan,connect=127.0.0.1:$port" -device e1000,id=nic,netdev=lan,romfile= \
    -monitor "pipe:$work/monitor" -serial stdio; }
pid=$VM_PID
input=${VM[1]}
output=${VM[0]}
IFS= read -r -t 10 -d ')' greeting <&9
mon set_link nic off
mon cont
expect 'RustFS mounted on /'
command_line 'net status' 'IPv4 0.0.0.0'
command_line 'net status' 'link down'
command_line 'ping -c 1 10.7.0.1' 'link down'
mon set_link nic on
sleep 1
command_line 'net status' 'link up'
command_line 'net dhcp' 'DHCP timeout'
command_line 'net static 10.7.0.2/24 0.0.0.0 0.0.0.0' '10.7.0.2/24'
command_line 'ping -c 1 10.8.0.1' 'no IPv4 address or route'
echo "PASS boot without DHCP, link down/up, timeout, static on-link route"
command_line "$probe" 'PASS guest socket ABI'
command_line 'net stats' 'sockets=0 (RAM)'
if [[ $mem == 16M ]]; then
    [[ $response == *'refused=2 '* ]]
    echo 'PASS failed accept at ENOMEM, retry and data transfer'
fi
echo "$response"
mon quit
wait "$pid"
wait "$peer"
unset peer
rg '^PASS' "$work/log"

# Return to DHCP automatically, including after a real carrier transition.
coproc VM { timeout 35s qemu-system-x86_64 -machine pc -smp 1 -m 512M -display none \
    -drive "file=$work/disk.img,format=raw,if=ide,index=0" \
    -netdev user,id=lan,ipv6=off -device e1000,id=nic,netdev=lan,romfile= \
    -monitor "pipe:$work/monitor" -serial stdio; }
pid=$VM_PID
input=${VM[1]}
output=${VM[0]}
IFS= read -r -t 10 -d ')' greeting <&9
expect 'RustFS mounted on /'
command_line 'net static 10.0.2.55/24 10.0.2.2 10.0.2.3' '10.0.2.55'
command_line 'net dhcp' 'IPv4 10.0.2.15/24'
mon set_link nic off
sleep .4
command_line 'net status' 'IPv4 0.0.0.0'
mon set_link nic on
for i in {1..25}; do
    sleep .4
    command_line 'net status' DHCP
    if [[ $response == *'IPv4 10.0.2.15/24'* ]]; then break; fi
done
[[ $response == *'IPv4 10.0.2.15/24'* ]]
command_line 'ping -c 1 10.0.2.2' 'seq=1'
mon quit
wait "$pid"
echo 'PASS ATA static -> DHCP, carrier loss and automatic reacquisition'
