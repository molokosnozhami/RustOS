#!/usr/bin/env bash
# Build unchanged Linux executables on Linux x86-64. No SDK, no ELF rewriting.
set -euo pipefail
export LC_ALL=C
cd -- "$(dirname -- "$0")/.."
[[ $(uname -sm) == 'Linux x86_64' ]] || { echo 'Need Linux x86-64' >&2; exit 1; }
out=$PWD/target/linux
mkdir -p "$out"
work=$(mktemp -d "$out/build.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
pkg=sbase-0.1.tar.gz
sum=86f6bb67bcc7df3ba7a3f11da72eaeb2cf58c23e9a35a7dbcd316395d934c634
archive=${SBASE_TAR:-"$out/$pkg"}
if [[ ! -f $archive && -z ${SBASE_TAR:-} ]]; then
    curl -fsSL "https://dl.suckless.org/sbase/$pkg" -o "$work/$pkg"
    echo "$sum  $work/$pkg" | sha256sum --check
    mv "$work/$pkg" "$archive"
fi
echo "$sum  $archive" | sha256sum --check
tar -xzf "$archive" -C "$work"
(
    cd "$work/sbase-0.1"
    musl-gcc -Os -s -static -no-pie -D_DEFAULT_SOURCE -o "$out/linux-cat" \
        cat.c libutil/{concat,writeall,eprintf}.c
    cp LICENSE "$out/LICENSE.sbase"
)
for name in hello filter files; do
    cc -Os -Wall -Wextra -Werror -s -static -no-pie -fno-pie -fno-stack-protector \
       -ffreestanding -nostdlib -o "$out/linux-$name" "tools/linux/$name.c"
done
# Separate rejection fixtures, never run on the host. Do not patch working ELFs.
printf '.global _start\n_start: ud2\n' | as --32 -o "$work/other.o"
ld -melf_i386 -o "$out/other" "$work/other.o"
printf 'int main(void) {return 0;}\n' | cc -no-pie -x c -o "$out/dynamic" -
head -c 19 "$out/other" > "$out/truncated"
(
    cd "$out"
    sha256sum linux-{hello,filter,files,cat} | tee SHA256SUMS
    readelf -hlW linux-{hello,filter,files,cat} other dynamic > headers.txt
)
