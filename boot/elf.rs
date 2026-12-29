//! RustOS boot ABI: a static ELF64 with page-aligned RX, R and RW loads.
//! Keep all program headers inside the first RustFS node (v2 and v3).
pub const BASE: usize = 0x100000;
const PAGE: usize = 4096;
const INVALID: &str = "invalid RustOS ELF64";
const HEADER: usize = 64;
const PH: usize = 56;
const LOADS: usize = 3;

pub struct Plan {
    pub entry: usize,
    pub end: usize,
    pub segments: [Segment; LOADS],
}

#[derive(Default, Clone, Copy)]
pub struct Segment {
    pub offset: usize,
    pub addr: usize,
    pub size: usize,
}

fn word(bytes: &[u8], at: usize) -> usize {
    u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap()) as usize
}

pub fn parse(len: usize, h: &[u8]) -> Result<Plan, &'static str> {
    if h.len() < HEADER + LOADS * PH
        || &h[..7] != b"\x7fELF\x02\x01\x01"
        || h[16..24] != [2,0,62,0,1,0,0,0] // ET_EXEC, EM_X86_64, EV_CURRENT
        || word(h, 32) != HEADER
        || h[52..58] != [HEADER as u8,0,PH as u8,0,LOADS as u8,0]
    {
        return Err(INVALID);
    }
    let entry = word(h, 24);
    let mut end = BASE;
    let mut file_end = HEADER + LOADS * PH;
    let mut segments = [Segment::default(); LOADS];
    for (i, flags) in [5usize, 4, 6].into_iter().enumerate() {
        let p = &h[HEADER + i * PH..];
        let offset = word(p, 8);
        let addr = word(p, 16);
        let size = word(p, 32);
        let mem = word(p, 40);
        // p_type (PT_LOAD) and p_flags occupy the first two little-endian u32s.
        let kind_and_flags = 1 | (flags << 32);
        if word(p, 0) != kind_and_flags
            || addr != end
            || word(p, 24) != addr
            || word(p, 48) != PAGE
            || !offset.is_multiple_of(PAGE)
            || offset < file_end
            || mem == 0
            || size > mem
        {
            return Err(INVALID);
        }
        file_end = offset.checked_add(size).ok_or(INVALID)?;
        end = addr
            .checked_add(mem)
            .and_then(|v| v.checked_next_multiple_of(PAGE))
            .ok_or(INVALID)?;
        if file_end > len || end > 0x80000000 || (i == 0 && !(addr..addr + size).contains(&entry)) {
            return Err(INVALID);
        }
        segments[i] = Segment { offset, addr, size };
    }
    Ok(Plan {
        entry,
        end,
        segments,
    })
}
