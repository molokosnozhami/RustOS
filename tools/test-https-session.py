#!/usr/bin/env python3
"""Local TLS origin, real E1000 guest, PS/2 input, COM1 + RustFS assertions."""
import argparse
import os
from pathlib import Path
import re
import runpy
import shutil
import socketserver
import subprocess
import tempfile
import threading
import time

from cryptography.hazmat.primitives.serialization import Encoding

ROOT = Path(__file__).resolve().parents[1]
LAB = runpy.run_path(str(ROOT / "tools/tls-lab.py"))
BODY = bytes(range(256)) * 512
SMALL = "Ответ из RustOS по HTTPS\n".encode()


class Request(socketserver.BaseRequestHandler):
    def handle(self):
        start = time.monotonic()
        self.request.settimeout(30)
        with self.server.ctx.wrap_socket(self.request, server_side=True) as tls:
            handshake = time.monotonic() - start
            request = b""
            while b"\r\n\r\n" not in request:
                data = tls.recv(1024)
                if not data or len(request) > 8192:
                    return
                request += data
            method, path, _ = request.split(b" ", 2)
            path = path.decode("ascii")
            if method != b"GET" or path not in self.server.ready:
                raise ValueError(request[:100])
            self.server.requests.append(path)
            print(f"GET {path} {tls.version()} server_handshake_ms={handshake * 1000:.1f}",
                  flush=True)
            body = SMALL if path == "/short" else BODY
            tls.sendall(f"HTTP/1.1 200 OK\r\nContent-Length: {len(body)}\r\n"
                        "Content-Type: text/plain\r\nConnection: close\r\n\r\n".encode())
            tls.sendall(body[:8192])
            self.server.ready[path].set()
            if path == "/cancel":
                try:
                    tls.recv(1)
                except OSError:
                    pass
                return
            if path in ("/gui", "/pipe") and not self.server.release.wait(20):
                raise TimeoutError("guest failed to overlap requests")
            if len(body) > 8192:
                tls.sendall(body[8192:])
            try:
                tls.unwrap().close()
            except OSError:  # peer closed after consuming the complete body
                pass


class Server(socketserver.ThreadingTCPServer):
    daemon_threads = True

    def reset(self):
        self.ready = {name: threading.Event() for name in
                      ("/cli", "/short", "/single", "/cancel", "/pipe", "/gui", "/decline")}
        self.release = threading.Event()
        self.requests = []


