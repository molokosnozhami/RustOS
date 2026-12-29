#![no_std]
#![no_main]
mod rustos;
use rustos::*;

#[no_mangle]
pub unsafe extern "C" fn app_main(
    argc: usize,
    argv: *const *const u8,
    _envp: *const *const u8,
) -> i32 {
    print("Привет, RustOS! v1 PID=".as_bytes());
    let mut v = pid();
    let mut digits = [0; 10];
    let mut i = digits.len();
    loop {
        i -= 1;
        digits[i] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    print(&digits[i..]);
    print(b"\n");
    for i in 0..argc {
        let p = unsafe { *argv.add(i) };
        let mut n = 0;
        while unsafe { *p.add(n) } != 0 {
            n += 1;
        }
        let bytes = unsafe { core::slice::from_raw_parts(p, n) };
        print(b"arg: ");
        print(bytes);
        print(b"\n");
    }
    0
}
