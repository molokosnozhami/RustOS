//! Per-process handles index open descriptions. dup shares position.
//! Readers coexist; a writer leases the resolved inode exclusively.
use super::*;
use crate::memory::Slots;
const PATH: usize = 512;
const IO: usize = 8192;

pub(super) fn spool(pid: u32, f: Frame, fs: &mut Fs, c: &Console) -> Sys {
    if f.rdi == 3 && rights::mask(pid) & CAP_FS == 0 && !gui::download_granted(pid) {
        return Err(EACCES);
    }
    let mut storage = [0; IO];
    let data = storage.get_mut(..f.rdx as usize).ok_or(EINVAL)?;
    match f.rdi {
        0 => {
            fs.reap_spools(|owner| owner != pid).map_err(errno)?;
            with(|s| s.procs[pid].resources.app.as_mut().unwrap().spooling = false);
            Ok(0)
        }
        1 | 3 if f.rdi == 3 || !data.is_empty() => {
            if !data.is_empty() {
                input(pid, f.rsi, data)?;
            }
            // Even a failed append may already have published the spool node.
            with(|s| s.procs[pid].resources.app.as_mut().unwrap().spooling = true);
            if f.rdi == 3 {
                fs.download(pid, data)
            } else {
                fs.spool_push(pid, data)
            }
            .map_err(errno)?;
            Ok(data.len() as u64)
        }
        4 | 5 => {
            let path = Path::fetch(pid, f.rsi, f.rdx)?;
            let p = path.bytes();
            if Some(fs.destination(p).map_err(errno)?) == c.editing {
                return Err(EBUSY);
            }
            match fs.metadata(p) {
                Ok(_) if f.rdi == 5 => return Err(EEXIST),
                Ok((id, _, false)) => {
                    rights::unpinned(id)?;
                    if leased(id, true) {
                        return Err(EBUSY);
                    }
                }
                Ok(_) => return Err(EISDIR),
                Err(crate::fs::MISSING) => (),
                Err(e) => return Err(errno(e)),
            }
            fs.publish_download(pid, p).map_err(errno)?;
            with(|s| s.procs[pid].resources.app.as_mut().unwrap().spooling = false);
            Ok(0)
        }
        2 => {
            check(pid, f.rsi, f.rdx, true)?;
            let n = fs.spool_pop(pid, data).map_err(errno)?;
            output(pid, f.rsi, &data[..n])?;
            Ok(n as u64)
        }
        _ => Err(EINVAL),
    }
}

struct Path {
    data: [u8; PATH],
    n: usize,
}
impl Path {
    fn fetch(pid: u32, addr: u64, len: u64) -> Sys<Self> {
        if len == 0 || len > PATH as u64 {
            return Err(EINVAL);
        }
        let mut p = Self {
            data: [0; PATH],
            n: len as usize,
        };
        input(pid, addr, &mut p.data[..p.n])?;
        if p.bytes().contains(&0) || core::str::from_utf8(p.bytes()).is_err() {
            return Err(EINVAL);
        }
        Ok(p)
    }
    fn bytes(&self) -> &[u8] {
        &self.data[..self.n]
    }
}
struct File {
    system: bool,
    cwd: u64,
    id: u64,
    path: Path,
    cursor: FileCursor,
    pos: usize,
    flags: u64,
}
impl File {
    fn read(&mut self, fs: &mut Fs, buf: &mut [u8]) -> Sys<usize> {
        if self.flags & O_READ == 0 {
            return Err(EBADF);
        }
        let mut system = if self.system {
            Some(crate::install::system(&fs.disk).map_err(errno)?)
        } else {
            None
        };
        let fs = system.as_mut().unwrap_or(fs);
        let mut n = 0;
        while n < buf.len() && self.pos < self.cursor.len {
            let part = match self.cursor.chunk(fs, self.pos) {
                Ok(b) => b,
                Err(_) if n != 0 => break,
                Err(e) => return Err(errno(e)),
            };
            let take = (buf.len() - n).min(part.len());
            buf[n..n + take].copy_from_slice(&part[..take]);
            n += take;
            self.pos += take;
        }
        Ok(n)
    }
    fn write(&mut self, fs: &mut Fs, data: &[u8]) -> Sys<usize> {
        if self.flags & O_WRITE == 0 {
            return Err(EBADF);
        }
        if data.is_empty() {
            return Ok(0);
        }
        if self.flags & O_APPEND != 0 {
            self.pos = self.cursor.len
        }
        // Short write at the old EOF: each successful call is one journal batch.
        let path = self.path.bytes();
        let n = data.len().min(4096);
        let n = if self.pos == self.cursor.len {
            fs.append(path, &data[..n]).map_err(errno)?;
            n
        } else {
            let count = n.min(self.cursor.len - self.pos);
            fs.patch(path, self.pos, &data[..count]).map_err(errno)?;
            count
        };
        self.cursor = fs.open_cursor(path).map_err(errno)?;
        self.pos += n;
        Ok(n)
    }
    fn seek(&mut self, offset: i64, origin: u64) -> Sys {
        let base = match origin {
            0 => 0,
            1 => self.pos,
            2 => self.cursor.len,
            _ => return Err(EINVAL),
        };
        let next = base
            .checked_add_signed(offset as isize)
            .filter(|p| *p <= self.cursor.len)
            .ok_or(EINVAL)?;
        if next > self.pos {
            self.cursor.remember();
        }
        self.pos = next;
        Ok(self.pos as u64)
    }
}

