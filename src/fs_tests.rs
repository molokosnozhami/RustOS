use super::*;
use std::collections::BTreeMap;

#[path = "editor.rs"]
mod editor;
#[path = "fs_recovery_tests.rs"]
mod recovery_tests;

#[test]
fn interrupted_full_stream_never_mixes_versions() {
    let mut v = sized(90);
    let old = vec![b'a'; 40000];
    let new = vec![b'b'; 40000];
    v.write(b"doc", &old).unwrap();
    v.checkpoint().unwrap();
    for cut in 0..55 {
        let mut t = Volume::mount(v.disk.clone()).unwrap();
        t.disk.fail_after = Some(t.disk.writes + cut);
        let result = t.replace_stream(b"doc", new.len(), |_, out| {
            out.fill(b'b');
            Ok(())
        });
        t.disk.fail_after = None;
        let mut reboot = Volume::mount(t.disk).unwrap();
        let got = contents(&mut reboot, b"doc");
        assert!(
            got == old || got == new,
            "cut {cut}: {} new bytes in {} bytes",
            got.iter().filter(|&&b| b == b'b').count(),
            got.len()
        );
        if result.is_ok() {
            assert_eq!(got, new);
        }
    }
}

#[test]
fn independent_gui_drafts_and_recovery() {
    for mut v in [fresh(), sized((1u64 << 32) + 3000)] {
        v.write(b"a", b"").unwrap();
        v.write(b"b", b"").unwrap();
        let mut a = [0; editor::PENDING];
        let mut b = [0; editor::PENDING];
        let mut left = editor::Editor::open(&mut v, b"a", &mut a).unwrap();
        let mut right = editor::Editor::open(&mut v, b"b", &mut b).unwrap();
        for i in 0..28 {
            for (pid, doc) in [(31, &mut left), (32, &mut right)] {
                v.draft_owner = pid;
                let pos = doc.length;
                doc.replace(&mut v, pos, pos, &[pid as u8; 8192], false)
                    .unwrap();
                if i >= 12 {
                    assert!(doc.spilled() > 0);
                }
            }
        }
        v.draft_owner = 31;
        left.save(&mut v, b"a").unwrap();
        assert_eq!(contents(&mut v, b"a"), vec![31; 8192 * 28]);
        v.draft_owner = 32;
        let mut peek = [0; 16];
        right.bytes(&mut v, 8192 * 12 - 8, &mut peek).unwrap();
        assert_eq!(peek, [32; 16]);
        right.save(&mut v, b"b").unwrap();
        assert_eq!(contents(&mut v, b"b"), vec![32; 8192 * 28]);
        let free = v.space().unwrap().1;
        v.spill(0, b"not saved").unwrap();
        v.draft_owner = 31;
        v.spill(0, b"not saved either").unwrap();
        let mut mounted = Volume::mount(v.disk).unwrap();
        assert_eq!(free, mounted.space().unwrap().1);
        assert_eq!(contents(&mut mounted, b"a"), vec![31; 8192 * 28]);
    }
}

#[test]
fn wide_links_and_sector_limits() {
    let mut v = sized(LBA48_SECTORS - START);
    let f = v.fmt;
    f.set(&mut v.h, f.high, LBA48_SECTORS - 100);
    f.set(&mut v.h, f.free, 100);
    v.mkdir(b"dir").unwrap();
    v.write(b"dir/msg", &[1; 32000]).unwrap();
    v.append(b"dir/msg", &[2; 500]).unwrap();
    let mut v = Volume::mount(v.disk).unwrap();
    assert_eq!(v.version(), 3);
    let mut want = vec![1; 32000];
    want.extend_from_slice(&[2; 500]);
    assert_eq!(contents(&mut v, b"dir/msg"), want);
    v.remove(b"dir/msg", false).unwrap();
    v.remove(b"dir", true).unwrap();
    assert_eq!(v.space().unwrap().1, 100);
    assert_eq!(
        format_new(&mut SimDisk::default(), LBA48_SECTORS + 1),
        Err(BAD)
    );
}

#[test]
fn paged_editor_boundaries_and_discard() {
    let mut v = fresh();
    let mut pending = [0; editor::PENDING];
    let mut out = [0; editor::PAGE];
    let mut text = vec![b'a'; editor::PAGE - 1];
    text.extend_from_slice("Я\nend\n".as_bytes());
    v.write(b"note", &text).unwrap();
    {
        let mut doc = editor::Editor::open(&mut v, b"note", &mut pending).unwrap();
        let (n, next) = doc.page(&mut v, editor::FIRST, &mut out).unwrap();
        assert_eq!(n, editor::PAGE - 1);
        assert_eq!(next.line, 1);
        let (n, _) = doc.page(&mut v, next, &mut out).unwrap();
        assert_eq!(&out[..n], "Я\nend\n".as_bytes());
        doc.change(&mut v, b":d", 1, b"").unwrap();
        assert!(doc.change(&mut v, b":r", 2, b"bad").is_err());
    }
    assert_eq!(contents(&mut v, b"note"), text);
    let mut doc = editor::Editor::open(&mut v, b"note", &mut pending).unwrap();
    doc.change(&mut v, b":r", 2, b"expanded").unwrap();
    doc.save(&mut v, b"note").unwrap();
    text.truncate(text.len() - 4);
    text.extend_from_slice(b"expanded\n");
    assert_eq!(contents(&mut v, b"note"), text);
}

#[test]
fn last_compact_and_first_wide_volumes() {
    for (sectors, version) in [(1 << 29, 2), ((1 << 32) - 1, 2), (1 << 32, 3)] {
        let mut v = sized(sectors - START);
        let f = v.fmt;
        f.set(&mut v.h, f.high, sectors - 3);
        f.set(&mut v.h, f.free, 3);
        let data = vec![b'x'; f.inline + 2 * f.payload];
        v.write(b"last", &data).unwrap();
        let mut v = Volume::mount(v.disk).unwrap();
        assert_eq!(v.version(), version);
        assert_eq!(v.space().unwrap().1, 0);
        assert_eq!(contents(&mut v, b"last"), data);
        v.remove(b"last", false).unwrap();
        assert_eq!(v.space().unwrap().1, 3);
    }
}

