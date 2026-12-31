#!/usr/bin/env python3
"""Offline BIOS acceptance using the real menu, PS/2, rendered frames and RustFS.
Only a private copy of target/rust-os.img is writable. QMP and stdlib only.
"""
import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess as sp
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
GUIDE = (ROOT / 'sdk/desktop/guide.txt').read_bytes()
COMMAND = 'echo rustos | wc -c'
KEY = {' ': 'spc', '-': 'minus', '/': 'slash', '.': 'dot', ':': 'shift-semicolon',
       '>': 'shift-dot', '#': 'shift-3', '_': 'shift-minus', '&': 'shift-7',
       '|': 'shift-backslash'}


class Machine:
    def __init__(self, process, serial, evidence):
        self.p, self.serial, self.evidence = process, serial, evidence
        self.f = process.stdout
        self.reply('QMP')
        self.qmp('qmp_capabilities')
        self.stats = {}

    def reply(self, key='return'):
        while raw := self.f.readline():
            msg = json.loads(raw)
            if 'error' in msg:
                raise RuntimeError(msg)
            if key in msg:
                return msg[key]
        raise RuntimeError(f'QEMU stopped: {self.p.poll()}')

    def qmp(self, command, **args):
        self.p.stdin.write(json.dumps({'execute': command, 'arguments': args}).encode() + b'\n')
        self.p.stdin.flush()
        return self.reply()

    def log(self):
        return self.serial.read_text(errors='replace')

    def expect(self, pattern, after=0, timeout=14):
        until = time.monotonic() + timeout
        while self.p.poll() is None and time.monotonic() < until:
            m = re.search(pattern, self.log()[after:], re.M)
            if m:
                return m
            time.sleep(.025)
        raise AssertionError(f'missing {pattern!r} in new serial output:\n{self.log()[after:][-2500:]}')

    def keys(self, *keys):
        mark = len(self.log())
        for key in keys:
            self.qmp('human-monitor-command', **{'command-line': f'sendkey {key} 18'})
            time.sleep(.055)
        return mark

    def wheel(self, delta):
        mark = len(self.log())
        self.qmp('human-monitor-command', **{'command-line': f'mouse_move 0 0 {delta}'})
        return mark

    def cpu_ticks(self):
        # Host CPU time, NOT counts of instructions run by the browser. QMP
        # identifies the threads independently of their names and of the bus.
        task = Path('/proc') / str(self.p.pid) / 'task'
        if not task.is_dir():
            return {}
        ticks = {}
        for cpu in self.qmp('query-cpus-fast'):
            stat = (task / str(cpu['thread-id']) / 'stat').read_text()
            fields = stat.rsplit(')', 1)[1].split()
            ticks[cpu['cpu-index']] = int(fields[11]) + int(fields[12])
        return ticks

    def text(self, s):
        return self.keys(*(KEY.get(c, c) for c in s))

    def line(self, s):
        mark = self.text(s)
        self.keys('ret')
        return mark

    def address(self, s):
        self.keys('ctrl-l')
        return self.line(s)

    def opened(self, mark):
        self.expect(r'Browser: ready ms=\d+', mark)
        return self.expect(r'Browser: first ms=\d+', mark)

    def sample(self, name):
        time.sleep(.25)
        mark = self.keys('f12')
        m = self.expect(r'desktop sample KiB=(\d+) free=(\d+) peak_KiB=(\d+).*?swaps=\d+\n', mark)
        self.stats[name] = dict(zip(('used_KiB', 'free_KiB', 'peak_KiB'), map(int, m.groups())))
        print(name, m.group(0).strip(), flush=True)

    def shot(self, label):
        time.sleep(.18)
        dest = self.evidence / (label + '.png')
        self.qmp('screendump', filename=str(dest), format='png')
        data = dest.read_bytes()
        assert data[:8] == b'\x89PNG\r\n\x1a\n' and len(data) > 1024
        size = struct.unpack_from('>2I', data, 16)
        assert f'{size[0]}x{size[1]}' in self.log(), size
        return dest

    def state(self):
        m = self.expect(r'Browser: state (\S+) pos=(\d+) tabs=(\d+)', self.keys('f8'))
        return m[1], int(m[2]), int(m[3])

    def search(self, s):
        self.keys('ctrl-f')
        m = self.line(s)
        return int(self.expect(r'Browser: find pos=(\d+)', m)[1])


