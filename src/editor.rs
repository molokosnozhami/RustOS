//! Line editor backed by an ordered list of spans from the original file
//! and a logical insertion stream (a private disk draft plus its RAM tail).
#[cfg(not(test))]
use crate::fs::{Blocks, FileCursor, Result, Volume, EDIT_BYTES, FULL, SAVED};
#[cfg(test)]
use crate::{Blocks, FileCursor, Result, Volume, EDIT_BYTES, FULL, SAVED};

use crate::Buffer;
pub const PAGE: usize = 8192;
pub const PENDING: usize = EDIT_BYTES;
const ROWS: usize = 16;
const LIMIT: usize = 1024;
const NO_LINE: &str = "no such line";

#[derive(Clone, Copy, Default)]
struct Span {
    start: usize,
    len: usize,
    inserted: bool,
}

#[derive(Clone, Copy)]
pub struct Position {
    pub offset: usize,
    pub line: usize,
    pub continued: bool,
}
pub const FIRST: Position = Position {
    offset: 0,
    line: 1,
    continued: false,
};

enum Pending<'a> {
    Slice(&'a mut [u8]),
    #[cfg(not(test))]
    Private(Buffer<u8, PENDING>),
}
impl core::ops::Deref for Pending<'_> {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match self {
            Self::Slice(b) => b,
            #[cfg(not(test))]
            Self::Private(b) => &b[..],
        }
    }
}
impl core::ops::DerefMut for Pending<'_> {
    fn deref_mut(&mut self) -> &mut [u8] {
        match self {
            Self::Slice(b) => b,
            #[cfg(not(test))]
            Self::Private(b) => &mut b[..],
        }
    }
}
pub struct Editor<'a> {
    source: FileCursor,
    draft: Option<FileCursor>,
    padding: usize,
    pieces: Buffer<Span, LIMIT>,
    count: usize,
    added: Pending<'a>,
    used: usize,
    pub length: usize,
    pub dirty: bool,
    pub point: u64,
    pub pending: bool,
    closed: bool,
    capacity: usize,
    anchor: Position,
}

impl<'a> Editor<'a> {
    #[cfg(not(test))]
    pub fn private<D: Blocks>(v: &mut Volume<D>, path: &[u8]) -> Result<Self> {
        let mut doc = Self::open(v, path, &mut [])?;
        doc.added = Pending::Private(Buffer::filled(0)?);
        Ok(doc)
    }
    pub fn bytes<D: Blocks>(
        &mut self,
        v: &mut Volume<D>,
        mut pos: usize,
        out: &mut [u8],
    ) -> Result<usize> {
        if self.closed {
            return Err(SAVED);
        }
        let n = self.length.checked_sub(pos).ok_or("offset")?.min(out.len());
        self.fill(v, &mut pos, &mut out[..n])?;
        Ok(n)
    }
    pub fn open<D: Blocks>(v: &mut Volume<D>, path: &[u8], added: &'a mut [u8]) -> Result<Self> {
        let capacity = v.edit_capacity(path)?;
        let source = v.open_cursor(path)?;
        let length = source.len;
        let mut pieces = Buffer::<Span, LIMIT>::filled(Span::default())?;
        pieces[0].len = length;
        Ok(Self {
            source,
            draft: None,
            padding: 0,
            pieces,
            count: usize::from(length != 0),
            added: Pending::Slice(added),
            used: 0,
            length,
            dirty: false,
            point: 0,
            pending: false,
            closed: false,
            capacity,
            anchor: FIRST,
        })
    }

    pub fn spilled(&self) -> usize {
        self.draft.as_ref().map_or(0, |d| d.len - self.padding)
    }

    pub fn discard<D: Blocks>(self, v: &mut Volume<D>) -> Result<()> {
        self.abandon(v)?;
        v.discard_draft()
    }

    pub fn abandon<D: Blocks>(&self, v: &mut Volume<D>) -> Result<()> {
        v.discard_point(self.point)
    }

