//! Foreground application group. Only the supervisor continuation calls
//! RustFS; a user trap queues a saved register frame, never a borrowed slice.
use super::*;
use crate::{idle::Frame, terminal::Console};
pub(crate) mod abi {
    include!("../../sdk/abi.rs");
}
use abi::*;
mod events;
pub(super) use events::io_deadline;
mod files;
mod gui;
mod jobs;
mod linux;
mod platform;
mod rights;
type Fs = Volume<Disk>;
type Sys<T = u64> = core::result::Result<T, u64>;
const BLOCKED: u64 = 0; // internal retry, never exposed as errno

// No register layout or syscall numbers in the file service.
#[derive(Clone, Copy)]
struct Span {
    addr: u64,
    len: u64,
}
enum Action {
    Stat(u64),
    LinuxStat(u64),
    List(u64, Span),
    Modify(Option<Span>, bool),
}
enum FileOp {
    Open(Span, u64),
    Transfer { fd: u64, buffer: Span, read: bool },
    Seek(u64, i64, u64),
    LinuxFstat(u64, u64),
    Close(u64),
    Dup(u64),
    Cwd(Span),
    Path(Span, Action),
}
impl FileOp {
    fn decode(f: Frame) -> Sys<Self> {
        let path = Span {
            addr: f.rdi,
            len: f.rsi,
        };
        Ok(match f.rax {
            SYS_OPEN => Self::Open(path, f.rdx),
            SYS_READ | SYS_WRITE => Self::Transfer {
                fd: f.rdi,
                buffer: Span {
                    addr: f.rsi,
                    len: f.rdx,
                },
                read: f.rax == SYS_READ,
            },
            SYS_SEEK => Self::Seek(f.rdi, f.rsi as i64, f.rdx),
            SYS_CLOSE => Self::Close(f.rdi),
            SYS_DUP => Self::Dup(f.rdi),
            SYS_GETCWD => Self::Cwd(path),
            SYS_STAT => Self::Path(path, Action::Stat(f.rdx)),
            SYS_LIST => Self::Path(
                path,
                Action::List(
                    f.rdx,
                    Span {
                        addr: f.r10,
                        len: f.r8,
                    },
                ),
            ),
            SYS_UNLINK => Self::Path(path, Action::Modify(None, false)),
            SYS_RENAME => Self::Path(
                path,
                Action::Modify(
                    Some(Span {
                        addr: f.rdx,
                        len: f.r10,
                    }),
                    f.r8 == 1,
                ),
            ),
            _ => return Err(ENOSYS),
        })
    }
}
pub(super) fn writing(id: u64) -> bool {
    files::leased(id, false)
}
pub(super) struct App {
    window: Option<Owned<gui::Window>>,
    doc: Option<Owned<gui::Document>>,
    reservation: Option<Owned<gui::Target>>,
    session: Option<Owned<gui::Session>>,
    pty: Option<memory::Shared<crate::terminal::Pty>>,
    desk: u32,
    frame: u32,
    pub(super) spooling: bool,
    next_media_report: u64,
    linux_trace: bool,
    clear_tid: u64,
    pub(super) receipt: Option<Owned<table::Receipt>>,
    files: files::Files,
    brk: usize,
    cwd: u64,
    name: [u8; 32],
    // Zero only for the process invoked by the recovery console. An ELF
    // descendant reparented to that console has no userspace waiter left.
    pub(super) batch: u32,
    staged: bool,
}
impl App {
    pub(super) fn browser(&self) -> bool {
        self.files.rights.mask & CAP_BROWSER != 0
    }
    pub fn handles(&self) -> usize {
        self.files.handles()
    }
}
fn errno(e: &str) -> u64 {
    match e {
        crate::fs::MISSING => ENOENT,
        crate::fs::FULL => ENOSPC,
        crate::fs::UNCERTAIN => EUNCONFIRMED,
        crate::fs::SAVED => EREOPEN,
        crate::fs::PINNED => EBUSY,
        "already exists" => EEXIST,
        "out of memory" => ENOMEM,
        "protected boot file" => EACCES,
        "not a directory" => ENOTDIR,
        "is a directory" => EISDIR,
        "same file" => EINVAL,
        "executable busy" => EBUSY,
        elf::ARGS => E2BIG,
        _ if e.starts_with("invalid name") => EINVAL,
        _ if e.starts_with("ELF:") => ENOEXEC,
        _ => EIO,
    }
}
fn input(pid: u32, addr: u64, data: &mut [u8]) -> Sys<()> {
    with(|s| s.procs[pid].resources.space.copy_in(addr as usize, data)).map_err(|_| EFAULT)
}
fn output(pid: u32, addr: u64, data: &[u8]) -> Sys<()> {
    with(|s| s.procs[pid].resources.space.copy_out(addr as usize, data)).map_err(|_| EFAULT)
}
fn check(pid: u32, addr: u64, n: u64, write: bool) -> Sys<()> {
    with(|s| {
        s.procs[pid]
            .resources
            .space
            .check_user(addr as usize, n as usize, write)
    })
    .map_err(|_| EFAULT)
}

