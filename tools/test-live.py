#!/usr/bin/env python3
"""Boot the ordinary launcher in Live mode. Requires an already built image."""
import os
from pathlib import Path
import select
import subprocess
import time

ROOT = Path(__file__).resolve().parents[1]


def boot(bus, cpus, gui):
    label = f"live-{bus}{cpus}-{'gui' if gui else 'tty'}"
    cmd = ["./run.sh", "--live"]
    if gui:
        cmd.append("--gui")
    if bus == "ata":
        cmd.append("ata")
    marker = b"desktop ready" if gui else b"rustos$"
    log = ROOT / "target" / (label + ".log")
    with subprocess.Popen(cmd, cwd=ROOT, env=dict(os.environ, RUSTOS_CPUS=str(cpus)),
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.STDOUT, start_new_session=True) as p:
        end = time.monotonic() + 40
        out = bytearray()
        try:
            while time.monotonic() < end and marker not in out:
                if select.select([p.stdout], [], [], 0.25)[0]:
                    data = os.read(p.stdout.fileno(), 10000)
                    if not data:
                        break
                    out.extend(data)
            if p.poll() is None:
                p.stdin.write(bytes([1, 120]))  # Ctrl+A, x: exit QEMU.
                p.stdin.flush()
            tail, _ = p.communicate(timeout=10)
            out.extend(tail)
        finally:
            log.write_bytes(out)
            if p.poll() is None:
                import signal
                os.killpg(p.pid, signal.SIGTERM)
        expected = [marker, f"SMP online={cpus}".encode(), b"RustFS mounted on /",
                    b"ATA/IDE" if bus == "ata" else b"SATA/AHCI"]
        if p.returncode or not all(item in out for item in expected) or b"kernel panic" in out:
            raise SystemExit(f"FAIL {label}: {log}")
        print("PASS", label, flush=True)


if __name__ == "__main__":
    for n in (1, 4):
        for controller in ("sata", "ata"):
            for graphical in (False, True):
                boot(controller, n, graphical)