@contextmanager
def boot(disk, folder, evidence, bus, cpus, mode, ram=512, extra_qemu=(), blkdebug=None):
    evidence.mkdir(parents=True, exist_ok=True)
    serial = evidence / 'serial.txt'
    serial.write_bytes(b'')
    with disk.open('r+b') as out:
        out.seek(509)
        out.write(bytes([mode]))
    source = f"blkdebug:{blkdebug}:{disk}" if blkdebug else disk
    cmd = ['qemu-system-x86_64', '-machine', 'pc' if bus == 'ata' else 'q35',
           '-m', f'{ram}M', '-smp', str(cpus), '-nic', 'none', '-display', 'none',
           '-vga', 'std', '-drive', f'file={source},format=raw,if=ide,index=0',
           '-serial', f'file:{serial}', '-qmp', 'stdio', '-monitor', 'none', *extra_qemu]
    with sp.Popen(cmd, cwd=folder, stdin=sp.PIPE, stdout=sp.PIPE) as p:
        g = None
        try:
            g = Machine(p, serial, evidence)
            g.expect(rf'SMP online={cpus}\b')
            g.expect('ATA/IDE' if bus == 'ata' else 'SATA/AHCI')
            g.expect('desktop VBE ' + ('1024x768' if mode in (1, 3) else '800x600'))
            g.expect('desktop ready KiB=')
            yield g
            assert not re.search(r'kernel panic|PAGE FAULT|window exit \d+ code=(132|139)', g.log())
        except Exception:
            if g is not None and p.poll() is None:
                g.shot('failure')
            raise
        finally:
            if g is not None and p.poll() is None:
                try:
                    g.qmp('quit')
                except (OSError, RuntimeError):
                    pass
            if p.poll() is None:
                try:
                    p.wait(timeout=3)
                except sp.TimeoutExpired:
                    p.kill()
            if g:
                g.f.close()


def off(disk, target, command, *args):
    """Call only before launch or after process exit: no concurrent image writer."""
    return sp.check_output([target / 'mkfs', disk, command, *args])


def audit(disk, target, out):
    report = off(disk, target, '--check')
    (out / 'rustfs.txt').write_bytes(report)
    assert re.search(rb'\btemporary=0\b.*\blost=0\b', report), report


