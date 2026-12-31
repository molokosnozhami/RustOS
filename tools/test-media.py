#!/usr/bin/env python3
"""Measure tiled playback via Files in a disposable BIOS guest, not a headless decoder."""
import argparse
from array import array
import json
import math
import os
from pathlib import Path
import re
import runpy
import subprocess as sp
import sys
import tempfile
import time
import wave

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
QMP = runpy.run_path(str(HERE / 'test-browser.py'))
PATTERN = runpy.run_path(str(HERE / 'media-pattern.py'))
AUDIO = ['-device', 'AC97,audiodev=pcm', '-audiodev', 'wav,id=pcm,path=out.wav,out.frequency=48000']
FIELDS = ('pid event guest_ms position_ms duration_ms src decoded sent skipped hidden '
          'worst_abs_av_ms last_abs_av_ms underruns read_ms decode_ms convert_ms publish_ms '
          'first_abs_av_ms worst_gap_ms pcm_played muted volume seek_count width height').split()
LINE = re.compile(r'media pid=(\d+(?: +\d+){24}) *\r?\n')


def events(log):
    return [dict(zip(FIELDS, map(int, m[1].split()))) for m in LINE.finditer(log)]


def capture(path, seconds):
    """Measure waveform in QEMU's file, not wall time. Time resolution 5 ms."""
    bursts = []
    with wave.open(str(path)) as f:
        assert (f.getframerate(), f.getnchannels(), f.getsampwidth()) == (48000, 2, 2)
        duration = f.getnframes() / 48000
        # 750 and 1200 Hz both have an integral number of cycles in 20 ms.
        kernels = [[math.sin(math.tau * hz * n / 48000) + 1j*math.cos(math.tau * hz * n / 48000)
                    for n in range(960)] for hz in (750, 1200)]
        ms = 0
        while raw := f.readframes(240):
            data = array('h', raw)
            if sys.byteorder == 'big':
                data.byteswap()
            if max(data) >= 500 or min(data) <= -500:
                if not bursts or ms - bursts[-1][1] > 30:
                    bursts.append([ms, ms, []])
                bursts[-1][1] = ms+5
                bursts[-1][2].extend(data)
            ms += 5
    markers = []
    for i, (start, end, samples) in enumerate(bursts):
        side = i & 1
        left, right = samples[::2], samples[1::2]
        amplitude = [max(map(abs, channel)) for channel in (left, right)]
        signal = (left, right)[side]
        power = [abs(sum(x * kernel[j % 960] for j, x in enumerate(signal)))
                 for kernel in kernels]
        markers.append(dict(start_ms=start, width_ms=end-start, peak_lr=amplitude,
                            expected_side=amplitude[side] > 4 * amplitude[1-side],
                            expected_hz=power[side] > 4 * power[1-side]))
    gaps = [b[0] - a[0] for a, b in zip(bursts, bursts[1:])]
    return dict(wav_seconds=round(duration, 3), pulses=len(bursts),
                wrong_side=sum(not m['expected_side'] for m in markers),
                wrong_hz=sum(not m['expected_hz'] for m in markers),
                width_outside_30_55ms=sum(not 30 <= m['width_ms'] <= 55 for m in markers),
                min_period_ms=min(gaps, default=None), max_period_ms=max(gaps, default=None),
                period_errors_over_20ms=sum(abs(g-1000) > 20 for g in gaps),
                span_error_ms=sum(gaps) - 1000*(seconds-1) if len(bursts) == seconds else None), markers


