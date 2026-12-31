#!/usr/bin/env python3
"""Real reader, Files, picker, editor and terminal; PS/2, no network or probes."""
from pathlib import Path
import argparse
import runpy
import shutil
import tempfile
import time

# Reuse exactly the BIOS/QMP driver from the offline browser suite.
qa = runpy.run_path(str(Path(__file__).with_name('test-browser.py')))
boot, off, target = qa['boot'], qa['off'], qa['ROOT'] / 'target'
marks = '/browser.bookmarks'


def close(g, key='alt-f4'):
    g.expect(r'window exit \d+ code=0', g.keys(key))
    time.sleep(.15)


def pick_and_paste(g):
    g.opened(g.keys('alt-w'))
    g.keys('ctrl-o')
    time.sleep(.4)
    close(g, 'esc')
    assert g.state()[0] == 'help:index.html'
    g.keys('ctrl-o')
    time.sleep(.4)
    # Choose the last regular file on the fresh, alphabetically sorted disk.
    g.keys('alt-ret', *['down'] * 12)
    g.shot('open-dialog')
    g.opened(g.keys('ret'))
    assert g.state()[0] == 'local:/zz.htm'
    g.keys('tab', 'ret')  # link to the adjacent, unauthorized document
    assert g.state()[0] == 'local:/zz.htm'
    g.address('local:/guide.txt')
    assert g.state()[0] == 'local:/zz.htm'
    g.keys('esc')
    # A browser-origin copy and a *second* user gesture paste into Ctrl+L.
    url = 'help:commands.html'
    g.search(url)
    g.expect(f'Browser: copied bytes={len(url)}\\b', g.keys('ctrl-c'))
    g.opened(g.keys('ctrl-l', 'ctrl-v', 'ret'))
    assert g.state()[0] == url
    g.opened(g.keys('backspace'))
    first = g.search('needle')
    g.expect('Browser: copied bytes=6', g.keys('ctrl-c'))
    g.search('marker')
    assert g.expect(r'Browser: find pos=(\d+)', g.keys('ctrl-f', 'ctrl-v', 'ret'))[1] == str(first)
    # Include the following LF. Pasting must not submit the command. Clear
    # once, paste again, then press Enter. Only ONE append may reach disk.
    cmd = 'echo explicit >> /line'
    g.search(cmd)
    g.expect(f'Browser: copied bytes={len(cmd)+1}\\b', g.keys('shift-right', 'ctrl-c'))
    g.keys('alt-t')
    time.sleep(.4)
    g.keys('ctrl-shift-v', 'ctrl-u', 'ctrl-shift-v')
    g.shot('terminal-before-enter')
    g.keys('ret')
    time.sleep(.45)


def concurrent(g):
    # Two browser processes. A looks at a stale list while B appends a URL.
    g.opened(g.keys('alt-w'))
    g.expect('Browser: bookmark added', g.keys('ctrl-d'))
    g.expect(r'Browser: bookmarks=1\b', g.keys('ctrl-b'))
    g.opened(g.keys('alt-w'))
    g.opened(g.keys('tab', 'ret'))
    g.expect('Browser: bookmark added', g.keys('ctrl-d'))
    close(g)
    g.keys(*['alt-tab'] * 3)
    g.expect('Browser: bookmark removed', g.keys('delete'))
    g.expect(r'Browser: bookmarks=1\b', g.keys('esc', 'ctrl-b'))
    g.opened(g.keys('ret'))
    assert g.state()[0] == 'help:files.html'
    # Leave the raw file open for editing. A browser save must not overwrite
    # even a clean document while the editor holds its lease.
    g.keys('alt-f')
    time.sleep(.4)
    g.keys('f3')
    g.line('browser.bookmarks')
    time.sleep(.35)
    g.keys('ret')
    time.sleep(.5)
    g.keys('ctrl-end')
    g.text('help:commands.html')
    g.keys('ctrl-s')
    time.sleep(.3)
    g.opened(g.keys('alt-w'))
    m = g.keys('ctrl-d')
    assert g.state()[0] == 'help:index.html'
    assert 'Browser: bookmark ' not in g.log()[m:]
    g.keys('f8', 'ctrl-b')
    g.shot('protected-by-editor')


def reserve(g, another_tab):
    g.opened(g.keys('alt-w'))
    g.expect('Browser: bookmark added', g.keys('ctrl-d'))
    if another_tab:
        g.opened(g.keys('ctrl-t'))
    g.keys('ctrl-l')
    g.text('http://example.test/old')
    g.keys('ctrl-s')
    time.sleep(.4)
    # Reserve a real existing file; do not confirm its replacement.
    g.keys('alt-ret')
    g.text('browser.bookmarks')
    g.keys('ret')
    g.shot('pending-replacement')
    g.keys('alt-ret')
    g.keys(*['alt-tab'] * 4)


