#!/usr/bin/env bash
# No public peers, port forwarding or persistent images.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
source tools/guest.sh
if [[ ${1:-} == --built ]]; then shift; else ./tools/build-image.sh; fi
buses=(sata ata)
if (( $# )); then
    [[ $# == 1 && ( $1 == sata || $1 == ata ) ]] || exit 2
    buses=("$1")
fi
work=$(mktemp -d target/net.XXXXXXXX)
cleanup(){
    if [[ -n ${VM_PID:-} ]]; then
        printf '\001x' >&"$input" || true
        wait "$VM_PID" || true
    fi
    if [[ -n ${server:-} ]]; then kill "$server" 2>/dev/null || true; fi
    rm -rf -- "$work"
}
trap cleanup EXIT
rustc --edition 2021 -O tools/net-server.rs -o "$work/server"
RUSTOS_SDK_OUT="$work/sdk" ./sdk/build.sh tools/socket-stress.c "$work/stress"
"$work/server" "$work" > "$work/port" &
server=$!
for i in {1..100}; do
    [[ -s "$work/port" ]] && break
    sleep .02
done
read -r port < "$work/port"
base="http://demo.test:$port"
static="net static 10.0.2.15/24 10.0.2.2 10.0.2.2:$port"
meters(){
    command_line "mem -v" "tasks=1 handles=3 statuses=0"
    meter=${response#*tasks=}
    echo "$bus: ${response#*BIOS }"
}
space(){
    command_line "df" ' free | entries: '
    blocks=$response
}
check_file(){
    ./tools/rustfs.sh "$work/guest.img" get "/$1" | cmp "$work/binary" -
}
long(){
    printf '%s\r' "$1" >&"$input"
    IFS= read -r -t 300 -u "$output" -d '$' response || { echo "timeout: $response"; exit 1; }
    response=${response//$'\r'/}
    [[ $response == *"$2"* ]] || { echo "unexpected: $response"; exit 1; }
}
live(){
    coproc VM { timeout 120s ./run.sh "$bus" --live --net "$1"; }
    pid=$VM_PID
    input=${VM[1]}
    output=${VM[0]}
    expect "RustFS mounted on /"
}
for bus in "${buses[@]}"; do
    live none
    command_line 'net status' 'no adapter'
    meters
    close_vm
    live user
    command_line 'net dhcp' '10.0.2.15/24 gateway 10.0.2.2 DNS 10.0.2.3'
    command_line 'ping -c 2 -W 1200 10.0.2.2' 'seq=2'
    command_line "$static" "DNS 10.0.2.2:$port"
    meters
    before=$meter
    command_line 'resolve demo.test' $'\n10.0.2.2\n10.0.2.3\n'
    command_line 'resolve missing.test' NXDOMAIN
    command_line 'resolve invalid.test' malformed
    command_line 'resolve cycle.test' 'alias loop'
    command_line 'resolve cut.test' truncated
    command_line 'resolve silent.test' 'server timeout'
    command_line 'ping -c 1 demo.test' 'seq=1'
    for mode in hello go fragment eof; do
        command_line "fetch $base/$mode" $'\nПривет из RustOS!\n'
    done
    command_line "fetch https://demo.test/" 'no trusted clock'
    command_line "fetch $base/secure" 'no trusted clock'
    command_line "fetch $base/loop" 'redirect loop'
    command_line "fetch file:///etc" 'forbidden URL scheme'
    command_line "fetch $base/dir/../hello | wc -c" $'\n26\n'
    command_line "fetch $base/unknown" 'HTTP 404'
    command_line "fetch $base/bad" 'framing'
    command_line 'echo original > old'
    space
    free=$blocks
    command_line "fetch -o old $base/bad204" 'framing'
    command_line "fetch -o old $base/short" 'incomplete response'
    printf 'fetch -o old %s/slow\r' "$base" >&"$input"
    sleep 1
    printf '\003' >&"$input"
    expect rustos
    command_line 'cat old' $'\noriginal\n'
    space
    [[ $blocks == "$free" ]]
    echo "PASS $bus DHCP, ARP, ICMP, DNS, HTTP, redirects, cancel, rollback"
    command_line "fetch -o saved $base/bin"
    command_line "fetch -o background $base/slow &" 'Running fetch'
    command_line "fetch -o other $base/bin"
    command_line 'ps' 'net'
    command_line 'mem -v' 'tasks=2'
    edit_line 'edit draft'
    edit_line 'in editor'
    expect 'on disk, original unchanged' '>'
    sleep 1
    edit_line ':mem' 'Free frames:'
    command_line ':wq' 'saved'
    command_line 'wait'
    command_line 'wc -c background' $'\n131103\n'
    command_line 'cat draft' 'in editor'
    for i in {1..20}; do
        command_line "fetch $base/hello" 'Привет из RustOS!'
    done
    command_line 'sleep 3'
    command_line 'net stats' 'sockets=0 (RAM)'
    echo "$response"
    meters
    [[ $before == "$meter" ]]
    command_line reboot 'RustFS mounted on /'
    command_line 'wc -c saved' $'\n131103\n'
    command_line 'cat old' $'\noriginal\n'
    echo "PASS $bus background, editor, 20 more connections, reboot"
    close_vm

    # Compare outside the VM after shutting down a non-Live disposable copy.
    machine=q35
    [[ $bus == sata ]] || machine=pc
    cp --reflink=auto target/rust-os.img "$work/guest.img"
    ./tools/rustfs.sh "$work/guest.img" put "$work/stress" /bin/stress
    coproc VM { timeout 600s qemu-system-x86_64 -machine "$machine" -m 512M -smp 1 -nic user,model=e1000,ipv6=off \
        -drive "file=$work/guest.img,format=raw,if=ide,index=0" -display none -monitor none -serial mon:stdio; }
    pid=$VM_PID
    input=${VM[1]}
    output=${VM[0]}
    expect 'RustFS mounted on /'
    command_line "$static" "DNS 10.0.2.2:$port"
    command_line "fetch -o binary $base/bin" '131103 bytes of 131103'
    [[ $response == *' B/s connect='*' ms first='*' ms'* ]]
    command_line 'sleep 3'
    command_line "stress connected $port" 'PASS 48 connected TCP clients and replies'
    echo "PASS $bus 48 TCP connections in one guest process"
    command_line 'sleep 3'
    command_line 'net stats' 'sockets=0 (RAM)'
    if [[ $bus == sata ]]; then
        space
        original=$blocks
        long "fetch -o binary $base/fill" 'disk full'
        space
        [[ $original == "$blocks" ]]
        command_line 'sleep 3'
        meters
        before=$meter
        long "fetch $base/huge | wc -c" $'\n537919488\n'
        command_line 'sleep 3'
        command_line 'net stats' 'sockets=0 (RAM)'
        echo "$response"
        meters
        [[ $before == "$meter" ]]
        echo "PASS 513 MiB through guest fetch | wc -c, disk full and cleanup"
    fi
    command_line reboot 'RustFS mounted on /'
    command_line 'wc -c binary' $'\n131103\n'
    close_vm
    check_file binary
    echo "PASS $bus byte comparison"
done
