#!/usr/bin/env bash
# No passthrough or disk arguments: even the writable control is a private copy.
set -euo pipefail
cd "$(dirname "$0")/.."
source tools/guest.sh
mkdir -p target
work=$(mktemp -d target/install.XXXXXXXX)
echo "Evidence: $work"
exec > >(tee "$work/log") 2>&1
trap 'if [[ -n ${pid:-} ]]; then kill "$pid" 2>/dev/null || true; fi' EXIT
trap 'echo "FAIL at $LINENO: $BASH_COMMAND"' ERR
copy(){ cp --reflink=auto "$work/$1" "$work/$2"; }
flag(){ printf '%b' "\\x$2" | dd of="$work/$1" bs=1 seek=509 count=1 conv=notrunc status=none; }
for version in 2 1; do
    RUSTOS_RELEASE=$version ./tools/build-usb-live.sh
    cp --reflink=auto target/rust-usb.img "$work/v$version"
    flag "v$version" 82
done
rustc -O --edition 2021 tools/ab-model.rs -o "$work/model"
"$work/model" "$work/v1" "$work/v2" "$work/v1" "$work/partial"
cp --reflink=auto target/rust-os.img "$work/control"
# Two reservations for the larger system with rustls and the browser.
# Keep identical target/control capacities for the duplicate-ID test.
truncate -s 16M "$work/control"
copy control original
truncate -s 16M "$work/blank"
copy blank disk
mkfifo "$work/hmp.in" "$work/hmp.out"
exec 8<>"$work/hmp.in"
cat "$work/hmp.out" >>"$work/hmp.log" &
drain=$!
exec 9<>"$work/hmp.out"
trap 'if [[ -n ${pid:-} ]]; then kill "$pid" 2>/dev/null || true; fi; kill "$drain" 2>/dev/null || true' EXIT
hmp(){ printf '%s\n' "$*" >&8; sleep .12; }
stop(){
    hmp quit
    wait "$pid"
    unset pid VM
    if [[ -n $medium ]];then cmp "$work/stick" "$work/$medium";fi
    cmp "$work/control" "$work/original"
}
cmd(){ command_line "$@"; echo "$response"; }
start(){
    medium=$1
    local second=${2:-none} port=0 other=1
    local args=()
    if [[ -n $medium ]];then
        copy "$medium" stick
        args+=(-device qemu-xhci,id=u -drive "file=$work/stick,if=none,id=stick,format=raw"
               -device usb-storage,id=flash,bus=u.0,port=1,bootindex=1,drive=stick)
    fi
    if [[ $second == reverse ]];then port=1; other=0;fi
    if [[ $second != none ]];then
        args+=(-drive "file=$work/control,if=none,id=ctrl,format=raw"
               -device "ide-hd,drive=ctrl,bus=ide.$other,unit=0,serial=R09RW-CONTROL")
    fi
    echo "Boot ${medium:-installed} $machine x$cpus port=$port"
    coproc VM { exec timeout 110s qemu-system-x86_64 -machine "$machine" -smp "$cpus" -m 512M -display none -nic none \
        "${args[@]}" -drive "file=$work/disk,if=none,id=dst,format=raw" \
        -device "ide-hd,drive=dst,bus=ide.$port,unit=0,serial=${serial:-R09RW-TEST001}" \
        -serial stdio -monitor "pipe:$work/hmp"; }
    pid=$VM_PID
    input=${VM[1]}
    output=${VM[0]}
    if [[ -z $medium ]];then
        diagnostic 'RustOS AB:'
        printf '%s' "${choice:-1}" >&"$input"
    fi
}
prompt(){ expect 'RustFS mounted on /'; echo "$response"; }
plan(){
    cmd "install plan $1" "install apply $1"
    [[ $response =~ apply\ $1\ ([0-9]+) ]]
    apply="install apply $1 ${BASH_REMATCH[1]}"
}
boot_ab(){
    start ''
    prompt
    [[ $response == *"Installed $1 kernel release $2"* && $response == *"Shell release $2"* ]]
}
machine=q35
cpus=4
start v1 control
prompt
cmd install 'candidate: plan required'
cmd 'install plan 1' 'error: not empty'
plan 0
cmd 'install cancel' 'Cancelled'
cmd "$apply" 'error: confirmation expired'
plan 0
stop
cmp "$work/disk" "$work/blank"
start v1 reverse
prompt
cmd "$apply" 'error: not empty'
plan 1
stop
cmp "$work/disk" "$work/blank"
serial=READONLY start v1
prompt
cmd 'install plan 0' 'error: not an authorised'
stop
start partial
prompt
cmd 'install plan 0' 'error: incompatible'
stop
cmp "$work/disk" "$work/blank"
truncate -s 3M "$work/disk"
copy disk small
start v1
prompt
cmd 'install plan 0' 'error: insufficient'
stop
cmp "$work/disk" "$work/small"
copy blank disk
printf 'foreign' | dd of="$work/disk" bs=512 seek=32767 conv=notrunc status=none
copy disk foreign
start v1
prompt
cmd 'install plan 0' 'error: not empty'
stop
cmp "$work/disk" "$work/foreign"
copy blank disk
serial=R09RW-CONTROL start v1 control
prompt
cmd 'install plan 0' 'error: ambiguous disk identity'
stop
cmp "$work/disk" "$work/blank"
echo 'PASS cancel, control, reordering, unprovisioned, partial kit, space'