def one(work, out, target, bus, cpus, mode):
    disk = work / 'disk.img'
    shutil.copyfile(target / 'rust-os.img', disk)
    article = work / 'example.html'
    article.write_text('<meta charset="utf-8"><h1>Личные заметки</h1>'
                       + '<p>Здесь русский текст для чтения. Отладка прокрутки.</p>\n' * 180
                       + '<pre>local-file-proof</pre><p>иголка</p><p>ещё одна иголка</p>', encoding='utf-8')
    off(disk, target, '--put-copy', article, '/example.html')
    with boot(disk, work, out, bus, cpus, mode) as g:
        g.sample('desktop')
        ticks, started = g.cpu_ticks(), time.monotonic()
        g.keys('f11', *['down'] * 5)
        g.shot('menu')
        g.opened(g.keys('ret'))
        g.sample('first_open')
        # In a narrow frame as well as maximized; keep the two neighboring apps.
        g.shot('index-tiled')
        g.keys('alt-ret')
        g.shot('index')
        assert g.state() == ('help:index.html', 0, 1)
        g.opened(g.keys('tab', 'ret'))
        g.keys('tab')
        start = g.keys('ret')
        anchor = int(g.expect(r'Browser: anchor pos=(\d+)', start)[1])
        assert anchor > 200, anchor
        g.shot('anchor')
        assert g.state()[0] == 'help:files.html#copy'
        assert 'Browser: first' not in g.log()[start:], 'local anchor caused reload'
        start = g.keys('backspace')
        restored = int(g.expect(r'Browser: history pos=(\d+)', start)[1])
        assert restored == 0
        assert int(g.expect(r'Browser: history pos=(\d+)', g.keys('shift-backspace'))[1]) > 0
        assert int(g.expect(r'Browser: history pos=(\d+)', g.keys('backspace'))[1]) == 0
        # Find text below the initial viewport, from the restored position.
        found = g.search(COMMAND)
        assert found >= anchor, (found, anchor)
        g.shot('find-command')
        g.expect(r'Browser: scroll ms=\d+', g.keys('pgdn'))
        before = g.state()[1]
        assert before > 0
        g.opened(g.address('help:commands.html'))
        m = g.keys('backspace')
        assert int(g.expect(r'Browser: history pos=(\d+)', m)[1]) == before
        # The return is to a document byte offset, not a row number.
        assert abs(g.state()[1] - before) <= 256
        g.expect(r'Browser: scroll ms=\d+', g.wheel(-1))
        g.expect(r'Browser: scroll ms=\d+', g.keys('down'))
        # Select the end manually, then switch away and back before copying.
        # A stale query highlight or a selection shared by tabs must not pass.
        assert g.search(COMMAND[:-5]) == found
        g.keys(*['shift-right'] * 5)
        g.opened(g.keys('ctrl-t'))
        assert g.state()[0] == 'help:index.html'
        g.keys('ctrl-shift-tab')
        assert g.state()[0] == 'help:files.html'
        g.shot('selected')
        start = g.keys('ctrl-c')
        assert int(g.expect(r'Browser: copied bytes=(\d+)', start)[1]) == len(COMMAND)
        g.keys('ctrl-tab', 'ctrl-w')
        # Content cannot type into the shell. Explicit paste, append redirection,
        # THEN press Enter; compare the on-disk command result after shutdown.
        g.keys('alt-t')
        time.sleep(.2)
        g.keys('ctrl-shift-v')
        g.text(' > /frombrowser')
        g.shot('before-enter')
        g.keys('ret')
        time.sleep(.25)
        g.shot('after-enter')
        g.keys('alt-f4')    # focus returns to Files
        time.sleep(.2)
        g.keys('alt-tab', 'alt-tab', 'alt-tab')  # Files -> existing Browser
        g.keys('esc')
        g.expect('Browser: bookmark added', g.keys('ctrl-d'))
        g.expect(r'Browser: bookmarks=1\b', g.keys('ctrl-b'))
        g.keys('esc')
        for _ in range(6):
            g.opened(g.keys('ctrl-t'))
        assert g.state()[2] == 7
        g.sample('seven_tabs')
        g.keys('ctrl-tab')
        g.shot('tabs')
        g.keys('ctrl-shift-tab')
        for _ in range(6):
            g.keys('ctrl-w')
        assert g.state()[::2] == ('help:files.html', 1)
        g.keys('ctrl-h')
        saved_state = g.state()
        g.keys('backspace')
        assert g.state() == saved_state
        # Failure here must not corrupt the neighboring editor's document.
        g.keys('alt-f4')
        time.sleep(.3)
        g.sample('after_close')
        g.opened(g.keys('alt-w'))
        g.sample('repeat_open')
        for last, first in [('after_close', 'desktop'), ('repeat_open', 'first_open')]:
            assert g.stats[last]['used_KiB'] <= g.stats[first]['used_KiB'] + 128
        g.keys('alt-f4')
        time.sleep(.2)
        # Existing Files frame opens the selected HTML with a one-file grant.
        g.keys('f3')
        g.line('example.html')
        time.sleep(.4)
        g.opened(g.keys('ret'))
        g.keys('alt-ret')
        assert g.search('local-file-proof') > 8000
        url, pos, _ = g.state()
        assert url == 'local:/example.html'
        g.keys('alt-ret')
        time.sleep(.2)
        assert abs(g.state()[1] - pos) <= 256
        g.shot('narrow-document')
        g.keys('alt-ret')
        time.sleep(.2)
        assert abs(g.state()[1] - pos) <= 256
        # Search Russian text (йцукен via the desktop's F2 layout) past line 180.
        g.keys('ctrl-f', 'f2')
        g.text('bujkrf')  # иголка
        g.keys('f2')
        first = int(g.expect(r'Browser: find pos=(\d+)', g.keys('ret'))[1])
        second = int(g.expect(r'Browser: find pos=(\d+)', g.keys('f3'))[1])
        previous = int(g.expect(r'Browser: find pos=(\d+)', g.keys('shift-f3'))[1])
        assert first > 8000 and second > first and previous == first
        g.shot('file-manager-document')
        g.keys('f6', 'f6', 'f3')
        g.shot('reader-2x')
        if ticks:
            end, elapsed = g.cpu_ticks(), time.monotonic() - started
            assert len(end) == cpus and ticks.keys() == end.keys()
            hz = os.sysconf('SC_CLK_TCK')
            usage = {k: round((end[k] - ticks[k]) * 100 / hz / elapsed, 2) for k in ticks}
            print(f'vCPU host-thread % over {elapsed:.2f} s: {usage}', flush=True)
            (out / 'cpu.json').write_text(json.dumps({
                'elapsed_s': round(elapsed, 3), 'host_thread_percent': usage
            }, indent=2) + '\n')
        g.keys('esc', 'alt-f4')
        time.sleep(.25)
        g.keys('alt-tab', 'ctrl-end')
        g.text(' /qa12')
        g.keys('ctrl-s')
        time.sleep(.3)
        g.keys('alt-x')
        g.expect('rustos\\$')
        g.expect('tasks=1 handles=3 statuses=0', g.line('mem -v'))
        mark = g.line('net stats')
        g.expect('rx packets=0 bytes=0 tx packets=0 bytes=0', mark)
        g.expect('sockets=0 memory=0 KiB', mark)
        (out / 'memory.json').write_text(json.dumps(g.stats, indent=2) + '\n')
    copied = off(disk, target, '--get', '/frombrowser')
    assert copied == b'7\n', copied
    (out / 'frombrowser.txt').write_bytes(copied)
    assert off(disk, target, '--get', '/guide.txt') == GUIDE + b' /qa12'
    bookmarks = off(disk, target, '--get', '/browser.bookmarks')
    assert bookmarks.splitlines() == [b'help:files.html']
    (out / 'saved-bookmarks.txt').write_bytes(bookmarks)
    audit(disk, target, out)
    # The SAME disposable image boots a new guest. Verify through Ctrl+B and
    # actual navigation, not merely by looking for the bookmark file on the host.
    with boot(disk, work, out / 'reboot', bus, cpus, mode) as g:
        g.opened(g.keys('alt-w'))
        g.expect(r'Browser: bookmarks=1\b', g.keys('ctrl-b'))
        g.opened(g.keys('ret'))
        g.keys('alt-m', 'alt-right', 'alt-right', 'alt-right', 'alt-right')
        g.shot('saved-bookmark-tiled')
        g.keys('alt-ret')
        assert g.search(COMMAND) > 200
        g.keys('esc')
        g.expect('Browser: bookmark removed', g.keys('ctrl-d'))
    assert b'help:files.html' not in off(disk, target, '--get', '/browser.bookmarks')
    bad = work / 'broken.txt'
    bad.write_bytes(b'bad\x01bookmark\n')
    off(disk, target, '--put-copy', bad, '/browser.bookmarks')
    with boot(disk, work, out / 'bad-bookmarks', bus, cpus, mode) as g:
        g.opened(g.keys('alt-w'))
        g.keys('ctrl-b', 'esc')
        g.opened(g.keys('tab', 'ret'))
        g.opened(g.keys('ctrl-r'))
        assert g.state()[0] == 'help:files.html'
    audit(disk, target, out / 'bad-bookmarks')
    print(f'PASS offline {bus} {cpus} vCPU; outputs: {out}', flush=True)


