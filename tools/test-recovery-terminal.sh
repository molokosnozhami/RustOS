#!/usr/bin/env bash
# Keyboard input through COM1 on an ephemeral Live image.
cd "$(dirname "$0")/.."
set -euo pipefail
source tools/guest.sh
if [[ ${1:-} != --built ]];then ./tools/build-image.sh;fi
coproc VM { timeout 70s ./run.sh --live --cpus=4; }
pid=$VM_PID
input=${VM[1]}
output=${VM[0]}
expect "SMP online=4"
edit_line "edit note"
edit_line "saved"
expect "on disk, original unchanged" '>'
edit_line ':w' 'saved'
edit_line 'second'
expect "on disk, original unchanged" '>'
edit_line ':w' 'saved'
command_line ':q'
command_line 'cat note' $'\nsaved\nsecond\n'
command_line 'reboot' 'RustFS mounted on /'
command_line 'recover' 'No recovery points'
edit_line "edit note"
for i in {1..33};do
    edit_line "continuous-$i"
    if [[ $response == *'on disk, original unchanged'* ]];then
        echo "PASS snapshot while typing: $i $response"
        expect 'edit' '>'
        break
    fi
    sleep 1
done
[[ $i -lt 33 ]]
command_line ':q!'
command_line 'recover' 'No recovery points'
command_line 'cat note' $'\nsaved\nsecond\n'
close_vm
echo 'PASS consecutive saves, reboot, sustained typing and explicit discard'