fn spawn(fs: &mut Fs, parent: u32, args: &[u8]) -> Result<u32> {
    start(fs, parent, args, elf::DEFAULT_ENV, None, None)
}
fn start(
    fs: &mut Fs,
    parent: u32,
    args: &[u8],
    env: &[u8],
    stage: Option<(u32, u32)>,
    grant: Option<rights::Rights>,
) -> Result<u32> {
    start_profile(fs, parent, args, env, stage, grant, None)
}

fn process_name(args: &[u8], linux: bool) -> [u8; 32] {
    let mut name = [0u8; 32];
    let path = args.split(|&v| v == 0).next().unwrap();
    let cmd = if !linux && path == b"/bin/box" {
        args[path.len() + 1..].split(|&v| v == 0).next().unwrap()
    } else {
        path.rsplit(|&v| v == b'/').next().unwrap()
    };
    for (out, &b) in name[..31].iter_mut().zip(cmd) {
        *out = if b.is_ascii_graphic() { b } else { b'?' }
    }
    name
}

fn start_profile(
    fs: &mut Fs,
    parent: u32,
    args: &[u8],
    env: &[u8],
    stage: Option<(u32, u32)>,
    grant: Option<rights::Rights>,
    trace: Option<bool>, // None = native, Some(trace) = explicit Linux
) -> Result<u32> {
    let (space, ctx) = if trace.is_some() {
        elf::load_linux(fs, args, env)?
    } else {
        elf::load(fs, args, env)?
    };
    let name = process_name(args, trace.is_some());
    let files = if let Some(rights) = grant {
        files::Files::limited(rights)
    } else if parent == SHELL {
        files::Files::limited(rights::Rights::ROOT)
    } else {
        with(|s| {
            s.procs[parent]
                .resources
                .app
                .as_ref()
                .unwrap()
                .files
                .inherit()
        })
    };
    let mut app = Owned::new(App {
        window: None,
        doc: None,
        reservation: None,
        session: None,
        pty: None,
        desk: 0,
        frame: 0,
        spooling: false,
        next_media_report: 0,
        linux_trace: trace.unwrap_or(false),
        clear_tid: 0,
        receipt: None,
        files,
        brk: elf::HEAP,
        cwd: fs.cwd_id(),
        name,
        batch: 0,
        staged: stage.is_some(),
    })?;
    with(|s| {
        let pid = s.next_pid();
        let pgid = if parent == SHELL {
            pid
        } else {
            let a = s.procs[parent].resources.app.as_ref().unwrap();
            app.pty = a.pty.clone();
            app.desk = if a.session.is_some() { parent } else { a.desk };
            app.frame = if a.session.is_some() { pid } else { a.frame };
            app.receipt = Some(table::Receipt::reserve(pid, parent)?);
            app.batch = stage.map_or(pid, |(id, _)| if id == 0 { pid } else { id });
            if a.session.is_some() || stage.is_some_and(|(_, root)| root == parent) {
                app.batch
            } else {
                s.procs[parent].pgid
            }
        };
        let mut process = Process::from_image(pid, parent, NAMES.len(), space, ctx, Some(app));
        process.pgid = pgid;
        process.task.stopped = stage.is_some();
        s.procs.insert(process)?;
        if parent != SHELL {
            s.procs[parent].children += 1;
        }
        s.external += 1;
        s.enqueue(pid);
        Ok(pid)
    })
}
fn replace(fs: &mut Fs, pid: u32, args: &[u8], env: &[u8], linux: bool) -> Result<()> {
    let (space, ctx) = if linux {
        elf::load_linux(fs, args, env)?
    } else {
        elf::load(fs, args, env)?
    };
    with(|s| {
        let _ = s.pcm.release(pid);
        let p = &mut s.procs[pid];
        p.resources.kib = space.private_pages() * 4;
        p.resources.space = space;
        let app = p.resources.app.as_mut().unwrap();
        app.brk = elf::HEAP;
        if linux {
            app.name = process_name(args, true);
        }
        p.task.ctx = ctx;
    });
    Ok(())
}
fn pages(pid: u32, delta: i64) -> Sys {
    with(|s| {
        let r = &mut s.procs[pid].resources;
        let a = r.app.as_mut().unwrap();
        let limit = if a.files.rights.raster { elf::HEAP + 8 * 1024 * 1024 } else { elf::LIMIT };
        let brk = &mut a.brk;
        let old = *brk;
        let size = delta.checked_mul(PAGE as i64).ok_or(EINVAL)?;
        let new = old.checked_add_signed(size as isize).ok_or(EINVAL)?;
        if !(elf::HEAP..=elf::LIMIT).contains(&new) {
            return Err(EINVAL);
        }
        if new > limit {
            return Err(ENOMEM);
        }
        for va in (old..new).step_by(PAGE) {
            if let Err(e) = r.space.map_zero(Virt(va), Access::ReadWrite) {
                for rollback in (old..va).step_by(PAGE) {
                    r.space.unmap(Virt(rollback)).expect("allocated page")
                }
                return Err(errno(e));
            }
        }
        for va in (new..old).step_by(PAGE) {
            r.space.unmap(Virt(va)).expect("heap page")
        }
        *brk = new;
        r.kib = r.space.private_pages() * 4;
        Ok(old as u64)
    })
}
fn pcm_request(pid: u32, f: Frame) -> Sys {
    if f.r10 != 0 || f.r8 != 0 || (f.rdi != PCM_WRITE && f.rdx != 0) {
        return Err(EINVAL);
    }
    with(|s| {
        let device = &mut s.pcm;
        match f.rdi {
            PCM_QUERY if f.rsi == 0 => return device.query(),
            PCM_OPEN if f.rsi == 0 => device.open(pid)?,
            PCM_CLOSE if f.rsi == 0 => device.release(pid)?,
            PCM_PAUSE if f.rsi <= 1 => device.owner(pid)?.pause(f.rsi != 0)?,
            PCM_RESET if f.rsi == 0 => device.owner(pid)?.reset()?,
            PCM_VOLUME => device.owner(pid)?.volume(f.rsi)?,
            PCM_DRAIN if f.rsi == 0 => device.owner(pid)?.drain()?,
            PCM_STATUS => {
                let data = device.owner(pid)?.status()?.map(u64::to_le_bytes);
                s.procs[pid].resources.space.copy_out(f.rsi as usize, data.as_flattened())
                    .map_err(|_| EFAULT)?;
            }
            PCM_WRITE => {
                let space = &s.procs[pid].resources.space;
                return device.owner(pid)?.write(f.rdx as usize, |buf| {
                    space.copy_in(f.rsi as usize, buf).map_err(|_| EFAULT)
                });
            }
            _ => return Err(EINVAL),
        }
        Ok(0)
    })
}
fn dispatch(pid: u32, f: Frame, fs: &mut Fs, c: &mut Console) -> Sys {
    let mask = rights::mask(pid);
    rights::authorize(mask, f)?;
    // The file dispatcher temporarily detaches the calling App. Never let
    // it mutate a namespace behind its own outstanding picker pin.
    if matches!(f.rax, SYS_UNLINK | SYS_RENAME | SYS_REDIRECT | SYS_LINUX_EXEC)
        || (f.rax == SYS_OPEN && f.rdx & O_WRITE != 0)
    {
        if with(|s| s.procs[pid].resources.app.as_ref().unwrap().reservation.is_some()) {
            return Err(EBUSY);
        }
    }
    if matches!(
        f.rax,
        SYS_SPOOL | SYS_OPEN | SYS_UNLINK | SYS_RENAME | SYS_REDIRECT | SYS_EXEC | SYS_LINUX_EXEC | SYS_DIRECTORY
    ) && with(|s| s.procs[pid].resources.app.as_ref().unwrap().doc.is_some())
    {
        return Err(EBUSY);
    }
    if matches!(f.rax, SYS_EXEC | SYS_LINUX_EXEC)
        && (pid == crate::video::OWNER.load(core::sync::atomic::Ordering::Relaxed)
            || with(|s| {
                s.procs[pid]
                    .resources
                    .app
                    .as_ref()
                    .unwrap()
                    .window
                    .is_some()
            }))
    {
        return Err(EBUSY);
    }
    // While the editor holds a cursor, defer namespace changes and new
    // leases. Existing descriptors were checked at entry. A private download
    // may still publish a different file (checked by canonical name).
    if c.editing.is_some()
        && matches!(
            f.rax,
            SYS_OPEN
                | SYS_UNLINK
                | SYS_RENAME
                | SYS_DIRECTORY
                | SYS_REDIRECT
                | SYS_MAINT
                | SYS_SPAWN
                | SYS_LIMIT
                | SYS_EXEC
                | SYS_PREPARE
                | SYS_LINUX_PREPARE
                | SYS_LINUX_EXEC
                | SYS_GROUP
        )
    {
        return Err(BLOCKED);
    }
    match f.rax {
        SYS_PCM => pcm_request(pid, f),
        SYS_WAIT_ANY => events::wait_any(pid, f, c),
        SYS_WAIT_CANCEL => events::cancel(pid, f),
        SYS_GUI => gui::dispatch(pid, f, fs, c),
        SYS_EXIT => {
            with(|s| s.finish(pid, f.rdi as u8));
            Ok(0)
        }
        SYS_PID => Ok(pid as u64),
        SYS_TIME => Ok(idle::now() * TICK_MS),
        SYS_REALTIME => platform::realtime(),
        SYS_RANDOM => platform::random(pid, f.rdi, f.rsi),
        SYS_CLOCK_CTL => platform::control(f.rdi, f.rsi),
        SYS_SLEEP => {
            let ticks = f.rdi.clamp(1, 86_400_000).div_ceil(TICK_MS);
            with(|s| s.procs[pid].task.state = State::Sleep(idle::now() + ticks));
            Ok(0)
        }
        SYS_WAIT => {
            let child = u32::try_from(f.rdi).map_err(|_| ECHILD)?;
            with(|s| match s.wait(pid, child).map_err(|_| ECHILD)? {
                Some(e) => Ok(e.code as u64),
                None => {
                    s.procs[pid].task.state = State::Wait(child);
                    Ok(0)
                }
            })
        }
        SYS_PREPARE | SYS_LINUX_PREPARE | SYS_LINUX_EXEC => jobs::prepare(pid, f, fs, c),
        SYS_SEED => jobs::seed(pid, f),
        SYS_SPOOL => files::spool(pid, f, fs, c),
        SYS_NET if f.rdi == 0 => {
            let mut out = [0; 176];
            for (dest, val) in out
                .as_chunks_mut::<8>()
                .0
                .iter_mut()
                .zip(crate::net::status())
            {
                dest.copy_from_slice(&val.to_le_bytes());
            }
            output(pid, f.rsi, &out)?;
            Ok(0)
        }
        SYS_NET => crate::net::config(f),
        SYS_SOCKET => {
            let result = with(|s| s.procs[pid].resources.app.as_mut().unwrap().files.socket(f));
            if result == Err(ENOMEM) {
                crate::net::allocation_failed();
            }
            result
        }
        SYS_CONNECT => jobs::connect(pid, f),
        SYS_REDIRECT => jobs::redirect(pid, f, fs),
        SYS_DIRECTORY => jobs::directory(pid, f, fs),
        SYS_GROUP => jobs::control(pid, u32::try_from(f.rdi).map_err(|_| EINVAL)?, f.rsi, c),
        SYS_CHECK => jobs::observe(pid, f),
        SYS_TTY => jobs::tty(pid, f, c),
        SYS_INFO => jobs::info(pid, f, fs),
        SYS_MAINT => {
            if pid != c.root || c.pty.is_some() {
                return Err(EBUSY);
            }
            let mut line = [0; 512];
            let line = line.get_mut(..f.rsi as usize).ok_or(EINVAL)?;
            input(pid, f.rdi, line)?;
            if let Some(path) = line.strip_prefix(b"edit ") {
                let path = path.trim_ascii_start();
                if let Ok((id, _, _)) = fs.metadata(path) {
                    if files::leased(id, true) {
                        return Err(EBUSY);
                    }
                }
                c.editing = Some(fs.destination(path).map_err(errno)?);
            } else if !matches!(&*line, b"cpu" | b"hw" | b"hw full") && with(|s| s.external != 1) {
                return Err(EBUSY);
            }
            let result = c.maintenance(fs, line);
            c.editing = None;
            with(Scheduler::notify_io);
            result.map_err(errno)?;
            Ok(0)
        }
        SYS_PAGES => pages(pid, f.rdi as i64),
        SYS_RIGHTS => Ok(mask),
        SYS_LIMIT | SYS_SPAWN | SYS_EXEC => {
            let mut args = [0; elf::ARG_BYTES];
            let args = args.get_mut(..f.rsi as usize).ok_or(E2BIG)?;
            input(pid, f.rdi, args)?;
            rights::executable(pid, args)?;
            if f.rax == SYS_LIMIT {
                rights::limited(pid, f, args, fs)
            } else if f.rax == SYS_SPAWN {
                spawn(fs, pid, args).map(u64::from).map_err(errno)
            } else {
                replace(fs, pid, args, elf::DEFAULT_ENV, false).map(|_| 0).map_err(errno)
            }
        }
        _ => {
            // A disk checkpoint can run other tasks but cannot complete a
            // queued syscall. This process stays blocked until we return.
            let op = FileOp::decode(f)?;
            file_dispatch(pid, op, fs, c)
        }
    }
}

