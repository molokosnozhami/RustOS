use super::*;

fn region(base: usize, n: usize, kind: u32) -> Region {
    Region {
        base: base as u64,
        length: n as u64,
        kind,
    }
}
fn ram(start: usize, pages: usize) -> Region {
    region(start, pages * PAGE, 1)
}

#[test]
fn holes_overlaps_priority_and_unsorted_regions() {
    let mut rs = [
        ram(LOW + 12 * PAGE, 4),
        region(LOW + 2 * PAGE + 3, 1, 2),
        ram(LOW, 8),
        ram(LOW + PAGE, 5),
        region(0, 0, 1),
        region(LOW + 6 * PAGE, 2 * PAGE, 4),
        ram(0, 64),
    ];
    for _ in 0..rs.len() {
        rs.rotate_left(1);
        let m = Map::parse(&rs).unwrap();
        assert_eq!(m.info.managed, 9);
        assert_eq!(m.info.low, 64 * PAGE as u64);
        assert_eq!(m.info.partial, 4095);
        assert_eq!(m.info.usable, 74 * PAGE as u64 - 1);
        let mut tags = vec![0; m.info.frames];
        let mut p = m.build(&mut tags).unwrap();
        let base = LOW / PAGE;
        for i in [2, 6, 7, 8, 9, 10, 11] {
            assert!(!p.ram(base + i));
        }
        assert_eq!(p.take(5, 1, END, TEST), Err(OOM));
        assert_eq!(p.take(4, 4, END, DMA), Ok(Phys(LOW + 12 * PAGE)));
        p.check().unwrap();
    }
}

#[test]
fn high_memory_partial_pages_and_neighbors() {
    let mut rs = [
        region(LOW + 1, 19, 1),
        region(LOW + 20, 10 * PAGE - 19, 1),
        ram(END - PAGE, 3),
        ram(END + 0x80000000, 400),
        region(END + 12, 1, 3),
        ram(LOW + PAGE * 64, 600),
    ];
    // One high frame below 4 GiB needs a full 4 MiB tag table. Fail
    // safely when no contiguous area is large enough for it.
    assert_eq!(Map::parse(&rs).err(), Some(OOM));
    rs[5] = ram(LOW + PAGE * 64, 1600);
    let m = Map::parse(&rs).unwrap();
    assert_eq!(m.info.high, 402 * PAGE as u64 - 1);
    assert_eq!(m.info.partial, PAGE as u64);
    assert_eq!(m.info.frames, END / PAGE);
    assert_eq!(m.info.managed, 1610);
    assert_eq!(m.info.metadata, LOW + PAGE * 64);
    // Adjacent usable ranges can collectively form a full page.
    let m = Map::parse(&[region(LOW, 10, 1), region(LOW + 10, 5 * PAGE - 10, 1)]).unwrap();
    assert_eq!(m.info.managed, 5);
}

#[test]
fn reject_malformed_or_exhausted_boot_maps() {
    for input in [
        &[][..],
        &[ram(0, 50)],
        &[ram(END, 50)],
        &[Region {
            base: u64::MAX - 100,
            length: 102,
            kind: 1,
        }],
        &[region(LOW, 9000, 0)],
        &[ram(LOW, 10); 130],
    ] {
        assert_eq!(Map::parse(input).err(), Some(BAD_MAP));
    }
    assert_eq!(Map::parse(&[ram(LOW, 1)]).err(), Some(OOM));
    let m = Map::parse(&[ram(LOW, 2)]).unwrap();
    let mut tags = vec![0; m.info.frames];
    let mut p = m.build(&mut tags).unwrap();
    let last = p.take(1, 1, END, HEAP).unwrap();
    assert_eq!(p.take(1, 1, END, HEAP), Err(OOM));
    p.release(last, 1, HEAP).unwrap();
    p.check().unwrap();
}

