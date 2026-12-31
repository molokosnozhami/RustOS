#!/usr/bin/env python3
"""Stage 12 HTTPS through the native browser, not a host rendering. See docs/browser-lab.md."""
import argparse
from datetime import datetime, timezone
from pathlib import Path
import os
import re
import runpy
import shutil
import socket
import socketserver
import ssl
import subprocess
import tempfile
import threading
import time
from contextlib import ExitStack

from cryptography.hazmat.primitives.serialization import Encoding

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
ORIGIN = runpy.run_path(str(HERE / "browser-origin.py"))
STAGE11 = runpy.run_path(str(HERE / "test-https-session.py"))
FIRST, READY, SCROLL = ("Browser: " + p + " ms=" for p in ("first", "ready", "scroll"))


class Trap(socketserver.BaseRequestHandler):
    def handle(self):
        self.server.hits += 1


def check(ok, message):
    if not ok:
        raise RuntimeError(message)


class Reader(STAGE11["Guest"]):
    def trace(self):
        return self.log.read_text(errors="replace")

    def mark(self):
        return len(self.trace())

    def seen(self, marker, since=0, timeout=16):
        end = time.monotonic() + timeout
        while self.vm.poll() is None and time.monotonic() < end:
            t = self.trace()[since:]
            if marker in t:
                return t
            time.sleep(.025)
        raise TimeoutError((marker, self.trace()[since:][-1500:]))

    def go(self, url):
        self.keys("ctrl-l")
        self.type(url)
        m = self.mark()
        self.keys("ret")
        return m

    def snapshot(self, name):
        ppm = self.evidence / (name + ".ppm")
        # Browser diagnostics precede the WM's next compositor pass. Give the
        # guest a turn; for the PNG we also check pixels, not just the log.
        time.sleep(.2)
        with tempfile.TemporaryDirectory() as d:
            raw = Path(d) / "screen.ppm"
            self.vm.stdin.write(f"screendump {raw}\n".encode())
            self.vm.stdin.flush()
            # Wait for the complete P6 payload, not just file creation.
            end = time.monotonic() + 4
            while time.monotonic() < end:
                data = raw.read_bytes() if raw.is_file() else b""
                h = re.match(rb"P6\s+(\d+)\s+(\d+)\s+255\s", data)
                if h and len(data) == h.end() + 3 * int(h[1]) * int(h[2]):
                    ppm.write_bytes(data)
                    return data[h.end():]
                time.sleep(.05)
            raise RuntimeError("no complete QEMU screendump")

    def sample(self, name):
        m = self.mark()
        self.keys("f12")
        t = self.seen("desktop sample KiB=", m)
        s = re.search(r'desktop sample KiB=(\d+) free=(\d+) peak_KiB=(\d+)', t)
        check(s, t)
        print(f"MEM {name}: guest_used_KiB={s[1]} free_KiB={s[2]} high_water_KiB={s[3]}", flush=True)

    def verify(self, srv, bad, trap, bus, cpus):
        self.wait(f"SMP online={cpus}")
        self.wait("SATA/AHCI" if bus == "sata" else "ATA/IDE")
        self.wait("desktop VBE " + ("1024x768" if bus == "sata" else "800x600"))
        self.wait("desktop ready")
        self.keys("alt-x")
        self.wait("rustos$")
        self.line("net dhcp")
        self.wait("IPv4 10.0.2.15/24")
        self.line("clock")
        stamp = re.search(r"RTC: (.{19}) UTC untrusted", self.seen("UTC untrusted | RNG: RDRAND"))
        check(stamp, "clock not displayed")
        rtc = datetime.strptime(stamp[1], "%Y-%m-%d %H:%M:%S").replace(tzinfo=timezone.utc)
        check(abs(time.time() - rtc.timestamp()) < 90, "lab UTC differs from host")
        self.line("clock trust")
        self.wait("UTC trusted (this boot)")
        self.resources(1)
        self.line("startx")
        self.wait("desktop ready", 2)
        self.sample("editor+terminal+files")
        self.keys("alt-w", "alt-ret")
        self.sample("browser-open")
        check(not srv.hellos and not bad.hellos and not trap.hits, "contacted lab on start")
        m = self.go(srv.url + "/entry")
        self.seen(READY, m)
        check(srv.paths == ["/entry", "/guide/index.html"], srv.paths)
        self.snapshot("guide-https")
        m = self.mark()
        self.keys("tab", "ret")
        self.seen(READY, m)
        check(srv.paths[-1] == "/guide/files.html", "relative link used wrong base: " + repr(srv.paths))
        m = self.mark()
        self.keys("tab", "ret")
        self.seen("Browser: anchor pos=", m)
        self.snapshot("guide-anchor")
        self.keys("backspace")
        self.seen("Browser: history pos=", m)
        check(srv.paths == ["/entry", "/guide/index.html", "/guide/files.html"], "anchor refetched")
        m = self.go(srv.url + "/chapter")
        self.seen("Browser: anchor pos=", m)
        self.seen(READY, m)
        self.keys("f8")
        self.seen("Browser: state " + srv.url + "/guide/files.html#copy pos=", m)
        self.snapshot("redirect-anchor")
        self.keys("f8")
        check(srv.paths[-2:] == ["/chapter", "/guide/files.html"], "fragment in GET")
        # The host withholds the tail until *after* the guest has published
        # a frame. A fast machine cannot accidentally pass by finishing early.
        ticks = self.cpu()
        start = time.monotonic()
        m = self.go(srv.url + "/slow")
        self.seen(FIRST, m)
        check(srv.gates["/slow"][0].wait(4) and READY not in self.trace()[m:], "not progressive")
        self.snapshot("first-before-tail")
        self.sample("first-before-tail")
        srv.gates["/slow"][1].set()
        self.seen(READY, m)
        m = self.mark()
        self.keys("pgdn")
        self.seen(SCROLL, m)
        duration = time.monotonic() - start
        after = self.cpu()
        check(len(after) == cpus and ticks.keys() == after.keys(), "no host vCPU metrics")
        for thread, value in sorted(after.items()):
            pct = (value - ticks[thread]) * 100 / os.sysconf("SC_CLK_TCK") / duration
            print(f"{thread}: host thread {pct:.1f}%, interval {duration:.3f}s", flush=True)
        m = self.go(srv.url + "/long")
        self.seen(READY, m)
        self.sample("long-open")
        self.keys("ctrl-f")
        self.line("echo")
        found = re.search(r"Browser: find pos=(\d+)", self.seen("Browser: find pos=", m))
        check(found and int(found[1]) > 8000, "missing distant command")
        self.snapshot("wide-code")
        m = self.mark()
        self.keys("ctrl-r")
        self.seen(READY, m)
        check(srv.paths.count("/long") == 2, "reload did not fetch")
        self.sample("long-reload")
        m = self.go(srv.url + "/cancel")
        self.seen(FIRST, m)
        check(srv.gates["/cancel"][0].wait(4), "cancel origin not waiting")
        self.keys("esc")
        self.seen("HTTP window: cancelled", m)
        m = self.go(srv.url + "/plain")
        self.seen(READY, m)
        count = self.trace()[m:].count(READY)
        srv.gates["/cancel"][1].set()
        time.sleep(.45)
        check(self.trace()[m:].count(READY) == count, "stale completion")
        m = self.go(srv.url + "/overlap")
        self.seen(FIRST, m)
        check(srv.gates["/overlap"][0].wait(4), "background origin not gated")
        self.keys("ctrl-t")
        m = self.go(srv.url + "/plain")
        self.seen(READY, m)
        srv.gates["/overlap"][1].set()
        self.seen("HTTP window: received " + str(len(srv.pages["/overlap"][0])), m)
        self.keys("f8")
        self.seen("Browser: state " + srv.url + "/plain pos=", m)
        self.keys("ctrl-w", "f8")
        self.seen("Browser: state " + srv.url + "/overlap pos=", m)
        m = self.go(srv.url + "/cut")
        self.seen("HTTP window: error 44", m)  # DL_SHORT
        check(READY not in self.trace()[m:], "incomplete body reported ready")
        self.snapshot("short-body")
        m = self.go(bad.url + "/plain")
        self.seen("HTTP window: error 49", m)  # DL_NAME
        check(bad.hellos and not bad.paths, "no rejected TLS handshake, or GET after rejection")
        self.snapshot("wrong-name")
        m = self.go(srv.url + "/charset")
        self.seen(READY, m)
        check(FIRST not in self.trace()[m:], "displayed unsupported encoding as UTF-8")
        self.snapshot("unsupported-charset")
        m = self.go(srv.url + "/picture/normal")
        self.seen(READY, m)
        check("/picture/sample.png" not in srv.paths, "image requested before opt-in")
        self.keys("f7")
        self.seen("Browser: image ready", m)
        check(srv.paths[-1] == "/picture/sample.png", "no network PNG")
        # One complete horizontal span of the sample's paper and terminal.
        # Check that the *guest* drew it; the server merely sent compressed PNG.
        span = bytes.fromhex("eaf0f2" * 66 + "0b1722" * 3 + "172b37" * 37)
        for _ in range(5):
            if span in self.snapshot("png"):
                break
        else:
            raise RuntimeError("no sample PNG pixels in QEMU framebuffer")
        self.sample("png")
        for name in ("wide", "bad"):
            m = self.go(srv.url + "/picture/" + name)
            self.seen("Browser: image unavailable", m)
            check(srv.paths[-1] == "/picture/" + name + ".png", "fallback without request")
            self.snapshot("fallback-" + name)
        m = self.go(srv.url + "/picture/mixed")
        self.seen(READY, m)
        time.sleep(.3)
        check(not trap.hits, "mixed content reached HTTP trap")
        m = self.go(srv.url + "/picture/held")
        check(srv.gates["/picture/held.png"][0].wait(10), "no in-flight PNG")
        # Task list order is creation order: while /held.png waits, the
        # final three live processes are raster, its stream peer, task manager.
        # Del confirms the marked PID in this *disposable* GUI session only.
        worker = re.search(r"raster12: worker pid=(\d+)", self.seen("raster12: worker pid=", m))
        check(worker, "decoder not started")
        self.keys("alt-p")
        time.sleep(.4)
        # Manager inherits the previous maximized presentation.
        self.keys(*["down"] * 16, "up", "up")
        self.snapshot("task-before-kill")
        m = self.mark()
        self.keys("delete", "ret")
        self.keys("alt-f4")
        srv.gates["/picture/held.png"][1].set()
        self.seen("Browser: image unavailable", m)
        check("Browser: image ready" not in self.trace()[m:], "decoder did not die")
        print("decoder failure observed; compare PID", worker[1], "in task-before-kill.ppm", flush=True)
        # Task manager was a normal window; closing it selects Files, not its
        # previous neighbour. Default order is Files, editor, terminal, browser.
        self.keys("alt-tab", "alt-tab", "alt-tab", "f7", "ctrl-t")
        self.seen(READY, m)
        m = self.go(srv.url + "/download")
        self.seen("HTTP window: received " + str(len(ORIGIN["BODY"])), m)
        # Closing a maximized manager/picker returns to the tiled layout.
        # Keep the *whole* confirmation path visible also at 800x600.
        self.keys("alt-ret", "ctrl-s")
        time.sleep(.4)
        self.line("keep")
        self.keys("tab", "ret")
        check(srv.gates["/download"][0].wait(10), "download not started")
        self.sample("downloading")
        self.snapshot("downloading")
        m = self.mark()
        self.keys("ctrl-w")
        self.seen("HTTP window: cancelled", m)
        srv.gates["/download"][1].set()
        # A separate successful publication under a new name (no overwrite).
        m = self.go(srv.url + "/download")
        self.seen("HTTP window: received " + str(len(ORIGIN["BODY"])), m)
        m = self.mark()
        self.keys("alt-ret", "ctrl-s")
        time.sleep(.4)
        self.line("saved")
        self.snapshot("confirm-create")
        self.keys("ret")  # explicit Create, after the filename step
        self.seen("HTTP window: saved " + str(len(ORIGIN["BODY"])), m)
        check(srv.paths.count("/download") == 4, "expected two previews and two saves")
        check(not trap.hits and not bad.paths, "unexpected insecure request")
        self.snapshot("saved")
        self.keys("alt-f4")
        self.sample("browser-closed")
        self.keys("alt-x")
        self.wait("desktop closing", 2)
        time.sleep(.5)
        self.resources(2)