def forced(g):
    reserve(g, False)
    assert g.state()[2] == 1
    # Forced exit bypasses the client's GUI 62 cleanup. Both the browser
    # and its unconfirmed picker must be gone before the next launch.
    g.expect(r'window exit \d+ code=137\s+window exit \d+ code=137', g.keys('alt-shift-f4'))
    g.opened(g.keys('alt-w'))
    g.expect('Browser: bookmark removed', g.keys('ctrl-d'))


def superseded(g):
    # An old dialog may remain on another frame after its initiating tab
    # closes. Dismissing it must not cancel the next tab's download.
    reserve(g, True)
    g.expect('HTTP window: cancelled', g.keys('ctrl-w'))
    assert g.state()[2] == 1
    # The pending reservation must be gone even before the old dialog exits.
    g.expect('Browser: bookmark removed', g.keys('ctrl-d'))
    g.keys('ctrl-l')
    g.text('http://example.test/new')
    g.keys('ctrl-s')
    time.sleep(.4)
    g.keys(*['alt-tab'] * 5)
    m = len(g.log())
    close(g, 'esc')  # old picker
    assert g.state()[2] == 1
    assert 'HTTP window: cancelled' not in g.log()[m:]
    # Confirm the current picker while another tab is active. Only NOW should
    # the worker run (and fail, since this guest has deliberately no NIC).
    g.opened(g.keys('ctrl-t'))
    g.keys('alt-tab', 'alt-ret')
    g.text('new-download')
    g.keys('ret')
    g.shot('confirm-new-download')
    assert 'HTTP window: error ' not in g.log()
    g.expect(r'HTTP window: error 40\b', g.keys('ret'))
    assert g.state()[2] == 2


def damaged(g):
    g.opened(g.keys('alt-w'))
    m = g.keys('ctrl-d', 'ctrl-b', 'esc')
    g.opened(g.keys('tab', 'ret'))
    assert g.state()[0] == 'help:files.html'
    assert 'Browser: bookmark' not in g.log()[m:]


def cases(work, bus):
    out = target / 'browser-rights' / bus
    cpus, mode = (4, 2) if bus == 'ata' else (1, 1)
    disk = work / 'disk.img'
    source = work / 'fixture'
    for name, run, damaged_data in (
        ('picker', pick_and_paste, None), ('concurrent', concurrent, None),
        ('superseded', superseded, None), ('forced', forced, None),
        ('invalid-utf8', damaged, b'\xff\n'),
        ('too-large', damaged, b'x' * 8193),
    ):
        shutil.copyfile(target / 'rust-os.img', disk)
        if run == pick_and_paste:
            source.write_bytes(b'<a href="guide.txt">neighbor</a><p>needle marker help:commands.html</p>'
                               b'<pre>echo explicit &gt;&gt; /line\nnext</pre>')
            off(disk, target, '--put-copy', source, '/zz.htm')
        if damaged_data is not None:
            source.write_bytes(damaged_data)
            off(disk, target, '--put-copy', source, marks)
        with boot(disk, work, out / name, bus, cpus, mode) as g:
            run(g)
            g.expect(r'rustos\$', g.keys('alt-x'))
            g.expect('tasks=1 handles=3 statuses=0', g.line('mem -v'))
        if run == pick_and_paste:
            assert off(disk, target, '--get', '/line') == b'explicit\n'
        if run == concurrent:
            assert off(disk, target, '--get', marks) == b'help:files.html\nhelp:commands.html'
        if run in (forced, superseded):
            assert off(disk, target, '--get', marks) == b''
        if damaged_data is not None:
            assert off(disk, target, '--get', marks) == damaged_data
        assert b'temporary=0' in off(disk, target, '--check')
        print(f'PASS {bus} {cpus} vCPU: {name}', flush=True)


if __name__ == '__main__':
    if not __debug__:
        raise SystemExit('Run tests without Python -O or PYTHONOPTIMIZE')
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--bus', choices=['sata', 'ata', 'both'], default='both')
    opt = parser.parse_args()
    for bus in ('sata', 'ata') if opt.bus == 'both' else [opt.bus]:
        with tempfile.TemporaryDirectory(prefix='rustos12-') as folder:
            cases(Path(folder), bus)
