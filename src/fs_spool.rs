//! Anonymous, journalled FIFOs. One per process, never in the directory
//! index. The head fits previously zero padding in both RustFS layouts.
//! Reuse store/free_data with the inline area reserved for FIFO metadata.
use super::*;

const SPOOL: u64 = 0xffff_fffd;
// A download has normal file layout, including the inline prefix. It can
// become a directory entry without copying the data chain, even at ENOSPC.
const DOWNLOAD: u64 = 0xffff_fffc;
pub(super) const SNAPSHOT: u64 = 0xffff_fffb;

impl<D: Blocks> Volume<D> {
    pub(super) fn spool_node(&mut self, id: u64) -> Result<Sector> {
        let f = self.fmt;
        if id < START {
            return Err(BAD);
        }
        let p = self.page(id)?;
        let size = long(&p, f.len) as usize;
        let kind = f.get(&p, 0);
        let skip = if kind == SPOOL {
            get(&p, f.text) as usize
        } else {
            0
        };
        let count = f.extra(size);
        if !matches!(kind, SPOOL | DOWNLOAD | SNAPSHOT)
            || f.get(&p, f.parent) > u32::MAX as u64
            || (f.get(&p, f.parent) == 0) != (kind == SNAPSHOT)
            || kind == SNAPSHOT && (size < 48 || &p[f.text..f.text + 8] != b"RUSTDOC1")
            || skip >= f.payload
            || kind == SPOOL && size < f.inline + skip
            || (size == f.inline + skip && skip != 0)
            || count >= (f.get(&self.h, 16) - START) as usize
            || (count == 0) != (f.get(&p, f.first) == 0)
            || (count == 0) != (f.get(&p, f.last) == 0)
            || (count != 0 && (f.get(&p, f.first) < START || f.get(&p, f.last) < START))
        {
            return Err(BAD);
        }
        Ok(p)
    }

    pub(super) fn detach_draft(&mut self, target: u64) -> Result<()> {
        let f = self.fmt;
        let mut id = f.get(&self.h, DRAFT - f.word);
        let mut prev = 0;
        for _ in START..f.get(&self.h, f.high) {
            let node = self.spool_node(id)?;
            let next = f.get(&node, f.link);
            if id == target
                && f.get(&node, 0) == DOWNLOAD
                && f.get(&node, f.parent) == self.draft_owner as u64
            {
                return self.detach_private(prev, next);
            }
            prev = id;
            id = next;
        }
        Err(BAD)
    }
    pub(super) fn spool_for(&mut self, pid: u32) -> Result<Option<(u64, Sector)>> {
        let f = self.fmt;
        let mut id = f.get(&self.h, DRAFT - f.word);
        for _ in START..f.get(&self.h, f.high) {
            if id == 0 {
                return Ok(None);
            }
            let p = self.spool_node(id)?;
            if pid != 0 && f.get(&p, f.parent) == pid as u64 {
                return Ok(Some((id, p)));
            }
            id = f.get(&p, f.link);
        }
        if id != 0 {
            return Err(BAD);
        }
        Ok(None)
    }

    pub fn spool_push(&mut self, pid: u32, bytes: &[u8]) -> Result<()> {
        self.push_private(pid, bytes, SPOOL)
    }

    pub fn download(&mut self, pid: u32, bytes: &[u8]) -> Result<()> {
        self.push_private(pid, bytes, DOWNLOAD)
    }

    fn push_private(&mut self, pid: u32, bytes: &[u8], kind: u64) -> Result<()> {
        let f = self.fmt;
        if (kind == SPOOL && bytes.is_empty()) || bytes.len() > CHUNK || pid == 0 {
            return Err(BAD);
        }
        let file = match self.spool_for(pid)? {
            Some(file) if f.get(&file.1, 0) == kind => file,
            Some(_) => return Err(BAD),
            None => {
                let mut p = [0; 512];
                f.set(&mut p, 0, kind);
                f.set(&mut p, f.parent, pid as u64);
                if kind == SPOOL {
                    put_long(&mut p, f.len, f.inline as u64);
                }
                let root = DRAFT - f.word;
                f.set(&mut p, f.link, f.get(&self.h, root));
                let mut id = 0;
                self.transaction(|v| {
                    id = v.allocate()?;
                    f.set(&mut v.h, root, id);
                    v.stage(id, p)
                })?;
                (id, p)
            }
        };
        let size = long(&file.1, f.len) as usize;
        if bytes.is_empty() {
            return Ok(());
        }
        if f.extra(size + bytes.len()) - f.extra(size) > f.get(&self.h, f.free) as usize {
            return Err(FULL);
        }
        self.store(Some(file), 0, b"", bytes, true).map(|_| ())
    }

