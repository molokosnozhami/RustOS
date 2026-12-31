# Serial QEMU helpers for test-memory.sh and test-loader.sh. All guests
# operate on disposable files under the caller's private work directory.
# Kernel/ABI regression suites intentionally run the recovery console
# without /bin/sh. test-shell.sh boots the full image.
normal=target/rust-rescue.img
diag=target/memory-test/rust-rescue.img

start_vm() {
    local machine=q35
    [[ $2 == sata ]] || machine=pc
    cp --reflink=auto "$1" "$work/guest.img"
    coproc VM { timeout "${guest_timeout:-50s}" qemu-system-x86_64 -machine "$machine" -m "${3}M" \
        -smp "${RUSTOS_CPUS:-1}" -cpu "${4:-qemu64}" -nic none \
        -drive "file=$work/guest.img,format=raw,if=ide,index=0" \
        -display none -monitor none -serial mon:stdio; }
    pid=$VM_PID
    input=${VM[1]}
    output=${VM[0]}
}

close_vm() {
    printf '\001x' >&"$input"
    wait "$pid"
    unset VM
}

expect() {
    local delim=${2:-$}
    if ! IFS= read -r -t "${prompt_timeout:-15}" -u "$output" -d "$delim" response; then
        echo "timeout waiting for '$1': $response" >&2
        exit 1
    fi
    response=${response//$'\r'/}
    if [[ $response != *"$1"* || ( $response == *'error: '* && $1 != 'error: '* ) ]]; then
        echo "expected '$1', got '$response'" >&2
        exit 1
    fi
}

boot() {
    start_vm "$@"
    expect 'RustFS mounted on /'
    [[ $response == *'RustOS stage 2 | RustFS /boot/kernel.elf'* ]]
}

command_line() {
    printf '%s\r' "$1" >&"$input"
    expect "${2:-rustos}" "${3:-$}"
}

edit_line() {
    command_line "$1" "${2:-edit}" '>'
}

# Faults have no prompt. Stop at a complete diagnostic or fail on timeout.
diagnostic() {
    local line
    while IFS= read -r -t 10 -u "$output" line; do
        if [[ $line == *"$1"* ]]; then
            response=$line
            return
        fi
        [[ $line != *'rustos$ '* && $line != *'RustFS mounted'* &&
           $line != *'RustOS stage 2: '* && $line != *'PAGE FAULT '* ]] || break
    done
    echo "Missing diagnostic '$1', last line '$line'" >&2
    exit 1
}