def pressure(work, out, target, ram=512):
    """Keep 512 MiB/ordinary kernel. A separate disposable app owns the ballast."""
    disk = work / 'stress.img'
    shutil.copyfile(target / 'rust-os.img', disk)
    article = work / 'long.html'
    phrase = '<p>Здесь большой документ. Строки не хранятся как полное изображение экрана.</p>\n'
    article.write_text('<meta charset="utf-8"><h1>Проверка памяти</h1>' + phrase * 1050
                       + '<pre>pressure-marker</pre>', encoding='utf-8')
    sp.run([ROOT / 'sdk/build.sh', ROOT / 'tools/browser-memory-load.c', work / 'hold12'],
           env=dict(os.environ, RUSTOS_SDK_OUT=str(work / 'sdk')), cwd=ROOT, check=True)
    off(disk, target, '--put-copy', work / 'hold12', '/bin/hold12')
    off(disk, target, '--put-copy', article, '/long.html')
    with boot(disk, work, out, 'sata', 1, 1, ram) as g:
        g.sample('baseline')
        g.line('/bin/hold12 &')
        g.keys('alt-tab', 'f3')
        g.line('long.html')
        time.sleep(.25)
        g.opened(g.keys('ret'))
        assert g.state()[0] == 'local:/long.html'
        for _ in range(2):
            g.opened(g.keys('ctrl-t'))
            g.opened(g.address('local:/long.html'))
        g.sample('before_pressure_three_articles')
        # Browser is the 4th frame, immediately after the original shell.
        g.keys('alt-tab', 'alt-tab', 'alt-tab')
        g.line('echo go > /br-arm')
        start = time.monotonic()
        while True:
            g.sample('external_pressure')
            if g.stats['external_pressure']['free_KiB'] < 1850:
                break
            if time.monotonic() - start > 60:
                raise TimeoutError('ballast did not start')
            time.sleep(.25)
        g.keys('alt-tab')
        assert g.state()[2] == 3
        mark = len(g.log())
        # No tab count limit. Several cache-bearing tabs compete with ordinary
        # physical allocations. Stop on observed eviction, not on a magic count.
        for _ in range(20):
            g.opened(g.keys('ctrl-t'))
            g.opened(g.address('local:/long.html'))
            if 'Browser: dropped inactive' in g.log()[mark:]:
                break
        g.expect('Browser: dropped inactive', mark)
        g.sample('after_eviction')
        assert g.search('pressure-marker') > 65536
        g.shot('surviving-active')
        g.keys('alt-f4')
        time.sleep(.25)
        g.sample('browser_closed_under_pressure')
        # The adjacent editor and shell are still alive under pressure. Save the
        # existing document before releasing the competing application's memory.
        g.keys('alt-tab', 'ctrl-end')
        g.text(' /afterload')
        g.keys('ctrl-s', 'alt-tab')
        g.line('echo done > /br-release')
        for _ in range(30):
            time.sleep(.2)
            g.sample('after_release')
            if g.stats['after_release']['free_KiB'] > g.stats['baseline']['free_KiB'] - 2048:
                break
        assert g.stats['after_release']['used_KiB'] < g.stats['baseline']['used_KiB'] + 2048
        g.keys('alt-x')
        g.expect(r'rustos\$')
        g.expect('tasks=1 handles=3 statuses=0', g.line('mem -v'))
        (out / 'memory.json').write_text(json.dumps(g.stats, indent=2) + '\n')
    assert off(disk, target, '--get', '/guide.txt') == GUIDE + b' /afterload'
    audit(disk, target, out)
    print(f'PASS physical-frame pressure + saved editor; outputs: {out}', flush=True)