class Guest:
    def __init__(self, vm, log):
        self.vm = vm
        self.log = log

    def wait(self, pattern, count=1, timeout=25):
        end = time.monotonic() + timeout
        while self.vm.poll() is None and time.monotonic() < end:
            if self.log.exists() and self.log.read_text(errors="replace").count(pattern) >= count:
                return
            time.sleep(.025)
        raise TimeoutError((pattern, count))

    def keys(self, *keys):
        for key in keys:
            self.vm.stdin.write(f"sendkey {key} 25\n".encode())
            self.vm.stdin.flush()
            time.sleep(.075)
        time.sleep(.25)

    def type(self, text):
        mapping = {" ": "spc", ":": "shift-semicolon", "/": "slash", ".": "dot",
                   "-": "minus", "|": "shift-backslash", ">": "shift-dot"}
        self.keys(*(mapping.get(c, c) for c in text))

    def line(self, text):
        self.type(text)
        self.keys("ret")

    def resources(self, count):
        for command, marker in (("mem -v", "tasks=1 handles=3 statuses=0"),
                                ("net stats", "sockets=0 (RAM)"),
                                ("df", " free | entries: ")):
            self.line(command)
            self.wait(marker, count)

    def cpu(self):
        ticks = {}
        for task in Path(f"/proc/{self.vm.pid}/task").iterdir():
            name = (task / "comm").read_text().strip()
            if name.startswith("CPU "):
                fields = (task / "stat").read_text().rsplit(")", 1)[1].split()
                ticks[name] = int(fields[11]) + int(fields[12])
        return ticks

    def session(self, server, cpus):
        url = f"https://10.0.2.2:{server.server_address[1]}"
        self.wait(f"SMP online={cpus}")
        self.wait("desktop ready")
        self.keys("alt-x")
        self.wait("rustos$")
        self.line("net dhcp")
        self.wait("IPv4 10.0.2.15/24")
        self.line("clock trust")
        self.wait("UTC trusted")
        self.resources(1)
        self.line("fetch -o /cli " + url + "/cli")
        self.wait(f"fetch: {len(BODY)} bytes")
        self.line("startx")
        self.wait("desktop ready", 2)
        self.keys("alt-w", "f12")

        def address(path):
            self.keys("ctrl-u")
            self.type(url + path)

        def preview(path, count, expected):
            if count == 1:
                address(path)
            start = time.monotonic()
            self.vm.stdin.write(b"sendkey ret 25\n")
            self.vm.stdin.flush()
            self.wait(f"HTTP window: received {expected} bytes", count)
            duration = time.monotonic() - start
            print(f"{path} sendkey_to_COM1_ms={duration * 1000:.1f} "
                  f"end_to_end_B_s={expected / duration:.1f}", flush=True)

        for i in range(1, 4):
            preview("/short", i, len(SMALL))
        preview("/single", 1, len(BODY))
        self.keys("f12")
        address("/decline")
        self.keys("ctrl-s")
        time.sleep(.5)
        self.line("keep")
        self.keys("ret")
        self.wait("HTTP window: cancelled")
        address("/cancel")
        self.keys("ret")
        if not server.ready["/cancel"].wait(10):
            raise TimeoutError("cancel before TLS body")
        self.keys("esc")
        self.wait("HTTP window: cancelled", 2)
        # Stage a second URL, then launch a real shell pipeline in the existing shell.
        address("/gui")
        self.keys("alt-tab", "alt-tab", "alt-tab")
        self.type(f"fetch {url}/pipe | wc -c > /count")
        ticks = self.cpu()
        start = time.monotonic()
        self.keys("ret")
        if not server.ready["/pipe"].wait(10):
            raise TimeoutError("pipeline")
        # Frames: Files, editor, shell, HTTPS.
        self.keys("alt-tab", "ret")
        if not server.ready["/gui"].wait(10):
            raise TimeoutError("window")
        self.keys("f12", "alt-tab", "alt-tab", "ctrl-end", "x", "y", "z",
                  "ctrl-s", "f12")
        server.release.set()
        self.wait(f"HTTP window: received {len(BODY)} bytes", 2)
        time.sleep(1)
        elapsed = time.monotonic() - start
        end = self.cpu()
        if len(ticks) != cpus or ticks.keys() != end.keys():
            raise RuntimeError("QEMU vCPU accounting unavailable")
        for cpu, value in sorted(end.items()):
            percent = (value - ticks[cpu]) * 100 / os.sysconf("SC_CLK_TCK") / elapsed
            print(f"{cpu} host_thread_cpu={percent:.1f}% interval={elapsed:.2f}s")
        self.keys("f12", "alt-x")
        self.wait("desktop closing", 2)
        time.sleep(.5)
        self.resources(2)
        if server.requests != ["/cli"] + ["/short"] * 3 + ["/single", "/cancel", "/pipe", "/gui"]:
            raise RuntimeError(server.requests)


def build(work, root):
    # The parent .cargo/config.toml applies to this private build, too.
    ca = work / "ca.der"
    ca.write_bytes(root[1].public_bytes(Encoding.DER))
    src = work / "src"
    shutil.copytree(ROOT, src, ignore=shutil.ignore_patterns(
        ".git", ".cargo", "target", ".rustos", ".snapshots"))
    (src / ".tls-lab-only").touch()
    env = dict(os.environ, RUSTOS_TLS_TEST_CA=str(ca))
    for key in ("RUSTOS_SDK_OUT", "CARGO_TARGET_DIR", "RUSTOS_MEMORY_TEST"):
        env.pop(key, None)
    subprocess.run(["./tools/build-image.sh"], cwd=src, env=env, check=True)
    return src / "target"


