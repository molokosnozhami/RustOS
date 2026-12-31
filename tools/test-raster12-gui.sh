#!/usr/bin/env bash
# Real keyboard, real compositor frame. One disposable copy, no network.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
if [[ ${1:-} == --built ]]; then shift; else ./tools/build-image.sh; fi
bus=${1:-sata}; mode=${2:-1}
[[ $bus == ata || $bus == sata ]] && [[ $mode == 1 || $mode == 2 ]] || exit 2
source tools/gui-vm.sh
out=${RASTER_OUT:-target/raster12-$bus-$mode}
mkdir -p "$out"
RUSTOS_SDK_OUT="$work/compiler" ./sdk/build.sh tools/browser-memory-load.c "$work/hold12"
target/mkfs "$work/disk.img" --put-copy "$work/hold12" /bin/hold12
boot_gui "$bus" "$mode"
expect_gui 'desktop ready'
expect_gui "SMP online=${RUSTOS_CPUS:-1}"
if [[ $bus == ata ]]; then expect_gui 'ATA/IDE'; else expect_gui 'SATA/AHCI'; fi
keys f12
type_gui '/bin/hold12 &'
keys ret
keys alt-w
expect_gui 'Browser: ready ms='
keys alt-ret ctrl-l
type_gui 'help:commands.html'
keys ret
capture() {
    monitor "screendump $work/$1.ppm"
    # Monitor and guest scheduler are independent. Wait for the complete file
    # rather than assuming a fixed disk-write duration.
    for i in {1..100}; do
        if [[ -s $work/$1.ppm ]] && python3 -c '
import pathlib,sys
p=pathlib.Path(sys.argv[1]).read_bytes().split(b"\n",3)
assert p[0]==b"P6" and len(p[3])==3*int(p[1].split()[0])*int(p[1].split()[1])' \
              "$work/$1.ppm" >/dev/null 2>&1; then return; fi
        sleep .03
    done
    echo "Missing or incomplete screendump" >&2; return 1
}
capture before
! grep -q 'raster12: worker' "$work/log" || exit 1
keys f12 f7
expect_gui 'Browser: image ready'
sleep .35
capture on
keys f12 f7
sleep .35
capture off
keys f12 alt-f4
expect_gui 'window exit '

# Reopen with three tabs, an editor, Files and the original terminal.
# Arm ordinary physical allocations from that terminal; do not lower RAM
# or replace the allocator. Load the picture only after pressure is real.
keys alt-w
for i in {1..100}; do
    [[ $(grep -c 'Browser: ready ms=' "$work/log") -ge 3 ]] && break
    sleep .05
done
keys ctrl-t ctrl-t ctrl-l
type_gui 'help:commands.html'
keys ret f8
expect_gui 'Browser: state help:commands.html pos=0 tabs=3'
# Put browser left (Alt+M), then Editor -> Terminal. Zoom and jump
# to the end first: the picture must remain dormant until we scroll back.
keys f8 alt-m f6 f6 end
keys alt-tab alt-tab
type_gui 'echo go > /br-arm'
keys ret
wait_memory() {
    local free
    for i in {1..120}; do
        keys f12
        free=$(sed -nE 's/.*desktop sample KiB=[0-9]+ free=([0-9]+) .*/\1/p' "$work/log" | tail -1)
        if [[ $free ]] && test "$free" "$1" "$2"; then return; fi
    done
    cat "$work/log"; echo 'Missing memory transition'; return 1
}
wait_memory -lt 1850
keys alt-tab alt-tab f7
[[ $(grep -c 'raster12: worker' "$work/log") == 1 ]]
keys home f6
for i in {1..100}; do
    if [[ $(grep -c 'Browser: image ready' "$work/log") == 2 ]]; then break; fi
    sleep .05
done
[[ $(grep -c 'Browser: image ready' "$work/log") == 2 ]] || { cat "$work/log"; exit 1; }
keys f12
capture pressure
keys alt-f4
keys f12 alt-tab
type_gui 'echo done > /br-release'
keys ret
wait_memory -gt 500000
keys alt-x
expect_gui 'rustos$'
type_gui 'mem -v'
keys ret
expect_gui 'tasks=1 handles=3 statuses=0'
stop_gui
cp "$work/log" "$out/serial.txt"
! grep -E 'PAGE FAULT|kernel panic|window exit [0-9]+ code=[1-9]' "$work/log" || exit 1
target/mkfs "$work/disk.img" --check
# Check the ENTIRE illustration, not just a guest-side log or colour count.
python3 - "$work" <<'PY'
from pathlib import Path
import struct,sys,zlib
d=Path(sys.argv[1])
s=Path('sdk/desktop/help12/sample.png').read_bytes()
pos=8; image=bytearray()
while pos<len(s):
    k,tag=struct.unpack_from('>I4s',s,pos)
    data=s[pos+8:pos+8+k];pos+=12+k
    if tag==b'IHDR': w,h,depth,col,*_=struct.unpack('>IIBBBBB',data);assert (depth,col)==(8,2)
    if tag==b'IDAT':image.extend(data)
png=zlib.decompress(bytes(image))
assert len(png)==h*(1+3*w) and all(not png[i*(1+3*w)] for i in range(h))
rows=[png[y*(1+3*w)+1:(y+1)*(1+3*w)] for y in range(h)]
for state in ['before','on','off','pressure']:
    magic,geom,scale,pix=(d/(state+'.ppm')).read_bytes().split(b'\n',3)
    W,H=map(int,geom.split())
    assert magic==b'P6' and scale==b'255' and len(pix)==3*W*H
    at=-1; hit=None
    while True:
        at=pix.find(rows[0],at+1)
        if at<0:break
        y,x=divmod(at//3,W)
        if at%3 or x+w>W or y+h>H:continue
        if all(pix[at+3*W*i:at+3*(W*i+w)]==row for i,row in enumerate(rows)):
            hit=x,y;break
    print(f'{state}: {W}x{H} exact PNG = {hit}')
    assert (hit is not None)==(state in ('on','pressure'))
PY
for state in before on off pressure; do
    magick "$work/$state.ppm" "$out/$state.png"
done
grep -E 'raster12:|Browser: image|desktop sample KiB=' "$work/log"
echo "PASS: offline Alt+W, F7 exact pixels, reopen and decode under pressure: $out"
