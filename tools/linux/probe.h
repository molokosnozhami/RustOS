// Linux x86-64 ABI probes, independent of the RustOS SDK. No libc startup.
// Pass the *original* initial stack to probe(). It must be 16-byte aligned.
#include <asm/unistd_64.h>
__asm__(".text\n"
        ".globl _start\n"
        "_start:\n"
        "mov %rsp,%rdi\n"
        "and $-16,%rsp\n"
        "call probe\n"
        "mov %eax,%edi\n"
        "mov $60,%eax\n"
        "syscall\n"
        "ud2\n");

static inline long raw(long nr, long a, long b, long c, long d) {
    register long fourth __asm__("r10") = d;
    __asm__ volatile ("syscall" : "+a"(nr) : "D"(a), "S"(b), "d"(c), "r"(fourth)
                      : "rcx", "r11", "cc", "memory");
    return nr;
}

static inline int output(int fd, const char *p, long left) {
    while (left) {
        long n = raw(__NR_write, fd, (long)p, left, 0);
        if (n <= 0 || n > left)
            return 1;
        p += n;
        left -= n;
    }
    return 0;
}