fn file_dispatch(pid: u32, op: FileOp, fs: &mut Fs, c: &mut Console) -> Sys {
    let mut app = with(|s| s.procs[pid].resources.app.take().unwrap());
    let result = app.files.dispatch(pid, op, fs, c);
    with(|s| s.procs[pid].resources.app = Some(app));
    result
}

// One pending operation per iteration, then a round-robin turn.
pub(crate) fn editor_step(fs: &mut Fs, c: &mut Console) -> bool {
    if crate::net::poll() {
        with(Scheduler::notify_io);
    }
    reap_spools(fs, c);
    request(fs, c);
    run_one() || with(|s| s.requests.head != 0)
}

fn request(fs: &mut Fs, c: &mut Console) -> bool {
    let Some((pid, f)) = with(|s| {
        let pid = s.requests.pop(&mut s.procs)?;
        Some((pid, s.procs[pid].task.ctx.regs))
    }) else {
        return false;
    };
    let previous = fs.cwd_id();
    fs.switch_cwd(with(|s| s.procs[pid].resources.app.as_ref().unwrap().cwd));
    let pty = with(|s| s.procs[pid].resources.app.as_ref().unwrap().pty.clone());
    if let Some(p) = &pty {
        p.borrow_mut().swap(c);
        c.pty = pty.clone();
    }
    let linux = with(|s| s.procs[pid].resources.space.linux());
    let result = if linux {
        linux::dispatch(pid, f, fs, c)
    } else {
        dispatch(pid, f, fs, c)
    };
    if let Some(p) = pty {
        c.pty = None;
        p.borrow_mut().swap(c);
    }
    fs.switch_cwd(previous);
    with(|s| {
        if s.procs.get(pid).is_none() {
            return;
        }
        let t = &mut s.procs[pid].task;
        if !linux && f.rax == SYS_WAIT_ANY && result == Err(events::RESCHEDULE) {
            // Terminal line discipline has more input but exhausted its slice.
            // Requeue the saved frame at the tail, without returning to user.
            t.state = State::Request;
        } else if result == Err(BLOCKED) {
            t.state = State::Park;
        } else {
            if t.state == State::Request {
                t.state = State::Ready
            }
            t.ctx.regs.rax = result.unwrap_or_else(u64::wrapping_neg);
        }
        // A compute-bound guest can consume an entire 10ms tick. Don't
        // make the compositor pay one tick for every single row/event
        // syscall. Bound the interactive burst and retain IRQ preemption.
        if crate::video::active()
            && t.state == State::Ready
            && !t.stopped
            && !linux
            && (f.rax == SYS_GUI
                || pid == crate::video::OWNER.load(core::sync::atomic::Ordering::Relaxed))
            && s.gui_burst < 48
        {
            s.gui_burst += 1;
            s.ready.push_front(&mut s.procs, pid);
        } else {
            if t.state == State::Ready {
                s.gui_burst = 0;
            }
            s.enqueue(pid);
        }
        let changed = if linux { linux::io_change(f.rax) }
            else { matches!(f.rax, SYS_READ | SYS_WRITE | SYS_CLOSE | SYS_REDIRECT) };
        if changed
            && result != Err(BLOCKED)
        {
            s.notify_io()
        }
    });
    result != Err(BLOCKED)
}

