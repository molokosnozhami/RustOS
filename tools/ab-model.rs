//! Run the guest writer against RAM. Inspect a power cut at every sector
//! boundary and at partial replacements, including both selector sectors.
#![allow(dead_code)]
#[path = "../src/ab.rs"]
mod ab;
#[path = "../src/fs.rs"]
mod fs;
mod host_buffer;
use ab::*;
use fs::{Blocks, Result, Sector};
use host_buffer::Buffer;

struct Ram {
    blocks: Vec<Sector>,
    writes: usize,
    // Snapshot of the confirmed system (including its entire reservation),
    // loader and shared data. No update may issue writes to these regions.
    guard: Option<Record>,
}
impl Ram {
    fn new(blocks: Vec<Sector>) -> Self {
        Self {
            blocks,
            writes: 0,
            guard: None,
        }
    }
    fn source(path: &str) -> Self {
        Self::new(
            std::fs::read(path)
                .unwrap()
                .chunks_exact(512)
                .map(|s| s.try_into().unwrap())
                .collect(),
        )
    }
    fn cut(&mut self, l: u64) {
        let rec = Record::load(self);
        if self.guard.is_some() || self.writes > 1 {
            assert!(rec.is_ok(), "{l}: {rec:?}");
        }
        if let Ok(r) = rec {
            if r.phase == INIT {
                assert_eq!(r.valid, 0);
                return;
            }
            if let Some(g) = self.guard {
                assert!(r.active == g.active || r.valid == 3 || r.phase == BACK);
                assert_eq!(g.id, r.id);
            }
            if (128..130).contains(&l) {
                assert_eq!(boot_crc(self, 0).unwrap(), r.boot);
                for i in 0..2 {
                    if r.valid & (1 << i) != 0 {
                        verify(self, r.start(i), r.span, r.kits[i as usize]).unwrap();
                    }
                }
            } else {
                assert_eq!(r.phase, COPYING);
                assert_eq!(r.valid, 1 << r.active);
            }
        }
    }
}
impl Blocks for Ram {
    fn capacity(&self) -> u64 {
        self.blocks.len() as u64
    }
    fn read(&mut self, l: u64, b: &mut Sector) -> Result<()> {
        *b = self.blocks[l as usize];
        Ok(())
    }
    fn flush(&mut self) -> Result<()> {
        Ok(())
    }
    fn write(&mut self, l: u64, b: &Sector) -> Result<()> {
        if let Some(g) = self.guard {
            let at = g.start(1 - g.active);
            assert!((128..130).contains(&l) || (at..at + g.span).contains(&l));
        }
        let old = self.blocks[l as usize];
        for n in [0, 11, 45, 256, 511, 512] {
            self.blocks[l as usize] = old;
            self.blocks[l as usize][..n].copy_from_slice(&b[..n]);
            self.cut(l);
        }
        self.writes += 1;
        Ok(())
    }
}
fn main() {
    let mut files = std::env::args().skip(1);
    let mut disk = Ram::new(vec![[0; 512]; 32768]);
    for phase in 0..3 {
        let mut src = Ram::source(&files.next().unwrap());
        let h = read(&mut src, 128).unwrap();
        let k = u32at(&h, 508);
        let limit = src.capacity();
        verify(&mut src, 128, limit, k).unwrap();
        let cap = disk.capacity();
        let mut r = if phase == 0 {
            Record {
                seq: 0,
                id: 1,
                capacity: cap,
                span: span(u32at(&h, 8) as u64),
                disk: 2,
                active: 0,
                phase: INIT,
                valid: 0,
                reason: 0,
                kits: [k, 0],
                boot: boot_crc(&mut src, 129).unwrap(),
            }
        } else {
            Record::load(&mut disk).unwrap()
        };
        let mut init = Initial::default();
        fs::format_new(&mut init, cap - r.data()).unwrap();
        commit(&mut String::new(), &mut src, &mut disk, r, &h, &init).unwrap();
        let old = r.active;
        r = Record::load(&mut disk).unwrap();
        if phase > 0 {
            assert_eq!(r.phase, TRIAL);
            assert_eq!(r.choose(&mut disk, false).unwrap(), 1 - old);
            let mut lost = Ram::new(disk.blocks.clone());
            lost.guard = disk.guard;
            let mut boot = Record::load(&mut lost).unwrap();
            assert_eq!(boot.choose(&mut lost, false).unwrap(), old);
            assert_eq!(boot.phase, BACK);
            r.active = 1 - old;
            r.phase = STABLE;
            r.save(&mut disk).unwrap();
        }
        assert_eq!(r.active, phase % 2);
        disk.guard = Some(r);
    }
    if let Some(path) = files.next() {
        // A bootable Live copy without the mandatory shell manifest entry.
        use std::io::Write;
        let mut bad = Ram::source(&std::env::args().nth(1).unwrap());
        let h = &mut bad.blocks[128];
        h[80..96].fill(0);
        fs::seal(h);
        let mut out = std::io::BufWriter::new(std::fs::File::create_new(path).unwrap());
        for b in bad.blocks {
            out.write_all(&b).unwrap();
        }
    }
    println!(
        "PASS AB writer: {} sector writes x 6 cut points, both directions",
        disk.writes
    );
}
