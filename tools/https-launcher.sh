#!/usr/bin/env bash
# Internal helper for test-https-session.py. Only the isolated build has this CA.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
[[ -f .tls-lab-only && $1 =~ ^[0-9]+$ ]] || exit 2
source tools/guest.sh
url="https://10.0.2.2:$1/short"
coproc VM { exec timeout 90s ./run.sh --live --rdrand --net user --cpus=1; }
pid=$VM_PID input=${VM[1]} output=${VM[0]}
trap 'if [[ -n ${pid:-} ]]; then printf "\001x" >&"$input" || true; fi' EXIT
expect 'RustFS mounted on /'
command_line 'net dhcp' 'IPv4 10.0.2.15/24'
command_line "fetch $url" 'fetch: no trusted clock'
echo "$response"
command_line 'clock trust' 'UTC trusted'
command_line "fetch $url" 'Ответ из RustOS по HTTPS'
echo "$response"
command_line 'net stats' 'sockets=0 (RAM)'
close_vm
unset pid
echo "PASS launcher Live: untrusted clock, approved lab UTC, verified Russian response"
