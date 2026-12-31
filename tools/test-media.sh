#!/usr/bin/env bash
# QEMU BIOS Session: only a separately formatted test image is attached.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ ${1:-} == --built ]]; then shift; elif [[ ${1:-} != --help ]]; then ./tools/build-image.sh; fi
exec python3 tools/test-media.py "$@"
