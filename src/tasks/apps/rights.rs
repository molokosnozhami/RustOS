//! A scoped grant holds a namespace lease on a resolved RustFS object.
//! RustFS can recycle a sector only after unlink. Every reference lives in
//! an App (including stopped children), so the last exit releases the pin.
use super::*;

const FULL: u64 = CAP_FS | CAP_WRITE | CAP_NET | CAP_DEVICE | CAP_CLIP | CAP_ADMIN;
const SCOPED: u64 = CAP_FILE | CAP_DIR;

#[derive(Clone, Copy)]
pub(super) struct Rights {
    pub mask: u64,
    pub object: u64,
    pub raster: bool,
    path: [u8; 512],
    len: usize,
}

pub(super) fn canonical(p: &[u8]) -> bool {
    p == b"/" || (p.starts_with(b"/") && !p.contains(&0)
        && p[1..].split(|&b| b == b'/').all(|c| !matches!(c, b"" | b"." | b"..")))
}
impl Rights {
    pub const NETWORK_WORKER: Self = Self { mask: CAP_NET | CAP_NOEXEC, ..Self::ROOT };
    pub const RASTER_WORKER: Self = Self { mask: CAP_NOEXEC, raster: true, ..Self::ROOT };
    pub const ROOT: Self = Self { mask: FULL, object: 0, raster: false, path: [0; 512], len: 0 };

    pub fn path(&self, p: &[u8], write: bool) -> Sys<()> {
        if write && self.mask & CAP_WRITE == 0 {
            return Err(EACCES);
        }
        if self.mask & CAP_FS != 0 {
            return Ok(());
        }
        let base = &self.path[..self.len];
        if self.len != 0 && canonical(p) && (p == base ||
            (self.mask & CAP_DIR != 0 && (base == b"/" ||
             p.strip_prefix(base).is_some_and(|tail| tail.starts_with(b"/"))))) {
            Ok(())
        } else { Err(EACCES) }
    }

    fn narrow(&self, pid: u32, f: Frame, fs: &mut Fs) -> Sys<Self> {
        let mask = f.rdx;
        let mut available = self.mask | SCOPED | CAP_NOEXEC;
        if self.mask & CAP_ADMIN != 0 {
            available |= CAP_TASK | CAP_BROWSER | CAP_PCM;
        }
        if self.mask & (CAP_FS | CAP_WRITE) == CAP_FS | CAP_WRITE {
            available |= CAP_CREATE | CAP_DELETE;
        }
        if self.mask & CAP_WRITE != 0 {
            available |= CAP_REPLACE;
        }
        if mask & !available != 0 || (mask & CAP_ADMIN != 0 && mask != FULL) {
            return Err(EACCES);
        }
        if mask & CAP_BROWSER != 0 && mask & !(CAP_BROWSER | CAP_FILE | CAP_CLIP) != 0 {
            return Err(EINVAL);
        }
        if (mask & CAP_REPLACE != 0 && mask & CAP_FILE == 0)
            || (mask & (CAP_CREATE | CAP_DELETE) != 0 && mask & CAP_DIR == 0)
            || (mask & CAP_CREATE != 0 && mask & CAP_WRITE == 0)
        {
            return Err(EINVAL);
        }
        let mut grant = Self { mask, ..Self::ROOT };
        if mask & SCOPED == 0 {
            if f.r8 != 0 || (mask & CAP_WRITE != 0 && mask & CAP_FS == 0) {
                return Err(EINVAL);
            }
            return Ok(grant)
        }
        if mask & SCOPED == SCOPED || mask & CAP_FS != 0 {
            return Err(EINVAL);
        }
        grant.len = f.r8 as usize;
        let path = grant.path.get_mut(..grant.len).ok_or(EINVAL)?;
        input(pid, f.r10, path)?;
        if !canonical(path) || core::str::from_utf8(path).is_err() {
            return Err(EINVAL);
        }
        if self.mask & CAP_FILE != 0 && mask & CAP_DIR != 0 {
            return Err(EACCES);
        }
        self.path(path, mask & CAP_WRITE != 0)?;
        let mut system = crate::install::for_path(fs, path).map_err(errno)?;
        let (id, _, dir) = system.as_mut().unwrap_or(fs).metadata(path).map_err(errno)?;
        let object = if system.is_some() { id | 1 << 63 } else { id };
        if self.mask & CAP_FILE != 0 && self.object != object {
            return Err(EACCES);
        }
        if !dir && system.is_none() && files::leased(id, false) {
            return Err(EBUSY);
        }
        grant.object = object;
        if dir != (mask & CAP_DIR != 0) {
            return Err(if dir { EISDIR } else { ENOTDIR });
        }
        Ok(grant)
    }
}

