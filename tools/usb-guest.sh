# Shared serial monitor, disposable images and write tracing for USB suites.
source tools/guest.sh
source tools/usb-model.sh
usb_model ohci
logdir=$(mktemp -d target/usb-logs.XXXXXXXX)
echo "Evidence: $logdir"
work=$(mktemp -d target/usb-test.XXXXXXXX)
# Per-suite FIFOs also work where AF_UNIX is unavailable.
mkfifo "$work/monitor.in" "$work/monitor.out"
exec 8<>"$work/monitor.in" 9<>"$work/monitor.out"
cat <&9 >>"$logdir/hmp" &
hmp_drain=$!
cleanup(){
    kill "$hmp_drain" 2>/dev/null || true
    wait "$hmp_drain" 2>/dev/null || true
    if [[ -n ${pid:-} ]];then kill "$pid" 2>/dev/null || true;fi
    rm -f -- "$work/monitor.in" "$work/monitor.out" "$work/stick" "$work/internal" "$work/before" "$work/other" "$work/4k"
    rmdir "$work"
}
trap cleanup EXIT
hmp(){ printf '%s\n' "$*" >&8; sleep .12; }
begin(){
    local model=$1 flag=$2
    shift 2
    local -a topology=("${controllers[@]}" -device usb-storage,id=flash,drive=stick,bus=u.0,port=1,bootindex=1,serial=DO-NOT-PUBLISH)
    if [[ $name == no_usb ]]; then
        # BIOS can read the same Live layout from virtio. The kernel has
        # no USB host at all in this case, even though VBE works.
        topology=(-device virtio-blk-pci,drive=stick,bootindex=1)
    fi
    cp --reflink=auto target/rust-usb.img "$work/stick"
    printf '%b' "\\x$flag" | dd of="$work/stick" bs=1 seek=509 count=1 conv=notrunc status=none
    cp --reflink=auto "$work/stick" "$work/before"
    cp --reflink=auto "$work/stick" "$work/internal"
    local stamp=${EPOCHREALTIME/./}
    coproc VM { exec timeout 80s qemu-system-x86_64 -machine "$model" -smp "${cpus:-4}" -m 512M -nic none \
        -drive "file=$work/stick,if=none,id=stick,format=raw" "${topology[@]}" \
        -trace 'enable=ide_sector_*' -trace 'enable=bdrv_co_pwrite*' -trace "enable=blk_co_p*,file=$logdir/$name.trace" \
        -display none -serial stdio -monitor "pipe:$work/monitor" "$@"; }
    pid=$VM_PID
    input=${VM[1]}
    output=${VM[0]}
    # Full-speed USB BIOS can take more than 15s to read the larger seed.
    prompt_timeout=50 expect 'BIOS EDD -> RAM seed'
    echo "$response" | tee "$logdir/$name.log"
    echo "boot_to_prompt_ms=$(( (${EPOCHREALTIME/./}-stamp)/1000 ))" | tee -a "$logdir/$name.log"
}
cmd(){
    command_line "$@"
    echo "$response" >> "$logdir/$name.log"
}
end(){
    hmp quit
    wait "$pid"
    unset VM pid
    cmp "$work/stick" "$work/before"
    rg -q '^blk_co_preadv' "$logdir/$name.trace"
    if rg 'pwrite|ide_sector_write' "$logdir/$name.trace";then echo 'unexpected write';exit 1;fi
    if rg 'FATAL|kernel panic|PAGE FAULT' "$logdir/$name.log";then exit 1;fi
    echo "PASS $name: no write requests"
}
