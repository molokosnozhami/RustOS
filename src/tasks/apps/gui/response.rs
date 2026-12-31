//! Opt-in COM1 trace. At most one outstanding key per traced window,
//! one transferred region per seat. Contention is a miss, never a sample.
use super::*;
use core::fmt::Write;

#[derive(Default)]
pub(super) struct Trace {
    enabled: bool,
    serial: u32,
    pending: Option<Mark>,
}

pub(super) struct Mark {
    id: u32,
    seq: u32,
    key: u32,
    start: u64,
    delivered: bool,
    published: Option<u64>,
    area: [u32; 4],
    canvas: u64,
    complete: bool,
}

impl Drop for Mark {
    fn drop(&mut self) {
        if !self.complete {
            let _ = write!(crate::Serial, "response id={} seq={} key={} missed\r\n",
                self.id, self.seq, self.key);
        }
    }
}

fn covers(a: [u32; 4], b: [u32; 4]) -> bool {
    a[0] <= b[0] && a[1] <= b[1] && a[0]+a[2] >= b[0]+b[2] && a[1]+a[3] >= b[1]+b[3]
}

impl Trace {
    pub fn enable(&mut self, on: bool) {
        self.enabled = on;
        self.pending = None;
    }
    pub fn enqueue(&mut self, id: u32, e: &mut [u32;8], full: bool) {
        if self.enabled && e[0] == 2 {
            self.serial = self.serial.wrapping_add(1).max(1);
            e[7] = self.serial;
            let mark = Mark { id, seq: self.serial, key:e[2], start:idle::now(),
                delivered:false, published:None, area:[0;4], canvas:0, complete:false };
            if !full && self.pending.is_none() {
                self.pending = Some(mark);
            }
        }
    }
    pub fn deliver(&mut self, event: &[u32;8]) {
        if let Some(mark) = &mut self.pending {
            if event[0] == 2 && event[7] == mark.seq {
                mark.delivered = true;
            }
        }
    }
    pub fn publish(&mut self, seq: u32, dirty: [u32;4]) {
        if let Some(mark) = &mut self.pending {
            if mark.published.is_some() {
                // A later publication replaced this surface before composition.
                self.pending = None;
            } else if mark.delivered && mark.seq == seq {
                mark.published = Some(idle::now());
                mark.area = dirty;
            }
        }
    }
    fn transfer(&mut self, spec:[u32;8], canvas:u64) -> Option<Mark> {
        let mark = self.pending.as_mut()?;
        mark.published?;
        if !covers(spec[..4].try_into().unwrap(), mark.area) {
            return None;
        }
        mark.area[0] = mark.area[0] - spec[0] + spec[4];
        mark.area[1] = mark.area[1] - spec[1] + spec[5];
        mark.canvas = canvas;
        self.pending.take()
    }
}

// Called only after a successful copy (including all SMP lanes).
pub(super) fn copied(op:u64, id:u32, spec:[u32;8], canvas:u64) {
    with(|s| {
        if op == 5 {
            let mark = window(s,id).ok().and_then(|w| w.trace.transfer(spec,canvas));
            if let Ok(seat) = session(s) {
                let [_,_,w,h,x,y,_,_] = spec;
                if seat.response.as_ref().is_some_and(|m| {
                    let [a,b,c,d] = m.area;
                    m.canvas == canvas && a < x+w && x < a+c && b < y+h && y < b+d
                }) {
                    seat.response = None;
                }
                if seat.response.is_none() { seat.response = mark; }
            }
        } else if let Ok(seat) = session(s) {
            if let Some(m) = &mut seat.response {
                if m.canvas == canvas && covers(spec[..4].try_into().unwrap(),m.area) {
                    let end = idle::now();
                    let _ = write!(crate::Serial,
                        "response id={} seq={} key={} publish_ms={} screen_ms={}\r\n",
                        m.id, m.seq, m.key, (m.published.unwrap()-m.start)*TICK_MS,
                        (end-m.start)*TICK_MS);
                    m.complete = true;
                    seat.response = None;
                }
            }
        }
    });
}
