//! MC146818-compatible fields in UTC; supported century 2000..2099.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Reading {
    pub display: u64,
    pub unix: u64,
}

// Mode, century, year, month, day, hour, minute, second.
pub(crate) fn decode([mode, century, year, month, day, hour, minute, second]: [u8; 8]) -> Option<Reading> {
    let value = |raw: u8| {
        if mode & 4 != 0 {
            Some(u64::from(raw))
        } else if raw >> 4 > 9 || raw & 15 > 9 {
            None
        } else {
            Some(u64::from(raw >> 4) * 10 + u64::from(raw & 15))
        }
    };
    if mode & 128 != 0 || value(century)? != 20 {
        return None;
    }
    let y = value(year)?;
    let m = value(month)?;
    let d = value(day)?;
    let h = if mode & 2 != 0 {
        value(hour)?
    } else {
        let h = value(hour & 127)?;
        if !(1..=12).contains(&h) {
            return None;
        }
        h % 12 + if hour & 128 == 0 { 0 } else { 12 }
    };
    let min = value(minute)?;
    let sec = value(second)?;
    let lengths = [31, 28 + u64::from(y % 4 == 0), 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    if y > 99 || !(1..=12).contains(&m) || !(1..=lengths[m as usize - 1]).contains(&d)
        || h > 23 || min > 59 || sec > 59
    {
        return None;
    }
    let days = y * 365 + y.div_ceil(4) + lengths[..m as usize - 1].iter().sum::<u64>() + d - 1;
    let unix = 946_684_800 + days * 86_400 + h * 3600 + min * 60 + sec;
    let display = [m, d, h, min, sec].into_iter().fold(2000 + y, |n, v| n * 100 + v);
    Some(Reading { display, unix })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epochs_and_modes() {
        assert_eq!(decode([2, 0x20, 0, 1, 1, 0, 0, 0]).unwrap().unix, 946_684_800);
        assert_eq!(decode([0, 0x20, 0x24, 2, 0x29, 0x12, 0, 0]).unwrap().unix, 1_709_164_800);
        assert_eq!(decode([4, 20, 24, 2, 29, 128 + 12, 0, 0]).unwrap().display, 20240229120000);
        assert_eq!(decode([6, 20, 99, 12, 31, 23, 59, 59]).unwrap().unix, 4_102_444_799);
    }

    #[test]
    fn invalid_fields() {
        for row in [
            [6, 20, 23, 2, 29, 0, 0, 0],
            [6, 20, 24, 0, 1, 0, 0, 0],
            [6, 20, 24, 1, 0, 0, 0, 0],
            [6, 20, 24, 1, 1, 24, 0, 0],
            [2, 0x20, 0x24, 1, 1, 0, 0x1a, 0],
            [6, 19, 99, 1, 1, 0, 0, 0],
            [134, 20, 24, 1, 1, 0, 0, 0],
        ] {
            assert!(decode(row).is_none());
        }
    }
}

pub(crate) fn manual(mut stamp: u64) -> Option<Reading> {
    let mut row = [6; 8];
    for field in row[1..].iter_mut().rev() {
        *field = (stamp % 100) as u8;
        stamp /= 100;
    }
    if stamp != 0 { return None; }
    decode(row)
}

pub(crate) fn corrected(unix: u64, offset: i64) -> Option<Reading> {
    let unix = unix.checked_add_signed(offset)?;
    let elapsed = unix.checked_sub(946_684_800)?;
    let mut days = elapsed / 86400;
    for y in 0..100 {
        for (m, n) in [31, 28 + u64::from(y % 4 == 0), 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
            .into_iter().enumerate()
        {
            if days < n {
                let date = ((2000 + y) * 100 + m as u64 + 1) * 100 + days + 1;
                let display = date * 1000000 + elapsed / 3600 % 24 * 10000
                    + elapsed / 60 % 60 * 100 + elapsed % 60;
                return Some(Reading { display, unix });
            }
            days -= n;
        }
    }
    None
}

pub(crate) fn consistent(base: u64, last: u64, elapsed: u64, now: u64) -> bool {
    now >= last && now.abs_diff(base + elapsed) <= 300
}

#[test]
fn correction_and_rollback() {
    assert!(manual(20230229010100).is_none());
    let t = manual(20240229235959).unwrap();
    assert_eq!(corrected(t.unix, 1).unwrap().display, 20240301000000);
    assert_eq!(corrected(t.unix, -86400).unwrap().display, 20240228235959);
    assert!(!consistent(100, 120, 21, 119));
    assert!(!consistent(100, 120, 20, 421));
    assert!(consistent(100, 120, 20, 120));
}