#[test]
fn pending_limit_spills_and_preserves_input() {
    let mut v = fresh();
    let mut pending = [0; editor::PENDING];
    let mut doc = editor::Editor::open(&mut v, b"doc", &mut pending).unwrap();
    let line = [b'x'; 511];
    for _ in 0..editor::PENDING / 512 {
        doc.change(&mut v, b"append", 0, &line).unwrap();
    }
    doc.change(&mut v, b"append", 0, b"end").unwrap();
    assert_eq!(doc.spilled(), editor::PENDING);
    assert_eq!(
        doc.find(&mut v, editor::FIRST, b"end").unwrap().offset,
        editor::PENDING
    );
    assert!(doc.find(&mut v, editor::FIRST, b"not there").is_err());
    assert_eq!(v.space().unwrap().2, 0);
    doc.save(&mut v, b"doc").unwrap();
    assert_eq!(doc.spilled(), 0);
    let text = contents(&mut v, b"doc");
    assert_eq!(text.len(), editor::PENDING + 4);
    assert!(text.ends_with(b"\nend\n"));
}

#[test]
fn search_across_blocks_and_long_lines() {
    let mut v = fresh();
    let mut pending = [0; editor::PENDING];
    let mut body = vec![b'a'; editor::PAGE * 2];
    body.extend_from_slice(b"abaab");
    v.write(b"find", &body).unwrap();
    let mut doc = editor::Editor::open(&mut v, b"find", &mut pending).unwrap();
    let hit = doc.find(&mut v, editor::FIRST, b"aaaabaab").unwrap();
    assert_eq!(hit.offset, body.len() - 8);
    assert!(hit.continued);
}

#[test]
fn append_draft_can_fill_last_sector() {
    for len in [0, 27, 424, 425, 927, 928, 929, 3134] {
        let mut v = sized(410);
        let mut want = vec![b'X'; len];
        v.write(b"note", &want).unwrap();
        let capacity = v.edit_capacity(b"note").unwrap();
        let mut pending = [0; editor::PENDING];
        let mut doc = editor::Editor::open(&mut v, b"note", &mut pending).unwrap();
        while want.len() < capacity {
            let n = 512.min(capacity - want.len());
            let line = vec![b'y'; n - 1];
            doc.change(&mut v, b"append", 0, &line).unwrap();
            want.extend_from_slice(&line);
            want.push(b'\n');
        }
        doc.save(&mut v, b"note").unwrap();
        let mut v = Volume::mount(v.disk).unwrap();
        assert_eq!(v.space().unwrap().1, 0);
        assert_eq!(contents(&mut v, b"note"), want);
        v.remove(b"note", false).unwrap();
        assert_eq!(v.space().unwrap().1, 410);
    }
}

#[test]
fn reclaim_obsolete_revisions_and_reuse_ram() {
    let mut v = sized(1);
    v.write(b"note", b"before\nafter\n").unwrap();
    let mut pending = [0; 128];
    let mut doc = editor::Editor::open(&mut v, b"note", &mut pending).unwrap();
    for i in 0..500 {
        doc.change(&mut v, b":r", 2, format!("line {i}").as_bytes())
            .unwrap();
        doc.change(&mut v, b":r", 1, format!("first {i}").as_bytes())
            .unwrap();
    }
    doc.save(&mut v, b"note").unwrap();
    assert_eq!(contents(&mut v, b"note"), b"first 499\nline 499\n");
}

#[test]
fn draft_multi_spill_append_reuses_blocks_at_all_alignments() {
    for base in [START, (1 << 32) + 77] {
        for original in [0, 7, 404, 424, 425, 900, 904, 928, 929, 12345] {
            let mut v = sized(base + 240 - START);
            let f = v.fmt;
            f.set(&mut v.h, f.high, base);
            f.set(&mut v.h, f.free, 240);
            let mut want = vec![b'x'; original];
            v.write(b"note", &want).unwrap();
            let mut pending = [0; 4096];
            let mut doc = editor::Editor::open(&mut v, b"note", &mut pending).unwrap();
            for i in 0..180 {
                let line = vec![b'a' + (i % 26) as u8; 511];
                doc.change(&mut v, b"append", 0, &line).unwrap();
                want.extend_from_slice(&line);
                want.push(b'\n');
            }
            assert!(doc.spilled() > 80000);
            assert_eq!(contents(&mut v, b"note"), &want[..original]);
            doc.save(&mut v, b"note").unwrap();
            let mut v = Volume::mount(v.disk).unwrap();
            assert_eq!(contents(&mut v, b"note"), want);
            assert_eq!(v.space().unwrap().1, 239 - f.extra(want.len()) as u64);
            v.remove(b"note", false).unwrap();
            assert_eq!(v.space().unwrap().1, 240);
        }
    }
}

#[test]
fn draft_edits_cross_storage_boundaries_and_discard_after_save() {
    let mut v = fresh();
    v.write(b"note", b"before\n").unwrap();
    let mut pending = [0; 1024];
    let mut doc = editor::Editor::open(&mut v, b"note", &mut pending).unwrap();
    let mut lines = vec!["before".to_owned()];
    for i in 0..1000 {
        let line = format!("строка {i}");
        doc.change(&mut v, b"append", 0, line.as_bytes()).unwrap();
        lines.push(line);
    }
    doc.change(&mut v, b":i", 2, b"second").unwrap();
    lines.insert(1, "second".into());
    doc.change(&mut v, b":r", 400, b"replaced").unwrap();
    lines[399] = "replaced".into();
    doc.change(&mut v, b":d", 3, b"").unwrap();
    lines.remove(2);
    let mut out = [0; editor::PAGE];
    let pos = doc.line(&mut v, 990).unwrap();
    let (n, _) = doc.page(&mut v, pos, &mut out).unwrap();
    assert_eq!(&out[..n], (lines[989..].join("\n") + "\n").as_bytes());
    assert_eq!(contents(&mut v, b"note"), b"before\n");
    doc.save(&mut v, b"note").unwrap();
    let before = v.space().unwrap();
    let want = (lines.join("\n") + "\n").into_bytes();
    assert_eq!(contents(&mut v, b"note"), want);
    for _ in 0..40 {
        doc.change(&mut v, b":i", 1, &[b'X'; 200]).unwrap();
    }
    assert!(doc.spilled() > 0);
    assert!(v.space().unwrap().1 < before.1);
    let mut reboot = Volume::mount(v.disk.clone()).unwrap();
    assert_eq!(reboot.space().unwrap(), before);
    assert_eq!(contents(&mut reboot, b"note"), want);
    doc.discard(&mut v).unwrap();
    assert_eq!(v.space().unwrap(), before);
    assert_eq!(contents(&mut v, b"note"), want);
}

