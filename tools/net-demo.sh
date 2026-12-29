#!/usr/bin/env bash
# An optional demo, not required for normal network access.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
bus=${1:-sata}
[[ $bus == sata || $bus == ata ]] || exit 2
./tools/build-image.sh
work=$(mktemp -d target/net-demo.XXXXXXXX)
trap 'if [[ -n ${server:-} ]]; then kill "$server" 2>/dev/null || true; fi; rm -rf -- "$work"' EXIT
rustc --edition 2021 -O tools/net-server.rs -o "$work/server"
"$work/server" "$work" > "$work/port" &
server=$!
for i in {1..100}; do
    [[ -s "$work/port" ]] && break
    sleep .02
done
read -r port < "$work/port"
cp --reflink=auto target/rust-os.img "$work/demo.img"
./tools/rustfs.sh "$work/demo.img" put "$work/demo-net" /demo-net
echo "Локальный сервер 127.0.0.1:$port. В RustOS введи:"
echo "sh /demo-net"
echo "cat /hello.txt"
echo "Для просмотра команд: cat /demo-net"
./run.sh "$bus" --live --net user --image="$work/demo.img"
