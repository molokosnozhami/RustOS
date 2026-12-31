#!/usr/bin/env bash
# Build ONLY inside this disposable tree: never install a QA trust anchor
# in target/rust-os.img. Uses TLS 1.3, Python cryptography and host loopback.
set -euo pipefail
cd "$(dirname "$0")/.."
source tools/guest.sh
umask 077
mkdir -p target
work=$(mktemp -d "$PWD/target/tls.XXXXXXXX")
disk_dir=$work
cleanup() {
    if [[ -n ${VM_PID:-} ]]; then
        printf '\001x' >&"$input" || true
        wait "$VM_PID" || true
    fi
    if [[ -n ${server:-} ]]; then
        kill "$server" 2>/dev/null || true
        wait "$server" || true
    fi
    if [[ $disk_dir != "$work" ]]; then rm -rf -- "$disk_dir"; fi
    rm -rf -- "$work"
}
trap cleanup EXIT
python3 tools/tls-lab.py "$work" --self-test
if [[ ${1:-} == --host ]]; then exit; fi
demo=no
public=no
case ${1:-} in
    --public) public=yes; shift ;;
    --demo|--demo-gui) demo=$1; shift ;;
esac
stream=no
if [[ ${1:-} == --stream ]]; then stream=yes; shift; fi
if [[ ${1:-} == --large ]]; then stream=large; shift; fi
if [[ $public == yes || $demo != no ]]; then [[ $stream == no ]] || exit 2; fi
buses=(sata ata)
if (( $# )); then
    [[ $# == 1 && ( $1 == sata || $1 == ata ) ]] || exit 2
    buses=("$1")
fi
python3 tools/tls-lab.py "$work" >"$work/log" &
server=$!
for _ in {1..250}; do
    [[ -s "$work/ports" ]] && break
    kill -0 "$server"
    sleep .02
done
read -r valid wrong expired foreign redirect trap_port future incomplete other upgrade dns <"$work/ports"

# The parent .cargo/config.toml already applies here; copying it would
# duplicate linker arguments. Include uncommitted changes for integration QA.
mkdir "$work/src"
tar --exclude=.git --exclude=.cargo --exclude=.rustos --exclude=target \
    --exclude=.snapshots -cf - . | tar -xf - -C "$work/src"
(
    cd "$work/src"
    unset CARGO_TARGET_DIR RUSTOS_MEMORY_TEST RUSTOS_SDK_OUT
    if [[ $public == yes ]]; then
        unset RUSTOS_TLS_TEST_CA
        ./tools/build-image.sh
    else
        touch .tls-lab-only
        RUSTOS_TLS_TEST_CA="$work/ca.der" ./tools/build-image.sh
    fi
)
if [[ $demo != no ]]; then
    python3 - "$work/payload" <<'PYDATA'
from pathlib import Path
import sys
Path(sys.argv[1]).write_bytes((b"RustOS TLS 1.3  " * 32768)[:524288])
PYDATA
    gui=()
    [[ $demo == --demo-gui ]] && gui=(--gui)
    cat <<DEMO
Лабораторный Live: временный корень, 512 МиБ, один CPU.
Выполните в терминале RustOS (Alt+T в GUI):
  net dhcp
  clock
Проверьте UTC по независимому источнику, затем:
  clock trust
  fetch https://10.0.2.2:$valid/
  fetch https://10.0.2.2:$wrong/
  fetch -o saved https://10.0.2.2:$valid/slow
Последний ответ — 512 КиБ, Ctrl+C отменяет запрос. Выход QEMU: Ctrl+A, X в консоли хоста.
DEMO
    if [[ $demo == --demo-gui ]]; then
        echo 'GUI: Alt+W, Ctrl+U, URL, Enter (просмотр) или Ctrl+S (сохранение), Esc (отмена).'
    fi
    (cd "$work/src" && ./run.sh --live --net user --rdrand --cpus=1 "${gui[@]}")
    exit 0
fi
start() {
    local machine=q35 throttle=
    if [[ $stream == yes ]]; then throttle=,throttling.bps-write=2097152; fi
    [[ $bus == sata ]] || machine=pc
    if [[ $stream == no ]]; then
        cp --reflink=auto "$work/src/target/rust-os.img" "$work/disk.img"
    fi
    coproc VM { exec timeout 2400s qemu-system-x86_64 -machine "$machine" -smp "${RUSTOS_CPUS:-1}" \
        -cpu "qemu64,$1" -rtc base=utc -m "${2:-512}M" -nic user,model=e1000,ipv6=off \
        -display none -monitor none -serial mon:stdio \
        -drive "file=$disk_dir/disk.img,format=raw,if=ide,index=0$throttle"; }
    pid=$VM_PID
    input=${VM[1]}
    output=${VM[0]}
    expect 'RustFS mounted on /'
    command_line 'net dhcp' 'IPv4 10.0.2.15/24'
}
fetch() {
    local cmd="fetch https://10.0.2.2:$1/${3:-}"
    if [[ $2 == fetch:* ]]; then
        cmd="fetch -o /keep https://10.0.2.2:$1/${3:-}"
    fi
    printf '%s\r' "$cmd" >&"$input"
    if ! IFS= read -r -t 45 -u "$output" -d '$' response || [[ $response != *"$2"* ]]; then
        echo "Expected '$2', got: $response" >&2
        cat "$work/log" >&2
        exit 1
    fi
    echo "$bus: $response"
    if [[ $2 == fetch:* ]]; then
        command_line 'cat /keep' 'unchanged-sentinel'
    fi
}
verify_saved() {
    printf "unchanged-sentinel\n" | cmp - <("$work/src/tools/rustfs.sh" "$work/disk.img" get /keep)
}
if [[ $stream != no ]]; then
    if [[ -n ${RUSTOS_LAB_VOLUME:-} ]]; then
        [[ $RUSTOS_LAB_VOLUME == /* && $RUSTOS_LAB_VOLUME != *,* ]] || exit 2
        disk_dir=$(mktemp -d "$RUSTOS_LAB_VOLUME/tls-volume.XXXXXXXX")
        echo "Disposable guest volume: $disk_dir"
    fi
    source tools/tls-stream.sh
    for bus in "${buses[@]}"; do stream_test; done
    exit 0
fi
for bus in "${buses[@]}"; do
    start +rdrand
    command_line 'echo unchanged-sentinel > /keep'
    fetch "$valid" 'fetch: no trusted clock'
    command_line 'clock trust' 'UTC trusted (this boot)'
    if [[ $public == yes ]]; then
        fetch "$valid" 'fetch: untrusted certificate chain'
        command_line 'net stats' 'sockets=0 (RAM)'
        close_vm
        verify_saved
        continue
    fi
    command_line "net static 10.0.2.15/24 10.0.2.2 10.0.2.2:$dns" "DNS 10.0.2.2:$dns"
    base=https://10.0.2.2:$valid
    fetch "$valid" 'Привет из RustOS!'
    command_line "fetch http://10.0.2.2:$upgrade/upgrade" 'Привет из RustOS!'
    fetch "$valid" 'Другой узел' cross
    fetch "$valid" 'fetch: certificate hostname mismatch' bad-cross
    fetch "$valid" 'Привет из RustOS!' relative
    fetch "$valid" 'fetch: redirect loop' loop
    fetch "$valid" 'fetch: forbidden URL scheme' scheme
    fetch "$valid" 'fetch: invalid or unsupported HTTP framing' bad
    command_line "fetch $base/chunked | wc -c" $'\n5\n'
    command_line "fetch $base/eof | wc -c" $'\n6\n'
    echo "$bus PASS HTTP upgrade, new HTTPS host, revalidation, relative, loop, scheme, framing, chunked and EOF"
    fetch "$wrong" 'fetch: certificate hostname mismatch'
    fetch "$expired" 'fetch: certificate expired'
    fetch "$future" 'fetch: certificate not yet valid'
    fetch "$incomplete" 'fetch: untrusted certificate chain'
    fetch "$foreign" 'fetch: untrusted certificate chain'
    fetch "$redirect" 'fetch: HTTPS to HTTP downgrade refused'
    sample() {
        command_line 'mem -v' 'tasks='
        echo "$bus $1: $response"
        meter=${response#*tasks=}
        command_line 'net stats' "sockets=$2 (RAM)"
        echo "$response"
    }
    # Do not send Ctrl+C until the server has seen the full HTTPS request.
    local_count=$(grep -cx 'hold valid' "$work/log" || true)
    printf 'fetch -o /keep %s/hold\r' "$base" >&"$input"
    for _ in {1..200}; do
        hits=$(grep -cx 'hold valid' "$work/log" || true)
        (( hits > local_count )) && break
        sleep .05
    done
    (( hits > local_count ))
    printf '\003' >&"$input"
    expect rustos
    command_line 'cat /keep' 'unchanged-sentinel'
    command_line 'sleep 3'
    echo "$bus PASS cancel before response headers"
    sample before 0
    initial=$meter
    command_line df ' free | entries: '
    echo "$response"
    free=$response
    for _ in {1..10}; do command_line "fetch $base/" 'Привет из RustOS!'; done
    command_line "fetch -o /keep $base/hold &" 'Running fetch'
    command_line 'sleep 1'
    command_line 'cat /keep' 'unchanged-sentinel'
    sample one 1
    command_line "fetch -o /keep2 https://other.test:$other/hold &" 'Running fetch'
    command_line 'sleep 1'
    sample two 2
    command_line wait
    command_line 'cat /keep' 'done'
    command_line 'cat /keep2' 'done'
    command_line 'rm /keep2'
    command_line 'echo unchanged-sentinel > /keep'
    command_line 'sleep 3'
    sample after 0
    [[ $initial == "$meter" ]] || { echo "$initial -> $meter"; exit 1; }
    command_line df ' free | entries: '
    [[ $response == "$free" ]] || { echo "$free -> $response"; exit 1; }
    command_line 'clock revoke' 'UTC untrusted'
    fetch "$valid" 'fetch: no trusted clock'
    command_line 'net stats' 'sockets=0 (RAM)'
    close_vm
    verify_saved
    start -rdrand
    command_line 'echo unchanged-sentinel > /keep'
    command_line 'clock trust' 'RNG: unavailable'
    fetch "$valid" 'fetch: no secure randomness'
    close_vm
    verify_saved
done
kill -0 "$server"
cat "$work/log"
if [[ $public == yes ]]; then
    [[ $(grep -cx 'hello valid' "$work/log") == "${#buses[@]}" ]]
    if grep -Eq '^GET|^UNSAFE' "$work/log"; then exit 1; fi
    echo 'PASS normal trust store rejects lab root, no GET'
    exit 0
fi
for label in valid wrong expired foreign future incomplete other redirect; do
    grep -qx "hello $label" "$work/log"
done
for entry in "GET redirect TLSv1.3" "HTTP upgrade"; do
    [[ $(grep -cx "$entry" "$work/log") == "${#buses[@]}" ]]
done
if grep -Eq '^UNSAFE|^GET (wrong|expired|foreign|future|incomplete)' "$work/log"; then
    echo 'FAIL: plaintext, downgrade or request to rejected peer' >&2
    exit 1
fi
echo 'PASS TLS guest verification, trust and entropy failures, no cleartext fallback'