def run(work, target, srv, bad, trap, args, bus, cpus):
    srv.reset()
    bad.reset()
    trap.hits = 0
    evidence = args.evidence / (bus + str(cpus))
    evidence.mkdir(parents=True, exist_ok=True)
    disk = work / "guest.img"
    shutil.copyfile(target / "rust-os.img", disk)
    mk = [target / "mkfs", disk]
    orig = work / "keep"
    orig.write_bytes(b"keep these bytes\0exactly")
    subprocess.run(mk + ["--put-copy", orig, "/keep"], check=True)
    with disk.open("r+b") as f:
        f.seek(509)
        f.write(b"\x01" if bus == "sata" else b"\x02")
    log = evidence / "COM1.log"
    log.write_bytes(b"")
    cmd = ["qemu-system-x86_64", "-machine", "q35" if bus == "sata" else "pc",
           "-name", "reader,debug-threads=on", "-smp", str(cpus), "-m", "512M",
           "-cpu", "qemu64,+rdrand", "-rtc", "base=utc", "-drive", f"file={disk},format=raw,if=ide,index=0",
           "-nic", "user,model=e1000,ipv6=off", "-display", "none", "-monitor", "stdio", "-serial", f"file:{log}"]
    with subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL) as vm:
        try:
            guest = Reader(vm, log)
            guest.evidence = evidence
            guest.verify(srv, bad, trap, bus, cpus)
            vm.communicate(b"quit\n", timeout=6)
        except Exception:
            if vm.poll() is None:
                guest.snapshot("failure")
            raise
        finally:
            if vm.poll() is None:
                vm.kill()
            print(log.read_text(errors="replace"), flush=True)
    tr = log.read_text(errors="replace")
    check(not vm.returncode and not re.search(r"kernel panic|PAGE FAULT", tr), "guest exit")
    check(subprocess.check_output(mk + ["--get", "/keep"]) == orig.read_bytes(), "cancel replaced old file")
    check(subprocess.check_output(mk + ["--get", "/saved"]) == ORIGIN["BODY"], "saved file mismatch")
    audit = subprocess.check_output(mk + ["--check"], text=True)
    print(audit, end="")
    check("temporary=0 recovery=0 recycled=0 lost=0" in audit, audit)
    meters = re.findall(r"tasks=1 handles=3 statuses=0 free=\d+ tables=\d+ heap=\d+", tr)
    check(len(meters) == 2 and meters[0] == meters[1], "resource counters changed: " + repr(meters))
    print("PASS QEMU browser HTTPS", bus, cpus, evidence, flush=True)


