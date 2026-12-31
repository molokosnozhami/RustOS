#!/usr/bin/env bash
# No .rustos disk, external sites, or host GUI. Runs both mandatory frame sizes.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ ${1:-} == --https ]]; then shift; exec python3 tools/test-browser-https.py "$@"; fi
if [[ ${1:-} == --built ]]; then shift; else ./tools/build-image.sh; fi
exec python3 tools/test-browser.py "$@"