# Disconnect and reinsert the same source between plan and confirmation.
start v1 control
prompt
plan 0
hmp 'device_del flash'
sleep .7
hmp "drive_add 0 if=none,id=again,format=raw,file=$work/stick"
hmp 'device_add usb-storage,id=replaced,bus=u.0,port=1,drive=again'
sleep 1
cmd "$apply" 'error: confirmation expired'
stop
cmp "$work/disk" "$work/blank"
echo 'PASS source unplug + reinsert: stale confirmation rejected'

# Kill QEMU after the guest's first durable INIT, before the loader is valid.
start v1 control
prompt
plan 0
printf '%s\r' "$apply" >&"$input"
diagnostic 'Copy A 0/'
stop
start v1 control
prompt
plan 0
[[ $response == *'RESUME port='* ]]
cmd "$apply" 'Installation complete'
stop
boot_ab A 1
cmd 'ls /boot' 'kernel.elf'
cmd 'ls /bin' 'hello'
cmd 'hello direct' 'arg: direct'
cmd 'cp /bin/hello /apps/check'
cmd '/apps/check user' 'arg: user'
cmd 'echo change > /bin/sh' 'access denied'
cmd 'echo before > /home/old'
cmd 'echo setting > /etc/theme'
cmd 'mem -v'
stop
boot_ab A 1
cmd 'cat /home/old' $'\nbefore\n'
edit_line 'edit /home/draft'
edit_line 'recoverable'
expect 'on disk, original unchanged' '>'
stop
copy disk stable
start v2
prompt
cmd 'mem -v'
cmd hw 'peak busy'
plan 0
[[ $response =~ B\ ([0-9]+)\.\.([0-9]+)\ DATA\ ([0-9]+) ]]
b=${BASH_REMATCH[1]}
data=${BASH_REMATCH[3]}
cmd "$apply" 'Trial ready'
cmd 'mem -v'
stop
copy disk trial
cmp -n $((128*512)) "$work/disk" "$work/stable"
cmp -i $((130*512)) -n $(((b-130)*512)) "$work/disk" "$work/stable"
cmp -i $((data*512)) "$work/disk" "$work/stable"
boot_ab B 2
cmd install 'state=attempted'
stop
boot_ab A 1
cmd install 'reason=not confirmed'
stop
echo 'PASS trial lost; A restored'