def main():
    if not __debug__:
        raise SystemExit('Run tests without Python -O or PYTHONOPTIMIZE')
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--target', type=Path, default=ROOT / 'target',
                        help='directory containing already built rust-os.img and mkfs')
    parser.add_argument('--evidence', type=Path, default=ROOT / 'target/browser-offline')
    parser.add_argument('--bus', choices=['sata', 'ata', 'both'], default='both')
    parser.add_argument('--pressure-ram', type=int, choices=[32, 64, 512], default=512)
    parser.add_argument('--pressure-only', action='store_true')
    parser.add_argument('--skip-pressure', action='store_true')
    opts = parser.parse_args()
    for bus, cpus, mode, size in [('sata', 1, 1, '1024x768'), ('ata', 4, 2, '800x600')]:
        if opts.bus in ('both', bus) and not opts.pressure_only:
            with tempfile.TemporaryDirectory(prefix='rustos12-') as folder:
                one(Path(folder), opts.evidence.resolve() / f'{bus}-{size}',
                    opts.target.resolve(), bus, cpus, mode)
    if not opts.skip_pressure and (opts.bus in ('sata', 'both') or opts.pressure_only):
        with tempfile.TemporaryDirectory(prefix='rustos12-') as folder:
            pressure(Path(folder), opts.evidence.resolve() / f'pressure-{opts.pressure_ram}',
                     opts.target.resolve(), opts.pressure_ram)


if __name__ == '__main__':
    main()
