// A direct child is interrupted once, then completes a fresh timer normally.
#![no_std]
#![no_main]
#[path = "../sdk/rustos.rs"]
mod rustos;
use rustos::*;
#[no_mangle]
pub extern "C" fn app_main(argc: usize, _: usize, _: usize) -> i32 {
    if argc > 1 {
        if wait_any(&[], u64::MAX) != -(EINTR as i64) {
            return 1;
        }
        let end = time_ms() + 30;
        return if wait_any(&[], end) == 0 && time_ms() >= end { 7 } else { 2 };
    }
    let id = spawn(b"/bin/wrust\0child\0");
    if id < 0 {
        return 3;
    }
    let id = id as u32;
    let end = time_ms() + 3000;
    loop {
        match wait_cancel(id) {
            0 => break,
            e if e == -(EAGAIN as i64) && time_ms() < end => { sleep_ms(10); }
            _ => return 4,
        }
    }
    let sources = [WaitSource::child(id), WaitSource::CHILD];
    if wait_any(&sources, end) != 3 || wait(id) != 7 || wait_cancel(id) != -(ECHILD as i64) {
        return 5;
    }
    print(b"PASS Rust EINTR retry child\n");
    0
}
