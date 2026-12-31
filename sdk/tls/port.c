// getrandom 0.2 (Linux x86_64 build target, linux_disable_fallback)
// uses libc::syscall(SYS_getrandom, dst, len, 0). No libc, /dev fallback
// or raw Linux syscall is present in the guest binary.
#include "network.h"
#include <stdarg.h>
static int last_error;
int *__errno_location(void) { return &last_error; }
long syscall(long nr, ...) {
    last_error = EIO;
    if (nr != 318)
        return -1;
    va_list ap;
    va_start(ap, nr);
    void *p = va_arg(ap, void *);
    size_t n = va_arg(ap, size_t);
    int flags = va_arg(ap, int);
    va_end(ap);
    if (flags != 0)
        return -1;
    if (n > 256)
        n = 256;
    return random_bytes(p, n) == (long)n ? (long)n : -1;
}
int tls_net(int fd, void *p, size_t n, int send, int64_t until) {
    return net_io(fd, p, n > 8192 ? 8192 : n, send, until);
}
// Some prebuilt liballoc objects retain unreachable unwind landing pads.
_Noreturn void _Unwind_Resume(void *unused) {
    (void)unused;
    call(SYS_EXIT, 101, 0, 0, 0, 0);
    __builtin_trap();
}
