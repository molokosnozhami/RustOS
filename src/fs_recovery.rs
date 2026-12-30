//! Document checkpoints live in the private list, never the directory index.
//! PID 0 is reserved; older writers reject the unknown kind before mounting.
//! The journal generation identifies a version even after a sector is reused.
use super::*;
use spool::SNAPSHOT;

const HEADER: usize = 48;

impl<D: Blocks> Volume<D> {
    fn snapshots(
        &mut self,
        mut visit: impl FnMut(u64, u64, &Sector) -> bool,
    ) -> Result<(u64, u64, Sector)> {
        let f = self.fmt;
        let mut id = f.get(&self.h, DRAFT - f.word);
        let mut prev = 0;
        for _ in START..f.get(&self.h, f.high) {
            if id == 0 {
                break;
            }
            let p = self.spool_node(id)?;
            if f.get(&p, 0) == SNAPSHOT && visit(long(&p, f.text + 8), long(&p, f.text + 16), &p) {
                return Ok((prev, id, p));
            }
            prev = id;
            id = f.get(&p, f.link);
        }
        if id == 0 {
            Err(MISSING)
        } else {
            Err(BAD)
        }
    }
    pub(super) fn check_pin(&mut self, id: u64) -> Result<()> {
        let own = self.retiring;
        match self.snapshots(|key, base, _| base == id && key != own) {
            Ok(_) => Err(PINNED),
            Err(MISSING) => Ok(()),
            Err(e) => Err(e),
        }
    }
    fn unlink_point(&mut self, key: u64) -> Result<()> {
        if key == 0 {
            return Ok(());
        }
        let (prev, id, p) = self.snapshots(|k, _, _| k == key)?;
        self.detach_private(prev, self.fmt.get(&p, self.fmt.link))?;
        self.free_data(&p)?;
        self.free_node(id)
    }
    pub(super) fn retire(&mut self) -> Result<()> {
        self.unlink_point(self.retiring)
    }
    pub fn discard_point(&mut self, key: u64) -> Result<()> {
        if key == 0 {
            return Ok(());
        }
        self.transaction(|v| v.unlink_point(key))
    }
    // Only the final transaction, never a TEMP or spill write, removes the point.
    pub fn publishing(
        &mut self,
        key: u64,
        save: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        self.retiring = key;
        let r = save(self);
        self.retiring = 0;
        r
    }

    fn absolute(&mut self, path: &[u8], out: &mut [u8]) -> Result<usize> {
        let mut at = 0;
        if !path.starts_with(b"/") {
            self.pwd(|part| {
                if let Some(dst) = out.get_mut(at..at + part.len()) {
                    dst.copy_from_slice(part)
                }
                at += part.len();
            })?;
            if at > 1 && at < out.len() {
                out[at] = b'/';
                at += 1
            }
        }
        out.get_mut(at..at + path.len())
            .ok_or("recovery path too long")?
            .copy_from_slice(path);
        Ok(at + path.len())
    }
    pub fn capture(
        &mut self,
        previous: u64,
        path: &[u8],
        base: (u64, usize),
        length: usize,
        body: usize,
        mut emit: impl FnMut(&mut Self, &mut [u8]) -> Result<()>,
    ) -> Result<u64> {
        let f = self.fmt;
        let mut pre = [0; HEADER + 1024];
        let n = self.absolute(path, &mut pre[HEADER..])?;
        let key = long(&self.h, 8).checked_add(1).ok_or(BAD)?;
        let size = HEADER + n + body;
        if f.extra(size) + 1 > f.get(&self.h, f.free) as usize {
            return Err(FULL);
        }
        pre[..8].copy_from_slice(b"RUSTDOC1");
        for (i, x) in [key, base.0, base.1 as u64, length as u64, n as u64]
            .iter()
            .enumerate()
        {
            pre[8 + i * 8..16 + i * 8].copy_from_slice(&x.to_le_bytes());
        }
        let mut prefix = &pre[..HEADER + n];
        let mut fresh = self.stage_stream(size, |v, out| {
            let part = prefix.len().min(out.len());
            out[..part].copy_from_slice(&prefix[..part]);
            prefix = &prefix[part..];
            emit(v, &mut out[part..])
        })?;
        self.transaction(|v| {
            v.unlink_point(previous)?;
            let id = v.allocate()?;
            f.set(&mut fresh, 0, SNAPSHOT);
            f.set(&mut fresh, f.link, f.get(&v.h, DRAFT - f.word));
            f.set(&mut v.h, DRAFT - f.word, id);
            f.set(&mut v.h, STAGING, 0);
            v.stage(id, fresh)
        })?;
        Ok(key)
    }