pub fn run(fs: &mut Fs, c: &mut Console, line: &[u8]) -> Result<(u32, u8)> {
    let mut args = [0; elf::ARG_BYTES];
    let mut n = 0;
    for word in line
        .split(u8::is_ascii_whitespace)
        .filter(|w| !w.is_empty())
    {
        let end = n + word.len();
        if end >= args.len() {
            return Err(elf::ARGS);
        }
        args[n..end].copy_from_slice(word);
        n = end + 1;
    }
    let pid = spawn(fs, SHELL, &args[..n]).map_err(|e| {
        if e == crate::fs::MISSING {
            "program not found"
        } else {
            e
        }
    })?;
    let interactive = line == b"/bin/sh";
    c.root = pid;
    c.give(pid, true);
    let mut code = None;
    let mut notified = None;
    while with(|s| s.external != 0) {
        crate::usb::poll();
        if crate::net::poll() {
            with(Scheduler::notify_io);
        }
        gui::service(c);
        if let Some(generation) = idle::pending_generation() {
            if !crate::video::active() && (!interactive || c.foreground != pid) && c.foreground != 0
            {
                if let Some(key) = idle::group_key() {
                    if interactive {
                        let _ = jobs::control(pid, c.foreground, if key == 26 { 3 } else { 5 }, c);
                    } else {
                        terminate_all();
                        code = Some(130);
                        break;
                    }
                }
            }
            // Typeahead can sit here for seconds while the foreground job
            // waits on an unrelated pipe. Deliver each arrival only once.
            if notified != Some(generation) {
                notified = Some(generation);
                with(Scheduler::notify_io);
            }
        }
        reap_spools(fs, c);
        request(fs, c);
        poll_file(fs);
        if !run_one() && with(|s| s.requests.head == 0) {
            service(u64::MAX, None, true);
        }
        if code.is_none() && !active(pid) {
            code = wait(pid)?.map(|e| e.code);
            if interactive {
                terminate_all();
                break;
            }
        }
    }
    reap_spools(fs, c);
    gui::service(c);
    c.give(0, false);
    c.root = 0;
    Ok((pid, code.ok_or("lost process status")?))
}
// A process may die in a fault or group operation. Do disk I/O only
// after releasing the scheduler borrow, before the next request.
fn reap_spools(fs: &mut Fs, c: &mut Console) {
    if with(|s| core::mem::take(&mut s.reap_spools)) && fs.reap_spools(active).is_err() {
        c.app_write(b"temporary storage cleanup failed; remount required\n");
    }
}
fn terminate_all() {
    with(|s| {
        let mut id = s.procs.first;
        while id != 0 {
            let next = s.procs[id].order.next;
            if s.procs[id].resources.app.is_some() {
                s.finish(id, 130);
                let _ = s.wait(SHELL, id);
            }
            id = next;
        }
    });
}
pub fn group(pid: u32) -> u32 {
    with(|s| s.procs[pid].pgid)
}