    pub fn snapshot<D: Blocks>(&mut self, v: &mut Volume<D>, path: &[u8]) -> Result<u64> {
        if self.closed {
            return Err(SAVED);
        }
        if !self.pending {
            return Ok(self.point);
        }
        let pin = self.source.len > PAGE && self.pieces[..self.count].iter().any(|s| !s.inserted);
        let source = if pin {
            (self.source.node_id, self.source.len)
        } else {
            (0, 0)
        };
        let body = self.pieces[..self.count]
            .iter()
            .map(|s| 16 + if !pin || s.inserted { s.len } else { 0 })
            .sum();
        let (mut index, mut at, mut offset) = (0, 0, 0);
        self.point = v.capture(self.point, path, source, self.length, body, |v, mut out| {
            while !out.is_empty() {
                let p = self.pieces[index];
                let literal = !pin || p.inserted;
                if at < 16 {
                    let mut pair = [0; 16];
                    pair[..8]
                        .copy_from_slice(&if literal { usize::MAX } else { p.start }.to_le_bytes());
                    pair[8..].copy_from_slice(&p.len.to_le_bytes());
                    let n = (16 - at).min(out.len());
                    out[..n].copy_from_slice(&pair[at..at + n]);
                    out = &mut out[n..];
                    at += n;
                }
                if at >= 16 && literal {
                    let n = out.len().min(p.len - (at - 16));
                    self.fill(v, &mut offset, &mut out[..n])?;
                    at += n;
                    out = &mut out[n..];
                }
                if at >= 16 && (!literal || at - 16 == p.len) {
                    if !literal {
                        offset += p.len;
                    }
                    index += 1;
                    at = 0;
                }
            }
            Ok(())
        })?;
        self.pending = false;
        Ok(self.point)
    }

    fn locate(&self, mut pos: usize) -> (usize, usize) {
        for (i, p) in self.pieces[..self.count].iter().enumerate() {
            if pos < p.len {
                return (i, pos);
            }
            pos -= p.len;
        }
        (self.count, 0)
    }

    fn chunk<D: Blocks>(&mut self, v: &mut Volume<D>, pos: usize) -> Result<&[u8]> {
        if self.closed {
            return Err(SAVED);
        }
        let (i, skip) = self.locate(pos);
        if i == self.count {
            return Err("unexpected end of file");
        }
        let p = self.pieces[i];
        let at = p.start + skip;
        let data = if p.inserted {
            let disk = self.spilled();
            if at >= disk {
                &self.added[at - disk..self.used]
            } else {
                self.draft.as_mut().unwrap().chunk(v, self.padding + at)?
            }
        } else {
            self.source.chunk(v, at)?
        };
        Ok(&data[..data.len().min(p.len - skip)])
    }

    fn fill<D: Blocks>(
        &mut self,
        v: &mut Volume<D>,
        offset: &mut usize,
        mut out: &mut [u8],
    ) -> Result<()> {
        while !out.is_empty() {
            let chunk = self.chunk(v, *offset)?;
            let n = out.len().min(chunk.len());
            out[..n].copy_from_slice(&chunk[..n]);
            out = &mut out[n..];
            *offset += n;
        }
        Ok(())
    }

    // The entire insertion stream can be published directly for a new file
    // or a pure append. Return the number of original bytes to preserve.
    fn direct_prefix(&self) -> Option<usize> {
        let (prefix, tail) = match &self.pieces[..self.count] {
            [b] => (0, b),
            [a, b] if !a.inserted && a.len == self.source.len => (a.len, b),
            _ => return None,
        };
        (tail.inserted && tail.start == 0 && tail.len == self.spilled() + self.used)
            .then_some(prefix)
    }

    fn spill<D: Blocks>(&mut self, v: &mut Volume<D>, n: usize) -> Result<()> {
        if n == 0 {
            return Ok(());
        }
        let padding = if self.draft.is_some() {
            self.padding
        } else {
            v.draft_padding(self.direct_prefix().unwrap_or(0))
        };
        let next = v.spill(padding + self.spilled(), &self.added[..n])?;
        self.draft = Some(next);
        self.padding = padding;
        self.added.copy_within(n..self.used, 0);
        self.used -= n;
        Ok(())
    }

