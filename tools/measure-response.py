"""Drive HMP on stdout, measure only guest-correlated events in COM1."""
import math
import os
from pathlib import Path
import re
import statistics
import sys
import time

log, pid, client = sys.argv[1:]
pattern = re.compile(rb"response id=(\d+) seq=(\d+) key=(\d+) "
                     rb"(?:publish_ms=(\d+) screen_ms=(\d+)|missed)\r?\n")


def cpu():
    result = {}
    for task in Path(f"/proc/{pid}/task").iterdir():
        name = (task / "comm").read_text().strip()
        if name.startswith("CPU "):
            fields = (task / "stat").read_text().rsplit(")", 1)[1].split()
            result[name] = int(fields[11]) + int(fields[12])
    return result


def report(*args):
    print(*args, file=sys.stderr)


samples = []
missed = timeouts = 0
ids, seq = set(), set()
before = cpu()
if not before:
    sys.exit("no QEMU CPU threads; enable debug-threads=on")
start = time.monotonic()
with open(log, "rb") as stream:
    stream.seek(0, 2)
    data = b""
    for key in "abcdefghijklmnopqrstuvwxy":
        print(f"sendkey {key} 25", flush=True)
        end = time.monotonic() + 3
        while time.monotonic() < end:
            data += stream.read()
            match = next((m for m in pattern.finditer(data)
                          if int(m[3]) == ord(key)), None)
            if match:
                ids.add(match[1])
                if match[2] in seq:
                    sys.exit("duplicate sequence")
                seq.add(match[2])
                if not match[4]:
                    missed += 1
                else:
                    pub, shown = int(match[4]), int(match[5])
                    if pub > shown:
                        sys.exit("screen before publish")
                    samples.append((pub, shown))
                break
            time.sleep(.005)
        else:
            report("timeout", key)
            timeouts += 1
        time.sleep(.08)
    elapsed = time.monotonic() - start
    for name, ticks in cpu().items():
        usage = 100 * (ticks - before[name]) / os.sysconf("SC_CLK_TCK") / elapsed
        report(name, f"host_thread_cpu={usage:.1f}%")
    report(f"sent=25 observations={len(samples)} missed={missed} timeouts={timeouts}")
    for label, series in zip(("publish", "screen"), zip(*samples)):
        p95 = sorted(series)[math.ceil(.95 * len(series)) - 1]
        report(label, "median_ms", statistics.median(series), "p95_ms", p95,
               "max_ms", max(series))
    if len(ids) != 1 or missed or timeouts:
        sys.exit("incomplete or ambiguous sample")
    if client == "reader" and b"scan pass" not in data:
        sys.exit("no concurrent scan progress")
    # Positive control outside the ordinary distribution.
    print("sendkey z 25", flush=True)
    data = b""
    end = time.monotonic() + 3
    while time.monotonic() < end:
        data += stream.read()
        if any(m[1] in ids and m[2] not in seq and int(m[3]) == ord("z")
               and m[4] and 340 <= int(m[4]) <= int(m[5])
               for m in pattern.finditer(data)):
            break
        time.sleep(.01)
    else:
        sys.exit("missing or early 350 ms control")