#[test]
fn fragment_pressure_compacts_without_publishing() {
    let mut v = fresh();
    v.write(b"note", b"header\nfooter\n").unwrap();
    let mut pending = [0; editor::PENDING];
    let mut doc = editor::Editor::open(&mut v, b"note", &mut pending).unwrap();
    let mut want = b"header\nfooter\n".to_vec();
    for i in 0..2400 {
        let line = format!("index-{i}");
        doc.change(&mut v, b":i", 2, line.as_bytes()).unwrap();
        want.splice(7..7, line.bytes().chain([b'\n']));
    }
    assert!(doc.spilled() > 16000);
    assert_eq!(contents(&mut v, b"note"), b"header\nfooter\n");
    doc.save(&mut v, b"note").unwrap();
    let mut v = Volume::mount(v.disk).unwrap();
    assert_eq!(contents(&mut v, b"note"), want);
    assert_eq!(
        v.space().unwrap().1,
        DEFAULT_SECTORS - START - 1 - COMPACT.extra(want.len()) as u64
    );
}

#[test]
fn interrupted_draft_write_and_publication_reclaim_all_private_blocks() {
    let mut v = sized(150);
    let original = vec![b'o'; 1103];
    let tail = vec![b't'; 13200];
    v.write(b"doc", &original).unwrap();
    let before = v.disk.clone();
    let pad = v.draft_padding(original.len());
    v.spill(pad, &tail).unwrap();
    let checkpoint = v.disk.writes;
    let length = original.len() + tail.len();
    v.publish_draft(b"doc", original.len(), length, &[])
        .unwrap();
    let mut expected = original.clone();
    expected.extend_from_slice(&tail);
    for stop in before.writes..v.disk.writes {
        let mut editing = Volume::mount(before.clone()).unwrap();
        editing.disk.fail_after = Some(stop);
        let result = editing
            .spill(pad, &tail)
            .and_then(|_| editing.publish_draft(b"doc", original.len(), length, &[]));
        assert!(result.is_err());
        editing.disk.fail_after = None;
        let mut reboot = Volume::mount(editing.disk).unwrap();
        let data = contents(&mut reboot, b"doc");
        assert!(data == original || (stop >= checkpoint && data == expected));
        assert_eq!(
            reboot.space().unwrap(),
            (150, 149 - COMPACT.extra(data.len()) as u64, 1)
        );
    }
}

#[test]
fn interrupted_compaction_reclaims_both_private_chains() {
    let mut v = sized(140);
    v.write(b"doc", b"before\n").unwrap();
    let before = v.space().unwrap();
    v.spill(0, &[1; 14200]).unwrap();
    let mut chunks = 0;
    let mut interrupted = None;
    v.compact_draft(28100, |vol, out| {
        if chunks == 2 {
            interrupted = Some(vol.disk.clone());
        }
        out.fill(2);
        chunks += 1;
        Ok(())
    })
    .unwrap();
    for disk in [interrupted.unwrap(), v.disk] {
        let mut reboot = Volume::mount(disk).unwrap();
        assert_eq!(reboot.space().unwrap(), before);
        assert_eq!(contents(&mut reboot, b"doc"), b"before\n");
    }
}

#[test]
fn draft_disk_full_preserves_accepted_edits_and_original() {
    let mut v = sized(11);
    let old = b"old\n".repeat(900);
    v.write(b"doc", &old).unwrap();
    let before = v.space().unwrap();
    let mut pending = [0; 1024];
    let mut doc = editor::Editor::open(&mut v, b"doc", &mut pending).unwrap();
    let mut changed = 0;
    for i in 1..900 {
        match doc.change(&mut v, b":r", i, b"new") {
            Ok(()) => changed += 1,
            Err(FULL) => break,
            Err(e) => panic!("{e}"),
        }
    }
    let disk_bytes = COMPACT.inline + 2 * COMPACT.payload;
    assert_eq!(changed, (disk_bytes + 1024) / 4);
    assert_eq!(doc.spilled(), disk_bytes);
    assert_eq!(contents(&mut v, b"doc"), old);
    let mut page = [0; editor::PAGE];
    let pos = doc.line(&mut v, changed).unwrap();
    doc.page(&mut v, pos, &mut page).unwrap();
    assert_eq!(&page[..8], b"new\nold\n");
    doc.discard(&mut v).unwrap();
    assert_eq!(v.space().unwrap(), before);
}

#[test]
fn aborted_stream_releases_staging_and_keeps_original() {
    let mut v = fresh();
    v.write(b"doc", b"before\n").unwrap();
    let before = v.space().unwrap();
    let mut chunks = 0;
    let result = v.replace_stream(b"doc", CHUNK * 4, |_, part| {
        if chunks == 2 {
            return Err("interrupted read");
        }
        chunks += 1;
        part.fill(b'x');
        Ok(())
    });
    assert_eq!(result, Err("interrupted read"));
    let mut v = Volume::mount(v.disk).unwrap();
    assert_eq!(contents(&mut v, b"doc"), b"before\n");
    assert_eq!(v.space().unwrap(), before);
}

