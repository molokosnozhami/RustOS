#!/usr/bin/env python3
"""Compare Linux x86-64 programs with the same files in RustFS. No SDK or host fallback."""
import argparse
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import re
import runpy
import select
import shlex
import shutil
import signal
import statistics
import subprocess as sp
import tempfile
import time

qa = runpy.run_path(str(Path(__file__).with_name('test-browser.py')))
ROOT = qa['ROOT']
TARGET = ROOT / 'target'
BIN = TARGET / 'linux'
ENV = {'PATH': '/bin', 'HOME': '/', 'PWD': '/', 'LC_ALL': 'C'}
DATA = {'empty': b'', 'utf8': 'Привет, мир! abc\n'.encode(),
        'binary': bytes(range(256)) + b'\x00last', 'big': bytes(range(256)) * 2048 + b'abc\x00'}
# argv[0] is identical too, including in error messages printed by sbase.
# name: executable suffix, additional argv, stdin file, expected exit status.
CASES = {
    'hello': ('hello', ['Привет Linux', '37'], 'empty', 37),
    'zero': ('hello', ['', '0'], 'empty', 0),
    'empty': ('filter', [], 'empty', 0),
    'utf8': ('filter', [], 'utf8', 0),
    'binary': ('filter', [], 'binary', 0),
    'stream': ('filter', [], 'big', 0),
    'files': ('files', ['binary'], 'empty', 0),
    'cat': ('cat', ['utf8', 'binary'], 'empty', 0),
    'missing': ('cat', ['missing', 'utf8'], 'empty', 1),
    'stdin': ('cat', ['-u', '-'], 'binary', 0),
    'blank': ('cat', [], 'empty', 0),
    'large': ('cat', ['big'], 'empty', 0),
    'slow': ('cat', ['big'], 'empty', 0),
    'closed': ('cat', ['big'], 'empty', 141),
}
ELFS = ['linux-hello', 'linux-filter', 'linux-files', 'linux-cat']
NEGATIVE = ['other', 'dynamic', 'truncated']


def dump(path, values):
    path.write_text(json.dumps(values, ensure_ascii=False, indent=2) + '\n')


def sha(data):
    return hashlib.sha256(data).hexdigest()


def fixtures(work, out):
    # No host result is imported into RustFS. Only named source data,
    # binaries and shell scripts are copied by install().
    for name, data in DATA.items():
        (work / name).write_bytes(data)
    scripts = {'slowreader': 'sleep 1\ncat > slow.out\n'}
    matrix = ['export LC_ALL=C', 'env > actual.env']
    for name, (suffix, args, stdin, rc) in CASES.items():
        binary = 'linux-' + suffix
        argv = ['/bin/' + binary, *args]
        command = f'linux {shlex.join(argv)} < {stdin}'
        if name in ('slow', 'closed'):
            scripts[name + 'writer'] = f'{command} 2> {name}.err\necho $? > {name}.rc\n'
            reader = 'sh slowreader' if name == 'slow' else 'sleep 1'
            matrix.append(f'sh {name}writer | {reader}')
        else:
            matrix.extend([f'{command} > {name}.out 2> {name}.err', f'echo $? > {name}.rc'])
        with (work / stdin).open('rb') as src:
            opts = dict(executable=BIN / binary, cwd=work, env=ENV, stdin=src, stderr=sp.PIPE)
            if name == 'closed':
                # Close the only reader; Linux delivers SIGPIPE by default.
                r, w = os.pipe()
                os.close(r)
                with os.fdopen(w, 'wb') as pipe:
                    proc = sp.run(argv, **opts, stdout=pipe, restore_signals=True, timeout=10)
                stdout, stderr = b'', proc.stderr
            elif name == 'slow':
                with sp.Popen(argv, **opts, stdout=sp.PIPE) as proc:
                    time.sleep(1)
                    assert proc.poll() is None, 'expected a blocked writer'
                    stdout, stderr = proc.communicate(timeout=10)
            else:
                proc = sp.run(argv, **opts, stdout=sp.PIPE, timeout=10)
                stdout, stderr = proc.stdout, proc.stderr
        status = proc.returncode
        if name == 'closed':
            # Python reports signal death as -13; compare with shell status 141,
            # preserving the raw host observation alongside it.
            assert status == -signal.SIGPIPE, status
            (out / 'closed.signal').write_text(f'{status}\n')
            status = 128 + signal.SIGPIPE
        assert status == rc, (name, status, stderr)
        (out / (name + '.out')).write_bytes(stdout)
        (out / (name + '.err')).write_bytes(stderr)
        (out / (name + '.rc')).write_text(f'{status}\n')
    matrix.append('echo matrix-finished')
    scripts['matrix'] = '\n'.join(matrix) + '\n'
    for name, source in scripts.items():
        (work / name).write_text(source)
        (out / name).write_text(source)
    dump(out / 'cases.json', dict(env=ENV, host_cwd=str(work), guest_cwd='/', cases=CASES))
    print('PASS Linux reference:', len(CASES), 'cases; outputs:', out, flush=True)
    return list(scripts)


