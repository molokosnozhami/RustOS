#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
if [[ ${1:-} != --built ]]; then ./tools/build-image.sh; fi
source tools/gui-vm.sh
./sdk/build.sh tools/response-probe.c "$work/probe"
for client in ack reader die; do
    ./tools/rustfs.sh "$work/disk.img" put "$work/probe" "/bin/$client"
done
boot_gui
expect_gui 'desktop ready'
keys alt-x
expect_gui 'rustos$'
type_gui 'startx /bin/ack /bin/reader /bin/die'
keys ret
expect_gui 'scan ready'
slow(){ for k; do keys "$k"; done; }
slow alt-e a alt-t
slow e c h o spc o k spc shift-dot spc slash r e s u l t
slow ret alt-tab alt-tab alt-tab x
expect_gui 'code=132'
measure(){
    python3 - "$work/log" "$1" >&"$input" <<'PY'
import os, sys, time, statistics
samples = []
with open(sys.argv[1], 'rb') as log:
    log.seek(0, 2)
    for key in sys.argv[2]:
        start = time.monotonic()
        os.write(1, f'sendkey {key} 25\n'.encode())
        data = b''
        while f'published {key}'.encode() not in data:
            data += log.read()
            if time.monotonic() - start > 3:
                sys.exit(f'missing response: {key}: {data!r}')
            time.sleep(.001)
        samples.append(round(1000 * (time.monotonic() - start), 1))
        if key == 'z' and samples[-1] < 120:
            sys.exit('slow response credited early')
        time.sleep(.06)
print(sys.argv[2], samples, 'median_ms', statistics.median(samples), 'max_ms', max(samples), file=sys.stderr)
PY
}
measure abcdefghij
measure z
slow alt-tab alt-tab b ctrl-s alt-tab
keys ret
sleep .5
keys alt-tab
measure klmnopqrst
slow alt-tab alt-tab c ctrl-s alt-tab
slow e c h o spc y e s spc shift-dot spc slash a g a i n
keys ret
sleep .5
keys alt-x
sleep .5
stop_gui
cat "$work/log"
awk '/scan pass/ && active {count++} /published a/ {active=1} /published t/ {active=0} END {exit !(count > 0)}' "$work/log"
get(){ ./tools/rustfs.sh "$work/disk.img" get "$1"; }
[[ $(get /note-1) == abc && $(get /result) == ok && $(get /again) == yes ]]
! rg -i 'kernel panic|PAGE FAULT|failed|short directory' "$work/log" || exit 1
echo 'PASS client crash, directory load, publications and focus'