#[test]
fn replay_keeps_forward_seek_origin_beyond_recent_checkpoints() {
    let mut v = sized(10_000);
    let data: Vec<_> = (0..4 * 1024 * 1024).map(|i| (i % 251) as u8).collect();
    v.write(b"log", &data).unwrap();
    let mut cursor = v.open_cursor(b"log").unwrap();
    let base = 1_500_000;
    cursor.chunk(&mut v, base).unwrap();
    cursor.remember();
    cursor.chunk(&mut v, base + 2_000_000).unwrap();
    v.disk.reads = 0;
    let pos = base + 8192;
    assert_eq!(cursor.chunk(&mut v, pos).unwrap()[0], data[pos]);
    assert!(v.disk.reads < 20, "read {} sectors", v.disk.reads);
}

#[test]
fn distant_page_edits_use_local_reads() {
    let mut v = fresh();
    let line = b"abcdefghijklmnopqrstuvwxyz\n";
    v.write(b"doc", &line.repeat(60000)).unwrap();
    let mut pending = [0; editor::PENDING];
    let mut out = [0; editor::PAGE];
    let mut doc = editor::Editor::open(&mut v, b"doc", &mut pending).unwrap();
    v.disk.reads = 0;
    doc.page(&mut v, editor::FIRST, &mut out).unwrap();
    assert!(v.disk.reads < 3);
    let start = doc.line(&mut v, 50001).unwrap();
    let (_, next) = doc.page(&mut v, start, &mut out).unwrap();
    doc.page(&mut v, next, &mut out).unwrap();
    v.disk.reads = 0;
    doc.page(&mut v, start, &mut out).unwrap();
    doc.change(&mut v, b":r", 50003, b"changed").unwrap();
    doc.page(&mut v, start, &mut out).unwrap();
    assert_eq!(&out[54..62], b"changed\n");
    assert!(v.disk.reads < 60, "read {} sectors", v.disk.reads);
    doc.change(&mut v, b":i", 1, b"prefix").unwrap();
    let moved = doc.line(&mut v, 50004).unwrap();
    doc.page(&mut v, moved, &mut out).unwrap();
    assert_eq!(&out[..8], b"changed\n");
}

#[test]
fn streamed_insert_refuses_full_then_retries() {
    for base in [START, (1 << 32) + 77] {
        let mut v = sized(base + 1800 - START);
        let f = v.fmt;
        f.set(&mut v.h, f.high, base);
        f.set(&mut v.h, f.free, 1800);
        v.write(b"reserve", &vec![0; f.inline + 999 * f.payload])
            .unwrap();
        let capacity = v.edit_capacity(b"doc").unwrap();
        let mut text = Vec::new();
        for i in 0..40000 {
            text.extend_from_slice(format!("line {i:05}\n").as_bytes());
        }
        text.truncate(capacity - editor::PENDING);
        v.write(b"doc", &text).unwrap();
        let mut pending = [0; editor::PENDING];
        let mut doc = editor::Editor::open(&mut v, b"doc", &mut pending).unwrap();
        for i in 0..editor::PENDING / 512 {
            let line = vec![b'a' + (i % 26) as u8; 511];
            doc.change(&mut v, b":i", 1, &line).unwrap();
            text.splice(..0, line.into_iter().chain([b'\n']));
        }
        assert_eq!(doc.change(&mut v, b"append", 0, b"x"), Err(FULL));
        assert_eq!(doc.save(&mut v, b"doc"), Err(FULL));
        assert_eq!(contents(&mut v, b"doc"), text[editor::PENDING..]);
        v.remove(b"reserve", false).unwrap();
        doc.save(&mut v, b"doc").unwrap();
        let mut v = Volume::mount(v.disk).unwrap();
        assert_eq!(v.space().unwrap().1, 1000);
        assert_eq!(contents(&mut v, b"doc"), text);
        for _ in 0..editor::PENDING / 512 {
            doc.change(&mut v, b":d", 1, &[]).unwrap();
        }
        text.drain(..editor::PENDING);
        doc.change(&mut v, b":r", 10001, b"short").unwrap();
        text.splice(110000..110011, b"short\n".iter().copied());
        doc.save(&mut v, b"doc").unwrap();
        let mut v = Volume::mount(v.disk).unwrap();
        assert_eq!(contents(&mut v, b"doc"), text);
        assert_eq!(v.space().unwrap().1, 1799 - f.extra(text.len()) as u64);
        v.remove(b"doc", false).unwrap();
        assert_eq!(v.space().unwrap().1, 1800);
    }
}

// Isolated fixture for test-large.sh. A reserved sparse prefix places the
// node and every data sector above the 32-bit LBA boundary.
#[test]
#[ignore]
fn large_image_fixture() {
    use std::io::{BufWriter, Seek, SeekFrom, Write};
    let mut image = std::fs::File::create_new("wide-test.img").unwrap();
    let base = (1u64 << 32) + 4096;
    let sectors = base
        + if std::env::var_os("RUSTOS_NEAR_FULL").is_some() {
            // The test imports the kernel, all apps (including rustls), and
            // two instrumented copies of tiles. Its reserve writer still
            // fills to <24 blocks before verifying actual ENOSPC in guest.
            WIDE.extra(513usize << 20) as u64 + 6144
        } else {
            1 << 22
        };
    image.set_len(sectors * 512).unwrap();
    let mut v = sized(sectors - START);
    let f = v.fmt;
    let length = 513usize << 20;
    let blocks = f.extra(length) as u64;
    f.set(&mut v.h, f.high, base);
    f.set(&mut v.h, f.free, sectors - base);
    v.transaction(|v| {
        let (id, mut node) = v.create(ROOT, b"huge", FILE)?;
        node[f.text..CRC].fill(b'x');
        node[f.text..f.text + 7].copy_from_slice(b"before\n");
        node[CRC - 1] = b'\n';
        put_long(&mut node, f.len, length as u64);
        f.set(&mut node, f.first, id + 1);
        f.set(&mut node, f.last, id + blocks);
        f.set(&mut v.h, f.high, id + blocks + 1);
        f.set(&mut v.h, f.free, sectors - id - blocks - 1);
        v.stage(id, node)
    })
    .unwrap();
    v.begin().unwrap();
    for (id, page) in v.disk.blocks {
        image.seek(SeekFrom::Start(id * 512)).unwrap();
        image.write_all(&page).unwrap();
    }
    image.seek(SeekFrom::Start((base + 1) * 512)).unwrap();
    let mut out = BufWriter::with_capacity(1 << 20, image);
    let mut page = [b'a'; 512];
    page[CRC - 1] = b'\n';
    for i in 1..=blocks {
        f.set(&mut page, 0, if i == blocks { 0 } else { base + i + 1 });
        if i == blocks {
            page[f.word + (length - f.inline - 1) % f.payload] = b'\n';
        }
        seal(&mut page);
        out.write_all(&page).unwrap();
    }
    out.flush().unwrap();
}

