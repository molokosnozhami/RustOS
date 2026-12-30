use super::*;

fn audit(disk: &SimDisk) -> Result<[u64; 6]> {
    let mut v = Volume::mount_read_only(disk.clone())?;
    let mut pages = std::collections::BTreeSet::new();
    let mut owners = std::collections::BTreeSet::new();
    let report = v.audit(|id| pages.insert(id), |id| owners.insert(id));
    assert_eq!(disk.blocks, v.disk.blocks);
    assert_eq!(disk.writes, v.disk.writes);
    report
}

#[test]
fn isolated_snapshots_and_pinned_bases() {
    for mut v in [fresh(), sized(1 << 33)] {
        let mut buf = [0; editor::PENDING];
        v.write(b"a", b"old").unwrap();
        let mut a = editor::Editor::open(&mut v, b"a", &mut buf).unwrap();
        a.replace(&mut v, 1, 2, "Я".as_bytes(), false).unwrap();
        v.checkpoint().unwrap();
        let start = v.disk.writes;
        let flushed = v.disk.flushes;
        let key = a.snapshot(&mut v, b"a").unwrap();
        let barriers = v.disk.flushes - flushed;
        eprintln!(
            "short point: {} sectors, {} flushes",
            v.disk.writes - start - barriers,
            barriers
        );
        let done = v.disk.writes;
        assert_eq!(a.snapshot(&mut v, b"a"), Ok(key));
        assert_eq!(v.disk.writes, done);
        v.rename(b"a", b"renamed").unwrap();
        v.remove(b"renamed", false).unwrap();
        v.write(b"a", b"new").unwrap();
        v.write(b"b", &[b'b'; 24000]).unwrap();
        let mut doc = editor::Editor::open(&mut v, b"b", &mut buf).unwrap();
        v.draft_owner = 3;
        doc.replace(&mut v, 10, 777, b"inserted", false).unwrap();
        for _ in 0..15 {
            doc.replace(&mut v, doc.length, doc.length, &[42; 8192], false)
                .unwrap();
        }
        let mut expected = vec![0; doc.length];
        doc.bytes(&mut v, 0, &mut expected).unwrap();
        let before = v.disk.writes;
        let flushed = v.disk.flushes;
        let large = doc.snapshot(&mut v, b"b").unwrap();
        let barriers = v.disk.flushes - flushed;
        eprintln!(
            "120 KiB + 8 inserted: {} sectors, {} flushes",
            v.disk.writes - before - barriers,
            barriers
        );
        v.download(5, b"network").unwrap();
        v.spool_push(8, b"grep").unwrap();
        assert_eq!(audit(&v.disk).unwrap()[1..3], [3, 2]);
        let mut v = Volume::mount(v.disk).unwrap();
        assert_eq!(audit(&v.disk).unwrap()[1..3], [0, 2]);
        assert_eq!(v.remove(b"b", false), Err(PINNED));
        assert_eq!(v.patch(b"b", 37, b"x"), Err(PINNED));
        assert_eq!(v.rename(b"b", b"c"), Err(PINNED));
        assert_eq!(v.restore(key, b"a"), Err(EXISTS));
        assert_eq!(contents(&mut v, b"a"), b"new");
        let mut out = [0; 1024];
        assert_eq!(v.point(0, &mut out), Ok((large, expected.len(), 2, true)));
        assert_eq!(v.point(1, &mut out), Ok((key, 4, 2, false)));
        assert_eq!(v.preview(large, 8190, &mut out), Ok(1024));
        assert_eq!(out, expected[8190..9214]);
        v.restore(key, b"copy").unwrap();
        assert_eq!(contents(&mut v, b"copy"), "oЯd".as_bytes());
        v.restore(large, b"large").unwrap();
        assert_eq!(contents(&mut v, b"large"), expected);
        v.write(b"b", b"released").unwrap();
        assert_eq!(audit(&v.disk).unwrap()[2], 0);
    }
}

#[test]
fn torn_editor_publications() {
    for kind in 0..8 {
        let old = vec![b'a'; 14000];
        let mut success = false;
        for cut in 0..500 {
            let mut v = sized(180);
            v.write(b"other", b"guard").unwrap();
            v.write(b"a", &old).unwrap();
            let mut buf = [0; 2048];
            let mut doc = editor::Editor::open(&mut v, b"a", &mut buf).unwrap();
            let (at, end, data): (usize, usize, &[u8]) = match kind {
                0 => (0, old.len(), b""),
                1 => (old.len(), old.len(), b"tail"),
                2 => (8190, 8194, "тю".as_bytes()),
                3 => (0, 2, b"insert"),
                4 => (old.len(), old.len(), &[b'X'; 2048]),
                6 => (1150, 1150, b"insertion"),
                7 => (1000, old.len(), b"truncate"),
                _ => (0, old.len(), b"new"),
            };
            doc.replace(&mut v, at, end, data, false).unwrap();
            if kind == 4 {
                doc.replace(&mut v, doc.length, doc.length, b"+", false)
                    .unwrap()
            }
            let mut new = vec![0; doc.length];
            doc.bytes(&mut v, 0, &mut new).unwrap();
            let key = doc.snapshot(&mut v, b"a").unwrap();
            v.disk.fail_after = Some(v.disk.writes + cut);
            let result = doc.save(&mut v, b"a");
            v.disk.fail_after = None;
            if result.is_err() {
                assert!(v.touch(b"unrelated").is_err())
            }
            let mut v = Volume::mount(v.disk).unwrap();
            let got = contents(&mut v, b"a");
            assert!(got == old || got == new);
            assert_eq!(contents(&mut v, b"other"), b"guard");
            let report = audit(&v.disk).unwrap();
            assert_eq!(report[2], u64::from(got == old));
            if got == old {
                v.discard_point(key).unwrap();
            }
            assert_eq!(v.space().unwrap().1, 178 - COMPACT.extra(got.len()) as u64);
            if result.is_ok() {
                assert_eq!(got, new);
                eprintln!("save case {kind}: {cut} boundaries");
                success = true;
                break;
            }
        }
        assert!(success)
    }
}

