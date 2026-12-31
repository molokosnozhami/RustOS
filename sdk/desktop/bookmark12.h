// Fixed-name UTF-8 file; no general namespace or file descriptor grant.
// Carry the version of the last successful read. A concurrent edit (also
// through the editor) makes the next replacement return -EBUSY, not erase it.
#pragma once
#define BOOKMARK12_MAX 8192
static uint64_t bookmark12_revision;
static inline int bookmark12_read(char *buf, int cap) {
    return gui(63, 0, buf, cap > BOOKMARK12_MAX ? BOOKMARK12_MAX : cap,
               (uintptr_t)&bookmark12_revision);
}
static inline int bookmark12_write(const char *buf, int n) {
    return gui(63, 1, buf, n, (uintptr_t)&bookmark12_revision);
}