#[derive(Clone, Default)]
struct SimDisk {
    blocks: BTreeMap<u64, Sector>,
    reads: usize,
    fail_after: Option<usize>,
    fail_reads_at: Option<usize>,
    flushes: usize,
    writes: usize,
}

impl SimDisk {
    fn step(&mut self) -> Result<()> {
        if self.fail_after == Some(self.writes) {
            return Err("interrupted");
        }
        self.writes += 1;
        Ok(())
    }
}

impl Blocks for SimDisk {
    fn read(&mut self, lba: u64, out: &mut Sector) -> Result<()> {
        self.reads += 1;
        if self.fail_reads_at == Some(self.writes) {
            return Err("read failed");
        }
        assert!((VOLUME..LBA48_SECTORS).contains(&lba));
        *out = self.blocks.get(&lba).copied().unwrap_or([0; 512]);
        Ok(())
    }
    fn write(&mut self, lba: u64, src: &Sector) -> Result<()> {
        assert!((VOLUME..LBA48_SECTORS).contains(&lba));
        if let Err(e) = self.step() {
            // Simulate a torn sector (including a torn commit header).
            let block = self.blocks.entry(lba).or_insert([0; 512]);
            block[..13].copy_from_slice(&src[..13]);
            return Err(e);
        }
        self.blocks.insert(lba, *src);
        Ok(())
    }
    fn flush(&mut self) -> Result<()> {
        self.flushes += 1;
        self.step()
    }
}

fn sized(count: u64) -> Volume<SimDisk> {
    let mut disk = SimDisk::default();
    format_new(&mut disk, START + count).unwrap();
    Volume::mount(disk).unwrap()
}

fn fresh() -> Volume<SimDisk> {
    sized(DEFAULT_SECTORS - START)
}

#[test]
fn private_download_atomicity_and_editor_isolation() {
    for mut v in [sized(80), sized(1u64 << 33)] {
        v.write(b"old", b"original").unwrap();
        let initial = v.space().unwrap();
        v.spill(0, b"draft").unwrap();
        let bytes = vec![0x5a; CHUNK + 300];
        for b in bytes.chunks(CHUNK) {
            v.download(20, b).unwrap();
        }
        v.download(21, b"unpublished").unwrap();
        v.spool_push(22, b"pipe").unwrap();
        let mut done = false;
        for step in 0..100 {
            let mut trial = Volume::mount_read_only(v.disk.clone()).unwrap();
            trial.read_only = false;
            trial.disk.fail_after = Some(trial.disk.writes + step);
            let result = trial.publish_download(20, b"old");
            trial.disk.fail_after = None;
            let mut mounted = Volume::mount(trial.disk).unwrap();
            let data = contents(&mut mounted, b"old");
            assert!(data == bytes || data == b"original");
            assert_eq!(
                mounted.space().unwrap().1 + mounted.fmt.extra(data.len()) as u64,
                initial.1
            );
            if result.is_ok() {
                assert_eq!(data, bytes);
                done = true;
                break;
            }
        }
        assert!(done);
        v.publish_download(20, b"fresh").unwrap();
        assert_eq!(contents(&mut v, b"fresh"), bytes);
        assert_eq!(v.spill(5, b"!").unwrap().len, 6);
        assert_eq!(v.spool_pop(22, &mut [0; 16]).unwrap(), 4);
        v.remove(b"fresh", false).unwrap();
        let mut v = Volume::mount(v.disk).unwrap();
        assert_eq!(v.space().unwrap(), initial);
        assert_eq!(v.destination(b"./old"), v.destination(b"/old"));
    }
}

#[test]
fn private_fifos_recycle_blocks_on_both_layouts() {
    for mut v in [sized(50), sized(LBA48_SECTORS - START)] {
        let f = v.fmt;
        if f.word == 8 {
            f.set(&mut v.h, f.high, LBA48_SECTORS - 50);
            f.set(&mut v.h, f.free, 50);
        }
        v.write(b"note", b"unchanged").unwrap();
        let initial = v.space().unwrap();
        v.spill(0, b"draft").unwrap();
        v.spool_push(1, b"one").unwrap();
        v.spool_push(2, b"two").unwrap();
        let mut buf = [0; CHUNK];
        let mut expected = Vec::new();
        for i in 0..60 {
            let bytes = vec![i; CHUNK];
            v.spool_push(3, &bytes).unwrap();
            expected.extend(bytes);
            let n = v.spool_pop(3, &mut buf[..CHUNK - 13]).unwrap();
            assert_eq!(n, CHUNK - 13);
            assert_eq!(&buf[..n], &expected[..n]);
            expected.drain(..n);
        }
        assert_eq!(v.space().unwrap().2, initial.2);
        v.reap_spools(|pid| pid != 2).unwrap();
        assert_eq!(v.spool_pop(2, &mut buf).unwrap(), 0);
        assert_eq!(v.spool_pop(1, &mut buf).unwrap(), 3);
        assert_eq!(&buf[..3], b"one");
        let n = v.spool_pop(3, &mut buf).unwrap();
        assert_eq!(&buf[..n], expected.as_slice());
        v.reap_spools(|_| false).unwrap();
        assert_eq!(v.spill(5, b"!").unwrap().len, 6);
        v.discard_draft().unwrap();
        assert_eq!(v.space().unwrap(), initial);
        assert_eq!(contents(&mut v, b"note"), b"unchanged");
    }
}

