#!/usr/bin/env bash
# Host comparison (direct Linux execution), then BIOS/COM1 and GUI in QEMU.
# --built skips the RustOS image build only, not the Linux fixtures.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ ${1:-} == --built ]]; then shift; else ./tools/build-image.sh; fi
./tools/build-linux.sh
exec python3 tools/test-linux.py "$@"
