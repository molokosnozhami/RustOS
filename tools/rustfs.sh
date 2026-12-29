#!/usr/bin/env bash
# Import, export or add missing standard applications. Lock the launcher's
# directory and the actual image (including QEMU's POSIX/OFD byte locks).
set -euo pipefail
root=$(cd -- "$(dirname -- "$0")/.." && pwd)
tool=$root/target/mkfs
image=${1:-}
usage() {
    echo "usage: $0 disk.img put local-file /dest | get /path | apps" >&2
    exit 2
}
case ${2:-} in
    put) [[ $# == 4 && $4 == /* && -f $3 ]] || usage ;;
    get) [[ $# == 3 && $3 == /* ]] || usage ;;
    apps) [[ $# == 2 ]] || usage ;;
    *) usage ;;
esac
[[ -f $image && ! -L $image && -x $tool ]] || usage
dir=$(dirname -- "$image")
exec 9<"$dir"
flock -n 9 || { echo "launcher busy" >&2; exit 1; }
exec 8<>"$image"
flock --fcntl -n 8 || { echo "disk busy" >&2; exit 1; }
if [[ $2 == get ]]; then
    "$tool" "$image" --get "$3"
    exit
fi
fresh=$(mktemp "$dir/.import.XXXXXXXX")
trap 'unlink "$fresh"' EXIT
cp --reflink=auto --sparse=always -- "$image" "$fresh"
if [[ $2 == put ]]; then
    "$tool" "$fresh" --put-copy "$3" "$4"
else
    "$tool" "$fresh" --apps-copy "$root/target/apps"
fi
mv -T -- "$fresh" "$image"
trap - EXIT
sync "$dir"
