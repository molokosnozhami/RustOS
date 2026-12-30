#!/usr/bin/env bash
# No media writer. All paths refer to files under target/.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ ${1:-} == --built ]]; then shift; else ./tools/build-image.sh; fi
work=$(mktemp -d target/usb-build.XXXXXXXX)
trap 'rm -f -- "$work/extra.img" "$work/control.txt" "$work/live.img"
rmdir "$work"' EXIT
cp --reflink=auto target/rust-os.img "$work/extra.img"
LC_ALL=C awk 'BEGIN{for(i=0;i<16384;i++) printf "%-63s\n",sprintf("%08d RustOS USB post-boot read-only control",i)}' > "$work/control.txt"
target/mkfs "$work/extra.img" --put-copy "$work/control.txt" /control.txt
if (( $# )); then
    [[ $# == 3 && $1 == --include && -f $2 && ! -L $2 && $3 == /* && $3 != /control.txt ]] || {
        echo 'usage: ./tools/build-usb-live.sh [--built] [--include local-file /name]' >&2; exit 2; }
    target/mkfs "$work/extra.img" --put-copy "$2" "$3"
fi
target/mkfs "$work/live.img" --usb-live target/rust-os.img "$work/extra.img"
mv -T "$work/live.img" target/rust-usb.img
echo "target/rust-usb.img (volatile root, data read-only)"
