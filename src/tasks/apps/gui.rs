//! GUI v1, single seat. Only the foreground session owner can read raw
//! input, present pixels or address its child windows. No shared mappings.
use super::*;
use crate::{
    memory::{Buffer, Shared},
    terminal::Pty,
    video::{self, OWNER},
};
use core::sync::atomic::Ordering::Relaxed;

mod response;

pub(super) struct Window {
    trace: response::Trace,
    scan: Option<crate::fs::NameScan>,
    manage: bool,
    clip_keys: u64, // eligible Ctrl+C/V events in queue from current focus epoch
    clip_op: u8,    // single use after delivery; cleared on next event read
    save_picker: u32,
    download: bool,
    pick_generation: u32,
    deferred_pick: bool,
    title: [u8; 96],
    events: [[u32; 8]; 64],
    head: usize,
    n: usize,
    overflow: bool,
    ptr: u64,
    w: u32,
    h: u32,
    dirty: [u32; 4],
    changed: bool,
    close: bool,
}
pub(super) struct Session {
    response: Option<response::Mark>,
    small: bool,
    focus: u32,
    clip: Buffer<u8, 4096>,
    browser_clip: bool,
    len: usize,
    path: [u8; 512],
    pending: usize,
    requester: u32,
    pulse: bool,
}
fn owner() -> u32 {
    OWNER.load(Relaxed)
}
fn app(s: &mut Scheduler, id: u32) -> Sys<&mut App> {
    s.procs.get(id).ok_or(ECHILD)?;
    s.procs[id].resources.app.as_deref_mut().ok_or(ECHILD)
}
fn session(s: &mut Scheduler) -> Sys<&mut Session> {
    app(s, owner())?.session.as_deref_mut().ok_or(ENODEV)
}
fn window(s: &mut Scheduler, id: u32) -> Sys<&mut Window> {
    let a = app(s, id)?;
    if a.desk != owner() {
        return Err(EACCES);
    }
    a.window.as_deref_mut().ok_or(EAGAIN)
}
pub(super) fn pending(s: &mut Scheduler, pid: u32) -> Sys<bool> {
    if owner() == 0 {
        return Err(ENODEV);
    }
    let w = window(s, pid)?;
    Ok(w.close || w.overflow || w.deferred_pick || w.n != 0)
}
fn pulse(s: &mut Scheduler) {
    if let Ok(d) = session(s) {
        d.pulse = true;
    }
    s.notify_io()
}
fn decode(pid: u32, p: u64) -> Sys<[u32; 8]> {
    let mut b = [0; 32];
    input(pid, p, &mut b)?;
    Ok(core::array::from_fn(|i| {
        u32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap())
    }))
}
fn encode(v: [u32; 8]) -> [u8; 32] {
    v.map(u32::to_le_bytes).as_flattened().try_into().unwrap()
}
fn rect([x, y, w, h, ..]: [u32; 8], width: u32, height: u32) -> Sys<[u32; 4]> {
    if w == 0 || h == 0 || w > width || h > height || x > width - w || y > height - h {
        return Err(EINVAL);
    }
    Ok([x, y, w, h])
}
fn kill_frame(s: &mut Scheduler, frame: u32, all: bool) {
    let mut id = s.procs.first;
    while id != 0 {
        let p = &s.procs[id];
        let next = p.order.next;
        if p.resources
            .app
            .as_ref()
            .is_some_and(|a| a.desk == owner() && (all || a.frame == frame))
        {
            s.finish(id, 137)
        }
        id = next;
    }
}
pub(super) fn service(c: &mut Console) {
    let id = owner();
    if id == 0 {
        return;
    }
    let restore = with(|s| {
        if s.procs.get(id).is_none() {
            kill_frame(s, 0, true);
            return true;
        }
        let t = &s.procs[id].task;
        if t.state == State::Park
            && !t.stopped
            && t.ctx.regs.rax == SYS_GUI
            && (s.procs[id].unread > 0 || ready(s, id))
        {
            s.unlink(id);
            s.procs[id].task.state = State::Request;
            s.enqueue(id);
        }
        false
    });
    if restore {
        OWNER.store(0, Relaxed);
        video::mouse(false);
        video::clear();
        c.reset_display();
    }
}
fn ready(s: &Scheduler, id: u32) -> bool {
    let mut cur = s.procs.first;
    while cur != 0 {
        let p = &s.procs[cur];
        if p.parent == id
            && p.resources
                .app
                .as_ref()
                .and_then(|a| a.pty.as_ref())
                .is_some_and(|p| p.borrow().ready > 0)
        {
            return true;
        }
        cur = p.order.next;
    }
    false
}
fn pty(id: u32) -> Sys<Shared<Pty>> {
    with(|s| {
        let a = app(s, id)?;
        if a.desk != owner() || a.frame != id {
            return Err(EACCES);
        }
        a.pty.clone().ok_or(EINVAL)
    })
}
fn clock() -> u64 {
    unsafe {
        let reg = |i| {
            crate::outb(0x70, i);
            crate::inb(0x71)
        };
        let status = reg(11);
        let val = |v: u8| {
            if status & 4 != 0 {
                v
            } else {
                v / 16 * 10 + v % 16
            }
        };
        let hour = reg(4);
        let h = val(hour & 127);
        let h = if status & 2 == 0 {
            h % 12 + 12 * (hour >> 7)
        } else {
            h
        };
        h as u64 * 60 + val(reg(2)) as u64
    }
}
pub(super) fn dispatch(pid: u32, f: Frame, fs: &mut Fs, c: &mut Console) -> Sys {
    // A numeric-only, rate-limited diagnostics channel for headless and
    // GUI measurements. The player never receives a TTY descriptor.
    if f.rdi == 64 {
        use core::fmt::Write;
        if rights::mask(pid) != CAP_FILE | CAP_NOEXEC | CAP_PCM { return Err(EACCES); }
        if f.rsi != 0 || f.r10 != 192 || f.r8 != 0 { return Err(EINVAL); }
        let mut counters = [0; 192];
        input(pid, f.rdx, &mut counters)?;
        with(|s| -> Sys<()> {
            let at = &mut app(s, pid)?.next_media_report;
            let now = idle::now() * TICK_MS;
            if now < *at { return Err(EAGAIN); }
            *at = now + 250;
            Ok(())
        })?;
        let _ = write!(crate::Serial, "media pid={pid}");
        for v in counters.as_chunks::<8>().0 {
            let _ = write!(crate::Serial, " {}", u64::from_le_bytes(*v));
        }
        crate::Serial.write_str("\r\n");
        return Ok(0);
    }
    let m = video::mode().ok_or(ENODEV)?;
    let op = f.rdi;
    let id = u32::try_from(f.rsi).map_err(|_| EINVAL)?;
    let p = f.rdx;
    let n = f.r10 as usize;
    let arg = f.r8;
    if op == 0 {
        if id != 1 || owner() != 0 || pid != c.foreground || c.pty.is_some() {
            return Err(EACCES);
        }
        let seat = Owned::new(Session {
            response: None,
            small: false,
            focus: 0,
            browser_clip: false,
            clip: Buffer::filled(0).map_err(errno)?,
            len: 0,
            path: [0; 512],
            pending: 0,
            requester: 0,
            pulse: false,
        })
        .map_err(errno)?;
        with(|s| app(s, pid).unwrap().session = Some(seat));
        OWNER.store(pid, Relaxed);
        let mouse = video::mouse(true);
        return Ok(m.w as u64
            | (m.h as u64) << 16
            | (m.bpp as u64) << 32
            | mouse << 40
            | (m.pitch as u64) << 44);
    }
    if owner() == 0 {
        return Err(ENODEV);
    }
    if op == 41 && pid == owner() && pid == c.root && crate::live::mode() != 0 {
        use core::fmt::Write;
        struct Report {
            data: [u8; 2048],
            used: usize,
        }
        impl Write for Report {
            fn write_str(&mut self, s: &str) -> core::fmt::Result {
                let count = s.len().min(self.data.len() - 1 - self.used);
                self.data[self.used..self.used + count].copy_from_slice(&s.as_bytes()[..count]);
                self.used += count;
                Ok(())
            }
        }
        let mut report = Report {
            data: [0; 2048],
            used: 0,
        };
        if arg < report.data.len() as u64 {
            return Err(EINVAL);
        }
        let mut args = [0; 32];
        let line = args.get_mut(..id as usize).ok_or(EINVAL)?;
        input(pid, p, line)?;
        output(pid, f.r10, &report.data)?;
        if let Err(e) = crate::install::command(&mut report, Some(fs), line, false) {
            let _ = writeln!(report, "error: {e}");
        }
        output(pid, f.r10, &report.data[..=report.used])?;
        return Ok(0);
    }
    if op == 40 && pid == owner() {
        return match fs.point(0, &mut [0; 1024]) {
            Ok(_) => Ok(1),
            Err(crate::fs::MISSING) => Ok(0),
            Err(e) => Err(errno(e)),
        };
    }
    // Only the WM pairs a trusted child picker with the exact editor
    // window that requested it. Replacing the document's process drops
    // the binding. A second request supersedes the older picker.
    if op == 49 && pid == owner() {
        let editor = u32::try_from(arg).map_err(|_| EINVAL)?;
        return with(|s| {
            if s.procs.get(id).is_none() || s.procs[id].parent != pid
                || session(s)?.focus != id || n > 1
                || (n == 0 && app(s, editor)?.doc.is_none())
                || (n == 1 && (app(s, editor)?.files.rights.mask & (CAP_NET | CAP_BROWSER) == 0
                    || app(s, editor)?.reservation.is_some()))
            {
                return Err(EACCES);
            }
            let w = window(s, editor)?;
            // A cancellation can arrive between the request and this bind.
            if n == 1 && (!w.download || w.save_picker != 0 || p != u64::from(w.pick_generation)) {
                return Err(EACCES);
            }
            w.download = n == 1;
            w.save_picker = id;
            Ok(0)
        });
    }
    if op == 53 {
        return with(|s| {
            let slot = &mut app(s, pid)?.reservation;
            if slot.as_ref().is_some_and(|r| r.editor != 0) {
                return Err(EACCES);
            }
            *slot = None;
            Ok(0)
        });
    }
    if op == 26 {
        if !with(|s| {
            s.procs[pid].parent == owner()
                && window(s, pid).is_ok_and(|w| w.manage)
                && session(s).is_ok_and(|d| d.focus == pid)
        }) || id == 0
        {
            return Err(EACCES);
        }
        return with(|s| {
            if app(s, id)?.desk != owner() {
                return Err(EACCES);
            }
            let frame = app(s, id)?.frame;
            if id == frame {
                kill_frame(s, frame, false)
            } else {
                s.finish(id, 137)
            }
            Ok(0)
        });
    }
    if op >= 20 {
        if !with(|s| s.procs[pid].parent == owner()) {
            // Foreground command in the focused graphical terminal. It
            // may request only a local player, never act as a WM client.
            if op != 25 || rights::mask(pid) & CAP_ADMIN == 0 { return Err(EACCES); }
            if c.pty.is_none() || !c.owns(pid) { return Err(EBUSY); }
            let mut path = [0; 512];
            if !(3..512).contains(&n) { return Err(EINVAL); }
            input(pid, p, &mut path[..n])?;
            if path[0] != b'+' || !rights::canonical(&path[1..n])
                || core::str::from_utf8(&path[1..n]).is_err()
            {
                return Err(EINVAL);
            }
            return with(|s| {
                let frame = app(s, pid)?.frame;
                if app(s, pid)?.desk != owner() || frame == 0 { return Err(EBUSY); }
                let d = session(s)?;
                if d.focus != frame || d.pending != 0 { return Err(EBUSY); }
                d.requester = frame;
                d.path = path;
                d.pending = n;
                pulse(s);
                Ok(0)
            });
        }
        if op == 63 {
            return bookmarks(pid, id, f, fs, c);
        }
        if op == 62 {
            return download_action(pid, id, fs, c);
        }
        if matches!(op, 48 | 50..=52) {
            return selection(pid, id, f, fs);
        }
        if op == 47 || op == 61 {
            if id == 2 && op == 61 {
                return with(|s| {
                    window(s, pid)?.scan = None;
                    Ok(0)
                });
            }
            // Start (0) or resume (1) a bounded directory scan. Return
            // the number of names, with bit 8 marking the last batch.
            let mut scan = match id {
                0 => {
                    let mut path = [0; 512];
                    let path = path.get_mut(..n).ok_or(EINVAL)?;
                    input(pid, p, path)?;
                    fs.start_names(path).map_err(errno)?
                }
                1 => with(|s| window(s, pid)?.scan.take().ok_or(EINVAL))?,
                _ => return Err(EINVAL),
            };
            let stride = if op == 61 { 72 } else { 56 };
            let mut names = [0; 42 * 72];
            let mut count = 0;
            let end = fs
                .scan_entries(&mut scan, |name, dir, size| {
                    let row = &mut names[count * stride..][..stride];
                    row[..name.len()].copy_from_slice(name);
                    if stride == 72 {
                        row[56..64].copy_from_slice(&(dir as u64).to_le_bytes());
                        row[64..].copy_from_slice(&(size as u64).to_le_bytes());
                    }
                    count += 1;
                })
                .map_err(errno)?;
            output(pid, arg, &names[..42 * stride])?;
            let progress = if op == 61 { fs.scan_percent(&scan) } else { 0 };
            return with(|s| {
                window(s, pid)?.scan = (!end).then_some(scan);
                Ok(count as u64 | ((end as u64) << 8) | (progress << 16))
            });
        }
        if op == 27 {
            // Return one directory page in one pass, not one scan per name.
            let mut path = [0; 512];
            let path = path.get_mut(..n).ok_or(EINVAL)?;
            input(pid, p, path)?;
            let mut out = [0u8; 72 * 42];
            let mut count = 0usize;
            fs.ls(path, |name, dir, size| {
                if let Some(i) = count.checked_sub(id as usize).filter(|i| *i < 42) {
                    let row = &mut out[i * 72..][..72];
                    row[..name.len()].copy_from_slice(name);
                    row[56..64].copy_from_slice(&(dir as u64).to_le_bytes());
                    row[64..].copy_from_slice(&(size as u64).to_le_bytes());
                }
                count += 1;
            })
            .map_err(errno)?;
            output(pid, arg, &out)?;
            return Ok(count as u64);
        }
        if (40..=43).contains(&op) {
            let mut buf = [0; 1056];
            if op == 40 {
                if n != buf.len() {
                    return Err(EINVAL);
                }
                let (key, length, _, pinned) =
                    fs.point(id as usize, &mut buf[24..1048]).map_err(errno)?;
                buf[..8].copy_from_slice(&key.to_le_bytes());
                buf[8..16].copy_from_slice(&length.to_le_bytes());
                buf[16] = pinned as u8;
                output(pid, p, &buf)?;
                return Ok(0);
            }
            if arg == 0 {
                return Err(EINVAL);
            }
            if op == 41 {
                let b = buf.get_mut(..n).ok_or(EINVAL)?;
                let mut offset = [0; 8];
                if n < 8 {
                    return Err(EINVAL);
                }
                input(pid, p, &mut offset)?;
                let used = fs
                    .preview(arg, usize::from_le_bytes(offset), b)
                    .map_err(errno)?;
                output(pid, p, &b[..used])?;
                return Ok(used as u64);
            }
            if with(|s| {
                let mut busy = false;
                s.procs.visit_mut(|pr| {
                    busy |= pr
                        .resources
                        .app
                        .as_ref()
                        .and_then(|a| a.doc.as_ref())
                        .is_some_and(|d| d.edit.point == arg)
                });
                busy
            }) {
                return Err(EBUSY);
            }
            if op == 42 {
                let name = buf.get_mut(..n).ok_or(EINVAL)?;
                input(pid, p, name)?;
                if !name.starts_with(b"/") {
                    return Err(EINVAL);
                }
                fs.restore(arg, name).map_err(errno)?;
            } else {
                if id != 1 {
                    return Err(EINVAL);
                }
                fs.discard_point(arg).map_err(errno)?;
            }
            return Ok(0);
        }
        if op == 60 {
            if id != 0 || p != 0 || n != 0 || arg > 1 {
                return Err(EINVAL);
            }
            return with(|s| {
                window(s, pid)?.trace.enable(arg != 0);
                Ok(0)
            });
        }
        if op >= 30 {
            return document(pid, f, fs);
        }
        return client(pid, op, p, n, arg);
    }
    if pid != owner() {
        return Err(EACCES);
    }
    match op {
        1 => Ok(match idle::pop() {
            Some(idle::Input::Serial(b)) => 256 + b as u64,
            Some(idle::Input::Scan(b)) => 512 + b as u64,
            Some(idle::Input::Mouse(b)) => 768 + b as u64,
            Some(idle::Input::Overflow) => 1024,
            Some(idle::Input::PointerLost) => 1025,
            None => 0,
        }),
        2 | 5 => {
            let mut m = m;
            if with(|s| session(s).is_ok_and(|d| d.small)) {
                m = m.centered();
            }
            let spec = decode(pid, p)?;
            let (source, stride, dst) = if op == 2 {
                (f.r10, m.w, 0)
            } else {
                let (src, w, h) = with(|s| {
                    // This is a different process's buffer. Reclaim its CPU
                    // before copying; no scheduling point until the last row.
                    window(s, id)?;
                    s.sync_user(id);
                    let a = window(s, id)?;
                    Ok::<_, u64>((a.ptr, a.w, a.h))
                })?;
                rect(spec, w, h)?;
                (src, w as usize, f.r10)
            };
            let [x, y, w, h] = rect(spec, m.w as u32, m.h as u32)?.map(|x| x as usize);
            if op == 5 {
                rect(
                    [spec[4], spec[5], spec[2], spec[3], 0, 0, 0, 0],
                    m.w as u32,
                    m.h as u32,
                )?;
            }
            // The BSP validates and copies user rows. Workers see only a
            // bounded kernel buffer and write disjoint rows of the aperture.
            if op == 2 && h >= 32 && crate::smp::count() > 1 {
                if let Ok(mut rows) = Buffer::<u32, { 32 * 1024 }>::filled(0) {
                    for first in (0..h).step_by(32) {
                        let lines = 32.min(h - first);
                        for j in 0..lines {
                            let bytes = unsafe {
                                core::slice::from_raw_parts_mut(
                                    rows[j * w..].as_mut_ptr().cast::<u8>(),
                                    w * 4,
                                )
                            };
                            let read = source
                                .checked_add((4 * ((first + j + y) * stride + x)) as u64)
                                .ok_or(EFAULT)?;
                            input(pid, read, bytes)?;
                        }
                        let src = &rows[..lines * w];
                        crate::smp::parallel(lines, |lane, n| {
                            for j in (lane..lines).step_by(n) {
                                m.row(x, y + first + j, &src[j * w..(j + 1) * w])
                            }
                        })
                    }
                    response::copied(op, id, spec, f.r10);
                    return Ok(0);
                }
            }
            let mut buf = [0u32; 1024];
            for i in 0..h {
                let line = &mut buf[..w];
                let bytes =
                    unsafe { core::slice::from_raw_parts_mut(line.as_mut_ptr() as *mut u8, w * 4) };
                let read = source
                    .checked_add((4 * ((i + y) * stride + x)) as u64)
                    .ok_or(EFAULT)?;
                input(if op == 2 { pid } else { id }, read, bytes)?;
                if op == 2 {
                    m.row(x, y + i, line)
                } else {
                    output(
                        pid,
                        dst.checked_add(
                            (4 * ((spec[5] as usize + i) * m.w + spec[4] as usize)) as u64,
                        )
                        .ok_or(EFAULT)?,
                        bytes,
                    )?
                }
            }
            response::copied(op, id, spec, f.r10);
            Ok(0)
        }
        3 => with(|s| {
            let d = session(s)?;
            if !core::mem::take(&mut d.pulse)
                && !idle::pending()
                && idle::now() * TICK_MS < arg
                && s.procs[pid].unread == 0
                && !ready(s, pid)
            {
                return Err(BLOCKED);
            }
            Ok(0)
        }),
        4 => {
            let mut buf = [0; 128];
            with(|s| {
                let w = window(s, id)?;
                let [x, y, dx, dy] = w.dirty;
                buf[..32].copy_from_slice(&encode([w.w, w.h, x, y, dx, dy, w.changed as u32, 0]));
                buf[32..].copy_from_slice(&w.title);
                w.dirty = [0; 4];
                w.changed = false;
                Ok::<_, u64>(())
            })?;
            output(pid, p, &buf)?;
            Ok(0)
        }
        6 => {
            let mut e = decode(pid, p)?;
            with(|s| {
                let focused = session(s)?.focus == id;
                let w = window(s, id)?;
                if e[0] == 5 {
                    w.close = true
                } else {
                    w.trace.enqueue(id, &mut e, w.n == 64);
                    let prev = (w.head + w.n + 63) % 64;
                    if w.n > 0 && matches!(e[0], 1 | 6 | 7 | 10) && w.events[prev][0] == e[0] {
                        w.events[prev] = e
                    } else if w.n == 64 {
                        // Losing the result would keep an unused reservation
                        // until window exit. Only defer the current dialog.
                        if e[0] == 11 && w.download && e[1] == w.pick_generation {
                            w.deferred_pick = true;
                            return Ok(0);
                        }
                        w.overflow = true;
                        return Err(EAGAIN);
                    } else {
                        let tail = (w.head + w.n) % 64;
                        if focused && clip_key(&e) != 0 {
                            w.clip_keys |= 1 << tail;
                        }
                        w.events[tail] = e;
                        w.n += 1
                    }
                }
                s.notify_io();
                Ok(0)
            })
        }
        7 => with(|s| {
            if app(s, id)?.desk != pid {
                return Err(EACCES);
            }
            let frame = app(s, id)?.frame;
            kill_frame(s, frame, false);
            Ok(0)
        }),
        8 => {
            let tty = Shared::new(Pty::new().map_err(errno)?).map_err(errno)?;
            let child = spawn(fs, pid, b"/bin/sh\0").map_err(errno)?;
            tty.borrow_mut().root = child;
            tty.borrow_mut().foreground = child;
            with(|s| {
                s.procs[child].pgid = child;
                app(s, child).unwrap().pty = Some(tty)
            });
            Ok(child as u64)
        }
        9 | 10 => {
            let tty = pty(id)?;
            let mut data = [0; 4096];
            let bytes = data.get_mut(..n).ok_or(EINVAL)?;
            let count = if op == 9 {
                check(pid, p, n as u64, true)?;
                let k = tty.borrow_mut().drain(bytes);
                output(pid, p, &bytes[..k])?;
                k
            } else {
                input(pid, p, bytes)?;
                let group = tty.borrow().foreground;
                if group != id && matches!(bytes, [3] | [26]) {
                    with(|s| {
                        let mut child = s.procs.first;
                        while child != 0 {
                            let pr = &s.procs[child];
                            let next = pr.order.next;
                            if pr.pgid == group
                                && pr.resources.app.as_ref().is_some_and(|a| a.frame == id)
                            {
                                if bytes[0] == 3 {
                                    s.finish(child, 130)
                                } else {
                                    let _ = s.signal(child, Signal::Stop);
                                }
                            }
                            child = next;
                        }
                    });
                } else if !tty.borrow_mut().feed(bytes) {
                    return Err(EAGAIN);
                }
                n
            };
            if count != 0 {
                with(Scheduler::notify_io)
            }
            Ok(count as u64)
        }
        11 => {
            pty(id)?.borrow_mut().size = arg;
            Ok(0)
        }
        12 => with(|s| {
            let old = session(s)?.focus;
            if old != id {
                if let Ok(w) = window(s, old) {
                    w.clip_keys = 0;
                    w.clip_op = 0;
                }
                session(s)?.focus = id;
            }
            Ok(0)
        }),
        13 => {
            let mut bytes = [0; 4096];
            let (k, requester) = with(|s| {
                let d = session(s)?;
                let src = &d.path[..core::mem::take(&mut d.pending)];
                bytes[..src.len()].copy_from_slice(src);
                Ok::<_, u64>((src.len(), d.requester))
            })?;
            if arg != 0 && k != 0 {
                output(pid, arg, &requester.to_le_bytes())?;
            }
            if k > n {
                return Err(E2BIG);
            }
            output(pid, p, &bytes[..k])?;
            Ok(k as u64)
        }
        14 => Ok(clock()),
        15 => {
            let m = memory::stats();
            Ok(m.info.usable / 1024 - ((m.info.managed - m.peak) * 4) as u64)
        }
        19 => with(|s| {
            window(s, id)?.manage = true;
            Ok(0)
        }),
        16 => clip(pid, p, n, true, false),
        17 => clip(pid, p, n, false, arg == 1),
        18 => {
            if arg > 1 || (arg == 1 && m.w < 1024) {
                return Err(EINVAL);
            }
            with(|s| session(s).unwrap().small = arg == 1);
            video::clear();
            Ok(0)
        }
        _ => Err(ENOSYS),
    }
}

