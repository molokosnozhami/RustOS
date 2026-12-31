#!/usr/bin/env python3
"""Stage 13 controls and negative cases, via actual PS/2, rendered output and Files."""
import argparse
from array import array
import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess as sp
import sys
import tempfile
import time
import wave

media = runpy.run_path(str(Path(__file__).with_name('test-media.py')))
qa, pattern = media['QMP'], media['PATTERN']
target = qa['ROOT'] / 'target'


def event(g, mark, code, timeout=12):
    until = time.monotonic() + timeout
    while g.p.poll() is None and time.monotonic() < until:
        for record in media['events'](g.log()[mark:]):
            if record['event'] == code:
                return record
            if record['event'] in (10, 11, 12):
                raise AssertionError(record)
        time.sleep(.025)
    raise AssertionError(f'expected event {code}: {g.log()[mark:][-1800:]}')


def press(g, key, code):
    time.sleep(.36)  # COM1 rate-limits player telemetry
    return event(g, g.keys(key), code)


def choose(g, filename):
    # Existing Files frame; pressing enter a second time opens the selected item.
    g.keys('f3')
    g.line(filename)
    time.sleep(.35)
    return g.keys('ret')


def close(g, pid, force=False):
    key, status = ('alt-shift-f4', 137) if force else ('alt-f4', 0)
    g.expect(f'window exit {pid} code={status}\\b', g.keys(key))
    time.sleep(.3)