pub(super) fn mask(pid: u32) -> u64 {
    with(|s| s.procs[pid].resources.app.as_ref().unwrap().files.rights.mask)
}

pub(super) fn current(pid: u32) -> Rights {
    with(|s| s.procs[pid].resources.app.as_ref().unwrap().files.rights)
}

// A restricted caller can execute installed programs, not inspect arbitrary
// files through the loader's diagnostics. Apply to prepare and exec too.
pub(super) fn executable(pid: u32, args: &[u8]) -> Sys<()> {
    if mask(pid) & CAP_FS != 0 {
        return Ok(());
    }
    let cmd = args.split(|&v| v == 0).next().unwrap();
    let name = cmd.strip_prefix(b"/bin/").unwrap_or(cmd);
    if name.contains(&b'/') || matches!(name, b"" | b"." | b"..") {
        return Err(EACCES);
    }
    Ok(())
}

pub(super) fn limited(pid: u32, f: Frame, args: &[u8], fs: &mut Fs) -> Sys {
    let grant = current(pid).narrow(pid, f, fs)?;
    start(fs, pid, args, elf::DEFAULT_ENV, None, Some(grant))
        .map(u64::from)
        .map_err(errno)
}

pub(super) fn authorize(mask: u64, f: Frame) -> Sys<()> {
    if mask & (CAP_NOEXEC | CAP_BROWSER) != 0 && matches!(f.rax, SYS_LINUX_PREPARE | SYS_LINUX_EXEC) {
        return Err(EACCES);
    }
    if mask & CAP_NOEXEC != 0 && matches!(f.rax, SYS_PREPARE | SYS_LIMIT | SYS_EXEC | SYS_SPAWN) {
        return Err(EACCES);
    }
    if mask & CAP_BROWSER != 0 {
        // This profile cannot run arbitrary ELFs or inherit its bookmark,
        // clipboard or local-file grants into even a trusted helper.
        if matches!(f.rax, SYS_LIMIT | SYS_EXEC | SYS_SPAWN)
            || (f.rax == SYS_PREPARE && f.r8 < u64::MAX - 1)
        {
            return Err(EACCES);
        }
    }
    if mask == FULL {
        return Ok(());
    }
    let required = match f.rax {
        SYS_INFO if matches!(f.rdi, 0 | 2) => CAP_TASK,
        SYS_MAINT | SYS_INFO | SYS_CLOCK_CTL => CAP_ADMIN,
        SYS_TTY => CAP_DEVICE,
        SYS_PCM => CAP_PCM,
        SYS_NET if f.rdi != 0 => CAP_ADMIN,
        SYS_SOCKET | SYS_NET => CAP_NET,
        SYS_GETCWD => CAP_FS,
        SYS_UNLINK if mask & CAP_DIR != 0 => CAP_DELETE,
        SYS_SPOOL if matches!(f.rdi, 0 | 3) && mask & CAP_BROWSER != 0 => CAP_BROWSER,
        SYS_SPOOL if matches!(f.rdi, 0 | 3) && mask & CAP_FS == 0 => CAP_NET | CAP_CLIP,
        SYS_SPOOL | SYS_UNLINK | SYS_RENAME => CAP_FS | CAP_WRITE,
        SYS_DIRECTORY if f.rdx == 0 => CAP_FS,
        SYS_DIRECTORY => CAP_FS | CAP_WRITE,
        SYS_GUI => match f.rdi {
            20..=22 | 25 | 30..=36 => 0,
            23 | 24 => CAP_CLIP,
            26 => CAP_TASK,
            62 if mask & CAP_BROWSER != 0 => CAP_BROWSER,
            62 => CAP_NET | CAP_CLIP,
            63 => CAP_BROWSER,
            64 => CAP_PCM,
            _ => CAP_ADMIN,
        },
        _ => 0,
    };
    if required & !mask != 0 { Err(EACCES) } else { Ok(()) }
}

// The user can submit aliases through a different process. Compare
// resolved object IDs, not user strings. Immutable system IDs carry bit 63.
pub(super) fn unpinned(id: u64) -> Sys<()> {
    let busy = with(|s| {
        let mut busy = false;
        s.procs.visit_mut(|p| {
            if let Some(app) = &p.resources.app {
                busy |= app.files.rights.object == id
                    || app.reservation.as_ref().is_some_and(|r| r.id == id || r.parent == id);
            }
        });
        busy
    });
    if busy { Err(EBUSY) } else { Ok(()) }
}