def run(work, build_dir, server, bus, cpus):
    print(f"TEST bus={bus} cpus={cpus}", flush=True)
    machine = "q35" if bus == "sata" else "pc"
    image = work / "disk.img"
    log = work / "serial"
    log.write_bytes(b"")
    shutil.copyfile(build_dir / "rust-os.img", image)
    original = work / "original"
    original.write_bytes(b"prior data")
    disk = [build_dir / "mkfs", image]
    subprocess.run(disk + ["--put-copy", original, "/keep"], check=True)
    with image.open("r+b") as fp:
        fp.seek(509)
        fp.write(b"\x01")
    server.reset()
    cmd = ["qemu-system-x86_64", "-machine", machine, "-m", "512M", "-smp", str(cpus),
           "-cpu", "qemu64,+rdrand", "-rtc", "base=utc", "-name", "qa,debug-threads=on",
           "-drive", f"file={image},format=raw,if=ide,index=0",
           "-nic", "user,model=e1000,ipv6=off", "-display", "none",
           "-monitor", "stdio", "-serial", f"file:{log}"]
    with subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL) as vm:
        try:
            Guest(vm, log).session(server, cpus)
            vm.communicate(b"quit\n", timeout=5)
        finally:
            if vm.poll() is None:
                vm.kill()
            trace = log.read_text(errors="replace")
            print(trace, flush=True)
    if vm.returncode or re.search(r"kernel panic|PAGE FAULT|HTTP window: error", trace):
        raise RuntimeError("guest error")
    for path, data in [("/keep", original.read_bytes()), ("/cli", BODY),
                       ("/guide.txt", (ROOT / "sdk/desktop/guide.txt").read_bytes() + b"xyz")]:
        if subprocess.check_output(disk + ["--get", path]) != data:
            raise RuntimeError(path)
    if subprocess.check_output(disk + ["--get", "/count"]).strip() != str(len(BODY)).encode():
        raise RuntimeError("pipe count")
    audit = subprocess.check_output(disk + ["--check"], text=True)
    print(audit, end="")
    if "temporary=0 recovery=0 recycled=0 lost=0" not in audit:
        raise RuntimeError("unexpected residual disk data")
    meters = re.findall(r"tasks=1 handles=3 statuses=0 free=\d+ tables=\d+ heap=\d+", trace)
    if len(meters) != 2 or meters[0] != meters[1]:
        raise RuntimeError("memory or descriptor accounting changed")
    print(f"PASS {bus} {cpus} CPU: HTTPS, preview, cancellation, pipe, editor, cleanup", flush=True)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--bus", choices=("sata", "ata"))
    parser.add_argument("--cpus", type=int, choices=(1, 4))
    args = parser.parse_args()
    (ROOT / "target").mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=ROOT / "target") as tmp:
        work = Path(tmp)
        root = LAB["issue"]("RustOS GUI test only")
        ctx = LAB["context"](work, LAB["issue"](LAB["HOST"], root))
        build_dir = build(work, root)
        with Server(("127.0.0.1", 0), Request) as server:
            server.ctx = ctx
            threading.Thread(target=server.serve_forever, daemon=True).start()
            try:
                server.reset()
                subprocess.run(["bash", "tools/https-launcher.sh", str(server.server_address[1])],
                               cwd=build_dir.parent, check=True)
                if server.requests != ["/short"]:
                    raise RuntimeError("unexpected GET before clock approval")
                for bus in [args.bus] if args.bus else ("sata", "ata"):
                    for cpus in [args.cpus] if args.cpus else (1, 4):
                        run(work, build_dir, server, bus, cpus)
            finally:
                server.shutdown()


if __name__ == "__main__":
    main()
