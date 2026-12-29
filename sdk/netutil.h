#pragma once
#include "common.h"
#include "network.h"

static int problem(int r) {
    switch (-r) {
    case ENODEV:
        return fail("net: no adapter (try --net user)\n");
    case ENETDOWN:
        return fail("net: link down or address changed\n");
    case ENETUNREACH:
        return fail("net: no IPv4 address or route\n");
    case ETIMEDOUT:
        return fail("net: timeout\n");
    case ECONNREFUSED:
        return fail("net: connection refused\n");
    case ECONNRESET:
        return fail("net: connection reset\n");
    case ENOMEM:
        return fail("net: out of memory\n");
    case EADDRINUSE:
        return fail("net: port in use or no free port\n");
    case EMFILE:
        return fail("net: descriptor limit\n");
    case EMSGSIZE:
        return fail("net: datagram too large\n");
    default:
        return report("net", r);
    }
}
static void ipstr(char *out, uint32_t a) {
    for (int i = 24; i >= 0; i -= 8) {
        if (i != 24)
            *out++ = '.';
        out += decimal(out, (a >> i) & 255);
    }
}
static inline void show(uint32_t a) {
    char s[16];
    ipstr(s, a);
    print(s);
}
static int parse4(const char *s, uint32_t *out) {
    uint32_t v = 0;
    for (int i = 0; i < 4; i++) {
        int n = 0;
        if (*s < '0' || *s > '9')
            return 0;
        do {
            n = 10 * n + *s++ - '0';
            if (n > 255)
                return 0;
        } while (*s >= '0' && *s <= '9');
        v = (v << 8) | n;
        if (i < 3 && *s++ != '.')
            return 0;
    }
    if (*s)
        return 0;
    *out = v;
    return 1;
}
static uint16_t get16(const unsigned char *p) { return (p[0] << 8) | p[1]; }
static void put16(unsigned char *p, uint16_t v) {
    p[0] = v >> 8;
    p[1] = v;
}
