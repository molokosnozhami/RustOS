//! Read-only graph walk. The host supplies sparse visited sets; no bitmap
//! proportional to disk capacity is allocated in the guest.
use super::*;
#[allow(dead_code)]
impl<D: Blocks> Volume<D> {
    pub fn audit(
        &mut self,
        mut mark: impl FnMut(u64) -> bool,
        mut owner: impl FnMut(u64) -> bool,
    ) -> Result<[u64; 6]> {
        if !self.read_only {
            return Err("audit requires read-only mount");
        }
        let f = self.fmt;
        let high = f.get(&self.h, f.high);
        let mut visited = 0;
        let mut claim = |id| {
            if !(START..high).contains(&id) {
                return Err("link outside allocated space");
            }
            if !mark(id) {
                return Err("cycle or overlapping block chains");
            }
            visited += 1;
            Ok(())
        };
        let mut counts = [0u64; 6];
        for i in 0..self.log_len() {
            if self.slot(f.get(&self.h, f.record(i))) != Some(i) {
                return Err("duplicate journal target");
            }
        }
        for b in 0..f.buckets {
            let field = f.index + b * f.word;
            let mut id = f.get(&self.h, field);
            while id != 0 {
                claim(id)?;
                let p = self.node(id)?;
                let parent = f.get(&p, f.parent);
                if f.bucket(parent, f.name(&p)) != field
                    || self.child(parent, f.name(&p))? != Some(id)
                {
                    return Err("invalid or duplicate directory entry");
                }
                let mut ancestor = parent;
                for _ in 0..=f.get(&self.h, f.count) {
                    if ancestor == ROOT {
                        break;
                    }
                    if !(START..high).contains(&ancestor) {
                        return Err("invalid parent");
                    }
                    let node = self.node(ancestor)?;
                    let up = f.get(&node, f.parent);
                    if f.get(&node, 0) != DIR || self.child(up, f.name(&node))? != Some(ancestor) {
                        return Err("orphan directory");
                    }
                    ancestor = up;
                }
                if ancestor != 0 {
                    return Err("directory cycle");
                }
                self.audit_chain(&p, &mut claim)?;
                counts[0] += 1;
                id = f.get(&p, f.link);
            }
        }
        if counts[0] != f.get(&self.h, f.count) {
            return Err("directory count mismatch");
        }
        let staged = f.get(&self.h, STAGING);
        if staged > 1 {
            return Err(BAD);
        }
        if staged != 0 {
            let p = self.page(TEMP)?;
            if f.get(&p, 0) != FILE {
                return Err("invalid staging owner");
            }
            self.audit_chain(&p, &mut claim)?;
            counts[1] += 1;
        }
        let draft = f.get(&self.h, DRAFT);
        if draft != 0 {
            claim(draft)?;
            let (_, p) = self.draft_node()?;
            self.audit_chain(&p, &mut claim)?;
            counts[1] += 1;
        }
        let mut id = f.get(&self.h, DRAFT - f.word);
        while id != 0 {
            claim(id)?;
            let p = self.spool_node(id)?;
            self.audit_chain(&p, &mut claim)?;
            if f.get(&p, 0) == spool::SNAPSHOT {
                let key = long(&p, f.text + 8);
                if key == 0 || key > long(&self.h, 8) || !owner(key) {
                    return Err("bad recovery generation");
                }
                self.validate_point(key)?;
                counts[2] += 1;
            } else {
                let pid = f.get(&p, f.parent);
                if !owner(pid | 1 << 63) {
                    return Err("duplicate spool PID");
                }
                counts[1] += 1;
            }
            id = f.get(&p, f.link);
        }
        id = f.get(&self.h, f.head);
        while id != 0 {
            claim(id)?;
            id = f.get(&self.page(id)?, 0);
            counts[3] += 1;
        }
        counts[4] = high - START - visited;
        counts[5] = long(&self.h, 8);
        if counts[4] != 0 {
            return Err("lost allocated blocks");
        }
        if counts[3] + f.get(&self.h, 16) - high != f.get(&self.h, f.free) {
            return Err("free space mismatch");
        }
        Ok(counts)
    }
    fn audit_chain(&mut self, p: &Sector, claim: &mut impl FnMut(u64) -> Result<()>) -> Result<()> {
        let f = self.fmt;
        let mut id = f.get(p, f.first);
        let mut last = 0;
        for _ in 0..f.extra(long(p, f.len) as usize) {
            claim(id)?;
            last = id;
            id = f.get(&self.page(id)?, 0);
        }
        if id != 0 || last != f.get(p, f.last) {
            return Err("wrong chain length or tail");
        }
        Ok(())
    }
}
