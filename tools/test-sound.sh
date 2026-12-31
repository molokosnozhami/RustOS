#!/usr/bin/env bash
# Run only disposable Live guests, and keep their WAVs for inspection.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
source tools/guest.sh
./tools/build-image.sh
work=$(mktemp -d target/sound.XXXXXXXX)

launch() {
    coproc VM { timeout 50s ./run.sh --live "$@"; }
    pid=$VM_PID
    input=${VM[1]}
    output=${VM[0]}
    expect 'RustFS mounted on /'
}

status() {
    command_line 'echo $?' 'echo '
    expect $'\n'"$1"$'\n'
}

launch sata --cpus=1
command_line 'sound info' 'no AC97 device'
close_vm
echo 'PASS absent device'

for bus in sata ata; do
    cpus=1
    if [[ $bus == ata ]]; then cpus=2; fi
    wav=$work/$bus.wav
    launch "$bus" --cpus="$cpus" --sound="wav:$wav"
    [[ $response == *"SMP online=$cpus"* ]]
    command_line 'sound info' '48000 Hz S16LE'
    command_line 'mem -v' 'tasks=1 handles=3'
    printf '%s before: %s\n' "$bus" "$response"
    command_line 'sound test' 'PCM played=48000 queued=0 underruns=0 overflows=0 resets=0'
    echo "$response"
    command_line 'sound check' 'PASS PCM rights busy reset pause resume wrap overflow underrun reopen'
    echo "$response"
    command_line 'sound crash'
    status 132
    printf 'sound hold\r' >&"$input"
    diagnostic 'PCM held'
    printf '\003' >&"$input"
    expect 'rustos'
    status 130
    command_line 'sound test' 'PCM played=48000 queued=0 underruns=0 overflows=0 resets=0'
    command_line 'mem -v' 'tasks=1 handles=3'
    printf '%s after: %s\n' "$bus" "$response"
    close_vm
    python3 - "$wav" <<'PY'
import sys, wave, struct
with wave.open(sys.argv[1]) as w:
    assert (w.getframerate(), w.getnchannels(), w.getsampwidth()) == (48000, 2, 2)
    samples = list(struct.iter_unpack('<hh', w.readframes(w.getnframes())))
# Silent gaps between closed/reopened voices are backend-dependent.
# Compare every non-silent stereo sample, including order and separation.
signal = [(12000, 0)] * 480 + [(0, 0)] * 9120 + [(0, -9000)] * 960
signal += [(0, 0)] * 8640 + ([(6000, 6000)] * 48 + [(-6000, -6000)] * 48) * 175
i = 0
for _ in range(2):
    k = samples.index((12000, 0), i)
    assert k - i >= 3000 and not any(l or r for l, r in samples[i:k])
    assert samples[k:k + len(signal)] == signal
    i = k + len(signal)
assert not any(l or r for l, r in samples[i:])
print('PASS exact L/R pulses, silence, 500 Hz; crash + Ctrl+C reopen:', sys.argv[1])
PY
done