use crate::memory::Shared;
const CAP: usize = 4096;
struct Ring {
    bytes: [u8; CAP],
    head: usize,
    len: usize,
    reader: bool,
    writer: bool,
}
struct End {
    ring: Shared<Ring>,
    read: bool,
}
impl Drop for End {
    fn drop(&mut self) {
        let mut r = self.ring.borrow_mut();
        if self.read {
            r.reader = false
        } else {
            r.writer = false
        }
    }
}
impl End {
    fn transfer(&self, buf: &mut [u8], read: bool) -> Sys<usize> {
        if self.read != read {
            return Err(EBADF);
        }
        if buf.is_empty() {
            return Ok(0);
        }
        let mut r = self.ring.borrow_mut();
        let n = buf.len().min(if read { r.len } else { CAP - r.len });
        if !read && !r.reader {
            return Err(EPIPE);
        }
        if n == 0 && (!read || r.writer) {
            return Err(BLOCKED);
        }
        let start = if read { r.head } else { (r.head + r.len) % CAP };
        let first = n.min(CAP - start);
        if read {
            buf[..first].copy_from_slice(&r.bytes[start..start + first]);
            buf[first..n].copy_from_slice(&r.bytes[..n - first]);
            r.head = (start + n) % CAP;
            r.len -= n;
        } else {
            r.bytes[start..start + first].copy_from_slice(&buf[..first]);
            r.bytes[..n - first].copy_from_slice(&buf[first..n]);
            r.len += n;
        }
        Ok(n)
    }
}
#[derive(Clone)]
enum Handle {
    Socket(Shared<crate::net::Socket>),
    Terminal(u8),
    Diagnostic, // filtered write-only COM1; no terminal input, control or PTY
    Disk(Shared<File>),
    Pipe(Shared<End>),
}
pub(super) struct Files {
    pub rights: rights::Rights,
    slots: Slots<Handle, 120>,
}
impl Files {
    pub(super) fn tty_input(&self, fd: u64) -> bool {
        matches!(self.handle(fd), Ok(Handle::Terminal(0)))
    }
    pub(super) fn ready(&self, fd: u64, event: u64) -> Sys<bool> {
        match self.handle(fd)? {
            Handle::Pipe(end) => {
                let end = end.borrow();
                if end.read != (event == WAIT_READ) {
                    return Err(EBADF);
                }
                let ring = end.ring.borrow();
                Ok(if end.read {
                    ring.len != 0 || !ring.writer
                } else {
                    ring.len != CAP || !ring.reader
                })
            }
            Handle::Socket(sock) => match sock.borrow().readable_or_writable(event) {
                Err(EAGAIN) => Ok(false),
                result => result.map(|_| true),
            },
            _ => Err(EINVAL),
        }
    }
    pub fn socket(&mut self, f: Frame) -> Sys {
        if matches!(f.rdi, 0 | 6) {
            let slot = self.slots.reserve().map_err(errno)?;
            let sock = Shared::try_new_with(errno, || {
                if f.rdi == 0 {
                    crate::net::Socket::new(f.rsi)
                } else {
                    let Handle::Socket(s) = self.handle(f.rsi)? else {
                        return Err(EBADF);
                    };
                    s.borrow_mut().accept()
                }
            })?;
            return Ok(self.slots.insert(slot, Handle::Socket(sock)) as u64);
        }
        let Handle::Socket(s) = self.handle(f.rsi)? else {
            return Err(EBADF);
        };
        s.borrow().control(f)
    }
    pub fn limited(rights: rights::Rights) -> Self {
        Self {
            rights,
            slots: Slots::new(core::array::from_fn(|i| {
                if rights.mask & CAP_BROWSER != 0 && matches!(i, 1 | 2) {
                    Some(Handle::Diagnostic)
                } else {
                    (rights.mask & CAP_DEVICE != 0).then_some(Handle::Terminal(i as u8))
                }
            })),
        }
    }
    pub fn inherit(&self) -> Self {
        Self {
            rights: self.rights,
            slots: Slots::new(self.slots.inline.clone()),
        }
    }
    pub fn connect(&mut self, writer: &mut Self, capture: bool) -> Sys {
        let ring = Shared::new(Ring {
            bytes: [0; CAP],
            head: 0,
            len: 0,
            reader: true,
            writer: true,
        })
        .map_err(errno)?;
        let r = Shared::new(End {
            ring: ring.clone(),
            read: true,
        })
        .map_err(errno)?;
        let w = Shared::new(End { ring, read: false }).map_err(errno)?;
        // A parent collecting a child's output must retain its own stdin.
        let fd = if capture {
            let slot = self.slots.reserve().map_err(errno)?;
            self.slots.insert(slot, Handle::Pipe(r))
        } else {
            self.slots.inline[0] = Some(Handle::Pipe(r));
            0
        };
        writer.slots.inline[1] = Some(Handle::Pipe(w));
        Ok(fd as u64)
    }
    pub fn redirect(&mut self, caller: u32, fs: &mut Fs, fd: u64, p: Span, flags: u64) -> Sys {
        if fd > 2 {
            return Err(EBADF);
        }
        let h = if p.len == 0 {
            self.handle(flags)?.clone()
        } else {
            let path = Path::fetch(caller, p.addr, p.len)?;
            let slot = self.open(fs, path, flags)?;
            self.slots.remove(slot as usize)
        };
        self.slots.inline[fd as usize] = Some(h);
        Ok(0)
    }
    pub fn tty(&self, fd: u64) -> bool {
        matches!(self.handle(fd), Ok(Handle::Terminal(_)))
    }
    pub fn handles(&self) -> usize {
        self.slots.iter().count()
    }
    fn handle(&self, fd: u64) -> Sys<&Handle> {
        self.slots.get(fd as usize).ok_or(EBADF)
    }
    fn conflict(&self, id: u64, write: bool) -> bool {
        self.slots.iter().any(|h| {
            if let Handle::Disk(file) = h {
                let f = file.borrow();
                !f.system && f.id == id && (write || f.flags & O_WRITE != 0)
            } else {
                false
            }
        })
    }
    fn check_busy(&self, id: u64, write: bool) -> Sys<()> {
        if self.conflict(id, write) || leased(id, write) {
            Err(EBUSY)
        } else {
            Ok(())
        }
    }
    fn open(&mut self, fs: &mut Fs, path: Path, flags: u64) -> Sys {
        let write = flags & O_WRITE != 0;
        self.rights.path(path.bytes(), write)?;
        if flags & O_CREATE != 0 && self.rights.mask & (CAP_CREATE | CAP_FS) == 0 {
            return Err(EACCES);
        }
        if flags & !(O_READ | O_WRITE | O_APPEND | O_TRUNC | O_CREATE | O_EXCL) != 0
            || (!write && flags != O_READ)
            || (flags & O_EXCL != 0 && flags & O_CREATE == 0)
            || (flags & O_TRUNC != 0 && flags & O_APPEND != 0)
        {
            return Err(EINVAL);
        }
        let fd = self.slots.reserve().map_err(errno)?;

        let mut system = crate::install::for_path(fs, path.bytes()).map_err(errno)?;
        let immutable = system.is_some();
        if immutable && write {
            return Err(EACCES);
        }
        let fs = system.as_mut().unwrap_or(fs);
        let exists = match fs.metadata(path.bytes()) {
            Ok((id, _, dir)) => {
                let object = if immutable { id | 1 << 63 } else { id };
                if self.rights.mask & CAP_FILE != 0 && object != self.rights.object {
                    return Err(EACCES);
                }
                if dir {
                    return Err(EISDIR);
                }
                if flags & O_EXCL != 0 {
                    return Err(EEXIST);
                }
                if !immutable {
                    self.check_busy(id, write)?;
                }
                if write {
                    fs.check_writable(id).map_err(errno)?
                }
                true
            }
            Err(crate::fs::MISSING) if flags & O_CREATE != 0 => false,
            Err(e) => return Err(errno(e)),
        };
        let cursor = fs.open_cursor(path.bytes()).map_err(errno)?;
        let storage = Shared::new(File {
            system: immutable,
            cwd: fs.cwd_id(),
            id: 0,
            path,
            cursor,
            pos: 0,
            flags,
        })
        .map_err(errno)?;
        let mut file = storage.borrow_mut();
        if !exists || flags & O_TRUNC != 0 {
            fs.write(file.path.bytes(), &[]).map_err(errno)?;
            file.cursor = fs.open_cursor(file.path.bytes()).map_err(errno)?;
        }
        file.id = fs.metadata(file.path.bytes()).map_err(errno)?.0;
        drop(file);
        Ok(self.slots.insert(fd, Handle::Disk(storage)) as u64)
    }