fn clip_key(e: &[u32; 8]) -> u8 {
    if e[0] != 2 || e[3] & 6 != 2 { return 0; }
    match (e[1], e[2]) { (46, 3) => 23, (47, 22) => 24, _ => 0 }
}

fn clip(pid: u32, p: u64, n: usize, put: bool, terminal_paste: bool) -> Sys {
    let mut b = [0; 4096];
    if put {
        if n > b.len() {
            return Err(E2BIG);
        }
        input(pid, p, &mut b[..n])?;
        core::str::from_utf8(&b[..n]).map_err(|_| EINVAL)?;
        let browser = rights::mask(pid) & CAP_BROWSER != 0;
        with(|s| {
            let d = session(s)?;
            d.browser_clip = browser;
            d.clip[..n].copy_from_slice(&b[..n]);
            d.len = n;
            Ok(n as u64)
        })
    } else {
        let k = with(|s| {
            let d = session(s)?;
            b[..d.len].copy_from_slice(&d.clip[..d.len]);
            if terminal_paste && d.browser_clip {
                // Pasting a web selection must NOT send Enter, Tab,
                // job-control characters or keyboard escapes to the PTY.
                for v in &mut b[..d.len] {
                    if v.is_ascii_control() { *v = b' '; }
                }
            }
            Ok::<_, u64>(d.len)
        })?;
        if k > n {
            return Err(E2BIG);
        }
        output(pid, p, &b[..k])?;
        Ok(k as u64)
    }
}
fn client(pid: u32, op: u64, p: u64, n: usize, arg: u64) -> Sys {
    match op {
        20 => {
            let mut title = [0; 96];
            if n >= 96 || arg != 1 {
                return Err(EINVAL);
            }
            input(pid, p, &mut title[..n])?;
            core::str::from_utf8(&title[..n]).map_err(|_| EINVAL)?;
            with(|s| {
                let a = app(s, pid)?;
                if a.name.starts_with(b"tiles\0") {
                    let mut short = [0; 32];
                    for (dst, &v) in short[..31].iter_mut().zip(&title) {
                        if v == 0 {
                            break;
                        }
                        *dst = v;
                    }
                    if let Err(e) = core::str::from_utf8(&short) {
                        short[e.valid_up_to()..].fill(0);
                    }
                    a.name = short;
                }
                if let Some(w) = &mut a.window {
                    w.title = title;
                    w.changed = true;
                } else {
                    a.window = Some(
                        Owned::new(Window {
                            trace: response::Trace::default(),
                            scan: None,
                            manage: false,
                            clip_keys: 0,
                            clip_op: 0,
                            save_picker: 0,
                            download: false,
                            pick_generation: 0,
                            deferred_pick: false,
                            title,
                            events: [[0; 8]; 64],
                            head: 0,
                            n: 0,
                            overflow: false,
                            ptr: 0,
                            w: 0,
                            h: 0,
                            dirty: [0; 4],
                            changed: true,
                            close: false,
                        })
                        .map_err(errno)?,
                    )
                }
                pulse(s);
                Ok(0)
            })
        }
        21 => {
            check(pid, p, 32, true)?;
            let e = with(|s| {
                let w = window(s, pid)?;
                w.clip_op = 0;
                if core::mem::take(&mut w.close) {
                    return Ok([5, 0, 0, 0, 0, 0, 0, 0]);
                }
                if core::mem::take(&mut w.overflow) {
                    return Ok([9, 0, 0, 0, 0, 0, 0, 0]);
                }
                if core::mem::take(&mut w.deferred_pick) {
                    return Ok([11, w.pick_generation, 0, 0, 0, 0, 0, 0]);
                }
                if w.n == 0 {
                    if arg == 0 {
                        return Err(EAGAIN);
                    }
                    if idle::now() * TICK_MS >= arg {
                        return Ok([8, 0, 0, 0, 0, 0, 0, 0]);
                    }
                    return Err(BLOCKED);
                }
                let event = w.events[w.head];
                let bit = 1u64 << w.head;
                if w.clip_keys & bit != 0 {
                    w.clip_op = clip_key(&event);
                    w.clip_keys &= !bit;
                }
                w.trace.deliver(&event);
                w.head = (w.head + 1) % 64;
                w.n -= 1;
                Ok(event)
            })?;
            output(pid, p, &encode(e))?;
            Ok(0)
        }
        22 => {
            let spec = decode(pid, p)?;
            let (w, h) = (spec[4], spec[5]);
            let m = video::mode().ok_or(ENODEV)?;
            if w > m.w as u32 || h > m.h as u32 {
                return Err(E2BIG);
            }
            let dirty = rect(spec, w, h)?;
            check(pid, arg, (w * h * 4) as u64, false)?;
            with(|s| {
                let a = window(s, pid)?;
                a.dirty = if w != a.w || h != a.h || a.dirty[2] != 0 {
                    [0, 0, w, h]
                } else {
                    dirty
                };
                a.trace.publish(spec[6], dirty);
                a.ptr = arg;
                a.w = w;
                a.h = h;
                pulse(s);
                Ok(0)
            })
        }
        23 | 24 => {
            let browser = rights::mask(pid) & CAP_BROWSER != 0;
            with(|s| -> Sys<()> {
                if session(s)?.focus != pid { return Err(EACCES); }
                if browser && core::mem::take(&mut window(s, pid)?.clip_op) != op as u8 {
                    return Err(EACCES);
                }
                Ok(())
            })?;
            clip(pid, p, n, op == 23, false)
        }
        25 => {
            let mut path = [0; 512];
            if n == 0 || n >= 512 {
                return Err(EINVAL);
            }
            input(pid, p, &mut path[..n])?;
            // Dialog request and cancellation carry no authority to open
            // an arbitrary path on behalf of a client.
            let save = path[0] == b'$' && matches!(n, 1 | 5);
            if rights::mask(pid) & CAP_ADMIN == 0 && !save
                && !matches!(&path[..n], b"?" | b"!" | b"^" | b"=" | b"~")
            {
                return Err(EACCES);
            }
            with(|s| {
                let d = session(s)?;
                if d.pending != 0 || d.focus != pid {
                    return Err(EBUSY);
                }
                if save {
                    let a = app(s, pid)?;
                    if a.files.rights.mask & (CAP_NET | CAP_BROWSER) == 0 || a.reservation.is_some() {
                        return Err(EACCES);
                    }
                    let w = window(s, pid)?;
                    if w.download {
                        return Err(EBUSY);
                    }
                    // Legacy one-byte '$' requests have generation zero.
                    w.pick_generation = u32::from_le_bytes(path[1..5].try_into().unwrap());
                    w.save_picker = 0;
                    w.download = true;
                }
                // Keep the reservation attached to the picker until the
                // request commits. A fault before GUI 25 drops its lease.
                let chosen = match &path[..n] {
                    [b':' | b'%' | b'+', rest @ ..] => rest,
                    other => other,
                };
                if chosen.starts_with(b"/") && app(s, pid)?.reservation.is_some() {
                    let pin = app(s, pid)?.reservation.take().unwrap();
                    if pin.editor != 0 || &pin.path[..pin.len] != chosen {
                        return Err(EACCES);
                    }
                    app(s, owner())?.reservation = Some(pin);
                }
                let d = session(s)?;
                d.requester = pid;
                d.path = path;
                d.pending = n;
                pulse(s);
                Ok(0)
            })
        }
        _ => Err(ENOSYS),
    }
}

