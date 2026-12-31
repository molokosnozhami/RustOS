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
"$work/server" "$work" > "$work/port" &
server=$!
for i in {1..100}; do
    [[ -s "$work/port" ]] && break
    sleep .02
done
read -r port < "$work/port"
static="net static 10.0.2.15/24 10.0.2.2 10.0.2.2:$port"
space(){
    command_line "df" ' free | entries: '
    blocks=$response
    [[ $blocks =~ ([0-9]+)\ used, ]]
    used=${BASH_REMATCH[1]}
}
# Skip the echoed '$' in each shell expansion.
status(){
    printf '%s\r' "$1" >&"$input"
    local rest=$1
    while [[ $rest == *'$'* ]]; do
        expect ''
        rest=${rest#*'$'}
    done
    expect "$2"
}
restored(){
    command_line 'cat old' $'\noriginal\n'
    space
    [[ $blocks == "$free" ]] || { echo "$free -> $blocks"; exit 1; }
    command_line 'sleep 3'
    command_line 'net stats' 'sockets=0 (RAM)'
    command_line 'mem -v' 'tasks=1 handles=3 statuses=0'
}
for bus in "${buses[@]}"; do
    machine=q35
    [[ $bus == sata ]] || machine=pc
    cp --reflink=auto target/rust-os.img "$work/guest.img"
    coproc VM { timeout 120s qemu-system-x86_64 -machine "$machine" -m 512M -smp "${RUSTOS_CPUS:-1}" \
        -nic user,model=e1000,ipv6=off -drive "file=$work/guest.img,format=raw,if=ide,index=0" \
        -display none -monitor none -serial mon:stdio; }
    pid=$VM_PID
    input=${VM[1]}
    output=${VM[0]}
    expect 'RustFS mounted on /'
    command_line "$static" "DNS 10.0.2.2:$port"
    command_line 'echo original > old'
    space
    free=$blocks
    initial=$used

    # Don't kill until the guest has allocated staging blocks.
    command_line "fetch -o old http://10.0.2.2:$port/slow &" 'Running fetch'
    for i in {1..30}; do
        sleep .1
        space
        [[ $blocks == "$free" ]] || break
    done
    echo "before: $free during: $blocks"
    (( used > initial ))
    command_line 'cat old' $'\noriginal\n'
    command_line 'net stats' 'sockets=1 (RAM)'
    status 'kill $!; wait $!; echo $?' $'\n143\n'
    restored
    echo "PASS $bus kill during body: destination, blocks and sockets"

    # The lab resolver drops silent.test requests. Verify an active
    # socket before bringing the job to the foreground for Ctrl+C.
    command_line "fetch -o old http://silent.test:$port/bin &" 'Running fetch'
    sleep .2
    command_line 'net stats' 'sockets=1 (RAM)'
    printf 'fg\r' >&"$input"
    sleep .2
    printf '\003' >&"$input"
    expect rustos
    status 'echo $?' $'\n130\n'
    restored
    close_vm
    printf 'original\n' | cmp - <(./tools/rustfs.sh "$work/guest.img" get /old)
    echo "PASS $bus Ctrl+C during DNS: destination, blocks and sockets"
done
