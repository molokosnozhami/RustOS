#![no_std]
#![no_main]
#[path = "../sdk/rustos.rs"]
mod rustos;
use rustos::*;

macro_rules! check {
    ($e:expr) => {
        if !$e {
            return line!() as i32;
        }
    };
}

// Invoked by EXEC from a restricted C process. guard is the PID of a
// prepared task belonging to the original unrestricted test runner.
#[no_mangle]
pub unsafe extern "C" fn app_main(argc: usize, argv: *const *const u8, _: *const *const u8) -> i32 {
    check!(argc == 2);
    let mut guard = 0u64;
    for i in 0..10 {
        let c = *(*argv.add(1)).add(i);
        check!(c.is_ascii_digit());
        guard = guard * 10 + u64::from(c - b'0');
    }
    let mut data = [0; 8];
    let deny = -(EACCES as i64);
    check!(rights() == CAP_FILE as i64);
    check!(dup(0) < 0 && dup(1) < 0 && dup(2) < 0 && dup(3) < 0);
    check!(open("/qa-a", O_WRITE | O_TRUNC) == deny);
    check!(open("/qa-ab", O_READ) == deny && list("/", 0, &mut data) == deny);
    check!(call(SYS_GUI, [1, 0, 0, 0, 0]) == deny);
    check!(call(SYS_TTY, [0, 5, 0, 0, 0]) == deny);
    check!(call(SYS_SOCKET, [0, 2, 0, 0, 0]) == deny);
    check!(call(SYS_GROUP, [guard, 4, 0, 0, 0]) < 0);
    check!(wait_any(&[WaitSource::child(guard as u32)], 0) < 0);
    let fd = open("/qa-a", O_READ);
    check!(fd >= 0 && read(fd as u32, &mut data) == 5 && &data[..5] == b"alpha");
    check!(close(fd as u32) == 0);
    73
}