fn picker_target(pid: u32, id: u32) -> Sys<()> {
    with(|s| {
        if session(s)?.focus != pid || window(s, id)?.save_picker != pid
            || (!window(s, id)?.download && app(s, id)?.doc.is_none())
        {
            return Err(EACCES);
        }
        Ok(())
    })
}

pub(super) struct Document {
    pub(super) id: u64,
    path: [u8; 512],
    len: usize,
    edit: crate::editor::Editor<'static>,
}
fn document(pid: u32, f: Frame, fs: &mut Fs) -> Sys {
    let mut b = [0; 8192];
    let data = b.get_mut(..f.r10 as usize).ok_or(EINVAL)?;
    if f.rdi == 30 {
        if data.is_empty() || data.len() > 512 {
            return Err(EINVAL);
        }
        input(pid, f.rdx, data)?;
        let grant = rights::current(pid);
        grant.path(data, grant.mask & CAP_REPLACE == 0)?;
        if data[0] != b'/' || with(|s| app(s, pid).is_ok_and(|a| a.doc.is_some() || a.spooling)) {
            return Err(EBUSY);
        }
        let (id, _, dir) = fs.metadata(data).map_err(errno)?;
        if grant.mask & CAP_FILE != 0 && grant.object != id {
            return Err(EACCES);
        }
        if dir || files::editor_busy(id, pid) {
            return Err(EBUSY);
        }
        let mut path = [0; 512];
        path[..data.len()].copy_from_slice(data);
        let edit = crate::editor::Editor::private(fs, data).map_err(errno)?;
        let size = edit.length;
        let doc = Owned::new(Document {
            id,
            path,
            len: data.len(),
            edit,
        })
        .map_err(errno)?;
        with(|s| {
            let a = app(s, pid).unwrap();
            a.spooling = true;
            a.doc = Some(doc)
        });
        return Ok(size as u64);
    }
    let mut d = with(|s| app(s, pid)?.doc.take().ok_or(EBADF))?;
    fs.draft_owner = pid;
    let doc = &mut *d;
    let at = f.r8 as usize;
    let result = (|| match f.rdi {
        31 => {
            let n = doc.edit.bytes(fs, at, data).map_err(errno)?;
            output(pid, f.rdx, &data[..n])?;
            Ok(n as u64)
        }
        32 => {
            input(pid, f.rdx, data)?;
            doc.edit
                .replace(
                    fs,
                    at,
                    at.checked_add(f.rsi as usize).ok_or(EINVAL)?,
                    data,
                    false,
                )
                .map_err(errno)?;
            Ok(doc.edit.length as u64)
        }
        33 => {
            let path = &doc.path[..doc.len];
            if fs.metadata(path).map_err(errno)?.0 != doc.id {
                return Err(EBUSY);
            }
            doc.edit.save(fs, path).map_err(errno)?;
            // All saves of existing files switch their contents in place;
            // this lease stays valid even if reopening the cursor fails.
            Ok(0)
        }
        34 => Ok(doc.edit.spilled() as u64),
        35 => {
            let at = idle::now();
            let key = doc.edit.snapshot(fs, &doc.path[..doc.len]).map_err(errno)?;
            crate::smp::checkpoint(key, (idle::now() - at) * TICK_MS);
            Ok(key)
        }
        36 => {
            doc.edit.abandon(fs).map_err(errno)?;
            Ok(0)
        }
        _ => Err(ENOSYS),
    })();
    fs.draft_owner = 0;
    with(|s| app(s, pid).unwrap().doc = Some(d));
    result
}