    // Drop superseded edits before spending disk space. Walk the disjoint
    // live ranges in insertion order, moving them only towards lower offsets.
    fn reclaim_ram(&mut self) {
        let disk = self.spilled();
        let pieces = &mut self.pieces[..self.count];
        let mut read = disk;
        let mut write = disk;
        while let Some(p) = pieces
            .iter_mut()
            .filter(|p| p.inserted && p.start + p.len > read)
            .min_by_key(|p| p.start)
        {
            let start = p.start.max(disk);
            read = p.start + p.len;
            if start != write {
                self.added
                    .copy_within(start - disk..read - disk, write - disk);
                p.start = write;
            }
            write += read - start;
        }
        self.used = write - disk;
    }

    fn drop_unused_draft<D: Blocks>(&mut self, v: &mut Volume<D>) -> Result<()> {
        let disk = self.spilled();
        let pieces = &mut self.pieces[..self.count];
        if self.draft.is_some() && !pieces.iter().any(|p| p.inserted && p.start < disk) {
            v.discard_draft()?;
            self.draft = None;
            self.padding = 0;
            for p in pieces.iter_mut().filter(|p| p.inserted) {
                p.start -= disk;
            }
        }
        Ok(())
    }

    // Retain references to the unchanged prefix and suffix. Only rebuild the
    // edited interval, using a second chain until every byte has been read.
    fn compact<D: Blocks>(&mut self, v: &mut Volume<D>) -> Result<()> {
        let spans = &self.pieces[..self.count];
        let prefix = spans
            .first()
            .filter(|s| !s.inserted && s.start == 0)
            .map_or(0, |s| s.len);
        let suffix = spans
            .last()
            .filter(|s| !s.inserted && s.start + s.len == self.source.len)
            .map_or(0, |s| s.len)
            .min(self.length - prefix);
        let length = self.length - prefix - suffix;
        let padding = if prefix == self.source.len {
            v.draft_padding(prefix)
        } else {
            0
        };
        let mut offset = prefix;
        let mut pad = padding;
        let next = v.compact_draft(padding + length, |vol, out| {
            let n = pad.min(out.len());
            out[..n].fill(0);
            pad -= n;
            self.fill(vol, &mut offset, &mut out[n..])
        })?;
        self.draft = Some(next);
        self.padding = padding;
        self.used = 0;
        self.count = 0;
        for span in [
            Span {
                start: 0,
                len: prefix,
                inserted: false,
            },
            Span {
                start: 0,
                len: length,
                inserted: true,
            },
            Span {
                start: self.source.len - suffix,
                len: suffix,
                inserted: false,
            },
        ] {
            if span.len != 0 {
                self.pieces[self.count] = span;
                self.count += 1;
            }
        }
        Ok(())
    }

    // Stop at the first page boundary, including in an extremely long line.
    pub fn page<D: Blocks>(
        &mut self,
        v: &mut Volume<D>,
        start: Position,
        out: &mut [u8; PAGE],
    ) -> Result<(usize, Position)> {
        let mut pos = start;
        let mut n = 0;
        while pos.offset < self.length && n < PAGE && pos.line - start.line < ROWS {
            let bytes = self.chunk(v, pos.offset)?;
            for &b in &bytes[..bytes.len().min(PAGE - n)] {
                out[n] = b;
                pos.offset += 1;
                n += 1;
                if b == b'\n' {
                    pos.line += 1;
                    if pos.line - start.line == ROWS {
                        break;
                    }
                }
            }
        }
        if let Err(e) = core::str::from_utf8(&out[..n]) {
            if e.error_len().is_some() || pos.offset == self.length {
                return Err("not UTF-8");
            }
            pos.offset -= n - e.valid_up_to();
            n = e.valid_up_to();
        }
        if !start.continued {
            self.anchor = start;
        }
        if n != 0 {
            pos.continued = out[n - 1] != b'\n';
        }
        Ok((n, pos))
    }