#[test]
fn committed_but_reopen_failed_never_replays() {
    let mut v = fresh();
    v.write(b"a", &[7; 2400]).unwrap();
    v.checkpoint().unwrap();
    let mut buf = [0; editor::PENDING];
    let mut doc = editor::Editor::open(&mut v, b"a", &mut buf).unwrap();
    doc.replace(&mut v, 1111, 1112, b"x", false).unwrap();
    // One staged sector, barrier, header, barrier. Reopening must read
    // the unchanged node from disk after the final barrier.
    v.disk.fail_reads_at = Some(v.disk.writes + 4);
    assert_eq!(doc.save(&mut v, b"a"), Err(SAVED));
    assert_eq!(doc.save(&mut v, b"a"), Err(SAVED));
    assert!(!doc.dirty);
    v.disk.fail_reads_at = None;
    let mut ro = Volume::mount_read_only(v.disk).unwrap();
    assert_eq!(contents(&mut ro, b"a")[1111], b'x');
    let mut v = Volume::mount(ro.disk).unwrap();
    v.checkpoint().unwrap();
    v.disk.fail_after = Some(v.disk.writes + 3);
    assert_eq!(v.patch(b"a", 1111, b"y"), Err(UNCERTAIN));
    assert!(v.write(b"a", b"blocked").is_err());
    v.disk.fail_after = None;
    let mut ro = Volume::mount_read_only(v.disk).unwrap();
    assert_eq!(contents(&mut ro, b"a")[1111], b'y');
}

impl Blocks for &mut SimDisk {
    fn read(&mut self, lba: u64, p: &mut Sector) -> Result<()> {
        (**self).read(lba, p)
    }
    fn write(&mut self, lba: u64, p: &Sector) -> Result<()> {
        (**self).write(lba, p)
    }
    fn flush(&mut self) -> Result<()> {
        (**self).flush()
    }
}

#[test]
fn repeated_power_cut_during_replay() {
    let mut v = sized(120);
    v.write(b"a", b"old").unwrap();
    let mut buf = [0; editor::PENDING];
    let mut doc = editor::Editor::open(&mut v, b"a", &mut buf).unwrap();
    doc.replace(&mut v, 3, 3, b"!", false).unwrap();
    let first = doc.snapshot(&mut v, b"a").unwrap();
    v.download(5, b"network").unwrap();
    v.spool_push(8, b"grep").unwrap();
    doc.replace(&mut v, 4, 4, &[b'x'; 9000], false).unwrap();
    let mut finished = false;
    for cut in 0..150 {
        let mut disk = v.disk.clone();
        let mut trial = Volume::mount_read_only(disk).unwrap();
        trial.read_only = false;
        trial.disk.fail_after = Some(trial.disk.writes + cut);
        let done = doc.snapshot(&mut trial, b"a").is_ok();
        disk = trial.disk;
        let mut cleaned = false;
        for second in 0..100 {
            let mut failed = disk.clone();
            failed.fail_after = Some(failed.writes + second);
            let clean = Volume::mount(&mut failed).is_ok();
            failed.fail_after = None;
            let mut after = Volume::mount(failed).unwrap();
            let report = audit(&after.disk).unwrap();
            assert_eq!(report[1..3], [0, 1]);
            assert_eq!(contents(&mut after, b"a"), b"old");
            let (key, _, _, _) = after.point(0, &mut [0; 1024]).unwrap();
            if done {
                assert_ne!(key, first)
            }
            let mut out = [0; 9004];
            let n = after.preview(key, 0, &mut out).unwrap();
            assert_eq!(&out[..4], b"old!");
            assert_eq!(n, if key == first { 4 } else { 9004 });
            assert!(out[4..n].iter().all(|b| *b == b'x'));
            after.discard_point(key).unwrap();
            assert_eq!(after.space().unwrap(), (120, 119, 1));
            if clean {
                cleaned = true;
                break;
            }
        }
        assert!(cleaned);
        if done {
            finished = true;
            break;
        }
    }
    assert!(finished)
}

#[test]
fn audit_detects_crosslinks_cycles_and_losses() {
    let mut v = sized(60);
    v.write(b"a", &[7; 650]).unwrap();
    v.write(b"b", &[7; 650]).unwrap();
    let f = v.fmt;
    let (a, p) = v.file(b"a").unwrap().unwrap();
    let (_, q) = v.file(b"b").unwrap().unwrap();
    for kind in 0..4 {
        let mut broken = Volume::mount(v.disk.clone()).unwrap();
        broken
            .transaction(|v| {
                let mut node = p;
                let id = f.get(&p, f.first);
                match kind {
                    0 => {
                        f.set(&mut node, f.first, f.get(&q, f.first));
                        f.set(&mut node, f.last, f.get(&q, f.last));
                        v.stage(a, node)?
                    }
                    1 => {
                        let mut b = v.page(id)?;
                        f.set(&mut b, 0, id);
                        v.stage(id, b)?
                    }
                    2 => {
                        v.allocate()?;
                    }
                    _ => f.set(&mut v.h, f.head, id),
                }
                Ok(())
            })
            .unwrap();
        assert!(audit(&broken.disk).is_err());
    }
}
