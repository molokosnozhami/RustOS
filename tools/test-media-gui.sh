#!/usr/bin/env bash
# All writes go to private copies of the disposable image.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ ${1:-} == --built ]]; then shift; else ./tools/build-image.sh; fi
exec python3 tools/test-media-gui.py "$@"