copy trial disk
boot_ab B 2
cmd 'install confirm' 'current=B state=confirmed'
cmd '/apps/check preserved' 'arg: preserved'
cmd 'echo after > /home/new'
cmd recover '/home/draft'
[[ $response =~ \#([0-9]+) ]]
draft=${BASH_REMATCH[1]}
cmd "recover view $draft" 'recoverable'
stop
copy disk confirmed
choice=2 boot_ab A 1
cmd install 'running=A current=B'
stop
boot_ab B 2
cmd 'install rollback' 'current=A state=rollback'
stop
boot_ab A 1
cmd install 'reason=manual'
cmd '/apps/check restored' 'arg: restored'
cmd 'cat /home/old' $'\nbefore\n'
cmd 'cat /home/new' $'\nafter\n'
cmd 'cat /etc/theme' $'\nsetting\n'
cmd "recover view $draft" 'recoverable'
stop
echo 'PASS normal A -> B -> A, settings, old and new documents, recovery'
copy confirmed disk
start v1
prompt
plan 0
cmd "$apply" 'Trial ready'
stop
boot_ab A 1
cmd 'install confirm' 'current=A state=confirmed'
cmd 'cat /home/new' $'\nafter\n'
stop
echo 'PASS update into A from B'

# Corrupt the actual ELF magic of /boot/kernel.elf (ELF64 ET_EXEC with kernel entry).
damage(){
    local first
    first=$(LC_ALL=C rg -aob -m1 --no-config '\x7fELF\x02\x01\x01\x00{9}\x02\x00\x3e\x00\x01\x00{5}\x10' "$work/$1" | sed -n '1s/:.*//p')
    [[ $first =~ ^[0-9]+$ ]]
    printf '!' | dd of="$work/disk" bs=1 seek=$((($2+1-129)*512+first)) conv=notrunc status=none
}
copy confirmed disk
printf 'X' | dd of="$work/disk" bs=512 seek=128 conv=notrunc status=none
boot_ab B 2
cmd install 'current=B'
stop
copy confirmed disk
damage v2 "$b"
boot_ab A 1
cmd install 'reason=damaged slot'
stop
copy confirmed disk
damage v2 "$b"
damage v1 130
copy disk damaged
start ''
diagnostic 'no valid slot: boot USB Live'
echo "$response"
stop
cmp "$work/disk" "$work/damaged"
echo 'PASS one record, bad B, both bad without writes'

desktop(){
    # serial input goes to the terminal after the desktop is ready
    local line
    while IFS= read -r -t 15 -u "$output" line;do
        echo "$line"
        if [[ $line == *'desktop ready'* ]];then return;fi
    done
    return 1
}
check_modes(){
    choice=3 start ''
    prompt
    [[ $response == *'RustOS rescue'* ]]
    cmd install 'running=A'
    stop
    choice=4 start ''
    desktop
    hmp 'sendkey f12'
    sleep .4
    hmp 'sendkey alt-x'
    expect 'Shell release 1'
    echo "$response"
    cmd 'mem -v'
    printf 'startx empty\r' >&"$input"
    desktop
    hmp 'sendkey alt-x'
    expect 'rustos'
    echo "$response"
    cmd 'mem -v'
    cmd simple 'RustOS rescue'
    cmd 'tasks demo' 'started spin'
    cmd 'tasks run spin' 'started spin'
    cmd 'tasks run spin' 'started spin'
    cmd 'top -1' 'RAM free'
    cmd cpu "Ring3 peak=$cpus"
    stop
}
copy stable disk
check_modes

machine=pc
cpus=1
copy blank disk
copy v1 gui
flag gui 81
start gui control
desktop
hmp 'sendkey alt-i'
diagnostic 'Read only. Type install plan'
hmp 'sendkey 0'
sleep .25
hmp 'sendkey ret'
diagnostic 'install apply 0 '
[[ $response =~ apply\ 0\ ([0-9]+) ]]
echo "$response"
printf '%s\r' "${BASH_REMATCH[1]}" >&"$input"
diagnostic 'Installation complete'
echo "$response"
stop
boot_ab A 1
cmd 'echo ata > /home/note'
stop
boot_ab A 1
cmd 'cat /home/note' $'\nata\n'
stop
check_modes
echo 'PASS GUI installer, standalone SATA/4 and IDE/1, rescue, desktop, CPU'
