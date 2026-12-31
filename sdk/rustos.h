#pragma once
#include "abi.h"
#include <stdint.h>
#include <stddef.h>

typedef struct {
    uint64_t id, size, directory;
} FileInfo;
_Static_assert(sizeof(FileInfo) == 24, "ABI layout");
static inline int64_t call(uint64_t nr, uint64_t a, uint64_t b, uint64_t c, uint64_t d,
                           uint64_t e) {
    register uint64_t fourth __asm__("r10") = d;
    register uint64_t fifth __asm__("r8") = e;
    __asm__ volatile("int $0x80"
                     : "+a"(nr)
                     : "D"(a), "S"(b), "d"(c), "r"(fourth), "r"(fifth)
                     : "memory", "cc");
    return (int64_t)nr;
}
static inline size_t len(const char *p) {
    size_t n = 0;
    while (p[n])
        ++n;
    return n;
}
static inline int64_t pid(void) { return call(SYS_PID, 0, 0, 0, 0, 0); }
static inline int64_t time_ms(void) { return call(SYS_TIME, 0, 0, 0, 0, 0); }
static inline int64_t sleep_ms(uint64_t n) { return call(SYS_SLEEP, n, 0, 0, 0, 0); }
typedef struct {
    uint32_t fd, event;
} WaitSource;
_Static_assert(sizeof(WaitSource) == 8, "wait ABI");
// Bit i: source i ready. Zero: deadline. Negative: -errno.
static inline int64_t wait_any(const WaitSource *sources, size_t count, uint64_t until) {
    return call(SYS_WAIT_ANY, (uintptr_t)sources, count, until, WAIT_VERSION, 0);
}
// No queued signal: -EAGAIN if the child has no pending v1 wait.
static inline int64_t wait_cancel(uint32_t child) {
    return call(SYS_WAIT_CANCEL, child, 0, 0, 0, 0);
}
static inline int64_t pages(int64_t delta) { return call(SYS_PAGES, delta, 0, 0, 0, 0); }
static inline int64_t spawn(const char *av, size_t n) {
    return call(SYS_SPAWN, (uintptr_t)av, n, 0, 0, 0);
}
static inline int64_t exec(const char *av, size_t n) {
    return call(SYS_EXEC, (uintptr_t)av, n, 0, 0, 0);
}
// Explicit profile switch. Both argument blocks contain NUL-terminated
// strings; the caller provides every byte including the final NUL.
static inline int64_t prepare_linux(const char *av, size_t n, const char *env,
                                    size_t bytes, uint32_t batch, int trace) {
    return call(SYS_LINUX_PREPARE, (uintptr_t)av, n, (uintptr_t)env, bytes,
                batch | ((uint64_t)(trace != 0) << 32));
}
static inline int64_t exec_linux(const char *av, size_t n, const char *env, size_t bytes) {
    return call(SYS_LINUX_EXEC, (uintptr_t)av, n, (uintptr_t)env, bytes, 0);
}
static inline int64_t wait(int64_t child) { return call(SYS_WAIT, child, 0, 0, 0, 0); }
static inline int64_t open(const char *p, uint64_t flags) {
    return call(SYS_OPEN, (uintptr_t)p, len(p), flags, 0, 0);
}
static inline int64_t read(int fd, void *b, size_t n) {
    return call(SYS_READ, fd, (uintptr_t)b, n, 0, 0);
}
static inline int64_t write(int fd, const void *b, size_t n) {
    return call(SYS_WRITE, fd, (uintptr_t)b, n, 0, 0);
}
static inline int64_t seek(int fd, int64_t delta, int whence) {
    return call(SYS_SEEK, fd, delta, whence, 0, 0);
}
static inline int64_t close(int fd) { return call(SYS_CLOSE, fd, 0, 0, 0, 0); }
static inline int64_t dup(int fd) { return call(SYS_DUP, fd, 0, 0, 0, 0); }
static inline int64_t stat(const char *p, FileInfo *out) {
    return call(SYS_STAT, (uintptr_t)p, len(p), (uintptr_t)out, 0, 0);
}
static inline int64_t getcwd(char *out, size_t cap) {
    return call(SYS_GETCWD, (uintptr_t)out, cap, 0, 0, 0);
}
static inline int64_t list(const char *p, uint64_t i, char *out, size_t cap) {
    return call(SYS_LIST, (uintptr_t)p, len(p), i, (uintptr_t)out, cap);
}
static inline int64_t unlink(const char *p) {
    return call(SYS_UNLINK, (uintptr_t)p, len(p), 0, 0, 0);
}
static inline int64_t rename(const char *p, const char *q) {
    return call(SYS_RENAME, (uintptr_t)p, len(p), (uintptr_t)q, len(q), 0);
}
static inline int64_t write_all(int fd, const void *p, size_t n) {
    const char *b = p;
    while (n) {
        int64_t k = write(fd, b, n);
        if (k <= 0)
            return k ? k : -EIO;
        b += k;
        n -= k;
    }
    return 0;
}
static inline void print(const char *s) { write_all(1, s, len(s)); }
static inline int fail(const char *s) {
    write_all(2, s, len(s));
    return 1;
}
static inline void number(uint64_t v) {
    char b[20];
    size_t i = sizeof b;
    do {
        b[--i] = '0' + v % 10;
        v /= 10;
    } while (v);
    write_all(1, b + i, sizeof b - i);
}
int app_main(int argc, char **argv, char **envp);
static inline int64_t tty(int fd, int op) { return call(SYS_TTY, fd, op, 0, 0, 0); }
static inline int64_t info(int kind, int index, void *buf) {
    return call(SYS_INFO, kind, index, (uintptr_t)buf, 128, 0);
}
static inline int64_t directory(const char *p, int op) {
    return call(SYS_DIRECTORY, (uintptr_t)p, len(p), op, 0, 0);
}
static inline int64_t group(int id, int op) { return call(SYS_GROUP, id, op, 0, 0, 0); }
static inline int64_t observe(int id, int block) { return call(SYS_CHECK, id, block, 0, 0, 0); }
static inline int64_t rights(void) { return call(SYS_RIGHTS, 0, 0, 0, 0, 0); }
static inline int64_t spawn_limited(const char *av, size_t n, uint64_t mask, const char *path) {
    return call(SYS_LIMIT, (uintptr_t)av, n, mask, (uintptr_t)path, path ? len(path) : 0);
}
static inline int64_t realtime_utc(void) { return call(SYS_REALTIME, 0, 0, 0, 0, 0); }
static inline int64_t random_bytes(void *dst, size_t n) {
    return call(SYS_RANDOM, (uintptr_t)dst, n, 0, 0, 0);
}
