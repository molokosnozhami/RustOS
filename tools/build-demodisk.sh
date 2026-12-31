#!/usr/bin/env bash
# Build a second disposable template; preserve target/rust-os.img and user data.
# Intentionally no pathname argument. Never accept physical drives.
set -euo pipefail
cd "$(dirname "$0")/.."
linux=no
if [[ ${1:-} == --linux ]];then linux=yes;shift;fi
[[ $# == 0 ]] || { echo 'usage: ./tools/build-demodisk.sh [--linux]' >&2; exit 2; }
[[ -x target/mkfs && -f target/rust-os.img && ! -L target/rust-os.img ]] ||
    { echo 'Build first: ./tools/build-image.sh' >&2; exit 1; }
d=$(mktemp -d target/demodisk.XXXXXXXX)
trap 'rm -rf -- "$d"' EXIT
cp --reflink=auto target/rust-os.img "$d/disk"
./tools/media-pattern.py "$d/clip.mpg" --width 320 --seconds 12
put(){
    target/mkfs "$d/disk" --put-copy "$1" "$2"
    target/mkfs "$d/disk" --get "$2" | cmp - "$1"
    sha256sum "$1"
}
put "$d/clip.mpg" /clip.mpg
if [[ $linux == yes ]];then
    [[ -f target/linux/linux-cat && -f target/linux/SHA256SUMS ]] ||
        { echo 'Build Linux fixtures first: ./tools/build-linux.sh' >&2; exit 1; }
    (cd target/linux && sha256sum -c SHA256SUMS)
    printf 'RustOS\nLinux\n' >"$d/hello.txt"
    put "$d/hello.txt" /hello.txt
    put target/linux/linux-cat /bin/linux-cat
fi
target/mkfs "$d/disk" --check
mv -T "$d/disk" target/rust-demo.img
echo './run.sh --live --gui --sound --cpus=1 --image=target/rust-demo.img'
