# Sourced by test-tls.sh --stream. One server, CA and private image per run.
mib=17
ram=16
sectors=49152
if [[ $stream == large ]]; then
    mib=513
    ram=512
    sectors=$((544 * 2048))
fi
python3 - "$work/payload" "$mib" <<'PY'
import random
import sys
rng = random.Random(11)  # reproducible binary test data, not key material
with open(sys.argv[1], "wb") as out:
    for _ in range(int(sys.argv[2]) * 16):
        out.write(rng.randbytes(65536))
PY
stream_test() {
    local disk=$disk_dir/disk.img out=$work/src/target base=https://10.0.2.2:$valid
    : >"$disk"
    "$out/mkfs" "$disk" --sectors "$sectors" --kernel "$out/kernel.elf"
    "$out/mkfs" "$disk" --base-copy "$out/apps"
    "$out/mkfs" "$disk" --apps-copy "$out/apps"
    dd if="$out/rust-os.img" of="$disk" bs=512 count=128 conv=notrunc status=none
    start +rdrand "$ram"
    command_line 'clock trust' 'UTC trusted (this boot)'
    command_line 'mem -v' 'tasks=1'
    echo "$bus: $response"
    transfer() {
        printf 'fetch -o saved %s/%s\r' "$base" "$1" >&"$input"
        if ! IFS= read -r -t 180 -u "$output" -d '$' response || [[ $response != *"$2"* ]]; then
            echo "Expected $2, got $response" >&2
            cat "$work/log" >&2
            exit 1
        fi
        echo "$bus $1: $response"
    }
    if [[ $stream == large ]]; then
        command_line df ' free | entries: '
        echo "$response"
        local started=$SECONDS line= ch
        printf 'fetch -o saved %s/large\r' "$base" >&"$input"
        while IFS= read -r -t 120 -u "$output" -d '$' -n 1 ch; do
            [[ -n $ch ]] || break
            if [[ $ch == $'\n' ]]; then
                printf '[%ds] %s\n' "$((SECONDS-started))" "$line"
                line=
            else
                line+=$ch
            fi
        done
        [[ $line == *rustos* ]]
        echo "$bus HTTPS: elapsed=$((SECONDS-started))s"
        command_line 'mem -v' 'tasks=1 handles=3 statuses=0'
        echo "$response"
        command_line 'sleep 3'  # allow TCP close timeout before checking residual sockets
        command_line 'net stats' 'sockets=0 (RAM)'
        echo "$response"
        command_line df ' free | entries: '
        echo "$response"
        command_line reboot 'RustFS mounted on /'
        close_vm
        "$work/src/tools/rustfs.sh" "$disk" get /saved | cmp - "$work/payload"
        ! grep -q '^UNSAFE' "$work/log" || exit 1
        echo "PASS $bus HTTPS 513 MiB in 512 MiB RAM; byte-for-byte cmp after reboot"
        return
    fi
    transfer large rustos
    command_line 'wc -c saved' '17825792'
    command_line df ' free | entries: '
    local before=$response
    transfer short 'incomplete response'
    transfer fill 'disk full'
    printf 'fetch -o saved %s/slow\r' "$base" >&"$input"
    # Interrupt only after the client reports actual body bytes.
    local line ready=no
    while IFS= read -r -t 20 -u "$output" line; do
        if [[ $line =~ fetch:\ ([0-9]+)\ bytes ]] && (( BASH_REMATCH[1] > 8192 )); then
            echo "$bus cancel: $line"
            ready=yes
            break
        fi
    done
    [[ $ready == yes ]]
    printf '\003' >&"$input"
    expect rustos
    command_line df ' free | entries: '
    [[ $response == "$before" ]] || { echo "$before -> $response"; exit 1; }
    command_line reboot 'RustFS mounted on /'
    close_vm
    "$work/src/tools/rustfs.sh" "$disk" get /saved | cmp - "$work/payload"
    ! grep -q '^UNSAFE' "$work/log" || exit 1
    echo "PASS $bus HTTPS 17 MiB in 16 MiB RAM; exact bytes after short body, full disk, Ctrl+C and reboot"
}
