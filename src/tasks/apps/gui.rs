//! GUI v1, single seat. Only the foreground session owner can read raw
//! input, present pixels or address its child windows. No shared mappings.
use super::*;
use crate::{
    memory::{Buffer, Shared},
    terminal::Pty,
    video::{self, OWNER},
};
use core::sync::atomic::Ordering::Relaxed;

pub(super) struct Window {
    manage: bool,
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
    small: bool,
    focus: u32,
    clip: Buffer<u8, 4096>,
    len: usize,
    path: [u8; 512],
    pending: usize,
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
        let now = idle::now() * TICK_MS;
        let mut cur = s.parked.head;
        while cur != 0 {
            let t = &s.procs[cur].task;
            let f = t.ctx.regs;
            let next = t.links.as_ref().unwrap().next;
            if f.rax == SYS_GUI
                && (now >= f.r8 || (cur == id && (s.procs[id].unread > 0 || ready(s, id))))
            {
                s.unlink(cur);
                s.procs[cur].task.state = State::Request;
                s.enqueue(cur);
            }
            cur = next;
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
            small: false,
            focus: 0,
            clip: Buffer::filled(0).map_err(errno)?,
            len: 0,
            path: [0; 512],
            pending: 0,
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
            return Err(EACCES);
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
            let e = decode(pid, p)?;
            with(|s| {
                let w = window(s, id)?;
                if e[0] == 5 {
                    w.close = true
                } else {
                    let prev = (w.head + w.n + 63) % 64;
                    if w.n > 0 && matches!(e[0], 1 | 6 | 7 | 10) && w.events[prev][0] == e[0] {
                        w.events[prev] = e
                    } else if w.n == 64 {
                        w.overflow = true;
                        return Err(EAGAIN);
                    } else {
                        w.events[(w.head + w.n) % 64] = e;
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
            session(s)?.focus = id;
            Ok(0)
        }),
        13 => {
            let mut bytes = [0; 4096];
            let k = with(|s| {
                let d = session(s)?;
                let src = &d.path[..core::mem::take(&mut d.pending)];
                bytes[..src.len()].copy_from_slice(src);
                Ok::<_, u64>(src.len())
            })?;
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
        16 => clip(pid, p, n, true),
        17 => clip(pid, p, n, false),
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

fn clip(pid: u32, p: u64, n: usize, put: bool) -> Sys {
    let mut b = [0; 4096];
    if put {
        if n > b.len() {
            return Err(E2BIG);
        }
        input(pid, p, &mut b[..n])?;
        core::str::from_utf8(&b[..n]).map_err(|_| EINVAL)?;
        with(|s| {
            let d = session(s)?;
            d.clip[..n].copy_from_slice(&b[..n]);
            d.len = n;
            Ok(n as u64)
        })
    } else {
        let k = with(|s| {
            let d = session(s)?;
            b[..d.len].copy_from_slice(&d.clip[..d.len]);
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
                            manage: false,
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
                if core::mem::take(&mut w.close) {
                    return Ok([5, 0, 0, 0, 0, 0, 0, 0]);
                }
                if core::mem::take(&mut w.overflow) {
                    return Ok([9, 0, 0, 0, 0, 0, 0, 0]);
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
                a.ptr = arg;
                a.w = w;
                a.h = h;
                pulse(s);
                Ok(0)
            })
        }
        23 | 24 => {
            if !with(|s| session(s).is_ok_and(|d| d.focus == pid)) {
                return Err(EACCES);
            }
            clip(pid, p, n, op == 23)
        }
        25 => {
            let mut path = [0; 512];
            if n == 0 || n >= 512 {
                return Err(EINVAL);
            }
            input(pid, p, &mut path[..n])?;
            with(|s| {
                let d = session(s)?;
                if d.pending != 0 || d.focus != pid {
                    return Err(EBUSY);
                }
                d.path = path;
                d.pending = n;
                pulse(s);
                Ok(0)
            })
        }
        _ => Err(ENOSYS),
    }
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
        if data[0] != b'/' || with(|s| app(s, pid).is_ok_and(|a| a.doc.is_some() || a.spooling)) {
            return Err(EBUSY);
        }
        let (id, _, dir) = fs.metadata(data).map_err(errno)?;
        if dir || files::leased(id, true) {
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
