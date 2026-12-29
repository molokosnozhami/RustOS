#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
coproc KEYS { TMPDIR="$work" timeout 18s qemu-system-x86_64 -machine q35 -m 512M -smp 1 -nic none \
    -drive file=target/rust-os.img,format=raw,if=ide,index=0,snapshot=on -display none \
    -monitor stdio -serial "file:$work/log"; }
pid=$KEYS_PID
input=${KEYS[1]}
for ((i=0;i<120;i++)); do
    if [[ -f $work/log && $(<"$work/log") == *'rustos$ '* ]]; then break; fi
    sleep .05
done
for key in e c h o spc f2 g h b d t n ret f2; do
    printf 'sendkey %s 30\n' "$key" >&"$input"
    sleep .12
done
printf 'screendump %s/screen.ppm\n' "$work" >&"$input"
sleep .25
printf 'quit\n' >&"$input"
wait "$pid"
log=$(<"$work/log")
[[ $log == *'[RU]'*$'\nпривет\r\n'* && -s $work/screen.ppm ]] || { echo "$log"; exit 1; }
if [[ $# == 1 ]]; then cp -n "$work/screen.ppm" "$1"; fi
echo 'PASS PS/2 IRQ1 F2 EN/RU + echo привет, VGA screen captured'
