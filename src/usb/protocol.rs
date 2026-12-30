//! Wire checks shared by the freestanding driver and its host tests.
type Result<T> = core::result::Result<T, &'static str>;
pub fn csw(packet: &[u8], tag: u32, n: usize, got: usize) -> Result<()> {
    if packet.len() != 13 {
        return Err("short USB CSW");
    }
    if &packet[..4] != b"USBS" || packet[4..8] != tag.to_le_bytes() || packet[12] > 1 {
        return Err("invalid mass-storage CSW");
    }
    if packet[12] == 1 {
        return Err("SCSI check condition");
    }
    if got != n || packet[8..12] != [0; 4] {
        return Err("short USB data");
    }
    Ok(())
}

pub fn active(port: u32, elapsed: u64) -> Result<()> {
    // CSC invalidates this generation even after a rapid replug.
    if port & 0x10003 != 3 {
        return Err("USB unplugged; request cancelled");
    }
    if elapsed >= 100 {
        return Err("OHCI transfer timeout");
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn short_residue_and_stale_status() {
        let mut s = [0u8; 13];
        s[..4].copy_from_slice(b"USBS");
        s[4] = 42;
        assert!(csw(&s, 42, 512, 512).is_ok());
        for len in 0..13 {
            assert!(csw(&s[..len], 42, 512, 512).is_err());
        }
        assert!(csw(&s, 41, 512, 512).is_err());
        assert!(csw(&s, 42, 512, 511).is_err());
        s[8] = 1;
        assert!(csw(&s, 42, 512, 512).is_err());
        s[8] = 0;
        s[12] = 2;
        assert!(csw(&s, 42, 512, 512).is_err());
    }
    #[test]
    fn timeout_and_fast_replacement() {
        assert_eq!(active(3, 99), Ok(()));
        assert_eq!(active(3, 100), Err("OHCI transfer timeout"));
        for port in [0, 1, 0x10003] {
            assert!(active(port, 0).is_err());
        }
    }
}