    // Consume a prefix and return whole sectors immediately, even when
    // tail must retain the rest of the same (possibly very long) line.
    pub fn spool_pop(&mut self, pid: u32, out: &mut [u8]) -> Result<usize> {
        let f = self.fmt;
        if out.len() > CHUNK {
            return Err(BAD);
        }
        let Some((id, mut p)) = self.spool_for(pid)? else {
            return Ok(0);
        };
        if f.get(&p, 0) != SPOOL {
            return Err(BAD);
        }
        let mut size = long(&p, f.len) as usize - f.inline;
        let mut skip = get(&p, f.text) as usize;
        let count = out.len().min(size - skip);
        if count == 0 {
            return Ok(0);
        }
        self.transaction(|v| {
            let mut used = 0;
            while used < count {
                let head = f.get(&p, f.first);
                let sector = v.page(head)?;
                let width = size.min(f.payload);
                let n = (width - skip).min(count - used);
                out[used..used + n].copy_from_slice(&sector[f.word + skip..f.word + skip + n]);
                used += n;
                skip += n;
                if skip == width {
                    let next = f.get(&sector, 0);
                    if (next == 0) != (size == width) || (next == 0) != (head == f.get(&p, f.last))
                    {
                        return Err(BAD);
                    }
                    f.set(&mut p, f.first, next);
                    if next == 0 {
                        f.set(&mut p, f.last, 0);
                    }
                    v.free_node(head)?;
                    size -= width;
                    skip = 0;
                }
            }
            set(&mut p, f.text, skip as u32);
            put_long(&mut p, f.len, (size + f.inline) as u64);
            v.stage(id, p)
        })?;
        Ok(count)
    }

    // Compare canonical directory/name pairs, including for a new editor file.
    pub fn destination(&mut self, path: &[u8]) -> Result<(u64, [u8; NAME])> {
        let (parent, name) = self.parent_name(path)?;
        let mut key = [0; NAME];
        key[..name.len()].copy_from_slice(name);
        Ok((parent, key))
    }
    pub(super) fn detach_private(&mut self, prev: u64, next: u64) -> Result<()> {
        let f = self.fmt;
        if prev == 0 {
            f.set(&mut self.h, DRAFT - f.word, next);
        } else {
            let mut parent = self.spool_node(prev)?;
            f.set(&mut parent, f.link, next);
            self.stage(prev, parent)?;
        }
        Ok(())
    }
    pub fn publish_download(&mut self, pid: u32, path: &[u8]) -> Result<()> {
        let f = self.fmt;
        let old = self.mutable_file(path)?;
        let (parent, name) = self.parent_name(path)?;
        let mut id = f.get(&self.h, DRAFT - f.word);
        let mut prev = 0;
        for _ in START..f.get(&self.h, f.high) {
            if id == 0 {
                break;
            }
            let mut p = self.spool_node(id)?;
            let next = f.get(&p, f.link);
            if f.get(&p, f.parent) == pid as u64 && f.get(&p, 0) == DOWNLOAD {
                return self.transaction(|v| {
                    v.detach_private(prev, next)?;
                    if let Some((dest, mut node)) = old {
                        v.free_data(&node)?;
                        node[f.first..f.name].copy_from_slice(&p[f.first..f.name]);
                        node[f.text..CRC].copy_from_slice(&p[f.text..CRC]);
                        v.free_node(id)?;
                        v.stage(dest, node)
                    } else {
                        f.set(&mut p, 0, FILE);
                        v.link(id, &mut p, parent, name);
                        let count = f.get(&v.h, f.count);
                        f.set(&mut v.h, f.count, count + 1);
                        v.stage(id, p)
                    }
                });
            }
            prev = id;
            id = next;
        }
        Err(MISSING)
    }
    // Each unlink is atomic and independently restartable after a reset.
    pub fn reap_spools(&mut self, mut keep: impl FnMut(u32) -> bool) -> Result<()> {
        let f = self.fmt;
        let root = DRAFT - f.word;
        let mut id = f.get(&self.h, root);
        let mut prev = 0;
        for _ in START..f.get(&self.h, f.high) {
            if id == 0 {
                return Ok(());
            }
            let p = self.spool_node(id)?;
            let next = f.get(&p, f.link);
            if f.get(&p, 0) == SNAPSHOT || keep(f.get(&p, f.parent) as u32) {
                prev = id;
            } else {
                self.transaction(|v| {
                    v.detach_private(prev, next)?;
                    v.free_data(&p)?;
                    v.free_node(id)
                })?;
            }
            id = next;
        }
        if id != 0 {
            return Err(BAD);
        }
        Ok(())
    }
}
