//! Shell views and controls. Formatting always runs on the supervisor stack.
use super::{split, Console, Disk, Key, Volume};
use crate::{
    fs::Result,
    idle::{self, Input, TICK_MS},
    memory,
    tasks::{self, Signal, Snapshot, NAMES},
};
use core::fmt::{self, Write};

impl Write for Console<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        Console::write_str(self, s);
        Ok(())
    }
}

pub(super) fn notices(c: &mut Console) {
    while let Some(f) = tasks::fault() {
        let _ = writeln!(
            c,
            "PID {} ({}) terminated: #{} {} rip={:#x} error={:#x}",
            f.pid, f.name, f.vector, f.reason, f.rip, f.error
        );
        if f.vector == 14 {
            let _ = writeln!(c, "  fault address={:#x}", f.addr);
        }
    }
    let mut buf = [0; 256];
    let n = tasks::output(&mut buf);
    if n != 0 {
        c.bytes(&buf[..n]);
    }
}

fn pid(s: &[u8]) -> Result<u32> {
    core::str::from_utf8(s)
        .ok()
        .and_then(|s| s.parse().ok())
        .ok_or("expected PID")
}

// Return q without requiring Enter. All other input belongs to the monitor.
fn quit(c: &mut Console) -> bool {
    match idle::pop() {
        Some(Input::Serial(b'q' | b'Q' | 3)) => true,
        Some(Input::Scan(code)) => {
            matches!(c.keyboard.decode(code), Some(Key::Character(b'q' | b'Q')))
        }
        _ => false,
    }
}
fn kernel_ticks(s: &Snapshot) -> u64 {
    (s.ticks * crate::smp::count() as u64).saturating_sub(s.idle + s.user)
}
fn ps(c: &mut Console) {
    let s = tasks::snapshot();
    c.write_str("  PID  PPID STATE NAME      CPU-ms KiB     progress  wake max-late-ms\n");
    let _ = writeln!(
        c,
        "    1     0 run   shell  {:>9}   -",
        kernel_ticks(&s) * TICK_MS
    );
    tasks::rows(0, s.active, |r| {
        let _ = writeln!(
            c,
            "{:>5} {:>5} {:5} {:7} {:>8} {:>3} {:>12} {:>5} {:>5}",
            r.pid,
            r.parent,
            r.state,
            r.name,
            r.ticks * TICK_MS,
            r.kib,
            r.progress,
            r.wakes,
            r.late
        );
    });
}
fn top(c: &mut Console, once: bool, mut volume: Option<&mut Volume<Disk>>) {
    let mut prev = tasks::sample();
    let mut page = 0;
    loop {
        let end = prev.ticks + if once { 25 } else { 100 };
        while idle::now() < end {
            if !once && quit(c) {
                return;
            }
            tasks::service(end, volume.as_deref_mut(), once);
        }
        let s = tasks::sample();
        let delta = (s.ticks - prev.ticks).max(1);
        let pct = |t: u64| t * 100 / delta;
        let overall = |t| pct(t) / crate::smp::count() as u64;
        let mem = memory::stats();
        if !once {
            c.clear();
        }
        let _ = writeln!(
            c,
            "+ RustOS | {} ms | user {}% kernel {}% idle {}% | q quits",
            delta * TICK_MS,
            overall(s.user - prev.user),
            overall(kernel_ticks(&s).saturating_sub(kernel_ticks(&prev))),
            overall(s.idle - prev.idle)
        );
        let _ = writeln!(
            c,
            "| RAM free {} KiB / {} KiB | tasks {} | waiting {}",
            mem.free * 4,
            mem.info.usable / 1024,
            s.active,
            s.waiters
        );
        c.write_str("|   PID  PPID STATE NAME      CPU%     CPU-ms  KiB      progress\n");
        let _ = writeln!(
            c,
            "|     1     0 run   shell     {:>3} {:>10}    -",
            pct(kernel_ticks(&s).saturating_sub(kernel_ticks(&prev))),
            kernel_ticks(&s) * TICK_MS
        );
        let pages = s.active.div_ceil(16).max(1);
        page %= pages;
        tasks::rows(
            if once { 0 } else { page * 16 },
            if once { s.active } else { 16 },
            |r| {
                let _ = writeln!(
                    c,
                    "| {:>5} {:>5} {:5} {:7} {:>5} {:>10} {:>4} {:>13}",
                    r.pid,
                    r.parent,
                    r.state,
                    r.name,
                    pct(r.interval),
                    r.ticks * TICK_MS,
                    r.kib,
                    r.progress
                );
            },
        );
        if once {
            return;
        }
        let _ = writeln!(
            c,
            "+ page {}/{} | private KiB including page tables",
            page + 1,
            pages
        );
        page += 1;
        prev = s;
    }
}

fn launch(c: &mut Console, program: usize) -> Result<u32> {
    let id = tasks::spawn(program)?;
    let _ = writeln!(c, "started {} PID {}", NAMES[program], id);
    Ok(id)
}