#[test]
fn interrupted_spills_and_consumption_leave_no_temporary_blocks() {
    let mut v = sized(40);
    v.write(b"data", b"keep").unwrap();
    let initial = v.space().unwrap();
    v.spool_push(1, &[3; CHUNK]).unwrap();
    v.spool_push(2, &[7; CHUNK]).unwrap();
    assert_eq!(v.spool_push(1, &[0; CHUNK]), Err(FULL));
    let mut completed = false;
    for step in 0..250 {
        let mut trial = Volume::mount_read_only(v.disk.clone()).unwrap();
        trial.read_only = false;
        trial.disk.fail_after = Some(trial.disk.writes + step);
        let run = (|| -> Result<()> {
            trial.spool_pop(1, &mut [0; 5500])?;
            trial.spool_push(2, &[8; 4800])?;
            trial.reap_spools(|pid| pid == 2)?;
            trial.reap_spools(|_| false)
        })();
        trial.disk.fail_after = None;
        let mut recovered = Volume::mount(trial.disk).unwrap();
        assert_eq!(recovered.space().unwrap(), initial);
        assert_eq!(contents(&mut recovered, b"data"), b"keep");
        if run.is_ok() {
            completed = true;
            break;
        }
    }
    assert!(completed);
}

fn contents(v: &mut Volume<SimDisk>, path: &[u8]) -> Vec<u8> {
    let mut data = Vec::new();
    v.read(path, |b| {
        data.extend_from_slice(b);
        Ok(())
    })
    .unwrap();
    data
}

fn interrupt(old: &[u8], new: &[u8]) {
    let mut v = fresh();
    v.write(b"note", old).unwrap();
    let disk = v.disk.clone();
    v.write(b"note", new).unwrap();
    let steps = v.disk.writes - disk.writes;
    for stop in 0..steps {
        let mut v = Volume::mount(disk.clone()).unwrap();
        v.disk.fail_after = Some(v.disk.writes + stop);
        assert!(v.write(b"note", new).is_err());
        assert!(v.touch(b"other").is_err());
        v.disk.fail_after = None;
        let mut rebooted = Volume::mount(v.disk).unwrap();
        let data = contents(&mut rebooted, b"note");
        assert!(
            data == old || data == new,
            "torn file after operation {stop}"
        );
        let (total, free, nodes) = rebooted.space().unwrap();
        assert_eq!(nodes, 1);
        assert_eq!(
            total - free,
            1 + COMPACT.extra(data.len()) as u64,
            "leaked space after {stop}"
        );
    }
}

#[test]
fn interrupted_application_replace_preserves_a_complete_file() {
    for size in [500, 1u64 << 33] {
        let mut v = sized(size);
        // Force both entries into a single chain with source at its head.
        let f = v.fmt;
        let temp = (0..10000)
            .map(|i| format!("temp{i}"))
            .find(|s| f.bucket(ROOT, s.as_bytes()) == f.bucket(ROOT, b"dest"))
            .unwrap();
        let tmp = temp.as_bytes();
        let old = [0xa7; 1200];
        let new = [0x42; 2031];
        v.write(b"dest", &old).unwrap();
        v.write(tmp, &new).unwrap();
        let before = v.space().unwrap();
        let disk = v.disk.clone();
        v.replace_name(tmp, b"dest").unwrap();
        let after = v.space().unwrap();
        assert_eq!(after.2, 1);
        assert_eq!(after.1, before.1 + 1 + f.extra(old.len()) as u64);
        assert_eq!(contents(&mut v, b"dest"), new);
        for stop in 0..v.disk.writes - disk.writes {
            let mut v = Volume::mount(disk.clone()).unwrap();
            v.disk.fail_after = Some(v.disk.writes + stop);
            assert!(v.replace_name(tmp, b"dest").is_err());
            v.disk.fail_after = None;
            let mut rebooted = Volume::mount(v.disk).unwrap();
            let data = contents(&mut rebooted, b"dest");
            if data == old {
                assert_eq!(contents(&mut rebooted, tmp), new);
                assert_eq!(rebooted.space().unwrap(), before);
            } else {
                assert_eq!(data, new);
                assert_eq!(rebooted.metadata(tmp), Err(MISSING));
                assert_eq!(rebooted.space().unwrap(), after);
            }
        }
    }
}

#[test]
fn interrupted_writes_publish_only_complete_versions() {
    interrupt(&[0x41; 1103], &[0x42; 2099]);
    interrupt(&[0x41; 900], &[0x42; 32007]);
}

#[test]
fn corrupt_log_recovery_and_refusal_to_format() {
    assert!(Volume::mount(SimDisk::default()).is_err());
    let mut v = fresh();
    v.write(b"a", b"old").unwrap();
    v.write(b"a", b"new").unwrap();
    v.disk.blocks.get_mut(&(BANKS[v.bank] + 1)).unwrap()[3] ^= 1;
    let mut rebooted = Volume::mount(v.disk).unwrap();
    assert!(rebooted.recovered);
    assert_eq!(contents(&mut rebooted, b"a"), b"old");
    rebooted.disk.blocks.get_mut(&BANKS[rebooted.bank]).unwrap()[0] ^= 1;
    assert!(Volume::mount(rebooted.disk).is_err());
}

#[test]
fn data_corruption_is_detected() {
    let mut v = fresh();
    v.write(b"note", b"abc").unwrap();
    v.touch(b"checkpoint").unwrap();
    v.disk.blocks.get_mut(&START).unwrap()[100] ^= 1;
    assert_eq!(v.read(b"note", |_| Ok(())), Err("sector checksum mismatch"));
}