def prepare(work, target, opts, out):
    clip = out / 'clip.mpg'
    meta = PATTERN['generate'](clip, opts.width, opts.seconds, False)
    disk = work / 'disk.img'
    disk.touch(exist_ok=False)
    # Format a larger disposable volume; do not resize a formatted master.
    sectors = (16 + 2 * (meta['bytes']//1048576 + 1)) * 2048
    for args in (('--sectors', str(sectors), '--kernel', target/'kernel.elf'),
                 ('--base-copy', target/'apps'), ('--apps-copy', target/'apps'),
                 ('--put-copy', clip, '/clip.mpg')):
        QMP['off'](disk, target, *args)
    if opts.load:
        load = work / 'input'
        load.write_bytes(b'RustOS\n' * 32768)
        QMP['off'](disk, target, '--put-copy', load, '/io')
    with disk.open('r+b') as dest, (target / 'rust-os.img').open('rb') as src:
        dest.write(src.read(128 * 512))
    print('Fixture:', meta, flush=True)
    (out / 'fixture.json').write_text(json.dumps(meta, indent=2) + '\n')
    return disk, meta


def workload(g):
    g.keys('alt-tab', 'alt-tab', 'alt-tab')   # player -> files -> editor -> terminal
    g.line('count /io >> /ok &')
    g.keys('alt-tab')


def play(g, opts):
    g.sample('desktop')
    g.keys('alt-tab', 'f3')
    g.line('clip.mpg')
    time.sleep(.25)
    g.shot('files')
    mark = g.keys('ret')
    # First event follows a complete index pass. Slow IDE under load can
    # take longer than the ordinary GUI timeout on a ten-minute fixture.
    g.expect(r'media pid=\d+ (?:1|10|11|12) ', mark, timeout=max(14, opts.seconds/10))
    started, ticks = time.monotonic(), g.cpu_ticks()
    g.sample('playing')
    g.shot('tiled')
    rounds, next_load = 0, 2
    pos = mark
    first = None
    while True:
        elapsed = time.monotonic() - started
        data = g.log()[pos:]
        if g.p.poll() is not None or elapsed > 3 * opts.seconds + 40:
            raise TimeoutError(g.log()[-2500:])
        current = events(data)
        if current:
            pos += data.rfind('\n') + 1
            for ev in current:
                if ev['event'] == 1:
                    first = ev
                if ev['event'] not in (1, 2, 3):
                    raise AssertionError(ev)
            if current[-1]['event'] == 3:
                break
        if opts.load and next_load <= elapsed < opts.seconds - 3:
            workload(g)
            rounds += 1
            next_load += 10
        time.sleep(.025)
    done, end = current[-1], g.cpu_ticks()
    assert first and first['pid'] == done['pid']
    guest_s = (done['guest_ms'] - first['guest_ms']) / 1000
    assert len(ticks) == opts.cpus and ticks.keys() == end.keys(), 'host needs Linux /proc'
    hz = os.sysconf('SC_CLK_TCK')
    cpu = {k: round((end[k]-ticks[k])*100 / hz / elapsed, 2) for k in ticks}
    g.sample('finished')
    samples = [tuple(map(int, row)) for row in re.findall(
        r'desktop sample .*? ticks=(\d+) idle=(\d+)', g.log()[mark:])]
    (t0, i0), (t1, i1) = samples[0], samples[-1]
    busy = round(100 * (1-(i1-i0)/(t1-t0)), 2)
    g.shot('finished')
    g.keys('alt-f4')
    g.sample('closed')
    g.keys('alt-x')
    g.expect(r'rustos\$')
    g.expect('tasks=1 handles=3 statuses=0', g.line('mem -v'))
    return dict(player=done, guest_s=guest_s, host_s=round(elapsed, 3),
                host_thread_percent=cpu, guest_busy_percent=busy, memory=g.stats,
                background_reads=rounds)


def benchmark(work, target, opts, out):
    disk, meta = prepare(work, target, opts, out)
    if opts.demo:
        sp.run([ROOT/'run.sh', '--live', opts.bus, '--gui', f'--cpus={opts.cpus}',
                f'--image={disk}', '--sound'], cwd=ROOT, check=True)
        return
    with QMP['boot'](disk, work, out, opts.bus, opts.cpus, 1, extra_qemu=AUDIO) as g:
        result = play(g, opts)
    (work / 'out.wav').replace(out / 'out.wav')
    result['capture'], markers = capture(out / 'out.wav', opts.seconds)
    (out / 'markers.json').write_text(json.dumps(markers, indent=2) + '\n')
    info = result['player']
    wav = result['capture']
    lost = meta['frames'] - info['sent']
    result['goal'] = dict(frames_99_percent=0 <= lost*100 <= meta['frames'],
                          av_100ms=info['worst_abs_av_ms'] <= 100,
                          no_underruns=info['underruns'] == 0,
                          wav_markers=wav['pulses'] == opts.seconds and not (
                              wav['wrong_side'] or wav['wrong_hz'] or wav['width_outside_30_55ms']))
    report = json.dumps(result, indent=2)
    (out / 'results.json').write_text(report + '\n')
    print(report)
    # Keep the performance evidence even on a separate disk audit or
    # keyboard failure. Only PASS if all checks below succeed too.
    QMP['audit'](disk, target, out)
    if opts.load:
        transcript = QMP['off'](disk, target, '--get', '/ok')
        (out / 'background.txt').write_bytes(transcript)
        assert result['background_reads'] > 0
        assert transcript == b'bytes=229376 lines=32768\n' * result['background_reads'], transcript
    assert (info['width'], info['height']) == (opts.width, meta['height'])
    assert info['src'] == meta['frames'] == info['decoded']
    assert info['decoded'] == info['sent'] + info['skipped'] and info['hidden'] == 0
    # One MP2 frame of encoder priming/padding is allowed by the profile.
    assert abs(info['pcm_played'] - opts.seconds*48000) <= 1152
    assert info['sent'] > 0 and wav['pulses'] > 0
    if not all(result['goal'].values()):
        raise SystemExit('Measured, target missed. See results.json and serial.txt')
    print('PASS media', out)


def main():
    if not __debug__:
        raise SystemExit('Run tests without Python -O or PYTHONOPTIMIZE')
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--target', type=Path, default=ROOT/'target')
    parser.add_argument('--width', type=int, choices=PATTERN['HEIGHT'], default=320)
    parser.add_argument('--seconds', type=int, default=12)
    parser.add_argument('--cpus', type=int, default=1)
    parser.add_argument('--bus', choices=['sata', 'ata'], default='sata')
    parser.add_argument('--load', action='store_true', help='type a background disk job every 10 s')
    parser.add_argument('--demo', action='store_true', help='interactive ./run.sh --live --gui --sound')
    opts = parser.parse_args()
    if not 8 <= opts.seconds <= 600 or opts.cpus <= 0:
        parser.error('expected 8–600 seconds and positive CPU count')
    target = opts.target.resolve()
    name = f'media-{opts.bus}{opts.cpus}-{opts.width}-{opts.seconds}s'
    if opts.load:
        name += '-load'
    (ROOT/'target').mkdir(exist_ok=True)
    out = Path(tempfile.mkdtemp(dir=ROOT/'target', prefix=name+'-'))
    print('Evidence:', out, flush=True)
    with tempfile.TemporaryDirectory(dir=out, prefix='session-') as tmp:
        benchmark(Path(tmp), target, opts, out)


if __name__ == '__main__':
    main()
