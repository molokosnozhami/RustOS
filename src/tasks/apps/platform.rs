//! Only the BSP supervisor services application requests, including CMOS
//! port access and trust transitions. No RTC contents are written.
use super::*;
use core::{
    arch::x86_64::{__cpuid, _rdrand64_step},
    sync::atomic::{AtomicU64, Ordering::Relaxed},
};
mod calendar;

fn reg(index: u8) -> u8 {
    unsafe {
        crate::outb(0x70, index);
        crate::inb(0x71)
    }
}

fn rtc() -> Sys<calendar::Reading> {
    // Don't combine two dates across an RTC update. Bounded even on a
    // missing device, a flat battery, or a stuck update-in-progress bit.
    let mut previous = None;
    for _ in 0..4 {
        for _ in 0..1024 {
            if reg(10) & 128 == 0 {
                break;
            }
            core::hint::spin_loop();
        }
        if reg(13) & 128 == 0 {
            return Err(ENODEV);
        }
        if reg(10) & 128 != 0 {
            return Err(EIO);
        }
        let row = [11, 0x32, 9, 8, 7, 4, 2, 0].map(reg);
        if reg(10) & 128 == 0 && previous == Some(row) {
            return calendar::decode(row).ok_or(EIO);
        }
        previous = Some(row);
    }
    Err(EIO)
}

// Volatile approval, never restored from an image. Detect jumps against
// uptime rather than accepting a new RTC baseline after each reading.
static BASE: AtomicU64 = AtomicU64::new(0);
static START: AtomicU64 = AtomicU64::new(0);
static LAST: AtomicU64 = AtomicU64::new(0);

static OFFSET: AtomicU64 = AtomicU64::new(0);
static REASON: AtomicU64 = AtomicU64::new(0);

fn revoke(reason: u64) {
    BASE.store(0, Relaxed);
    REASON.store(reason, Relaxed);
}

fn sample() -> Sys<calendar::Reading> {
    let raw = rtc().inspect_err(|_| revoke(3))?;
    let reading = calendar::corrected(raw.unix, OFFSET.load(Relaxed) as i64)
        .ok_or(EIO).inspect_err(|_| revoke(3))?;
    let base = BASE.load(Relaxed);
    if base != 0 {
        let elapsed = (idle::now() - START.load(Relaxed)) * TICK_MS / 1000;
        if !calendar::consistent(base, LAST.load(Relaxed), elapsed, reading.unix) {
            revoke(2);
        } else {
            LAST.store(reading.unix, Relaxed);
        }
    }
    Ok(reading)
}

pub(super) fn realtime() -> Sys {
    if BASE.load(Relaxed) == 0 {
        return Err(EACCES);
    }
    let reading = sample()?;
    if BASE.load(Relaxed) == 0 {
        return Err(EACCES);
    }
    Ok(reading.unix)
}

pub(super) fn control(op: u64, arg: u64) -> Sys {
    match op {
        0 => Ok(sample()?.display),
        1 => {
            BASE.store(0, Relaxed);
            let reading = sample()?;
            START.store(idle::now(), Relaxed);
            LAST.store(reading.unix, Relaxed);
            BASE.store(reading.unix, Relaxed);
            Ok(reading.display)
        }
        2 => {
            revoke(1);
            Ok(0)
        }
        3 => {
            // Correct this boot only; never write CMOS or confer trust.
            revoke(4);
            let requested = calendar::manual(arg).ok_or(EINVAL)?;
            let raw = rtc()?;
            OFFSET.store(requested.unix.wrapping_sub(raw.unix), Relaxed);
            Ok(requested.display)
        }
        4 => {
            let adjusted = OFFSET.load(Relaxed) != 0;
            Ok(REASON.load(Relaxed) | ((adjusted as u64) << 8))
        }
        _ => Err(EINVAL),
    }
}

pub(super) fn random(pid: u32, dst: u64, n: u64) -> Sys {
    let mut buf = [0u8; 256];
    let data = buf.get_mut(..n as usize).ok_or(EINVAL)?;
    if data.is_empty() {
        return Ok(0);
    }
    check(pid, dst, n, true)?;
    if __cpuid(1).ecx & (1 << 30) == 0 {
        return Err(ENODEV);
    }
    for chunk in data.chunks_mut(8) {
        let mut word = 0;
        // SAFETY: RDRAND feature checked above. A cleared carry flag
        // means no output; never substitute a timer or unseeded PRNG.
        if !(0..10).any(|_| unsafe { _rdrand64_step(&mut word) == 1 }) {
            return Err(EIO);
        }
        chunk.copy_from_slice(&word.to_le_bytes()[..chunk.len()]);
    }
    output(pid, dst, data)?;
    Ok(n)
}