    // Newest first, stable keys rather than mutable row numbers for actions.
    pub fn point(&mut self, index: usize, path: &mut [u8]) -> Result<(u64, usize, usize, bool)> {
        let f = self.fmt;
        let mut i = 0;
        let (_, id, p) = self.snapshots(|_, _, _| {
            i += 1;
            i - 1 == index
        })?;
        let key = long(&p, f.text + 8);
        let base = long(&p, f.text + 16);
        let length = long(&p, f.text + 32) as usize;
        let n = long(&p, f.text + 40) as usize;
        let dst = path.get_mut(..n).ok_or(BAD)?;
        self.cursor(id, p).exact(self, HEADER, dst)?;
        Ok((key, length, n, base != 0))
    }
    fn reader(&mut self, key: u64) -> Result<Reader> {
        let f = self.fmt;
        let (_, id, p) = self.snapshots(|k, _, _| k == key)?;
        let base = long(&p, f.text + 16);
        let mut source = None;
        if base != 0 {
            if base < START {
                return Err(BAD);
            }
            let node = self.node(base)?;
            if f.get(&node, 0) != FILE || long(&node, f.len) != long(&p, f.text + 24) {
                return Err(BAD);
            }
            source = Some(self.cursor(base, node));
        }
        let n = long(&p, f.text + 40) as usize;
        if !(1..=1024).contains(&n) {
            return Err(BAD);
        }
        Ok(Reader {
            record: self.cursor(id, p),
            source,
            at: HEADER + n,
            remaining: long(&p, f.text + 32) as usize,
            part: 0,
            start: 0,
        })
    }
    pub fn preview(&mut self, key: u64, offset: usize, out: &mut [u8]) -> Result<usize> {
        let mut r = self.reader(key)?;
        let size = r.remaining.saturating_sub(offset).min(out.len());
        if size != 0 {
            r.take(self, offset, &mut out[..size])?
        }
        Ok(size)
    }
    pub(super) fn validate_point(&mut self, key: u64) -> Result<()> {
        self.export_point(key, |_| Ok(()))
    }
    pub fn export_point(
        &mut self,
        key: u64,
        mut emit: impl FnMut(&[u8]) -> Result<()>,
    ) -> Result<()> {
        let mut r = self.reader(key)?;
        let mut buf = [0; CHUNK];
        if r.remaining == 0 {
            return r.take(self, 0, &mut []);
        }
        while r.remaining != 0 {
            let n = r.remaining.min(CHUNK);
            r.take(self, 0, &mut buf[..n])?;
            emit(&buf[..n])?;
        }
        Ok(())
    }
    pub fn restore(&mut self, key: u64, dest: &[u8]) -> Result<()> {
        if self.file(dest)?.is_some() {
            return Err(EXISTS);
        }
        let mut r = self.reader(key)?;
        self.publishing(key, |v| {
            v.replace_stream(dest, r.remaining, |v, out| r.take(v, 0, out))
        })
    }
}

impl FileCursor {
    fn exact<D: Blocks>(
        &mut self,
        v: &mut Volume<D>,
        mut pos: usize,
        mut out: &mut [u8],
    ) -> Result<()> {
        while !out.is_empty() {
            let src = self.chunk(v, pos)?;
            let n = src.len().min(out.len());
            if n == 0 {
                return Err(BAD);
            }
            out[..n].copy_from_slice(&src[..n]);
            out = &mut out[n..];
            pos += n;
        }
        Ok(())
    }
}
struct Reader {
    record: FileCursor,
    source: Option<FileCursor>,
    at: usize,
    remaining: usize,
    part: usize,
    start: usize,
}
impl Reader {
    fn take<D: Blocks>(
        &mut self,
        v: &mut Volume<D>,
        mut skip: usize,
        mut out: &mut [u8],
    ) -> Result<()> {
        while !out.is_empty() {
            if self.part == 0 {
                let mut pair = [0; 16];
                self.record.exact(v, self.at, &mut pair)?;
                self.at += 16;
                self.start = usize::from_le_bytes(pair[..8].try_into().unwrap());
                self.part = usize::from_le_bytes(pair[8..].try_into().unwrap());
                let (at, end) = if self.start == usize::MAX {
                    (self.at, self.record.len)
                } else {
                    (self.start, self.source.as_ref().ok_or(BAD)?.len)
                };
                if self.part == 0
                    || self.part > self.remaining
                    || self.part > end.saturating_sub(at)
                {
                    return Err(BAD);
                }
            }
            let drop = self.part.min(skip);
            skip -= drop;
            let n = (self.part - drop).min(out.len());
            let (src, at) = if self.start == usize::MAX {
                (&mut self.record, &mut self.at)
            } else {
                (self.source.as_mut().ok_or(BAD)?, &mut self.start)
            };
            *at += drop;
            src.exact(v, *at, &mut out[..n])?;
            *at += n;
            self.part -= n + drop;
            self.remaining -= n + drop;
            out = &mut out[n..];
        }
        if self.remaining == 0 && self.at != self.record.len {
            return Err(BAD);
        }
        Ok(())
    }
}
