use super::*;

// Park retains only the saved frame. The supervisor serializes source
// transitions and registration; no guest pointer survives as a borrow.
pub(in crate::tasks) fn io_deadline(f: Frame) -> u64 {
    if f.vector == 129 { return u64::MAX; }
    match f.rax {
        SYS_WAIT_ANY => f.rdx,
        SYS_SOCKET if f.rdi == 3 => f.r10,
        SYS_GUI if matches!(f.rdi, 3 | 21) => f.r8,
        _ => u64::MAX,
    }
}

pub(super) const RESCHEDULE: u64 = u64::MAX;

pub(super) fn wait_any(pid: u32, f: Frame, c: &mut Console) -> Sys {
    if !matches!(f.r10, 0 | WAIT_VERSION) || f.r8 != 0 {
        return Err(EINVAL);
    }
    if f.rsi > WAIT_MAX {
        return Err(E2BIG);
    }
    let mut bytes = [0; WAIT_MAX as usize * 8];
    let entries = &mut bytes[..f.rsi as usize * 8];
    if !entries.is_empty() {
        input(pid, f.rdi, entries)?;
    }
    // Check ownership and all source types before touching the line
    // discipline. Never recursively borrow Scheduler through Console::owns.
    let (mut mask, terminal) = with(|s| {
        let mut mask = 0;
        let mut terminal = 0u64;
        for (i, entry) in entries.chunks_exact(8).enumerate() {
            let fd = u32::from_le_bytes(entry[..4].try_into().unwrap()) as u64;
            let event = u32::from_le_bytes(entry[4..].try_into().unwrap()) as u64;
            let ready = match event {
                WAIT_PCM if fd == 0 && f.r10 == WAIT_VERSION => s.pcm.ready(pid, idle::now())?,
                WAIT_GUI if fd == 0 => gui::pending(s, pid)?,
                WAIT_CHILD if fd == 0 => s.procs[pid].unread != 0,
                WAIT_CHILD => {
                    let child = fd as u32;
                    if s.pending.has_exit(child, Some(pid)) {
                        true
                    } else if s.procs.get(child).is_some_and(|p| p.parent == pid) {
                        false
                    } else {
                        return Err(ECHILD);
                    }
                }
                WAIT_READ | WAIT_WRITE => {
                    let app = s.procs[pid].resources.app.as_ref().unwrap();
                    if f.r10 == WAIT_VERSION && event == WAIT_READ && app.files.tty_input(fd) {
                        terminal |= 1 << i;
                        continue;
                    }
                    app.files.ready(fd, event)?
                }
                _ => return Err(EINVAL),
            };
            mask |= (ready as u64) << i;
        }
        Ok((mask, terminal))
    })?;
    if terminal != 0 {
        if !c.owns(pid) {
            return Err(EIO);
        }
        match c.tty_ready().map_err(errno)? {
            Some(true) => mask |= terminal,
            None if mask == 0 && idle::now() * TICK_MS < f.rdx => return Err(RESCHEDULE),
            _ => (),
        }
    }
    if mask == 0 && idle::now() * TICK_MS < f.rdx {
        Err(BLOCKED)
    } else {
        Ok(mask)
    }
}

// Request (including a retry after notify_io) and Park both have a saved
// frame and no running user context. Unlink before overwriting either state.
pub(super) fn cancel(pid: u32, f: Frame) -> Sys {
    let child = u32::try_from(f.rdi).map_err(|_| ECHILD)?;
    with(|s| {
        let p = s.procs.get(child).filter(|p| p.parent == pid).ok_or(ECHILD)?;
        let t = &p.task;
        if p.resources.space.linux() || !matches!(t.state, State::Request | State::Park)
            || t.ctx.regs.rax != SYS_WAIT_ANY
            || t.ctx.regs.r10 != WAIT_VERSION
            || t.ctx.regs.r8 != 0
        {
            return Err(EAGAIN);
        }
        s.unlink(child);
        let t = &mut s.procs[child].task;
        t.ctx.regs.rax = EINTR.wrapping_neg();
        t.state = State::Ready;
        s.enqueue(child);
        Ok(0)
    })
}
