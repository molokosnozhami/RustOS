#pragma once
#include "rustos.h"
typedef struct {
    uint64_t present, link, mac, address, prefix, gateway, dns, dhcp, lease;
    uint64_t rx, rx_bytes, tx, tx_bytes, drops, full, refused, active, bytes, peak, limit; // 0: no quota
    uint64_t icmp_errors, last_icmp;
} NetInfo;
_Static_assert(sizeof(NetInfo) == 176, "net ABI");
enum { TCP4 = 1, UDP4 = 2, ECHO4 = 3, READABLE = 1, WRITABLE = 2 };
static inline int net_info(NetInfo *n) { return call(SYS_NET, 0, (uintptr_t)n, 0, 0, 0); }
static inline int net_socket(int type) { return call(SYS_SOCKET, 0, type, 0, 0, 0); }
static inline int net_bind(int fd, uint32_t ip, uint16_t port) {
    return call(SYS_SOCKET, 1, fd, ip, port, 0);
}
static inline int net_connect(int fd, uint32_t ip, uint16_t port) {
    return call(SYS_SOCKET, 2, fd, ip, port, 0);
}
static inline int net_wait(int fd, int mask, uint64_t until) {
    if (mask < READABLE || mask > (READABLE | WRITABLE))
        return -EINVAL;
    WaitSource sources[] = {{fd, WAIT_READ}, {fd, WAIT_WRITE}};
    int r = wait_any(sources + (mask == WRITABLE), mask == 3 ? 2 : 1, until);
    if (!r)
        return until ? -ETIMEDOUT : -EAGAIN;
    return r > 0 && mask == WRITABLE ? WRITABLE : r;
}
static inline int net_shutdown(int fd) { return call(SYS_SOCKET, 4, fd, 0, 0, 0); }
static inline int net_listen(int fd) { return call(SYS_SOCKET, 5, fd, 0, 0, 0); }
static inline int net_accept(int fd) { return call(SYS_SOCKET, 6, fd, 0, 0, 0); }
static inline int64_t net_peer(int fd) { return call(SYS_SOCKET, 7, fd, 0, 0, 0); }
static inline int64_t net_local(int fd) { return call(SYS_SOCKET, 8, fd, 0, 0, 0); }
static inline int net_io(int fd, void *buf, size_t n, int sending, int64_t until) {
    for (;;) {
        int r = net_wait(fd, sending ? WRITABLE : READABLE, until);
        if (r < 0)
            return r;
        r = sending ? write(fd, buf, n) : read(fd, buf, n);
        if (r != -EAGAIN)
            return r;
        if (time_ms() >= until)
            return -ETIMEDOUT;
    }
}
