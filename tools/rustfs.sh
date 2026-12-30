#!/usr/bin/env bash
# Import, export or add missing standard applications. Lock the launcher's
# directory and the actual image (including QEMU's POSIX/OFD byte locks).
set -euo pipefail
root=$(cd -- "$(dirname -- "$0")/.." && pwd)
tool=$root/target/mkfs
image=${1:-}
usage() {
    echo "usage: $0 disk.img put local-file /dest | get /path | apps | check | get-point ID" >&2
    exit 2
}
case ${2:-} in
    put) [[ $# == 4 && $4 == /* && -f $3 ]] || usage ;;
    get) [[ $# == 3 && $3 == /* ]] || usage ;;
    get-point) [[ $# == 3 && $3 =~ ^[0-9]+$ ]] || usage ;;
    apps|check) [[ $# == 2 ]] || usage ;;
    *) usage ;;
esac
[[ -f $image && ! -L $image && -x $tool ]] || usage
dir=$(dirname -- "$image")
exec 9<"$dir"
flock -n 9 || { echo "launcher busy" >&2; exit 1; }
if [[ $2 == get || $2 == check || $2 == get-point ]]; then
    exec 8<"$image"
    flock --fcntl -s -n 8 || { echo "disk busy" >&2; exit 1; }
    if [[ $2 == check ]]; then exec "$tool" "$image" --check; fi
    "$tool" "$image" "--$2" "$3"
    exit
fi
exec 8<>"$image"
flock --fcntl -n 8 || { echo "disk busy" >&2; exit 1; }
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