// A picker holds one single-use reservation, never a directory capability
// passed to the editor. An open request lives on the WM across picker exit.
pub(super) struct Target {
    pub id: u64,
    pub parent: u64,
    pub editor: u32,
    sender: u32,
    path: [u8; 512],
    len: usize,
}

fn selection(pid: u32, id: u32, f: Frame, fs: &mut Fs) -> Sys {
    if f.rdi == 51 {
        with(|s| app(s, pid).unwrap().reservation = None);
        return Ok(0);
    }
    let opening = f.rdi == 52;
    if opening {
        if id != 0 || !with(|s| session(s).is_ok_and(|d| d.focus == pid)) {
            return Err(EACCES);
        }
    } else {
        picker_target(pid, id)?;
    }
    let mut path = [0; 512];
    let len = f.r10 as usize;
    let name = path.get_mut(..len).ok_or(EINVAL)?;
    input(pid, f.rdx, name)?;
    if !rights::canonical(name) || name == b"/" {
        return Err(EINVAL);
    }
    let mut system = crate::install::for_path(fs, name).map_err(errno)?;
    if system.is_some() && !opening {
        return Err(EACCES);
    }
    let vol = system.as_mut().unwrap_or(fs);
    let parent = vol.destination(name).map_err(errno)?.0;
    let object = match vol.metadata(name) {
        Ok((_, _, true)) => return Err(EISDIR),
        Ok((object, _, false)) => object,
        Err(crate::fs::MISSING) if !opening => 0,
        Err(e) => return Err(errno(e)),
    };
    let mut confirmed = None;
    if f.rdi == 48 {
        let grant = with(|s| app(s, pid)?.reservation.take().ok_or(EACCES))?;
        if grant.editor != id || grant.sender != pid || grant.id != f.r8
            || grant.path[..grant.len] != *name
        {
            return Err(EACCES);
        }
        if object != grant.id || parent != grant.parent {
            return Err(EBUSY);
        }
        confirmed = Some(grant);
    }
    if opening && system.is_none() && files::leased(object, false) {
        return Err(EBUSY);
    }
    if object != 0 && !opening {
        rights::unpinned(object)?;
        if files::leased(object, true) {
            return Err(EBUSY);
        }
        fs.check_writable(object).map_err(errno)?;
    }
    if f.rdi != 48 {
        let target = Owned::new(Target {
            id: object,
            parent,
            sender: pid,
            editor: id,
            path,
            len,
        }).map_err(errno)?;
        return with(|s| {
            let slot = &mut app(s, pid)?.reservation;
            if slot.is_some() {
                return Err(EBUSY);
            }
            *slot = Some(target);
            Ok(object)
        });
    }

    if with(|s| window(s, id).is_ok_and(|w| w.download)) {
        // The chosen name never comes from a response or from the worker.
        // Keep both directory and existing object pinned across the transfer.
        return with(|s| {
            picker_download(s, id, pid)?;
            app(s, id)?.reservation = confirmed;
            Ok(0)
        });
    }

    // Stream from the editor's current pieces, including spill. RustFS
    // commits the replacement in one transaction. Never retire the source
    // recovery point or switch the editor's document for "save a copy".
    let mut d = with(|s| app(s, id)?.doc.take().ok_or(EBADF))?;
    let old = fs.draft_owner;
    fs.draft_owner = id;
    let mut offset = 0;
    let result = fs.replace_stream(name, d.edit.length, |v, bytes| {
        if d.edit.bytes(v, offset, bytes)? != bytes.len() {
            return Err("short editor read");
        }
        offset += bytes.len();
        Ok(())
    });
    fs.draft_owner = old;
    with(|s| app(s, id).unwrap().doc = Some(d));
    result.map_err(errno)?;
    Ok(0)
}