#[test]
fn check_ownership_lengths_and_dma_limit() {
    let m = Map::parse(&[ram(LOW, 2000)]).unwrap();
    let mut tags = vec![0; m.info.frames];
    let mut p = m.build(&mut tags).unwrap();
    let initial = p.free;
    assert!(p.take(0, 1, END, TEST).is_err());
    assert!(p.take(2, 3, END, TEST).is_err());
    assert!(p.release(Phys(m.info.metadata), 1, TEST).is_err());
    assert_eq!(p.take(3, 8, LOW + 11 * PAGE - 1, DMA), Err(OOM));
    let a = p.take(3, 8, LOW + 11 * PAGE, DMA).unwrap();
    let b = p.take(1, 1, END, DMA).unwrap();
    for (addr, n, who) in [
        (0, 3, DMA),
        (a.0 + 1, 3, DMA),
        (a.0 + PAGE, 2, DMA),
        (a.0, 3, TEST),
        (a.0, 1, DMA),
        (a.0, 4, DMA),
        (a.0, usize::MAX, DMA),
    ] {
        assert!(p.release(Phys(addr), n, who).is_err());
    }
    p.release(a, 3, DMA).unwrap();
    assert!(p.release(a, 3, DMA).is_err());
    assert_eq!(p.take(3, 8, END, TEST).unwrap(), a);
    assert!(p.release(a, 3, DMA).is_err());
    p.release(a, 3, TEST).unwrap();
    p.release(b, 1, DMA).unwrap();
    assert_eq!(p.free, initial);
    p.check().unwrap();
}

#[test]
fn random_order_fragmentation_and_coalescing() {
    let m = Map::parse(&[ram(LOW, 386)]).unwrap();
    let mut tags = vec![0; m.info.frames];
    let mut p = m.build(&mut tags).unwrap();
    let initial = p.free;
    let mut live = Vec::new();
    let mut seed = 12345678usize;
    for _ in 0..12000 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        if !live.is_empty() && (seed >> 13) % 5 < 2 {
            let (a, n, owner) = live.swap_remove(seed % live.len());
            p.release(a, n, owner).unwrap();
        } else {
            let n = 1 + (seed >> 16) % 13;
            let align = 1 << ((seed >> 7) % 5);
            let owner = 100 + (seed % 256) as u32;
            if let Ok(a) = p.take(n, align, END, owner) {
                assert_eq!(a.0 % (align * PAGE), 0);
                assert!(live
                    .iter()
                    .all(|(b, k, _)| a.0 + n * PAGE <= b.0 || b.0 + k * PAGE <= a.0));
                live.push((a, n, owner));
            }
        }
        p.check().unwrap();
    }
    for (a, n, owner) in live {
        p.release(a, n, owner).unwrap();
    }
    let all = p.take(initial, 1, END, TEST).unwrap();
    assert_eq!(p.free, 0);
    p.release(all, initial, TEST).unwrap();
    p.check().unwrap();
}

#[test]
fn kernel_growth_cannot_overlap_metadata_or_cross_a_hole() {
    let mut m = Map::parse(&[ram(LOW, 600), ram(LOW + 620 * PAGE, 640)]).unwrap();
    assert!(m.reserve_kernel(LOW + 601 * PAGE).is_err());
    m.reserve_kernel(LOW + 600 * PAGE).unwrap();
    assert_eq!(m.info.metadata, LOW + 620 * PAGE);
    assert_eq!(m.info.managed, 640);
    let mut tags = vec![0; m.info.frames];
    let mut pool = m.build(&mut tags).unwrap();
    assert!(!(LOW / PAGE..LOW / PAGE + 600).any(|p| pool.ram(p)));
    assert!(pool.take(1, 1, END, KERNEL).unwrap().0 > m.info.metadata);
    pool.check().unwrap();
    let mut missing = Map::parse(&[ram(LOW + PAGE, 512)]).unwrap();
    assert!(missing.reserve_kernel(LOW + 5 * PAGE).is_err());
}