def install(work, scripts):
    disk = work / 'disk.img'
    shutil.copyfile(TARGET / 'rust-os.img', disk)
    for name in ELFS + NEGATIVE:
        qa['off'](disk, TARGET, '--put-copy', BIN / name, '/bin/' + name)
    for name in [*DATA, *scripts]:
        qa['off'](disk, TARGET, '--put-copy', work / name, '/' + name)
    return disk


def compare(disk, linux, out):
    get = lambda path: qa['off'](disk, TARGET, '--get', path)
    checksums = {}
    for name in ELFS + NEGATIVE:
        actual = get('/bin/' + name)
        expected = (BIN / name).read_bytes()
        checksums[name] = dict(linux=sha(expected), rustfs=sha(actual))
        assert actual == expected, checksums[name]
    dump(out / 'checksums.json', checksums)
    env = get('/actual.env')
    (out / 'actual.env').write_bytes(env)
    assert sorted(env.splitlines()) == sorted(f'{k}={v}'.encode() for k, v in ENV.items()), env
    for name in CASES:
        for ext in ('rc', 'out', 'err'):
            key = f'{name}.{ext}'
            expected = (linux / key).read_bytes()
            # A pipe with no reader has no receivable stdout on either system.
            if name == 'closed' and ext == 'out':
                assert not expected
                continue
            actual = get('/' + key)
            (out / key).write_bytes(actual)
            assert actual == expected, (key, len(actual), len(expected), actual[:90], expected[:90])
    assert get('/mixed') == DATA['utf8'].upper()
    assert get('/mixed-err') == b'EOF\n'
    assert get('/bg') == DATA['binary']
    assert get('/trace') == DATA['utf8']
    assert get('/tail4') == DATA['binary'][-4:]
    print('PASS Linux/RustFS SHA256, environment, exact stdout/stderr/status, pipes:', out, flush=True)
    qa['audit'](disk, TARGET, out)


class Console:
    def __init__(self, process, log):
        self.p, self.log = process, log

    def send(self, raw):
        self.p.stdin.write(raw)
        self.p.stdin.flush()

    def prompt(self, expected, timeout=25):
        deadline = time.monotonic() + timeout
        buf = bytearray()
        while self.p.poll() is None and time.monotonic() < deadline:
            if select.select([self.p.stdout], [], [], .25)[0]:
                data = os.read(self.p.stdout.fileno(), 65536)
                if not data:
                    break
                self.log.write(data)
                self.log.flush()
                buf.extend(data)
                if re.search(rb'(?:\n|\x1b\[\?25h)rustos\$ ', buf):
                    # COM1 is used only for shell control. Application byte
                    # comparisons read offline files, not cooked terminal text.
                    text = buf.decode(errors='replace').replace('\r', '')
                    assert expected in text and 'kernel panic' not in text, (expected, text[-1500:])
                    return text
        raise AssertionError((expected, buf[-1500:]))

    def cmd(self, line, expected='rustos$', timeout=25):
        self.send(line.encode() + b'\r')
        return self.prompt(expected, timeout)


@contextmanager
def boot(disk, out, bus, cpus):
    # The user-facing launcher, pointing only at our new disposable copy.
    cmd = ['./run.sh', f'--image={disk}', bus, f'--cpus={cpus}', '--net=none']
    with (out / 'serial.txt').open('wb') as log, sp.Popen(
            cmd, cwd=ROOT, stdin=sp.PIPE, stdout=sp.PIPE, stderr=sp.STDOUT,
            start_new_session=True) as p:
        g = Console(p, log)
        try:
            hello = g.prompt('RustOS /bin/sh')
            assert f'SMP online={cpus}' in hello
            assert ('ATA/IDE' if bus == 'ata' else 'SATA/AHCI') in hello
            yield g
        finally:
            if p.poll() is None:
                g.send(b'\x01x')
                try:
                    p.wait(timeout=5)
                except sp.TimeoutExpired:
                    os.killpg(p.pid, signal.SIGKILL)
                    p.wait()
            assert p.returncode == 0, p.returncode