fn picker_download(s: &mut Scheduler, id: u32, picker: u32) -> Sys<()> {
    let w = window(s, id)?;
    if !w.download || w.save_picker != picker || app(s, id)?.reservation.is_some() {
        return Err(EACCES);
    }
    Ok(())
}

pub(super) fn download_granted(pid: u32) -> bool {
    with(|s| {
        window(s, pid).is_ok_and(|w| w.download)
            && app(s, pid).is_ok_and(|a| a.reservation.as_ref().is_some_and(|r| r.editor == pid))
    })
}

// GUI 62 never accepts a pathname. Commit consumes the one-shot grant
// even on failure; the supervisor serializes revalidation and publication.
fn download_action(pid: u32, action: u32, fs: &mut Fs, c: &Console) -> Sys {
    if action == 0 {
        return Ok(download_granted(pid) as u64);
    }
    if !matches!(action, 1 | 2) {
        return Err(EINVAL);
    }
    let grant = with(|s| {
        let w = window(s, pid)?;
        if !w.download {
            return Err(EACCES);
        }
        let picker = core::mem::take(&mut w.save_picker);
        w.download = false;
        w.deferred_pick = false;
        // While the question "Replace?" is on screen the lease still
        // belongs to the picker (GUI 50), not to the browser (GUI 48).
        // Closing the originating tab must release either form of lease.
        if picker != 0 {
            if let Ok(a) = app(s, picker) {
                if a.reservation.as_ref().is_some_and(|r| r.editor == pid && r.sender == picker) {
                    a.reservation = None;
                }
            }
        }
        Ok::<_, u64>(app(s, pid)?.reservation.take())
    })?;
    if action == 2 {
        return Ok(0);
    }
    let grant = grant.ok_or(EACCES)?;
    if grant.editor != pid {
        return Err(EACCES);
    }
    let name = &grant.path[..grant.len];
    let dest = fs.destination(name).map_err(errno)?;
    if dest.0 != grant.parent || Some(dest) == c.editing {
        return Err(EBUSY);
    }
    match fs.metadata(name) {
        Ok((id, _, false)) if id == grant.id && id != 0 => {
            rights::unpinned(id)?;
            if files::leased(id, true) {
                return Err(EBUSY);
            }
            fs.check_writable(id).map_err(errno)?;
        }
        Err(crate::fs::MISSING) if grant.id == 0 => {}
        _ => return Err(EBUSY),
    }
    fs.publish_download(pid, name).map_err(errno)?;
    with(|s| app(s, pid).unwrap().spooling = false);
    Ok(0)
}