def control(good, bad, root):
    ctx = ssl.create_default_context(cadata=root[1].public_bytes(Encoding.PEM).decode())
    for srv in (good, bad):
        for path in ("/entry", "/guide/index.html", "/picture/wide.png", "/cut"):
            with socket.create_connection(srv.server_address, timeout=4) as tcp:
                try:
                    with ctx.wrap_socket(tcp, server_hostname=ORIGIN["HOST"]) as tls:
                        check(srv is good and tls.version() == "TLSv1.3", "wrong lab peer accepted")
                        tls.sendall(f"GET {path} HTTP/1.1\r\nHost: {ORIGIN['HOST']}\r\n\r\n".encode())
                        chunks = bytearray()
                        while (data := tls.recv(16384)):
                            chunks.extend(data)
                        head, body = chunks.split(b"\r\n\r\n", 1)
                        if path == "/entry":
                            check(b"Location: /guide/index.html" in head, "redirect")
                        elif path == "/cut":
                            check(len(body) < len(srv.pages[path][0]), path)
                        else:
                            check(body == srv.pages[path][0], path)
                except ssl.SSLCertVerificationError as err:
                    check(srv is bad and err.verify_code == 64, err)
                    break
    print("PASS host lab controls (not a RustOS test)", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument("--demo", action="store_true", help="launch interactive GUI Live with ephemeral TLS origin")
    modes.add_argument("--self-test", action="store_true", help="host TLS/fixture checks only, no guest")
    parser.add_argument("--bus", choices=("sata", "ata"))
    parser.add_argument("--cpus", type=int, choices=(1, 4))
    parser.add_argument("--evidence", type=Path, default=ROOT / "target/browser-https")
    args = parser.parse_args()
    (ROOT / "target").mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=ROOT / "target", prefix="reader-lab.") as t, ExitStack() as stack:
        work = Path(t)
        root = ORIGIN["TLS"]["issue"]("RustOS temporary reader lab CA")
        good, bad = (stack.enter_context(ORIGIN["Origin"](work, root, wrong=v, manual=args.demo)) for v in (False, True))
        trap = stack.enter_context(socketserver.ThreadingTCPServer(("127.0.0.1", 0), Trap))
        trap.hits = 0
        body, mime = good.pages["/picture/mixed"]
        good.pages["/picture/mixed"] = (body.replace(b":1/forbidden.png", f":{trap.server_address[1]}/forbidden.png".encode()), mime)
        for srv in (good, bad, trap):
            threading.Thread(target=srv.serve_forever, daemon=True).start()
            stack.callback(srv.shutdown)
        control(good, bad, root)
        if args.self_test:
            return
        target = STAGE11["build"](work, root)  # only this disposable copy trusts the lab CA
        if args.demo:
            print(f"""
RustOS Live — лабораторный корень только в одноразовой копии.
В терминале гостя: net dhcp; clock; если дата и время UTC верны — clock trust.
Откройте Alt+W, затем Ctrl+L, введите адрес и нажмите Enter:
  {good.url}/entry              оглавление с перенаправлением
  {good.url}/chapter            перенаправление сразу к примеру команды
  {good.url}/slow               первая часть, затем пауза 4 с
  {good.url}/cut                неполный ответ
  {good.url}/charset            неподдерживаемая кодировка
  {good.url}/long               длинный текст, код, таблица
  {good.url}/picture/normal     PNG; F7 переключает загрузку изображений
  {good.url}/picture/wide       слишком широкая PNG
  {good.url}/picture/bad        повреждённая PNG
  {good.url}/picture/mixed      запрет открытого HTTP
  {good.url}/download           Ctrl+S в браузере
  {bad.url}/plain               сертификат выписан на другое имя
Страницы не требуют подключения к интернету. Выход из QEMU: Ctrl+A, x в консоли хоста.
""", flush=True)
            subprocess.run(["./run.sh", "--live", "--gui", "--rdrand", "--net=user",
                            "--cpus=" + str(args.cpus or 1), args.bus or "sata"], cwd=target.parent, check=True)
            return
        pairs = [(args.bus or "sata", args.cpus or 1)] if args.bus or args.cpus else [("sata", 1), ("ata", 4)]
        for bus, cpus in pairs:
            run(work, target, good, bad, trap, args, bus, cpus)


if __name__ == "__main__":
    main()