    // KMP state spans source blocks, the on-disk draft and in-RAM edits.
    // For a very long line start the page at the match, not 8 KiB before it.
    pub fn find<D: Blocks>(
        &mut self,
        v: &mut Volume<D>,
        mut pos: Position,
        needle: &[u8],
    ) -> Result<Position> {
        if needle.is_empty() || needle.len() > 512 {
            return Err("usage: :/ TEXT");
        }
        let mut prefix = [0u16; 512];
        let mut k = 0;
        for i in 1..needle.len() {
            while k > 0 && needle[i] != needle[k] {
                k = prefix[k - 1] as usize;
            }
            if needle[i] == needle[k] {
                k += 1;
            }
            prefix[i] = k as u16;
        }
        k = 0;
        let mut line = pos;
        while pos.offset < self.length {
            for &b in self.chunk(v, pos.offset)? {
                pos.offset += 1;
                if b == b'\n' {
                    pos.line += 1;
                    pos.continued = false;
                    line = pos;
                }
                while k > 0 && needle[k] != b {
                    k = prefix[k - 1] as usize;
                }
                if needle[k] == b {
                    k += 1;
                }
                if k == needle.len() {
                    if pos.offset - line.offset > PAGE {
                        line.offset = pos.offset - k;
                        line.continued = true;
                    }
                    return Ok(line);
                }
            }
        }
        Err("text not found")
    }

    fn next_line<D: Blocks>(&mut self, v: &mut Volume<D>, mut pos: usize) -> Result<usize> {
        if pos >= self.length {
            return Err(NO_LINE);
        }
        while pos < self.length {
            let chunk = self.chunk(v, pos)?;
            if let Some(i) = chunk.iter().position(|&b| b == b'\n') {
                return Ok(pos + i + 1);
            }
            pos += chunk.len();
        }
        Ok(pos)
    }

    pub fn line<D: Blocks>(&mut self, v: &mut Volume<D>, line: usize) -> Result<Position> {
        if line == 0 {
            return Err(NO_LINE);
        }
        let start = if line >= self.anchor.line {
            self.anchor
        } else {
            FIRST
        };
        let mut offset = start.offset;
        for _ in start.line..line {
            offset = self.next_line(v, offset)?;
        }
        Ok(Position {
            line,
            offset,
            continued: false,
        })
    }

    fn boundary(&mut self, pos: usize) -> usize {
        let (i, skip) = self.locate(pos);
        if skip == 0 {
            return i;
        }
        let p = self.pieces[i];
        self.pieces.copy_within(i + 1..self.count, i + 2);
        self.pieces[i].len = skip;
        self.pieces[i + 1] = Span {
            start: p.start + skip,
            len: p.len - skip,
            ..p
        };
        self.count += 1;
        i + 1
    }

    fn splice<D: Blocks>(
        &mut self,
        v: &mut Volume<D>,
        start: usize,
        end: usize,
        text: Option<&[u8]>,
    ) -> Result<()> {
        self.replace(v, start, end, text.unwrap_or_default(), text.is_some())
    }
    pub fn replace<D: Blocks>(
        &mut self,
        v: &mut Volume<D>,
        start: usize,
        end: usize,
        data: &[u8],
        newline: bool,
    ) -> Result<()> {
        if self.closed {
            return Err(SAVED);
        }
        if end > self.length || start > end {
            return Err("range");
        }
        let n = data.len() + usize::from(newline);
        let size = self.length - (end - start) + n;
        if size > self.capacity {
            return Err(FULL);
        }
        let limit = self.added.len().min(PENDING);
        if n > limit {
            return Err("line too long");
        }
        if self.count + 3 > LIMIT {
            self.compact(v)?;
        } else if self.used + n > limit {
            self.reclaim_ram();
            self.drop_unused_draft(v)?;
            if self.used + n > limit {
                let room = self
                    .draft
                    .as_ref()
                    .map_or(self.used, |d| v.draft_room(d.len));
                if room < self.used + n - limit {
                    return Err(FULL);
                }
                self.spill(v, room.min(self.used))?;
            }
        }
        let inserted_at = self.spilled() + self.used;
        let i = self.boundary(start);
        let j = self.boundary(end);
        let mut next = i;
        if n != 0 {
            self.added[self.used..self.used + data.len()].copy_from_slice(data);
            if newline {
                self.added[self.used + n - 1] = b'\n';
            }
            if i != 0
                && self.pieces[i - 1].inserted
                && self.pieces[i - 1].start + self.pieces[i - 1].len == inserted_at
            {
                self.pieces[i - 1].len += n;
            } else {
                next += 1;
            }
        }
        self.pieces.copy_within(j..self.count, next);
        if next != i {
            self.pieces[i] = Span {
                start: inserted_at,
                len: n,
                inserted: true,
            };
        }
        self.count = self.count - j + next;
        self.used += n;
        self.length = size;
        if start < self.anchor.offset {
            self.anchor = FIRST;
        }
        self.dirty = true;
        self.pending = true;
        Ok(())
    }