fn demo(c: &mut Console) -> Result<()> {
    let mut ids = [0; 3];
    for (i, &kind) in [0, 1, 2].iter().enumerate() {
        match tasks::spawn(kind) {
            Ok(id) => ids[i] = id,
            Err(e) => {
                for &id in &ids[..i] {
                    tasks::signal(id, Signal::Kill)?;
                    tasks::wait(id)?;
                }
                return Err(e);
            }
        }
    }
    for (i, id) in ids.into_iter().enumerate() {
        let _ = writeln!(c, "started {} PID {}", NAMES[i], id);
    }
    Ok(())
}

pub(super) fn command(
    c: &mut Console,
    cmd: &[u8],
    args: &[u8],
    mut volume: Option<&mut Volume<Disk>>,
) -> Result<()> {
    let (a, b) = split(args);
    match cmd {
        b"ps" => ps(c),
        b"top" if args.is_empty() || args == b"-1" => top(c, !args.is_empty(), volume),
        b"top" => return Err("usage: top [-1]"),
        b"wait" => {
            let id = pid(args)?;
            loop {
                if let Some(e) = tasks::wait(id)? {
                    let _ = writeln!(c, "PID {} ({}) exit {}", e.pid, e.name, e.code);
                    break;
                }
                if idle::cancel_wait() {
                    return Err("wait interrupted");
                }
                tasks::service(u64::MAX, volume.as_deref_mut(), true);
            }
        }
        b"tasks" => match a {
            b"" | b"help" => c.write_str(
                "tasks demo | stats | history | stress\n\
                tasks run counter|spin|sleep|event|exit|parent|orphan|hello|reader\n\
                tasks fault kernel|stack|code|ud|port|cr3|vga|nx|div\n\
                ps | top [-1] | wait PID (q cancels) | wake PID\n\
                kill [-9] PID | stop PID | cont PID\n",
            ),
            b"demo" => demo(c)?,
            b"stats" => {
                let s = tasks::snapshot();
                let _ = writeln!(
                    c,
                    "ticks={} user={} kernel={} idle={} extra={} switches={}",
                    s.ticks,
                    s.user,
                    kernel_ticks(&s),
                    s.idle,
                    s.extra,
                    s.switches
                );
                let _ = writeln!(
                    c,
                    "tasks={} waiters={} statuses={} handles={} input-lost={} output-lost={}",
                    s.active,
                    s.waiters,
                    s.statuses,
                    s.handles,
                    idle::lost(),
                    s.dropped
                );
                let _ = writeln!(
                    c,
                    "io-turns={} free={} tables={}",
                    s.io_turns,
                    memory::stats().free,
                    memory::stats().tables
                );
                let _ = writeln!(
                    c,
                    "save-ms={} requests={} turns={} max-gap-ms={}",
                    s.save.ticks * TICK_MS,
                    s.save.requests,
                    s.save.turns,
                    s.save.max_gap * TICK_MS
                );
            }
            b"history" => {
                for e in tasks::history().into_iter().flatten() {
                    let _ = writeln!(
                        c,
                        "PID {} parent {} ({}) exit {}",
                        e.pid, e.parent, e.name, e.code
                    );
                }
            }
            #[cfg(feature = "memory-test")]
            b"capacity" => {
                let (peak, free) = tasks::capacity()?;
                let _ = writeln!(
                    c,
                    "PASS capacity: {} live, {} pages free, reuse and cleanup OK",
                    peak, free
                );
            }
            b"stress" => {
                tasks::stress()?;
                c.write_str("PASS 1000 exits, pages, tables, queue and status counts restored\n");
            }
            b"run" | b"fault" => {
                let kind = NAMES
                    .iter()
                    .position(|name| name.as_bytes() == b)
                    .ok_or("unknown program")?;
                if a == b"fault" && !(9..tasks::READER).contains(&kind) {
                    return Err("expected fault probe");
                }
                if b == b"nx" && !memory::stats().nx {
                    return Err("NX unavailable");
                }
                if kind == tasks::READER {
                    let id = tasks::start_reader(volume.ok_or("no volume")?)?;
                    let _ = writeln!(c, "started reader PID {}", id);
                    return Ok(());
                }
                let id = launch(c, kind)?;
                if kind >= 8 {
                    while tasks::active(id) {
                        tasks::run_one();
                    }
                    notices(c);
                }
            }
            _ => return Err("try tasks help"),
        },
        _ => {
            let (sig, arg) = match cmd {
                b"kill" if a == b"-9" => (Signal::Kill, b),
                b"kill" => (Signal::Term, args),
                b"stop" => (Signal::Stop, args),
                b"cont" => (Signal::Continue, args),
                _ => (Signal::Wake, args),
            };
            let id = pid(arg)?;
            tasks::signal(id, sig)?;
            let _ = writeln!(c, "PID {} OK", id);
        }
    }
    Ok(())
}
