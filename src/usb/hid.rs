use super::Kind;
use crate::{
    idle::{self, Input},
    video,
};

#[derive(Default, Clone, Copy)]
pub struct State {
    keys: [u8; 8],
    buttons: u8,
    repeat: u8,
    due: u64,
    pub reports: usize,
}
fn scan(code: u8, up: bool) {
    if code == 0 {
        return;
    }
    if code & 128 != 0 {
        idle::inject(Input::Scan(0xe0))
    }
    idle::inject(Input::Scan(code & 127 | if up { 128 } else { 0 }));
}
fn key(usage: u8) -> u8 {
    match usage {
        4..=29 => [
            30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38, 50, 49, 24, 25, 16, 19, 31, 20, 22, 47,
            17, 45, 21, 44,
        ][usage as usize - 4],
        30..=39 => usage - 28,
        40..=57 => [
            28, 1, 14, 15, 57, 12, 13, 26, 27, 43, 43, 39, 40, 41, 51, 52, 53, 58,
        ][usage as usize - 40],
        58..=67 => usage + 1,
        68 => 87,
        69 => 88,
        73..=82 => 128 | [82, 71, 73, 83, 79, 81, 77, 75, 80, 72][usage as usize - 73],
        88 => 128 | 28,
        100 => 86,
        _ => 0,
    }
}
impl State {
    fn keyboard(&mut self, keys: [u8; 8]) {
        if keys[2..].iter().any(|k| (1..=3).contains(k)) {
            return;
        }
        for &usage in &self.keys[2..] {
            if usage != 0 && !keys[2..].contains(&usage) {
                scan(key(usage), true);
                if self.repeat == usage {
                    self.repeat = 0
                }
            }
        }
        for (i, k) in [29, 42, 56, 0, 157, 54, 184, 0].into_iter().enumerate() {
            if (self.keys[0] ^ keys[0]) & (1 << i) != 0 {
                scan(k, keys[0] & (1 << i) == 0)
            }
        }
        for &usage in &keys[2..] {
            if usage != 0 && !self.keys[2..].contains(&usage) {
                scan(key(usage), false);
                if (4..=56).contains(&usage) || (73..=82).contains(&usage) {
                    self.repeat = usage;
                    self.due = idle::now() + 45;
                }
            }
        }
        self.keys = keys;
    }
    pub fn release(&mut self) {
        self.keyboard([0; 8]);
        if self.buttons != 0 && video::active() {
            idle::inject(Input::PointerLost)
        }
        self.buttons = 0;
    }
    pub fn process(&mut self, kind: Kind, r: [u8; 8], n: usize) {
        if n > 0 {
            self.reports += 1
        }
        match kind {
            Kind::Keyboard => {
                if n == 8 {
                    self.keyboard(r)
                }
                if self.repeat != 0 && idle::now() >= self.due {
                    scan(key(self.repeat), false);
                    self.due = idle::now() + 4;
                }
            }
            Kind::Mouse if n >= 3 && video::active() => {
                let dx = r[1] as i8;
                let dy = (r[2] as i8).saturating_neg();
                self.buttons = r[0] & 7;
                let flags = 8 | self.buttons | ((dx < 0) as u8) << 4 | ((dy < 0) as u8) << 5;
                idle::mouse_packet([flags, dx as u8, dy as u8, if n >= 4 { r[3] } else { 0 }]);
            }
            _ => (),
        }
    }
}