// A small, readable preference file. Neither operation accepts a pathname.
// The revision is an optimistic-concurrency cookie, NOT a security token.
fn bookmarks(pid: u32, op: u32, f: Frame, fs: &mut Fs, c: &Console) -> Sys {
    const NAME: &[u8] = b"/browser.bookmarks";
    const LIMIT: usize = 8192;
    const BASIS: u64 = 14695981039346656037;
    fn accumulate(h: u64, bytes: &[u8]) -> u64 {
        bytes.iter().fold(h, |h, &b| (h ^ u64::from(b)).wrapping_mul(1099511628211))
    }
    fn check_text(bytes: &[u8]) -> Sys<()> {
        let text = core::str::from_utf8(bytes).map_err(|_| EINVAL)?;
        if text.chars().any(|c| c != '\n' && c.is_control()) {
            return Err(EINVAL);
        }
        Ok(())
    }
    let n = f.r10 as usize;
    if n > LIMIT || op > 1 {
        return Err(E2BIG);
    }
    with(|s| -> Sys<()> {
        window(s, pid)?;
        if op == 1 && session(s)?.focus != pid { return Err(EACCES); }
        Ok(())
    })?;
    check(pid, f.r8, 8, true)?;
    let mut revision = BASIS;
    let size = match fs.metadata(NAME) {
        Ok((_, _, true)) => return Err(EISDIR),
        Ok((id, len, false)) => {
            if len > LIMIT || (op == 0 && len > n) { return Err(E2BIG); }
            if files::leased(id, op == 1) { return Err(EBUSY); }
            if op == 1 {
                rights::unpinned(id)?;
                fs.check_writable(id).map_err(errno)?;
            }
            len
        }
        Err(crate::fs::MISSING) => 0,
        Err(e) => return Err(errno(e)),
    };
    let mut data = Buffer::<u8, LIMIT>::filled(0).map_err(errno)?;
    if size != 0 {
        let mut at = 0;
        fs.read(NAME, |part| {
            let end = at + part.len();
            data.get_mut(at..end).ok_or("invalid bookmarks length")?.copy_from_slice(part);
            at = end;
            Ok(())
        }).map_err(errno)?;
        if at != size { return Err(EIO); }
        check_text(&data[..size])?;
        revision = accumulate(revision, &data[..size]);
    }
    if op == 0 {
        output(pid, f.rdx, &data[..size])?;
        output(pid, f.r8, &revision.to_le_bytes())?;
        return Ok(size as u64);
    }
    let mut seen = [0; 8];
    input(pid, f.r8, &mut seen)?;
    if revision != u64::from_le_bytes(seen) || Some(fs.destination(NAME).map_err(errno)?) == c.editing {
        return Err(EBUSY);
    }
    input(pid, f.rdx, &mut data[..n])?;
    check_text(&data[..n])?;
    fs.write(NAME, &data[..n]).map_err(errno)?;
    output(pid, f.r8, &accumulate(BASIS, &data[..n]).to_le_bytes())?;
    Ok(0)
}
