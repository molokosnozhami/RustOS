#!/usr/bin/env python3
"""Real RustOS worker and nonblocking receiver, on a private BIOS Live image."""
import argparse
import http.server
from pathlib import Path
import os
import shutil
import signal
import struct
import subprocess as sp
import tempfile
import threading
import time
import zlib

root=Path(__file__).resolve().parents[1]
sample=(root/'sdk/desktop/help12/sample.png').read_bytes()

class Origin(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        chunks=sample
        if self.path=='/bad.png':
            chunks=chunks[:-1]+bytes([chunks[-1]^1])  # bad IEND CRC
        elif self.path=='/large.png':
            # Valid PNG IHDR/CRC but deliberately outside reader resolution.
            hdr=struct.pack('>I',513)+chunks[20:29]
            chunks=chunks[:16]+hdr+struct.pack('>I',zlib.crc32(b'IHDR'+hdr))+chunks[33:]
        elif self.path in ('/over.png','/unknown.png'):
            # A normal, intact PNG with a valid tEXt chunk. Exactly one
            # byte above the input budget, with and without Content-Length.
            n=256*1024+1-len(chunks)-12
            metadata=b'tEXtNote\0'+b'a'*(n-5)
            block=struct.pack('>I',n)+metadata+struct.pack('>I',zlib.crc32(metadata))
            chunks=chunks[:33]+block+chunks[33:]
        elif self.path not in ('/sample.png','/hold.png'):
            return self.send_error(404)
        self.send_response(200)
        self.send_header('Content-type','image/png')
        if self.path!='/unknown.png':
            self.send_header('Content-Length',str(len(chunks)))
        self.end_headers()
        if self.path=='/hold.png':
            self.wfile.write(chunks[:32]); self.wfile.flush()
            self.server.held.set()
            time.sleep(2)
            chunks=chunks[32:]
        try: self.wfile.write(chunks)
        except OSError: pass

def main():
    os.chdir(root)
    ap=argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--built',action='store_true')
    ap.add_argument('--bus',choices=['ata','sata'],default='sata')
    ap.add_argument('--cpus',type=int,default=1)
    args=ap.parse_args()
    if not args.built: sp.run(['./tools/build-image.sh'],check=True)
    with tempfile.TemporaryDirectory(dir=root/'target',prefix='raster-') as d, \
            http.server.ThreadingHTTPServer(('127.0.0.1',0), Origin) as server:
        server.held=threading.Event()
        threading.Thread(target=server.serve_forever,daemon=True).start()
        d=Path(d); disk=d/'seed.img'
        shutil.copyfile(root/'target/rust-os.img',disk)
        sp.run(['./sdk/build.sh','tools/raster12-probe.c',d/'probe'],check=True,
               env={**os.environ,'RUSTOS_SDK_OUT':str(d/'sdk')})
        sp.run(['target/mkfs',disk,'--put-copy',d/'probe','/bin/raprobe'],check=True)
        log=d/'serial.txt'
        with log.open('wb') as stdout:
            vm=sp.Popen(['./run.sh',args.bus,'--live','--net','user',f'--cpus={args.cpus}',
                         f'--image={disk}'],stdin=sp.PIPE,stdout=stdout,stderr=sp.STDOUT,
                        start_new_session=True)
            def expect(fragment):
                until=time.monotonic()+35
                while vm.poll() is None and time.monotonic()<until:
                    buf=log.read_text(errors='replace')
                    if fragment in buf:return
                    if 'FAIL raster line' in buf or 'PAGE FAULT' in buf: break
                    time.sleep(.03)
                raise AssertionError(log.read_text(errors='replace')[-10000:])
            def line(cmd): vm.stdin.write(cmd.encode()+b'\r'); vm.stdin.flush()
            try:
                expect('rustos$')
                line('net static 10.0.2.15/24 10.0.2.2 10.0.2.2')
                expect('DNS 10.0.2.2')
                line(f'raprobe http://10.0.2.2:{server.server_port}')
                expect('PASS raster12:')
                assert server.held.is_set()
                line('sleep 3; mem -v; net stats')
                expect('tasks=1 handles=3 statuses=0');expect('sockets=0 (RAM)')
                observed=log.read_text(errors='replace')
                assert ('ATA/IDE' if args.bus=='ata' else 'SATA/AHCI') in observed
                assert f'online={args.cpus}' in observed.split()
                assert not any(e in observed for e in ('kernel panic','PAGE FAULT'))
                print(observed)
            finally:
                if vm.poll() is None:
                    try:
                        vm.stdin.write(b'\x01x'); vm.stdin.flush()
                        vm.wait(timeout=5)
                    except (BrokenPipeError,sp.TimeoutExpired):
                        os.killpg(vm.pid,signal.SIGTERM); vm.wait()
                server.shutdown()

if __name__=='__main__': main()