#[test]
fn grow_catalog_until_disk_full_then_reuse_all() {
    let mut v = sized(521);
    for i in 0..521 {
        v.touch(i.to_string().as_bytes()).unwrap();
    }
    let mut v = Volume::mount(v.disk).unwrap();
    assert_eq!(v.space(), Ok((521, 0, 521)));
    assert_eq!(v.mkdir(b"overflow"), Err(FULL));
    v.rename(b"520", b"last").unwrap();
    v.write(b"last", b"inline").unwrap();
    assert_eq!(contents(&mut v, b"last"), b"inline");
    for i in 0..520 {
        v.remove(i.to_string().as_bytes(), false).unwrap();
    }
    v.remove(b"last", false).unwrap();
    let mut v = Volume::mount(v.disk).unwrap();
    assert_eq!(v.space(), Ok((521, 521, 0)));
    let full = vec![42; COMPACT.inline + 520 * COMPACT.payload];
    v.write(b"one", &full).unwrap();
    assert_eq!(v.space(), Ok((521, 0, 1)));
    assert_eq!(contents(&mut v, b"one"), full);
}

#[test]
fn file_can_fill_the_whole_volume_even_beyond_the_default_image() {
    for sectors in [DEFAULT_SECTORS, DEFAULT_SECTORS * 2] {
        let mut v = sized(sectors - START);
        let capacity = v.edit_capacity(b"full").unwrap();
        let mut content = vec![0u8; capacity];
        for (i, b) in content.iter_mut().enumerate() {
            *b = (i % 251) as u8;
        }
        v.write(b"full", &content).unwrap();
        let mut v = Volume::mount(v.disk).unwrap();
        assert_eq!(v.space().unwrap().1, 0);
        assert_eq!(v.append(b"full", b"x"), Err(FULL));
        assert_eq!(v.touch(b"other"), Err(FULL));
        let mut offset = 0;
        v.read(b"full", |part| {
            assert_eq!(part, &content[offset..offset + part.len()]);
            offset += part.len();
            Ok(())
        })
        .unwrap();
        assert_eq!(offset, capacity);
        v.remove(b"full", false).unwrap();
        assert_eq!(v.space().unwrap().1, sectors - START);
        eprintln!("{sectors} sectors, {capacity} bytes, no free blocks left");
    }
}

#[test]
fn full_disk_rewrite_shrink_append_and_delete() {
    for count in [1, 2, 20, 45, 177] {
        let mut v = sized(count);
        let capacity = COMPACT.inline + (count as usize - 1) * COMPACT.payload;
        let mut expected = vec![13; capacity];
        v.write(b"file", &expected).unwrap();
        assert_eq!(v.append(b"file", b"!"), Err(FULL));
        assert_eq!(v.write(b"file", &vec![0; capacity + 1]), Err(FULL));
        assert_eq!(contents(&mut v, b"file"), expected);
        if count > 19 {
            assert_eq!(v.write(b"file", &vec![99; capacity]), Err(FULL));
            assert_eq!(contents(&mut v, b"file"), expected);
        } else {
            expected.fill(99);
            v.write(b"file", &expected).unwrap();
        }
        let mut v = Volume::mount(v.disk).unwrap();
        assert_eq!(contents(&mut v, b"file"), expected);
        for n in [capacity - 1, capacity / 2, 1, 0] {
            if COMPACT.extra(n) > TX - 6 {
                assert_eq!(v.write(b"file", &expected[..n]), Err(FULL));
                assert_eq!(contents(&mut v, b"file"), expected);
                continue;
            }
            v.write(b"file", &expected[..n]).unwrap();
            assert_eq!(contents(&mut v, b"file"), expected[..n]);
            for chunk in expected[n..].chunks(483) {
                v.append(b"file", chunk).unwrap();
            }
            assert_eq!(contents(&mut v, b"file"), expected);
        }
        v.remove(b"file", false).unwrap();
        assert_eq!(v.space(), Ok((count, count, 0)));
    }
}

#[test]
fn fragmented_chains_and_deep_folders() {
    let mut v = sized(340);
    for _ in 0..160 {
        v.mkdir(b"d").unwrap();
        v.cd(b"d").unwrap();
    }
    let mut cwd = Vec::new();
    v.pwd(|part| cwd.extend_from_slice(part)).unwrap();
    assert_eq!(cwd, b"/d".repeat(160));
    for n in 0..90 {
        v.write(n.to_string().as_bytes(), &[5; 512]).unwrap();
    }
    for n in (0..90).step_by(2) {
        v.remove(n.to_string().as_bytes(), false).unwrap();
    }
    let data: Vec<_> = (0..44000).map(|i| (i % 251) as u8).collect();
    v.write(b"big", &data).unwrap();
    let mut v = Volume::mount(v.disk).unwrap();
    v.cd(&cwd).unwrap();
    assert_eq!(contents(&mut v, b"big"), data);
    for n in (1..90).step_by(2) {
        assert_eq!(contents(&mut v, n.to_string().as_bytes()), [5; 512]);
    }
}

#[test]
fn tree_invariants_and_relative_paths() {
    let mut v = fresh();
    v.mkdir(b"a").unwrap();
    v.mkdir(b"/a/b").unwrap();
    assert!(v.rename(b"a", b"a/b/c").is_err());
    assert!(v.mkdir(b"a").is_err());
    v.cd(b"a//b/").unwrap();
    v.write(b"../msg", b"text").unwrap();
    assert!(v.cd(b"../msg").is_err());
    assert!(v.remove(b".", true).is_err());
    assert!(v.remove(b"/a", true).is_err());
    assert!(v.remove(b"/", true).is_err());
    assert!(v.write(b"/a", b"bad").is_err());
    assert!(v.rename(b"../msg", b"/a/b").is_err());
    assert!(v.touch(&[b'x'; NAME + 1]).is_err());
    v.touch(&[b'x'; NAME]).unwrap();
    v.rename(b"/a", b"/docs").unwrap();
    let mut cwd = Vec::new();
    v.pwd(|part| cwd.extend_from_slice(part)).unwrap();
    assert_eq!(cwd, b"/docs/b");
    let mut v = Volume::mount(v.disk).unwrap();
    assert_eq!(contents(&mut v, b"/../docs/./msg"), b"text");
}