    pub fn change<D: Blocks>(
        &mut self,
        v: &mut Volume<D>,
        op: &[u8],
        line: usize,
        text: &[u8],
    ) -> Result<()> {
        if op == b"append" {
            return self.splice(v, self.length, self.length, Some(text));
        }
        let pos = self.line(v, line)?.offset;
        match op {
            b":i" => self.splice(v, pos, pos, Some(text)),
            b":r" | b":d" => {
                let end = self.next_line(v, pos)?;
                self.splice(v, pos, end, if op == b":d" { None } else { Some(text) })
            }
            _ => Err("unknown editor command"),
        }
    }

    fn save_changes<D: Blocks>(&mut self, v: &mut Volume<D>, path: &[u8]) -> Result<()> {
        let spans = &self.pieces[..self.count];
        if self.length == 0 {
            return v.write(path, &[]);
        }
        if let Some(draft) = &self.draft {
            if let Some(prefix) = self.direct_prefix() {
                if self.padding == v.draft_padding(prefix) {
                    self.spill(v, self.used.min(v.draft_room(draft.len)))?;
                    return v.publish_draft(path, prefix, self.length, &self.added[..self.used]);
                }
            }
        }
        if let [s] = spans {
            if s.inserted && self.draft.is_none() {
                return v.write(path, &self.added[s.start..s.start + s.len]);
            }
            if !s.inserted && s.start == 0 && s.len == self.source.len {
                return v.discard_point(self.point);
            }
        }
        if let [a, b] = spans {
            if self.draft.is_none()
                && !a.inserted
                && a.len == self.source.len
                && b.inserted
                && b.len <= PAGE
            {
                return v.append(path, &self.added[b.start..b.start + b.len]);
            }
        }
        // Multiple aligned edits may be far apart. Use one journal transaction
        // and a fresh cursor: rollback must not poison the editor's cached data.
        if self.length == self.source.len && self.draft.is_none() {
            let mut off = 0;
            let aligned = spans.iter().all(|p| {
                let valid = p.inserted || p.start == off;
                off += p.len;
                valid
            });
            if aligned {
                let mut cursor = v.open_cursor(path)?;
                let mut pos = 0;
                let parts = spans.iter().filter_map(|p| {
                    let at = pos;
                    pos += p.len;
                    p.inserted
                        .then(|| (at, &self.added[p.start..p.start + p.len]))
                });
                match v.patch_many(&mut cursor, parts) {
                    Err("transaction overflow") => (),
                    result => return result,
                }
            }
        }
        if let Some(p) = spans
            .first()
            .filter(|p| !p.inserted && p.start == 0 && p.len >= 512)
        {
            let mut offset = p.len;
            return v.replace_tail(path, p.len, self.length, |vol, out| {
                self.fill(vol, &mut offset, out)
            });
        }
        let mut offset = 0;
        v.replace_stream(path, self.length, |vol, out| {
            self.fill(vol, &mut offset, out)
        })
    }

    pub fn save<D: Blocks>(&mut self, v: &mut Volume<D>, path: &[u8]) -> Result<()> {
        if self.closed {
            return Err(SAVED);
        }
        self.drop_unused_draft(v)?;
        v.publishing(self.point, |v| self.save_changes(v, path))?;
        self.point = 0;
        self.dirty = false;
        self.pending = false;
        self.closed = true;
        let source = v.open_cursor(path).map_err(|_| SAVED)?;
        v.discard_draft().map_err(|_| SAVED)?;
        self.closed = false;
        self.draft = None;
        self.padding = 0;
        self.source = source;
        self.pieces[0] = Span {
            start: 0,
            len: self.length,
            inserted: false,
        };
        self.count = usize::from(self.length != 0);
        self.dirty = false;
        self.used = 0;
        Ok(())
    }
}
