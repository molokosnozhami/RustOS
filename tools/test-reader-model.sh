#!/usr/bin/env bash
set -eu
cd "$(dirname "$0")/.."
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
sed -nE 's/^pub const ([A-Z0-9_]+): u64 = ([0-9]+);.*/#define \1 \2/p' sdk/abi.rs >"$tmp/abi.h"
cc -std=c11 -g -O1 -Wall -Wextra -Werror ${READER_CFLAGS:-} -I"$tmp" -Isdk tools/reader-model.c -o "$tmp/check"
"$tmp/check"