#[test]
fn boot_mount_reads_journal_without_recovery_writes() {
    let mut v = fresh();
    v.mkdir(b"boot").unwrap();
    v.write(KERNEL_PATH, &[7; 66000]).unwrap();
    v.spill(0, &[1; 8000]).unwrap();
    let writes = v.disk.writes;
    let mut ro = Volume::mount_read_only(v.disk).unwrap();
    assert_eq!(contents(&mut ro, KERNEL_PATH), vec![7; 66000]);
    assert!(ro.touch(b"x").is_err());
    assert_eq!(ro.disk.writes, writes);
    let mut v = Volume::mount(ro.into_disk())
        .unwrap()
        .protect_boot()
        .unwrap();
    assert!(v.disk.writes > writes);
    v.cd(b"boot").unwrap();
    assert!(v.patch(b"./kernel.elf", 4, b"oops").is_err());
    assert!(v.rename(b"../boot", b"/old").is_err());
    assert_eq!(contents(&mut v, KERNEL_PATH), vec![7; 66000]);
}

// Run by tools/test-loader.sh in its own empty subdirectory of target.
#[test]
#[ignore]
fn boot_image_fixtures() {
    let normal = std::fs::read("../rust-os.img").unwrap();
    let kernel = std::fs::read("../kernel.elf").unwrap();
    let large = std::fs::read("../boot-growth/x86_64-unknown-linux-gnu/release/os").unwrap();
    assert!(large.len() > 2 << 20);
    let save = |path: &str, disk: &SimDisk| {
        let mut bytes = vec![0; DEFAULT_SECTORS as usize * 512];
        bytes[..65536].copy_from_slice(&normal[..65536]);
        for (&id, page) in &disk.blocks {
            let at = id as usize * 512;
            bytes[at..at + 512].copy_from_slice(page);
        }
        std::fs::write(path, bytes).unwrap();
    };
    let mut v = fresh();
    v.mkdir(b"boot").unwrap();
    save("missing.img", &v.disk);
    v.write(KERNEL_PATH, b"user data").unwrap();
    save("conflict.img", &v.disk);
    v.remove(KERNEL_PATH, false).unwrap();
    for (name, at, word) in [
        ("magic.img", 0, 0u64),
        ("entry.img", 24, 0x80000),
        ("offset.img", 64 + 8, u64::MAX - 4095),
        ("address.img", 64 + 16, 0x90000),
        ("memory.img", 64 + 56 * 2 + 40, 128 << 20),
    ] {
        let mut invalid = kernel.clone();
        invalid[at..at + 8].copy_from_slice(&word.to_le_bytes());
        v.write(KERNEL_PATH, &invalid).unwrap();
        save(name, &v.disk);
    }
    v.write(KERNEL_PATH, &kernel).unwrap();
    v.touch(b"checkpoint").unwrap();
    let node = v.file(KERNEL_PATH).unwrap().unwrap().1;
    let first = v.fmt.get(&node, v.fmt.first);
    v.disk.blocks.get_mut(&first).unwrap()[25] ^= 0x80;
    save("crc.img", &v.disk);

    let mut v = fresh();
    v.mkdir(b"boot").unwrap();
    for i in 0..100 {
        v.touch(format!("node{i}").as_bytes()).unwrap();
    }
    for i in (0..100).step_by(2) {
        v.remove(format!("node{i}").as_bytes(), false).unwrap();
    }
    v.write(KERNEL_PATH, &large).unwrap();
    let n = v.file(KERNEL_PATH).unwrap().unwrap().1;
    let first = v.fmt.get(&n, v.fmt.first);
    assert_ne!(v.fmt.get(&v.page(first).unwrap(), 0), first + 1);
    save("fragmented.img", &v.disk);

    let mut bad = normal.clone();
    let offsets: Vec<_> = bad[..512]
        .windows(3)
        .enumerate()
        .filter_map(|(i, b)| (b == [0x0f, 0xb7, 0xfd]).then_some(i))
        .collect();
    assert_eq!(offsets.len(), 1);
    bad[offsets[0]..offsets[0] + 3].copy_from_slice(&[0x31, 0xff, 0x90]);
    std::fs::write("map.img", bad).unwrap();
    let mut bad = normal;
    bad[1000] ^= 1;
    std::fs::write("loader.img", bad).unwrap();
}

#[test]
fn bounded_name_scan_filters_restarts_and_rejects_stale_cursor() {
    for mut v in [fresh(), sized((1u64 << 32) + 3000)] {
        v.mkdir(b"docs").unwrap();
        let mut expected = Vec::new();
        for i in 0..127 {
            let name = format!("doc{i:03}");
            v.touch(format!("docs/{name}").as_bytes()).unwrap();
            expected.push(name.into_bytes());
            v.touch(format!("outside{i}").as_bytes()).unwrap();
        }
        let mut stale = v.start_names(b"/docs").unwrap();
        assert!(!v.scan_names(&mut stale, |_| {}).unwrap());
        v.touch(b"unrelated").unwrap();
        assert_eq!(
            v.scan_names(&mut stale, |_| panic!("stale entry")),
            Err("volume changed")
        );
        let mut scan = v.start_names(b"/docs").unwrap();
        let mut names = Vec::new();
        let mut rounds = 0;
        loop {
            let before = names.len();
            let done = v.scan_names(&mut scan, |n| names.push(n.to_vec())).unwrap();
            assert!(names.len() - before <= 42);
            rounds += 1;
            assert!(rounds <= 260, "cursor failed to advance");
            if done {
                break;
            }
        }
        names.sort();
        assert_eq!(names, expected);
    }
}
