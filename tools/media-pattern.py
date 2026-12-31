#!/usr/bin/env python3
"""Generate the RustOS playback test signal. Python stdlib + host FFmpeg; no input media."""
import argparse
import hashlib
import json
import math
from pathlib import Path
import struct
import subprocess as sp
import tempfile

FPS, RATE = 24, 48000
HEIGHT = {320: 240, 640: 360}
# Three bits per row, most significant bit at left. No dependency on installed fonts.
DIGITS = ((7,5,5,5,7), (2,6,2,2,7), (7,1,7,4,7), (7,1,7,1,7), (5,5,7,1,1),
          (7,4,7,1,7), (7,4,7,5,7), (7,1,2,2,2), (7,5,7,5,7), (7,5,7,1,7))


def rectangle(buf, stride, x, y, w, h, color):
    # Planar YUV420P, all edges on the 2x2 chroma grid.
    plane = len(buf) * 2 // 3
    for pos, component in zip((0, plane, plane + plane//4), color):
        row = bytes([component]) * w
        for offset in range(pos + y * stride + x, pos + (y + h) * stride + x, stride):
            buf[offset:offset+w] = row
        if pos == 0:
            stride, x, y, w, h = (n // 2 for n in (stride, x, y, w, h))


def frames(width, seconds):
    height = HEIGHT[width]
    scale = width // 320
    # Draw once except for numbers, two markers and moving block.
    bg = bytearray(width * height * 3 // 2)
    paper = (230, 128, 128)
    cyan = (186, 152, 49)
    amber = (183, 41, 174)
    rect = lambda *a: rectangle(bg, width, *a)
    rect(0, 0, width, height, (32, 140, 124))
    for k, color in enumerate([paper, amber, cyan, (130,64,52),
                               (98,192,185), (81,90,220), (48,221,111), (16,128,128)]):
        rect(k*width//8, 0, width//8, 16*scale, color)
    y = height - 38*scale
    rect(16*scale, y, width-32*scale, 2*scale, (101,140,124))
    s = 8*scale
    top = (height//4 - 10*scale) & ~1
    for n in range(seconds * FPS):
        frame = bg.copy()
        draw = lambda *a: rectangle(frame, width, *a)
        for i, d in enumerate(f'{n:05d}'):
            x = (68 + i*40)*scale
            for r, row in enumerate(DIGITS[int(d)]):
                for b in range(3):
                    if row & (4 >> b):
                        draw(x+b*s, top+r*s, s, s, paper)
        side = (n // FPS) % 2
        if n % FPS == 6:
            draw((16 + 256*side)*scale, top, 32*scale, 40*scale, amber if side else cyan)
        # Reverses direction every two seconds.
        x = ((24 + abs(n%96 - 48)*5)*scale) & ~1
        draw(x, y-14*scale, 32*scale, 28*scale, cyan if n%96 < 48 else amber)
        yield frame


def signal(path, seconds):
    # One 40 ms burst, starting on frame 6 of each second. Alternate L/R.
    with path.open('wb') as out:
        for i in range(seconds):
            side = i & 1
            out.write(bytes(4 * RATE // 4))
            for n in range(1920):
                pulse = round(20000 * math.sin(math.tau * (1200 if side else 750) * n / RATE))
                out.write(struct.pack('<hh', 0 if side else pulse, pulse if side else 0))
            out.write(bytes(4 * (RATE * 3 // 4 - 1920)))


def generate(path, width, seconds, silent):
    cmd = ['ffmpeg', '-v', 'error', '-nostdin', '-cpuflags', '0', '-f', 'rawvideo',
           '-pixel_format', 'yuv420p', '-video_size', f'{width}x{HEIGHT[width]}',
           '-framerate', str(FPS), '-i', 'pipe:0']
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='pattern-', dir=path.parent) as tmp:
        pcm, movie = Path(tmp)/'pcm', Path(tmp)/'output.mpg'
        if not silent:
            signal(pcm, seconds)
            cmd += ['-f', 's16le', '-ar', str(RATE), '-ac', '2', '-i', str(pcm),
                    '-c:a', 'mp2', '-b:a', '128k', '-flags:a', '+bitexact']
        cmd += ['-c:v', 'mpeg1video', '-threads:v', '1', '-flags:v', '+bitexact',
                '-g', '12', '-bf', '0', '-q:v', '4', '-fflags', '+bitexact', '-f', 'mpeg', str(movie)]
        with sp.Popen(cmd, stdin=sp.PIPE) as p:
            with p.stdin:
                for frame in frames(width, seconds):
                    p.stdin.write(frame)
            if p.wait():
                raise SystemExit('FFmpeg failed')
        movie.replace(path)
    sha = hashlib.sha256()
    with path.open('rb') as f:
        while part := f.read(1024*1024):
            sha.update(part)
    return dict(width=width, height=HEIGHT[width], fps=FPS, frames=seconds*FPS, seconds=seconds,
                audio='none' if silent else 'MP2 128k 48k stereo', bytes=path.stat().st_size,
                total_bps=round(path.stat().st_size * 8 / seconds), sha256=sha.hexdigest(),
                ffmpeg=sp.check_output(['ffmpeg', '-version'], text=True).splitlines()[0])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output', type=Path, help='destination .mpg (replaced atomically)')
    parser.add_argument('--width', type=int, choices=HEIGHT, default=320)
    parser.add_argument('--seconds', type=int, default=12)
    parser.add_argument('--silent', action='store_true', help='omit audio stream entirely')
    args = parser.parse_args()
    if not 1 <= args.seconds <= 3600:
        parser.error('expected 1–3600 seconds')
    print(json.dumps(generate(args.output, args.width, args.seconds, args.silent), indent=2))


if __name__ == '__main__':
    main()
