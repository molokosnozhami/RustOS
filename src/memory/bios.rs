//! Read the packed boot-time E820 buffer. The loader and kernel must
//! exclude exactly the same MMIO and firmware ranges.
use super::frames::*;
pub unsafe fn boot_map(
    count: usize,
    abar: Option<usize>,
) -> Result<(Map, core::ops::Range<usize>)> {
    if !(1..=128).contains(&count) {
        return Err(BAD_MAP);
    }
    let mut regions = [Region::default(); 129];
    for (i, r) in regions[..count].iter_mut().enumerate() {
        let p = (0x5000 + i * 20) as *const u8;
        r.base = p.cast::<u64>().read_unaligned();
        r.length = p.add(8).cast::<u64>().read_unaligned();
        r.kind = p.add(16).cast::<u32>().read_unaligned();
    }
    let mmio = if let Some(base) = abar {
        if !(LOW..=END - 0x1100).contains(&base) {
            return Err("invalid AHCI MMIO");
        }
        let start = base & !(PAGE - 1);
        let end = (base + 0x1100).next_multiple_of(PAGE);
        regions[count] = Region {
            base: start as u64,
            length: (end - start) as u64,
            kind: 2,
        };
        start..end
    } else {
        0..0
    };
    let map = Map::parse(&regions[..=count])?;
    let info = map.info;
    if !info.boot_covered {
        return Err("E820 does not cover bootstrap and stacks");
    }
    Ok((map, mmio))
}