    fn transfer(
        &self,
        pid: u32,
        fd: u64,
        buffer: Span,
        read: bool,
        fs: &mut Fs,
        c: &mut Console,
    ) -> Sys {
        let h = self.handle(fd)?;
        check(pid, buffer.addr, buffer.len, read)?;
        let mut storage = [0; IO];
        let buf = &mut storage[..(buffer.len as usize).min(IO)];
        if !read {
            input(pid, buffer.addr, buf)?
        }
        let n = match h {
            Handle::Socket(s) => s.borrow().io(buf, read)?,
            Handle::Pipe(end) => end.borrow().transfer(buf, read)?,
            Handle::Disk(file) if read => file.borrow_mut().read(fs, buf)?,
            Handle::Disk(file) => {
                let mut file = file.borrow_mut();
                let old = fs.cwd_id();
                fs.switch_cwd(file.cwd);
                let result = file.write(fs, buf);
                fs.switch_cwd(old);
                result?
            }
            Handle::Diagnostic if !read => {
                for &b in buf.iter().take(256) {
                    // In particular, never emit terminal escape sequences.
                    crate::machine::Serial.write_byte(match b { b'\n' | 32..=126 => b, _ => b'?' });
                }
                buf.len().min(256)
            }
            Handle::Terminal(0) if read => {
                if buf.is_empty() {
                    return Ok(0);
                }
                if !c.owns(pid) {
                    return Err(EIO);
                }
                c.read_tty(buf).ok_or(BLOCKED)?.map_err(errno)?
            }
            Handle::Terminal(1 | 2) if !read => {
                if buf.is_empty() {
                    return Ok(0);
                }
                if let Some(p) = &c.pty {
                    let n = p.borrow_mut().send(buf);
                    return if n == 0 { Err(BLOCKED) } else { Ok(n as u64) };
                }
                c.app_write(buf);
                buf.len()
            }
            _ => return Err(EBADF),
        };
        if read {
            output(pid, buffer.addr, &buf[..n])?
        }
        Ok(n as u64)
    }
    fn namespace(&self, pid: u32, src: Span, action: Action, fs: &mut Fs) -> Sys {
        let path = Path::fetch(pid, src.addr, src.len)?;
        let p = path.bytes();
        // Destructive operations are independently gated by authorize().
        self.rights.path(p, false)?;
        if matches!(action, Action::List(..)) && self.rights.mask & CAP_FILE != 0 {
            return Err(EACCES);
        }
        let mut system = crate::install::for_path(fs, p).map_err(errno)?;
        let immutable = system.is_some();
        if immutable && matches!(action, Action::Modify(..)) {
            return Err(EACCES);
        }
        let fs = system.as_mut().unwrap_or(fs);
        let (id, size, dir) = fs.metadata(p).map_err(errno)?;
        let id = if immutable { id | 1 << 63 } else { id };
        if self.rights.mask & CAP_FILE != 0 && id != self.rights.object {
            return Err(EACCES);
        }
        match action {
            Action::LinuxStat(dest) => {
                linux::stat(pid, dest, id, size as u64, if dir { 0o040000 } else { 0o100000 })?;
            }
            Action::Stat(dest) => {
                let mut out = [0; 24];
                for (i, v) in [id, size as u64, dir as u64].iter().enumerate() {
                    out[i * 8..i * 8 + 8].copy_from_slice(&v.to_le_bytes());
                }
                output(pid, dest, &out)?;
            }
            Action::List(desired, dest) => {
                if !dir {
                    return Err(ENOTDIR);
                }
                check(pid, dest.addr, dest.len, true)?;
                let mut index = 0;
                let mut bytes = [0; crate::fs::NAME];
                let mut len = 0;
                fs.ls(p, |name, _, _| {
                    if index == desired {
                        len = name.len();
                        bytes[..len].copy_from_slice(name)
                    }
                    index += 1;
                })
                .map_err(errno)?;
                if len as u64 > dest.len {
                    return Err(ERANGE);
                }
                output(pid, dest.addr, &bytes[..len])?;
                return Ok(len as u64);
            }
            Action::Modify(target, no_replace) => {
                if dir {
                    return Err(EISDIR);
                }
                rights::unpinned(id)?;
                self.check_busy(id, true)?;
                if let Some(dst) = target {
                    let dest = Path::fetch(pid, dst.addr, dst.len)?;
                    match fs.metadata(dest.bytes()) {
                        Ok(_) if no_replace => return Err(EEXIST),
                        Ok((other, _, _)) => {
                            rights::unpinned(other)?;
                            self.check_busy(other, true)?;
                        }
                        Err(crate::fs::MISSING) => (),
                        Err(e) => return Err(errno(e)),
                    }
                    fs.replace_name(p, dest.bytes()).map_err(errno)?;
                } else {
                    fs.remove(p, false).map_err(errno)?
                }
            }
        }
        Ok(0)
    }
    pub fn dispatch(&mut self, pid: u32, op: FileOp, fs: &mut Fs, c: &mut Console) -> Sys {
        match op {
            FileOp::Open(path, flags) => {
                self.open(fs, Path::fetch(pid, path.addr, path.len)?, flags)
            }
            FileOp::Transfer { fd, buffer, read } => self.transfer(pid, fd, buffer, read, fs, c),
            FileOp::LinuxFstat(fd, dest) => {
                let (id, len, kind) = match self.handle(fd)? {
                    Handle::Disk(file) => {
                        let file = file.borrow();
                        let id = file.id | ((file.system as u64) << 63);
                        (id, file.cursor.len as u64, 0o100000)
                    }
                    Handle::Terminal(_) | Handle::Diagnostic => (0, 0, 0o020000),
                    Handle::Pipe(_) => (0, 0, 0o010000),
                    Handle::Socket(_) => (0, 0, 0o140000),
                };
                linux::stat(pid, dest, id, len, kind)?;
                Ok(0)
            }
            FileOp::Seek(fd, offset, origin) => match self.handle(fd)? {
                Handle::Disk(file) => file.borrow_mut().seek(offset, origin),
                _ => Err(ESPIPE),
            },
            FileOp::Close(fd) => {
                self.handle(fd)?;
                self.slots.remove(fd as usize);
                Ok(0)
            }
            FileOp::Dup(fd) => {
                let h = self.handle(fd)?.clone();
                let fd = self.slots.reserve().map_err(errno)?;
                Ok(self.slots.insert(fd, h) as u64)
            }
            FileOp::Cwd(dest) => {
                check(pid, dest.addr, dest.len, true)?;
                let mut used = 0;
                let mut error = Ok(());
                fs.pwd(|part| {
                    if error.is_err() {
                        return;
                    }
                    if part.len() as u64 > dest.len - used {
                        error = Err(ERANGE);
                        return;
                    }
                    error = output(pid, dest.addr + used, part);
                    used += part.len() as u64;
                })
                .map_err(errno)?;
                error?;
                Ok(used)
            }
            FileOp::Path(path, action) => self.namespace(pid, path, action, fs),
        }
    }
}

pub(super) fn leased(id: u64, write: bool) -> bool {
    conflicts(id, write, None)
}

pub(super) fn editor_busy(id: u64, pid: u32) -> bool {
    conflicts(id, true, Some(pid))
}

fn conflicts(id: u64, write: bool, editor: Option<u32>) -> bool {
    with(|s| {
        let mut busy = false;
        s.procs.visit_mut(|p| {
            if let Some(app) = &p.resources.app {
                let grant = &app.files.rights;
                let protected = grant.mask & (CAP_FILE | CAP_WRITE) == CAP_FILE;
                busy |= (protected && grant.object == id && write && editor != Some(p.pid))
                    || app.reservation.as_ref().is_some_and(|r| {
                        r.id == id && write && (r.editor != 0 || editor.is_none())
                    })
                    || app.files.conflict(id, write)
                    || app.doc.as_ref().is_some_and(|doc| doc.id == id)
            }
        });
        busy
    })
}
