//! Standalone GUI v1 example. No direct framebuffer or C runtime.
#![no_std]
#![no_main]
mod rustos;
use rustos::*;
fn gui(op: u64, ptr: u64, n: u64, arg: u64) -> i64 {
    unsafe { call(SYS_GUI, [op, 0, ptr, n, arg]) }
}
#[no_mangle]
pub extern "C" fn app_main() -> i32 {
    let title = "Мозаика · Rust";
    if gui(20, title.as_ptr() as u64, title.len() as u64, 1) < 0 {
        return 1;
    }
    let mut base = 0;
    let mut size = 0;
    let mut w = 0;
    let mut h = 0;
    let mut shift = 0;
    loop {
        let mut e = [0u32; 8];
        if gui(21, e.as_mut_ptr() as u64, 0, u64::MAX) < 0 {
            return 1;
        }
        match e[0] {
            5 => return 0,
            1 => {
                w = e[1];
                h = e[2];
                let count = (w * h).div_ceil(1024) as i64;
                let addr = unsafe { pages(count - size) };
                if addr < 0 {
                    return 12;
                }
                if size == 0 {
                    base = addr
                }
                size = count;
            }
            2 | 4 => shift += 1,
            10 => {} // Restore a previously hidden surface.
            _ => continue,
        }
        if size == 0 {
            continue;
        }
        let colors = [0x142738, 0x20394b, 0x63dfbd, 0x398a85, 0xf1c889];
        let px = unsafe { core::slice::from_raw_parts_mut(base as *mut u32, (w * h) as usize) };
        for y in 0..h {
            for x in 0..w {
                let (a, b) = (x / 32, y / 32);
                let i = (a * 7 + b * 3 + ((x % 32 + y % 32) / 32) + shift) % 5;
                px[(y * w + x) as usize] = colors[i as usize];
            }
        }
        let r = [0, 0, w, h, w, h, 0, 0];
        if gui(22, r.as_ptr() as u64, 0, base as u64) < 0 {
            return 1;
        }
    }
}