def exercises(g, out):
    baseline = g.cmd('mem -v', 'tasks=1 handles=3 statuses=0')
    g.cmd('cpu')
    g.cmd('export LC_ALL=C')
    g.cmd('linux /bin/linux-hello start 37', '\nstart\n')
    g.cmd('echo $?', '\n37\n')
    matrix = g.cmd('sh /matrix', '\nmatrix-finished\n', 120)
    assert 'linux pid=' not in matrix
    trace = g.cmd('linux --trace /bin/linux-cat utf8 > /trace')
    assert re.search(r'linux pid=\d+ nr=0 name=read result=\d+', trace), trace
    assert DATA['utf8'].decode().strip() not in trace
    trace = g.cmd('linux --trace /bin/linux-files binary > /tail4')
    assert re.search(r'linux pid=\d+ nr=9999 name=unknown result=-38', trace), trace
    g.cmd('echo $?', '\n0\n')
    g.cmd('echo native-alive | wc -c', '\n13\n')
    g.cmd('cat utf8 | linux /bin/linux-filter 2> mixed-err | cat > mixed')
    g.cmd('linux /bin/linux-cat binary > bg & wait $!; echo $?', '\n0\n')
    g.send(b'linux /bin/linux-cat\r')
    time.sleep(.5)
    g.send(b'\x03')
    g.prompt('rustos$')
    g.cmd('echo $?', '\n130\n')
    g.cmd('linux /bin/linux-cat utf8', '\n' + DATA['utf8'].decode())
    for bad, why in [('linux /bin/other', 'need x86-64'),
                     ('linux /bin/dynamic', 'dynamic/PIE unsupported'),
                     ('linux /bin/truncated', 'unsupported ELF'),
                     ('/bin/linux-cat', 'unsupported ELF'),
                     ('linux /bin/count', 'unsupported ELF')]:
        g.cmd(bad, why)
        g.cmd('echo $?', '\n126\n')
        g.cmd('echo native-alive | wc -c', '\n13\n')
    # Alternate the order. Wall time includes COM1 echo, sh, RustFS,
    # and the same native sink on both sides, not just syscall entry.
    times = {'cat': [], 'linux /bin/linux-cat': []}
    for i in range(4):
        for command in list(times)[::1 if i % 2 == 0 else -1]:
            start = time.monotonic()
            g.cmd(command + ' big | wc -c', f"\n{len(DATA['big'])}\n", 60)
            times[command].append(round(1000 * (time.monotonic() - start), 2))
    g.cmd('cpu')
    after = g.cmd('mem -v', 'tasks=1 handles=3 statuses=0')
    medians = {k: statistics.median(v) for k, v in times.items()}
    dump(out / 'timing.json', dict(host_ms=times, median_ms=medians,
                                  bytes=len(DATA['big']), before=baseline, after=after))
    print('Median wall ms (whole pipeline):', medians, flush=True)


def graphical(work, disk, out, bus, cpus):
    with qa['boot'](disk, work, out, bus, cpus, 1 if bus == 'sata' else 4) as g:
        g.sample('desktop')
        g.line('linux /bin/linux-cat utf8 > /gui')
        time.sleep(.25)
        g.line('cat /gui')
        g.shot('terminal')
        for label, command in (('native', 'cat'), ('linux', 'linux /bin/linux-cat')):
            g.line(f'{command} big | sleep 2')
            g.sample(label + '_blocked')
            time.sleep(2.4)
            g.sample(label + '_closed')
        g.keys('alt-x')
        g.expect(r'rustos\$')
        g.expect('tasks=1 handles=3 statuses=0', g.line('mem -v'))
        dump(out / 'memory.json', g.stats)
    assert qa['off'](disk, TARGET, '--get', '/gui') == DATA['utf8']
    qa['audit'](disk, TARGET, out)
    print(f'PASS {bus} GUI terminal, {cpus} vCPU; outputs:', out, flush=True)


def main():
    if not __debug__:
        raise SystemExit('Run tests without Python -O or PYTHONOPTIMIZE')
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--bus', choices=['sata', 'ata', 'both'], default='both')
    p.add_argument('--host-only', action='store_true')
    opts = p.parse_args()
    with tempfile.TemporaryDirectory(prefix='rustos14-') as name:
        work = Path(name)
        host = BIN / 'reference'
        host.mkdir(exist_ok=True)
        scripts = fixtures(work, host)
        if opts.host_only:
            return
        for bus, cpus in [('sata', 1), ('ata', 4)]:
            if opts.bus not in ('both', bus):
                continue
            out = BIN / bus
            out.mkdir(exist_ok=True)
            disk = install(work, scripts)
            with boot(disk, out, bus, cpus) as g:
                exercises(g, out)
            compare(disk, host, out)
            graphical(work, disk, out / 'gui', bus, cpus)


if __name__ == '__main__':
    main()