def fullscreen(g):
    # Compare centers of the top color bars against the synthetic YUV reference.
    # Require correct letterboxing in both RGB565 and XRGB8888 modes without PIL.
    path = g.evidence / 'fullscreen.ppm'
    g.qmp('screendump', filename=str(path), format='ppm')
    with path.open('rb') as ppm:
        assert ppm.readline().strip() == b'P6'
        w, h = map(int, ppm.readline().split())
        assert ppm.readline().strip() == b'255'
        pixels = ppm.read()
    assert len(pixels) == w * h * 3
    width = min(w, (h - 31) * 4 // 3)
    x = (w - width) // 2
    expected = [(249, 249, 249), (255, 191, 19), (72, 253, 246),
                (11, 220, 4), (186, 24, 225), (223, 16, 0), (10, 12, 225), (0, 0, 0)]
    samples = []
    for i, wanted in enumerate(expected):
        start = (w * (width // 40) + x + width * (2 * i + 1) // 16) * 3
        got = pixels[start:start + 3]
        samples.append(list(got))
        assert max(abs(a - b) for a, b in zip(got, wanted)) < 22, (i, list(got), wanted)
    (g.evidence / 'bars.json').write_text(json.dumps(samples) + '\n')
    path.unlink()


def controls(g):
    g.sample('desktop')
    g.keys('alt-tab')
    initial = event(g, choose(g, 'clip.mpg'), 1)
    pid = initial['pid']
    assert initial['duration_ms'] == 12000 and initial['src'] == 288
    paused = press(g, 'spc', 4)
    assert 0 < paused['position_ms'] < 4000, paused
    g.shot('pause')
    g.keys('alt-ret')
    g.sample('fullscreen')
    g.shot('fullscreen')
    fullscreen(g)
    g.keys('esc')
    g.shot('tiled')
    for key, volume, muted in [('down', 70, 0), ('up', 80, 0), ('m', 80, 1), ('m', 80, 0)]:
        data = press(g, key, 7)
        assert data['position_ms'] == paused['position_ms'], (data, paused)
        assert (data['volume'], data['muted']) == (volume, muted)
    for count, key in enumerate(('right', 'left', 'right'), 1):
        seek = press(g, key, 6)
        assert seek['seek_count'] == count
        goal = paused['position_ms'] + (5000 if count % 2 else 0)
        assert abs(seek['position_ms'] - goal) < 45, seek
    g.shot('seek-paused')
    play = press(g, 'spc', 5)
    assert play['position_ms'] == seek['position_ms']
    hidden = press(g, 'alt-2', 8)
    time.sleep(.6)
    shown = press(g, 'alt-1', 9)
    assert shown['sent'] == hidden['sent'] and shown['hidden'] > hidden['hidden']
    assert shown['pcm_played'] > hidden['pcm_played']
    # Preserve a result of editing in the *existing* terminal, while playing.
    g.keys('alt-tab', 'alt-tab', 'alt-tab')
    g.line('echo ok > /typing')
    g.keys('alt-tab')
    time.sleep(.25)
    press(g, 'spc', 4)
    endseek = press(g, 'right', 6)
    assert endseek['position_ms'] > 11500
    time.sleep(.45)
    assert not any(e['event'] == 3 for e in media['events'](g.log()))
    event(g, g.keys('spc'), 3)
    replay = press(g, 'spc', 6)
    assert replay['position_ms'] == 0
    close(g, pid, force=True)
    again = event(g, g.keys('ret'), 1)
    assert again['pid'] != pid
    assert press(g, 'spc', 4)['pcm_played'] > 0
    press(g, 'spc', 5)
    # Disable background audio and really minimize the window. Alt+Tab
    # cycles from Files through the editor and terminal back to the player.
    g.keys('b')
    stopped = press(g, 'alt-minus', 4)
    time.sleep(.65)
    restored = event(g, g.keys('alt-tab', 'alt-tab', 'alt-tab'), 5)
    assert restored['position_ms'] == stopped['position_ms']
    close(g, again['pid'])
    g.sample('after_close')
    assert g.stats['after_close']['used_KiB'] < g.stats['desktop']['used_KiB'] + 256


def waveform(g, path):
    # The WAV backend need not record wall-clock pauses. Store its actual
    # file offsets while paused; allow for buffering when checking markers.
    def mark():
        time.sleep(.15)
        return (path.stat().st_size - 44) // (48 * 4)

    first = event(g, g.line('play /clip.mpg'), 1)
    time.sleep(.23)
    initial = press(g, 'spc', 4)
    assert 350 < initial['position_ms'] < 1050, initial
    marks = [0, mark()]
    for step in ('seek', 'mute', 'volume'):
        press(g, 'home', 6)
        if step == 'seek':
            g.keys('right', 'left', 'right')  # don't wait for telemetry in between
        elif step == 'mute':
            press(g, 'm', 7)
        else:
            g.keys('down', 'down', 'down', 'down')  # also unmutes
        time.sleep(.5)
        play = press(g, 'spc', 5)
        assert play['position_ms'] == (5000 if step == 'seek' else 0)
        assert play['seek_count'] == {'seek': 4, 'mute': 5, 'volume': 6}[step]
        assert play['muted'] == (step == 'mute')
        assert play['volume'] == (40 if step == 'volume' else 80)
        time.sleep(1.13)
        paused = press(g, 'spc', 4)
        assert 1350 < paused['position_ms'] - play['position_ms'] < 2100, paused
        marks.append(mark())
    close(g, first['pid'])
    return marks


def verify_waveform(path, marks, out):
    with wave.open(str(path)) as f:
        assert (f.getframerate(), f.getnchannels(), f.getsampwidth()) == (48000, 2, 2)
        samples = array('h', f.readframes(f.getnframes()))
    if sys.byteorder == 'big':
        samples.byteswap()
    # Find *all* bursts independently of the player. A residual pulse from
    # the old 0 s queue would be left, not right, at 5.25 s after the seek.
    pulses = []
    for i in range(0, len(samples), 480):
        chunk = samples[i:i+480]
        peaks = [max(map(abs, chunk[side::2])) for side in range(2)]
        if max(peaks) < 500:
            continue
        ms = i // 96
        if not pulses or ms - pulses[-1][1] > 30:
            pulses.append([ms, ms, 0, 0])
        last = pulses[-1]
        last[1] = ms + 5
        last[2:] = map(max, last[2:], peaks)
    proof = dict(paused_wav_ms=marks, pulses_start_end_peakL_peakR=pulses)
    (out / 'pulses.json').write_text(json.dumps(proof, indent=2) + '\n')
    shutil.copyfile(path, out / 'controls.wav')
    assert len(pulses) == 5, proof
    for (begin, end, left, right), (segment, offset, side) in zip(
            pulses, [(0, 250, 0), (1, 250, 1), (1, 1250, 0), (3, 250, 0), (3, 1250, 1)]):
        assert abs(begin - marks[segment] - offset) < 80, proof
        assert 30 <= end - begin <= 55, proof
        assert (left, right)[side] > 4 * (right, left)[side], proof
    assert marks[3] - marks[2] > 1300, proof
    assert max(map(abs, samples[marks[2]*96:marks[3]*96])) < 500, proof
    assert 0 < pulses[3][2] < pulses[2][2] and 0 < pulses[4][3] < pulses[1][3], proof
    print('Interactive WAV:', proof, flush=True)


def errors(g):
    g.keys('alt-tab')
    for name, errno in [('unknown.mpg', 8), ('cut.mpg', 22)]:
        bad = event(g, choose(g, name), 12)
        # For a failure event field 16 holds errno rather than publishing time.
        assert bad['publish_ms'] == errno, bad
        g.shot(name.split('.')[0])
        close(g, bad['pid'])
    mark = choose(g, 'silent.mpg')
    silent = event(g, mark, 1)
    done = event(g, mark, 3)
    assert done['sent'] > 0 and done['pcm_played'] == 0
    close(g, silent['pid'])
    # Focus existing terminal using Alt+Tab from Files. This goes through sh,
    # not the file manager and not the headless decoder test interface.
    g.keys('alt-tab', 'alt-tab')
    first = event(g, g.line('play /clip.mpg'), 1)
    g.keys('alt-tab')
    busy = event(g, choose(g, 'clip.mpg'), 11)
    assert busy['pid'] != first['pid']
    g.shot('busy')
    close(g, busy['pid'])
    g.keys('alt-tab', 'alt-tab', 'alt-tab')
    close(g, first['pid'])


def no_device(g):
    asked = event(g, g.line('play /clip.mpg'), 10)
    g.shot('no-device')
    assert press(g, 'spc', 1)['pid'] == asked['pid']
    paused = press(g, 'spc', 4)
    assert paused['sent'] > 0 and paused['pcm_played'] == 0 and paused['position_ms'] > 0
    g.shot('silent-fallback')
    close(g, asked['pid'])


def read_error(g, sector):
    g.keys('alt-tab')
    mark = choose(g, 'clip.mpg')
    g.expect(f'storage: read lba={sector}:', mark)
    bad = event(g, mark, 12)
    assert bad['publish_ms'] == 5, bad
    g.shot('read-error')
    close(g, bad['pid'])


def pressure(g):
    g.sample('baseline')
    g.line('/bin/hold 1152 &')
    g.line('echo go > /br-arm')
    until = time.monotonic() + 60
    while time.monotonic() < until:
        g.sample('pressure')
        if g.stats['pressure']['free_KiB'] < 1300:
            break
    else:
        raise TimeoutError('ballast did not start')
    g.keys('alt-tab')
    failure = event(g, choose(g, 'large.mpg'), 12)
    assert failure['publish_ms'] == 12, failure
    g.shot('no-memory')
    close(g, failure['pid'])
    g.keys('alt-tab', 'alt-tab')
    g.line('echo done > /br-release')
    time.sleep(.6)
    g.sample('after_release')
    assert g.stats['after_release']['free_KiB'] > g.stats['baseline']['free_KiB'] - 512
    g.keys('alt-tab')
    again = event(g, g.keys('ret'), 1)
    assert press(g, 'spc', 4)['sent'] > 0
    close(g, again['pid'])


def run(work, out, case, bus):
    out.mkdir(parents=True, exist_ok=True)
    cpus, mode = (1, 1) if bus == 'sata' else (4, 4)
    disk = work / 'disk.img'
    shutil.copyfile(target / 'rust-os.img', disk)
    put = lambda path, name: qa['off'](disk, target, '--put-copy', path, '/' + name)
    clip = work / 'clip.mpg'
    pattern['generate'](clip, 320, 12, False)
    put(clip, 'clip.mpg')
    conf = None
    if case == errors:
        bad = work / 'bad'
        bad.write_bytes(b'Not a video!' + bytes(2036))
        put(bad, 'unknown.mpg')
        bad.write_bytes(clip.read_bytes()[:8099])
        put(bad, 'cut.mpg')
        pattern['generate'](bad, 320, 2, True)
        put(bad, 'silent.mpg')
    elif case == pressure:
        sp.run([qa['ROOT'] / 'sdk/build.sh', qa['ROOT'] / 'tools/browser-memory-load.c', work / 'hold'],
               env=dict(os.environ, RUSTOS_SDK_OUT=str(work / 'sdk')), check=True)
        put(work / 'hold', 'bin/hold')
        pattern['generate'](clip, 640, 3, False)
        put(clip, 'large.mpg')
    elif case == read_error:
        # Locate a unique run of payload bytes, not a sector in the boot area,
        # directory, or journal. Ask QEMU to fail one actual guest read of it.
        data, content = disk.read_bytes(), clip.read_bytes()
        for i in range(len(content) // 3, len(content) // 2, 97):
            part = content[i:i + 80]
            pos = data.find(part)
            if pos > 128 * 512 and data.find(part, pos + 1) < 0:
                break
        else:
            raise AssertionError('no unique payload location')
        sector = pos // 512
        conf = work / 'io.conf'
        conf.write_text(f'[inject-error]\nevent = "read_aio"\nerrno = "5"\nsector = "{sector}"\nonce = "on"\n')
        shutil.copyfile(conf, out / 'io.conf')
    audio = () if case == no_device else media['AUDIO']
    with qa['boot'](disk, work, out, bus, cpus, mode, extra_qemu=audio, blkdebug=conf) as g:
        if case == read_error:
            case(g, sector)
        elif case == waveform:
            marks = case(g, work / 'out.wav')
        else:
            case(g)
        g.keys('alt-x')
        g.expect(r'rustos\$')
        if case == read_error:
            # RustFS deliberately fences a failed disk until reboot. No fake
            # retry in the player; verify the rescue console is still usable.
            g.expect('disk error, reboot before accessing files')
            g.expect('Free frames:', g.line('mem -v'))
        else:
            g.expect('tasks=1 handles=3 statuses=0', g.line('mem -v'))
        (out / 'memory.json').write_text(json.dumps(g.stats, indent=2) + '\n')
    if case == waveform:
        verify_waveform(work / 'out.wav', marks, out)
    if case == read_error:
        with qa['boot'](disk, work, out / 'reboot', bus, cpus, mode, extra_qemu=audio) as g:
            g.keys('alt-tab')
            retry = event(g, choose(g, 'clip.mpg'), 1)
            assert press(g, 'spc', 4)['sent'] > 0
            close(g, retry['pid'])
    if case == controls:
        assert qa['off'](disk, target, '--get', '/typing') == b'ok\n'
    qa['audit'](disk, target, out)
    print(f'PASS {case.__name__} {bus} {cpus} vCPU; outputs: {out}', flush=True)


def main():
    if not __debug__:
        raise SystemExit('Run tests without Python -O or PYTHONOPTIMIZE')
    cases = {f.__name__: f for f in (controls, waveform, errors, no_device, read_error, pressure)}
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--bus', choices=['sata', 'ata', 'both'], default='both')
    p.add_argument('--case', choices=cases)
    opts = p.parse_args()
    for bus in ('sata', 'ata'):
        for name, case in cases.items():
            if opts.bus not in ('both', bus) or opts.case not in (None, name):
                continue
            with tempfile.TemporaryDirectory(prefix='rustos-media-') as work:
                run(Path(work), target / 'media-gui' / bus / name, case, bus)


if __name__ == '__main__':
    main()
